//! Non-finite input is refused when it is recorded (ADR-0306 §4).
//!
//! [`DrawOp::is_finite`] checks every `f64` an op holds, its path's points and
//! its paint's values; [`refusal`] decides, by the op's kind, what a list
//! records in place of an op that fails the check or arrives under a
//! non-finite transform. Both match every variant with no wildcard, so a new
//! variant states its check and its refusal.

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Offset, Point, RRect, RSuperellipse, Radius, Rect};

use super::command::DrawOp;
use super::payload::StoredPayload;
use crate::paint::ColorFilter;
use crate::paint::{ClipOp, DashPattern, ImageShader, Paint, Shader};

/// How many ops a list refused because they were not finite, by reason.
///
/// A refused draw is left out, a refused clip clips everything, a refused
/// save-layer opens unbounded, and a scope marker under a non-finite
/// transform is kept under the identity (ADR-0306 §4). The counts saturate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct NonFiniteOps {
    /// Ops recorded under a transform with a non-finite element.
    pub transform: usize,
    /// Ops holding a non-finite value.
    pub geometry: usize,
}

impl NonFiniteOps {
    /// Whether nothing was refused.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.transform == 0 && self.geometry == 0
    }

    /// Both counts of `self` and `other`, saturating.
    #[must_use]
    pub(crate) const fn saturating_add(self, other: Self) -> Self {
        Self {
            transform: self.transform.saturating_add(other.transform),
            geometry: self.geometry.saturating_add(other.geometry),
        }
    }
}

/// Why an op was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NonFinite {
    /// The transform it was recorded under has a non-finite element.
    Transform,
    /// The op holds a non-finite value.
    Geometry,
}

impl NonFiniteOps {
    pub(crate) fn count(&mut self, reason: NonFinite) {
        let slot = match reason {
            NonFinite::Transform => &mut self.transform,
            NonFinite::Geometry => &mut self.geometry,
        };
        *slot = slot.saturating_add(1);
    }
}

/// What a list records in place of a refused op, and whether the refusal counts.
pub(crate) enum Refused {
    /// Nothing is recorded; the refusal counts.
    Omitted,
    /// `op` is recorded under the identity; the refusal counts.
    Replaced(DrawOp),
    /// A scope marker, kept under the identity: it holds no geometry, so nothing
    /// is lost and nothing counts.
    Marker(DrawOp),
}

/// What replaces `op`, refused by its kind (ADR-0306 §4).
pub(crate) fn refusal(op: DrawOp) -> Refused {
    match op {
        DrawOp::ClipRect { clip_behavior, .. }
        | DrawOp::ClipRRect { clip_behavior, .. }
        | DrawOp::ClipRSuperellipse { clip_behavior, .. }
        | DrawOp::ClipPath { clip_behavior, .. } => Refused::Replaced(DrawOp::ClipRect {
            rect: Rect::ZERO,
            clip_op: ClipOp::Intersect,
            clip_behavior,
        }),
        DrawOp::SaveLayer { paint, .. } => {
            let paint = if paint_finite(&paint) {
                paint
            } else {
                Arc::new(
                    Paint::fill(paint.color)
                        .with_blend_mode(paint.blend_mode)
                        .with_anti_alias(paint.anti_alias),
                )
            };
            Refused::Replaced(DrawOp::SaveLayer {
                bounds: None,
                paint,
            })
        }
        DrawOp::Save => Refused::Marker(DrawOp::Save),
        DrawOp::Restore => Refused::Marker(DrawOp::Restore),
        DrawOp::RestoreLayer => Refused::Marker(DrawOp::RestoreLayer),
        DrawOp::Line { .. }
        | DrawOp::Rect { .. }
        | DrawOp::RRect { .. }
        | DrawOp::RSuperellipse { .. }
        | DrawOp::Circle { .. }
        | DrawOp::Oval { .. }
        | DrawOp::Path { .. }
        | DrawOp::Paragraph { .. }
        | DrawOp::ParagraphShadow { .. }
        | DrawOp::Image { .. }
        | DrawOp::ImageRegion { .. }
        | DrawOp::ImageRepeat { .. }
        | DrawOp::ImageNineSlice { .. }
        | DrawOp::ImageFiltered { .. }
        | DrawOp::Texture { .. }
        | DrawOp::Shadow { .. }
        | DrawOp::InsetShadow { .. }
        | DrawOp::Arc { .. }
        | DrawOp::DRRect { .. }
        | DrawOp::Points { .. }
        | DrawOp::Vertices { .. }
        | DrawOp::Color { .. }
        | DrawOp::Paint { .. }
        | DrawOp::Atlas { .. }
        | DrawOp::Spatial { .. } => Refused::Omitted,
    }
}

