//! A vertex mesh (`Canvas::draw_vertices`): its streams checked, its strip or fan made one
//! triangle list, and its paint read at each vertex's texture coordinate (ADR-0457 §2).

use flui_foundation::geometry::{Point, Rect};
use flui_painting::{
    VertexMesh,
    paint::{BlendMode, Paint, Shader, VertexBlendMode, VertexMode},
    styling::Color,
};

use super::{
    DrawBatcher, RecordTarget,
    gradients::place_mesh_gradient,
    shader_fills::{ShaderFillShape, program_over},
};
use crate::{
    record::{
        command_ir::{ShaderFillGeometry, ShaderFillPaint, TexturedMeshVertex},
        state_stack::GpuStateStack,
        vertex::Vertex,
    },
    shaders::keys::PipelineKey,
};

impl DrawBatcher {
    /// Draws a vertex mesh (ADR-0457 §2), as Flutter's `Canvas.drawVertices` does.
    ///
    /// A strip or a fan is expanded here to the triangle list it stands for, so the
    /// GPU draws one topology. A paint with a shader is read per fragment at the
    /// interpolated texture coordinate (the position where the mesh has none) and
    /// combined with the vertex colour by `blend_mode` (`Self::draw_shaded_vertices`);
    /// a paint without one, or whose image is not there yet, draws the vertex colours,
    /// or its own colour where the mesh has none.
    ///
    /// # Refusals
    ///
    /// An index past the vertex count is a `GeometryError::VertexIndexOutOfRange`
    /// fault of the list being recorded, which leaves that list out of the frame
    /// (ADR-0463 §2), and a triangle list the recording
    /// budget cannot hold fails it with a `Limit` before the list is built. A
    /// colour or texture-coordinate count that differs from the vertex count, or a
    /// coordinate that is not finite, draws nothing; so does a mesh of fewer than
    /// three indices.
    // Kept a function: CI's `size` job looks for its name in the counter (ADR-0594).
    #[inline(never)]
    pub(crate) fn draw_vertices(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        mesh: &VertexMesh,
        blend_mode: VertexBlendMode,
        paint: &Paint,
    ) {
        if target.segment.recording_result().is_err() {
            return;
        }
        let vertices = mesh.vertices.as_slice();
        let colors = mesh.colors.as_deref();
        let tex_coords = mesh.tex_coords.as_deref();
        let indices = mesh.indices.as_slice();

        if vertices.is_empty() || indices.len() < 3 {
            return;
        }

        if let Some(colors_arr) = colors
            && colors_arr.len() != vertices.len()
        {
            #[cfg(debug_assertions)]
            tracing::error!(
                "DrawVertices: color count ({}) doesn't match vertex count ({})",
                colors_arr.len(),
                vertices.len()
            );
            return;
        }

        if !vertices
            .iter()
            .all(|pos| pos.x.is_finite() && pos.y.is_finite())
        {
            return;
        }

        if let Some(uvs) = tex_coords
            && (uvs.len() != vertices.len()
                || !uvs.iter().all(|uv| uv.x.is_finite() && uv.y.is_finite()))
        {
            return;
        }

        let vertex_count = vertices.len();
        if let Some(&index) = indices
            .iter()
            .find(|&&index| usize::try_from(index).map_or(true, |index| index >= vertex_count))
        {
            target
                .segment
                .budget
                .record_error(crate::record::command_ir::RecordError::Geometry(
                    crate::error::GeometryError::VertexIndexOutOfRange {
                        index,
                        vertex_count,
                    },
                ));
            return;
        }

        // The triangle list's length, checked against the budget before it is built:
        // a strip or a fan of `n` indices is `3(n − 2)`.
        let list_len = match mesh.mode {
            VertexMode::Triangles => indices.len() - indices.len() % 3,
            VertexMode::TriangleStrip | VertexMode::TriangleFan => {
                (indices.len() - 2).saturating_mul(3)
            }
        };
        if list_len == 0
            || !target.segment.budget.admits_elements(
                "vertex mesh triangle list",
                vertex_count.saturating_add(list_len),
            )
        {
            return;
        }
        if u32::try_from(list_len).is_err() {
            target
                .segment
                .budget
                .record_error(crate::record::command_ir::RecordError::Limit {
                    resource: "vertex mesh triangle list",
                    requested: list_len,
                    limit: u32::MAX as usize,
                });
            return;
        }
        self.scratch_indices.clear();
        expand_triangle_list(mesh.mode, indices, &mut self.scratch_indices);

        // An image shader whose image is not there yet leaves the vertex colours.
        let shader = (paint.shader.as_ref())
            .filter(|shader| !matches!(shader, Shader::Image(image) if image.image.is_none()));
        if let Some(shader) = shader {
            let mesh = ShadedMesh {
                vertices,
                colors,
                shader_points: tex_coords.unwrap_or(vertices),
                indices: &self.scratch_indices,
                blend_mode,
            };
            Self::draw_shaded_vertices(target, state, mesh, paint, shader);
            return;
        }
        let default_color = paint.color;
        let gpu_vertices = vertices.iter().enumerate().map(|(i, pos)| {
            let color = colors
                .and_then(|c| c.get(i))
                .copied()
                .unwrap_or(default_color);

            let uv = tex_coords
                .and_then(|tc| tc.get(i))
                .map_or([0.0, 0.0], |p| [p.x, p.y]);

            Vertex {
                position: [(pos.x as f32), (pos.y as f32)],
                color: color.to_rgba_f32_array(),
                tex_coord: (uv).map(|v| v as f32),
            }
        });

        let pipeline_key = if paint.blend_mode == BlendMode::SrcOver {
            PipelineKey::alpha_blend()
        } else {
            PipelineKey::from_paint(paint)
        };

        Self::submit_transformed_geometry(
            target,
            state,
            gpu_vertices,
            &self.scratch_indices,
            pipeline_key,
            crate::device::samples::SingleCoverage::NotNeeded,
        );
    }

    /// Records a mesh `shader` fills, over the mesh's bounds: each vertex carries its unit
    /// position in the bounds, where the shader is read for it, and its colour premultiplied,
    /// which `blend_mode` combines with what is read there.
    ///
    /// An image is read at a point from the origin of the bounds, a program at its `uv`, which
    /// spans the bounds, and a gradient at a place in a box of its own around every point the
    /// vertices name.
    fn draw_shaded_vertices(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        mesh: ShadedMesh<'_>,
        paint: &Paint,
        shader: &Shader,
    ) {
        let ShadedMesh {
            vertices,
            colors,
            shader_points,
            indices,
            blend_mode,
        } = mesh;
        let bounds = bounds_of(vertices);
        if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
            return;
        }
        // A gradient holds a point past its box to the edge of it, where the points here end.
        let sampled = bounds_of(shader_points);
        let room = 1.0 + sampled.width().max(sampled.height()) / 1024.0;
        let sampled = Rect::from_ltrb(
            sampled.left() - room,
            sampled.top() - room,
            sampled.right() + room,
            sampled.bottom() + room,
        );
        let (origin, unit) = match shader {
            Shader::Image(_) => (bounds, [1.0; 2]),
            Shader::Fragment(_) => (bounds, [bounds.width(), bounds.height()]),
            _ => (sampled, [1.0; 2]),
        };
        let shader_point = |point: &Point<f64>| {
            [
                ((point.x - origin.left()) / unit[0]) as f32,
                ((point.y - origin.top()) / unit[1]) as f32,
            ]
        };
        // A finite `f64` that is no `f32` there is dropped as a non-finite one is.
        if !(shader_points.iter()).all(|point| shader_point(point).into_iter().all(f32::is_finite))
        {
            return;
        }
        // A solid shader supplies its whole colour (`Paint::color`).
        let whole = paint.clone().with_color(Color::WHITE);
        let paint = match shader {
            Shader::Solid { .. } => &whole,
            _ => paint,
        };
        let fill = match shader {
            Shader::Image(image) => ShaderFillPaint::Image(image.clone()),
            Shader::Fragment(program) => program_over(bounds, bounds, program),
            gradient => {
                let transform = glam::DMat4::from_cols_array(&state.current_transform_matrix().m);
                let (across, down) = (transform.x_axis.truncate(), transform.y_axis.truncate());
                let pixels = bounds.width() * bounds.height() * across.cross(down).z.abs();
                let Some(placed) = place_mesh_gradient(target, gradient, sampled, pixels) else {
                    return;
                };
                ShaderFillPaint::Gradient(placed)
            }
        };
        Self::push_shader_fill(
            target.segment,
            state,
            bounds,
            paint,
            fill,
            |segment, bounds| {
                let vertex = |(index, (position, point)): (usize, (&Point<f64>, &Point<f64>))| {
                    let color = colors.and_then(|colors| colors.get(index));
                    TexturedMeshVertex {
                        unit: [
                            ((position.x - bounds.left()) / bounds.width()) as f32,
                            ((position.y - bounds.top()) / bounds.height()) as f32,
                        ],
                        shader_point: shader_point(point),
                        color: color.map_or([1.0; 4], |color| {
                            let [r, g, b, a] = color.to_rgba_f32_array();
                            [r * a, g * a, b * a, a]
                        }),
                    }
                };
                let placed = vertices.iter().zip(shader_points).enumerate().map(vertex);
                let drawn = segment.append_textured_mesh(placed, indices)?;
                Some(ShaderFillShape::of(ShaderFillGeometry::TexturedMesh {
                    indices: drawn,
                    blend: colors.map(|_| blend_mode),
                }))
            },
        );
    }
}