impl DrawOp {
    /// Whether every value this op holds is finite: coordinates, radii,
    /// angles, elevation, opacity, source and tile rectangles, an atlas's
    /// transforms, vertices and texture coordinates, a path's points, and its
    /// paint's values.
    ///
    /// `paint_finite` answers for a paint; the canvas answers from the
    /// verdict it took once, when it interned the paint.
    #[expect(
        clippy::match_same_arms,
        reason = "one arm per `DrawOp` variant family keeps each op's finiteness checks beside its fields"
    )]
    pub(crate) fn is_finite(&self, paint_finite: impl Fn(&Arc<Paint>) -> bool) -> bool {
        let optional_paint = |paint: &Option<Arc<Paint>>| paint.as_ref().is_none_or(&paint_finite);
        match self {
            DrawOp::ClipRect { rect, .. } => rect_finite(rect),
            // A payload is checked apart, by `payload_finite`.
            DrawOp::ClipRRect { .. }
            | DrawOp::ClipRSuperellipse { .. }
            | DrawOp::ClipPath { .. } => true,
            DrawOp::Line { p1, p2, paint } => {
                point_finite(p1) && point_finite(p2) && paint_finite(paint)
            }
            DrawOp::Rect { rect, paint } | DrawOp::Oval { rect, paint } => {
                rect_finite(rect) && paint_finite(paint)
            }
            DrawOp::RRect { paint, .. }
            | DrawOp::RSuperellipse { paint, .. }
            | DrawOp::Path { paint, .. }
            | DrawOp::DRRect { paint, .. } => paint_finite(paint),
            DrawOp::Circle {
                center,
                radius,
                paint,
            } => point_finite(center) && radius.is_finite() && paint_finite(paint),
            DrawOp::Paragraph { offset, .. } | DrawOp::ParagraphShadow { offset, .. } => {
                offset_finite(offset)
            }
            DrawOp::Image { dst, paint, .. } | DrawOp::ImageRepeat { dst, paint, .. } => {
                rect_finite(dst) && optional_paint(paint)
            }
            DrawOp::ImageRegion { paint, .. } | DrawOp::ImageNineSlice { paint, .. } => {
                optional_paint(paint)
            }
            DrawOp::ImageFiltered { dst, paint, .. } => rect_finite(dst) && optional_paint(paint),
            DrawOp::Texture { .. } => true,
            DrawOp::Shadow { elevation, .. } => elevation.is_finite(),
            DrawOp::InsetShadow { offset, spread, .. } => {
                offset_finite(offset) && spread.is_finite()
            }
            DrawOp::Arc {
                rect,
                start_angle,
                sweep_angle,
                paint,
                ..
            } => {
                rect_finite(rect)
                    && start_angle.is_finite()
                    && sweep_angle.is_finite()
                    && paint_finite(paint)
            }
            DrawOp::Points { points, paint, .. } => {
                points.iter().all(point_finite) && paint_finite(paint)
            }
            // The mesh is its payload's to check; the blend mode is a finite enum.
            DrawOp::Vertices {
                mesh: _,
                blend_mode: _,
                paint,
            } => paint_finite(paint),
            DrawOp::Color { .. } => true,
            DrawOp::Paint { paint } => paint_finite(paint),
            DrawOp::Atlas { paint, .. } => optional_paint(paint),
            DrawOp::Spatial { dst, .. } => rect_finite(dst),
            DrawOp::SaveLayer { bounds, paint } => {
                bounds.as_ref().is_none_or(rect_finite) && paint_finite(paint)
            }
            DrawOp::RestoreLayer | DrawOp::Save | DrawOp::Restore => true,
        }
    }
}

/// Whether every value of `paint` is finite: stroke width, dash intervals and
/// phase, and its shader's coordinates, radii, angles and stops.
pub(crate) fn paint_finite(paint: &Paint) -> bool {
    paint.stroke_width.is_finite()
        && paint.stroke_miter_limit.is_finite()
        && paint.mask_filter.is_none_or(|f| f.sigma().is_finite())
        && paint.dash_pattern.as_ref().is_none_or(dash_finite)
        && paint.shader.as_ref().is_none_or(shader_finite)
}

/// Whether every element of `matrix` is finite.
pub(crate) fn matrix_finite(matrix: &Matrix4) -> bool {
    matrix.m.iter().all(|value| value.is_finite())
}

fn dash_finite(dash: &DashPattern) -> bool {
    dash.phase.is_finite() && dash.intervals.iter().all(|value| value.is_finite())
}

fn stops_finite(stops: Option<&Vec<f64>>) -> bool {
    stops.is_none_or(|stops| stops.iter().all(|value| value.is_finite()))
}

fn shader_finite(shader: &Shader) -> bool {
    match shader {
        Shader::LinearGradient {
            from, to, stops, ..
        } => offset_finite(from) && offset_finite(to) && stops_finite(stops.as_ref()),
        Shader::RadialGradient {
            center,
            radius,
            stops,
            focal,
            focal_radius,
            ..
        } => {
            offset_finite(center)
                && radius.is_finite()
                && stops_finite(stops.as_ref())
                && focal.as_ref().is_none_or(offset_finite)
                && focal_radius.is_none_or(f64::is_finite)
        }
        Shader::SweepGradient {
            center,
            stops,
            start_angle,
            end_angle,
            ..
        } => {
            offset_finite(center)
                && stops_finite(stops.as_ref())
                && start_angle.is_finite()
                && end_angle.is_finite()
        }
        Shader::Solid { .. } => true,
        Shader::Image(ImageShader { transform, .. }) => transform
            .as_ref()
            .is_none_or(|rows| rows.iter().flatten().all(|value| value.is_finite())),
        Shader::InColorSpace { shader, .. } => shader_finite(shader),
        Shader::Fragment(fragment) => fragment
            .uniform_bytes()
            .as_chunks::<4>()
            .0
            .iter()
            .all(|&bytes| f32::from_ne_bytes(bytes).is_finite()),
    }
}

fn color_filter_finite(filter: &ColorFilter) -> bool {
    match filter {
        ColorFilter::Matrix(matrix) => matrix.values.iter().all(|value| value.is_finite()),
        ColorFilter::Mode { .. }
        | ColorFilter::LinearToSrgbGamma
        | ColorFilter::SrgbToLinearGamma => true,
    }
}

fn point_finite(point: &Point<f64>) -> bool {
    point.x.is_finite() && point.y.is_finite()
}

/// Whether every value of a payload an op names is finite.
pub(crate) fn payload_finite(payload: &StoredPayload) -> bool {
    match payload {
        StoredPayload::Path(path) => path.is_finite(),
        StoredPayload::RRect(rrect) => rrect_finite(rrect),
        StoredPayload::RSuperellipse(rse) => rsuperellipse_finite(rse),
        StoredPayload::NestedRRects(rrects) => {
            rrect_finite(&rrects.outer) && rrect_finite(&rrects.inner)
        }
        StoredPayload::ImageRegion(region) => {
            rect_finite(&region.src)
                && rect_finite(&region.dst)
                && region.tile.as_ref().is_none_or(rect_finite)
                && region.filter.as_ref().is_none_or(color_filter_finite)
        }
        StoredPayload::ImageNineSlice(slice) => {
            rect_finite(&slice.center_slice) && rect_finite(&slice.dst)
        }
        StoredPayload::Texture(placement) => {
            rect_finite(&placement.dst)
                && placement.src.as_ref().is_none_or(rect_finite)
                && placement.opacity.is_finite()
        }
        StoredPayload::Vertices(mesh) => {
            mesh.vertices.iter().all(point_finite)
                && mesh
                    .tex_coords
                    .as_ref()
                    .is_none_or(|coords| coords.iter().all(point_finite))
        }
        StoredPayload::Atlas(atlas) => {
            atlas.sprites.iter().all(rect_finite) && atlas.transforms.iter().all(matrix_finite)
        }
        StoredPayload::ColorFilter(filter) => color_filter_finite(filter),
        StoredPayload::Spatial(spatial) => match spatial {
            super::payload::SpatialPlacement::Scene3d(scene) => scene.is_finite(),
            super::payload::SpatialPlacement::CardScene3d(group) => group.is_finite(),
        },
    }
}
fn offset_finite(offset: &Offset<f64>) -> bool {
    offset.dx.is_finite() && offset.dy.is_finite()
}

fn rect_finite(rect: &Rect<f64>) -> bool {
    point_finite(&rect.min) && point_finite(&rect.max)
}

fn radius_finite(radius: Radius<f64>) -> bool {
    radius.x.is_finite() && radius.y.is_finite()
}

fn rrect_finite(rrect: &RRect) -> bool {
    rect_finite(&rrect.rect)
        && radius_finite(rrect.top_left)
        && radius_finite(rrect.top_right)
        && radius_finite(rrect.bottom_right)
        && radius_finite(rrect.bottom_left)
}

fn rsuperellipse_finite(shape: &RSuperellipse) -> bool {
    rect_finite(&shape.outer_rect())
        && radius_finite(shape.tl_radius())
        && radius_finite(shape.tr_radius())
        && radius_finite(shape.br_radius())
        && radius_finite(shape.bl_radius())
}