/// The checked streams of a mesh a shader fills: its positions, its colours if any, the point
/// the shader is read at for each vertex, its triangle list and how a colour (the destination)
/// combines with what is read (the source).
#[derive(Clone, Copy)]
struct ShadedMesh<'a> {
    vertices: &'a [Point<f64>],
    colors: Option<&'a [Color]>,
    shader_points: &'a [Point<f64>],
    indices: &'a [u32],
    blend_mode: VertexBlendMode,
}

/// The box of `points`, of which there is one at least.
fn bounds_of(points: &[Point<f64>]) -> Rect<f64> {
    let nowhere = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    let [left, top, right, bottom] = points.iter().fold(nowhere, |[l, t, r, b], point| {
        [
            l.min(point.x),
            t.min(point.y),
            r.max(point.x),
            b.max(point.y),
        ]
    });
    Rect::from_ltrb(left, top, right, bottom)
}

/// Appends to `list` the triangle list `indices` stand for under `mode`: a list
/// keeps its whole triangles, a strip's `k`-th triangle is `(i[k], i[k+1], i[k+2])`
/// with every odd one wound back to `(i[k+1], i[k], i[k+2])`, and a fan's turns
/// about `i[0]`.
fn expand_triangle_list(mode: VertexMode, indices: &[u32], list: &mut Vec<u32>) {
    match mode {
        VertexMode::Triangles => {
            list.extend_from_slice(&indices[..indices.len() - indices.len() % 3]);
        }
        VertexMode::TriangleStrip => {
            list.reserve(3 * (indices.len() - 2));
            for (k, triangle) in indices.windows(3).enumerate() {
                if k % 2 == 0 {
                    list.extend_from_slice(triangle);
                } else {
                    list.extend_from_slice(&[triangle[1], triangle[0], triangle[2]]);
                }
            }
        }
        VertexMode::TriangleFan => {
            list.reserve(3 * (indices.len() - 2));
            for pair in indices[1..].windows(2) {
                list.extend_from_slice(&[indices[0], pair[0], pair[1]]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::SegmentPool;
    use super::*;
    use crate::record::command_ir::DrawSegment;

    fn mesh(
        mode: VertexMode,
        vertices: &[Point<f64>],
        tex_coords: Option<&[Point<f64>]>,
        indices: &[u32],
    ) -> VertexMesh {
        VertexMesh::new(
            mode,
            vertices.to_vec(),
            None,
            tex_coords.map(<[Point<f64>]>::to_vec),
            indices.to_vec(),
        )
    }

    const TRIANGLE: [Point<f64>; 3] = [
        Point::new(0.0, 0.0),
        Point::new(10.0, 0.0),
        Point::new(0.0, 10.0),
    ];

    /// An index past the vertex count is recorded as a typed geometry error, and
    /// nothing of the mesh is recorded. With no scope open, as here, the error is
    /// the frame's; inside a list's scope it is the list's fault (ADR-0463 §2).
    ///
    /// Red-check: return before the `record_error` of the index check in
    /// `draw_vertices` and the result stays `Ok`.
    /// ```diff
    /// src/record/batches/vertices.rs
    /// +            return;
    ///              target
    ///                  .segment
    ///                  .budget
    ///                  .record_error(crate::record::command_ir::RecordError::Geometry(
    /// ```
    #[test]
    fn a_vertex_index_past_the_vertex_count_is_refused_at_recording() {
        let mut batcher = DrawBatcher::new();
        let mut segment = Box::new(DrawSegment::new());
        let mut draw_order = Vec::new();
        let mut pool = SegmentPool::new();
        let mut ramps = crate::record::ramps::Ramps::default();
        let mut target = RecordTarget {
            segment: &mut segment,
            order: &mut draw_order,
            pool: &mut pool,
            ramps: &mut ramps,
            blends: crate::shaders::keys::BlendSources::Two,
        };
        let state = GpuStateStack::new();
        let paint = Paint::fill(Color::RED);

        batcher.draw_vertices(
            &mut target,
            &state,
            &mesh(VertexMode::Triangles, &TRIANGLE, None, &[0, 1, 99]),
            VertexBlendMode::Modulate,
            &paint,
        );
        assert!(
            target.segment.vertices.is_empty() && target.segment.tess_batches.is_empty(),
            "an index past the vertex count records no geometry"
        );
        assert!(
            matches!(
                target.segment.budget.error(),
                Some(crate::record::command_ir::RecordError::Geometry(
                    crate::error::GeometryError::VertexIndexOutOfRange {
                        index: 99,
                        vertex_count: 3,
                    }
                ))
            ),
            "{:?}",
            target.segment.budget.error()
        );
        assert!(target.segment.recording_result().is_err());
    }

    /// A strip whose triangle list the budget cannot hold fails the frame with a
    /// `Limit` before the list is built: its `n` indices fit, its `3(n − 2)` do not.
    ///
    /// Red-check: drop the `admits_elements` check and the scratch list grows to
    /// the expansion before the arena refuses it.
    /// ```diff
    /// src/record/batches/vertices.rs
    /// -            || !target.segment.budget.admits_elements(
    /// -                "vertex mesh triangle list",
    /// -                vertex_count.saturating_add(list_len),
    /// -            )
    /// ```
    #[test]
    fn a_strip_expansion_past_the_index_limit_is_refused_before_it_is_built() {
        const STRIP: usize = 1000;
        let mut batcher = DrawBatcher::new();
        let mut segment = Box::new(DrawSegment::new());
        // The strip's own vertices and indices fit; its expansion does not.
        segment.budget = crate::record::budget::RecordingBudget::new(usize::MAX, 2 * STRIP);
        let mut draw_order = Vec::new();
        let mut pool = SegmentPool::new();
        let mut ramps = crate::record::ramps::Ramps::default();
        let mut target = RecordTarget {
            segment: &mut segment,
            order: &mut draw_order,
            pool: &mut pool,
            ramps: &mut ramps,
            blends: crate::shaders::keys::BlendSources::Two,
        };
        let state = GpuStateStack::new();
        let vertices: Vec<Point<f64>> = (0..STRIP)
            .map(|i| Point::new((i / 2) as f64, (i % 2) as f64))
            .collect();
        let indices: Vec<u32> = (0..STRIP as u32).collect();

        batcher.draw_vertices(
            &mut target,
            &state,
            &mesh(VertexMode::TriangleStrip, &vertices, None, &indices),
            VertexBlendMode::Modulate,
            &Paint::fill(Color::RED),
        );
        assert!(
            matches!(
                target.segment.budget.error(),
                Some(crate::record::command_ir::RecordError::Limit {
                    resource: "vertex mesh triangle list",
                    requested,
                    limit,
                }) if requested == STRIP + 3 * (STRIP - 2) && limit == 2 * STRIP
            ),
            "{:?}",
            target.segment.budget.error()
        );
        assert_eq!(
            batcher.scratch_indices.capacity(),
            0,
            "the triangle list is not built"
        );
        assert!(target.segment.vertices.is_empty());
    }

    /// The triangle list a strip and a fan expand to, both windings of a strip
    /// included.
    #[test]
    fn vertex_modes_expand_to_their_triangle_lists() {
        let mut list = Vec::new();
        expand_triangle_list(VertexMode::TriangleStrip, &[0, 1, 2, 3, 4], &mut list);
        assert_eq!(list, [0, 1, 2, 2, 1, 3, 2, 3, 4]);
        list.clear();
        expand_triangle_list(VertexMode::TriangleFan, &[0, 1, 2, 3, 4], &mut list);
        assert_eq!(list, [0, 1, 2, 0, 2, 3, 0, 3, 4]);
        list.clear();
        expand_triangle_list(VertexMode::Triangles, &[0, 1, 2, 3, 4], &mut list);
        assert_eq!(list, [0, 1, 2], "a trailing partial triangle is dropped");
    }

    #[test]
    fn draw_vertices_rejects_non_finite_coords_and_mismatched_streams() {
        let mut batcher = DrawBatcher::new();
        let mut segment = Box::new(DrawSegment::new());
        let mut draw_order = Vec::new();
        let mut pool = SegmentPool::new();
        let mut ramps = crate::record::ramps::Ramps::default();
        let mut target = RecordTarget {
            segment: &mut segment,
            order: &mut draw_order,
            pool: &mut pool,
            ramps: &mut ramps,
            blends: crate::shaders::keys::BlendSources::Two,
        };
        let state = GpuStateStack::new();
        let paint = Paint::fill(Color::RED);
        let tri = TRIANGLE;

        // Non-finite vertex position must be rejected.
        let nan_tri = [
            Point::new(f64::NAN, 0.0),
            Point::new(10.0, 0.0),
            Point::new(0.0, 10.0),
        ];
        batcher.draw_vertices(
            &mut target,
            &state,
            &mesh(VertexMode::Triangles, &nan_tri, None, &[0, 1, 2]),
            VertexBlendMode::Modulate,
            &paint,
        );
        assert!(
            target.segment.vertices.is_empty() && target.segment.tess_batches.is_empty(),
            "non-finite vertex position must be rejected"
        );

        // Non-finite tex_coord must be rejected.
        let bad_uv = [
            Point::new(f64::INFINITY, 0.0),
            Point::new(1.0, 0.0),
            Point::new(0.0, 1.0),
        ];
        batcher.draw_vertices(
            &mut target,
            &state,
            &mesh(VertexMode::Triangles, &tri, Some(&bad_uv), &[0, 1, 2]),
            VertexBlendMode::Modulate,
            &paint,
        );
        assert!(
            target.segment.vertices.is_empty()
                && target.segment.tess_batches.is_empty()
                && target.order.is_empty(),
            "non-finite tex_coord must be rejected"
        );

        // Mismatched tex_coord length must be rejected.
        let short_uv = [Point::new(0.0, 0.0)];
        batcher.draw_vertices(
            &mut target,
            &state,
            &mesh(VertexMode::Triangles, &tri, Some(&short_uv), &[0, 1, 2]),
            VertexBlendMode::Modulate,
            &paint,
        );
        assert!(
            target.segment.vertices.is_empty()
                && target.segment.tess_batches.is_empty()
                && target.order.is_empty(),
            "mismatched tex_coord length must be rejected"
        );
    }
}
