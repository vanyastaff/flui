//! What a list refuses when it records it (ADR-0306 §4, ADR-0465 §2).
//!
//! [`DrawOp::is_finite`] checks every `f64` an op holds, its path's points and
//! its paint's values, and [`DrawOp::every_paint`] each paint's gradient
//! against [`Shader::check_stops`]; [`replacement`] decides, by the op's kind,
//! what a list records in place of an op that fails a check or arrives under
//! a transform it refuses ([`TransformRefusal`]). All three match every
//! variant with no wildcard, so a new variant states its check and its
//! refusal. [`DrawOp::drops_mask_filter`] names the ops a list keeps without
//! their paint's mask filter (ADR-0455 §2), with no wildcard either.

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Offset, Point, RRect, RSuperellipse, Radius, Rect};

use super::box_shadow::BoxShadowSide;
use super::command::DrawOp;
use super::payload::StoredPayload;
use crate::paint::ColorFilter;
use crate::paint::{ClipOp, DashPattern, ImageShader, Paint, Shader};
use crate::styling::Color;

/// What a list did not record as given: the ops it refused at record, by
/// reason, and the draws it kept but whose mask filter no engine route
/// draws.
///
/// A refused draw is left out, a refused clip clips everything until its
/// scope's restore, a save-layer refused for its transform or geometry opens
/// unbounded (while one refused only for its paint's gradient keeps its finite
/// bounds with the shader stripped), and a scope marker
/// under a refused transform is kept under the identity (ADR-0306 §4,
/// ADR-0465 §2). A draw counted in
/// [`dropped_mask_filters`](Self::dropped_mask_filters) is not refused: it is
/// recorded whole and draws sharp (ADR-0455 §2). The counts saturate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RefusedOps {
    /// Ops recorded under a transform with a non-finite element.
    pub transform: usize,
    /// Ops holding a non-finite value.
    pub geometry: usize,
    /// Ops recorded under a finite transform with a perspective row
    /// ([`Matrix4::has_perspective_row`]): a canvas command draws only under
    /// an affine map of its plane, and a `Transform3d` layer draws a subtree
    /// under a camera (ADR-0437 §2).
    pub perspective: usize,
    /// Ops holding a finite paint whose gradient breaks the rule
    /// [`Shader::check_stops`] states: no colour, a stop count other than the
    /// colour count, or a stop below the one before it.
    pub gradients: usize,
    /// Draws the list kept whole whose paint's mask filter no engine route
    /// draws, so each draws sharp: an image, an atlas, a vertex mesh, an arc
    /// or a double rounded rectangle (ADR-0455 §2). None of them is refused. A paragraph holds no paint, so
    /// no mask filter reaches text.
    pub dropped_mask_filters: usize,
}

impl RefusedOps {
    /// Whether the list refused no op and kept no draw without its mask
    /// filter: every count is zero.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.transform == 0
            && self.geometry == 0
            && self.perspective == 0
            && self.gradients == 0
            && self.dropped_mask_filters == 0
    }

    /// How many ops were refused for a value that is not finite, in the
    /// transform or in the op, saturating. A perspective refusal is not one:
    /// what the list kept is finite.
    #[must_use]
    pub const fn non_finite(&self) -> usize {
        self.transform.saturating_add(self.geometry)
    }

    /// Every count of `self` and `other`, saturating.
    #[must_use]
    pub(crate) const fn saturating_add(self, other: Self) -> Self {
        Self {
            transform: self.transform.saturating_add(other.transform),
            geometry: self.geometry.saturating_add(other.geometry),
            perspective: self.perspective.saturating_add(other.perspective),
            gradients: self.gradients.saturating_add(other.gradients),
            dropped_mask_filters: self
                .dropped_mask_filters
                .saturating_add(other.dropped_mask_filters),
        }
    }

    pub(crate) fn count(&mut self, reason: RefusalReason) {
        let slot = match reason {
            RefusalReason::Transform => &mut self.transform,
            RefusalReason::Geometry => &mut self.geometry,
            RefusalReason::Perspective => &mut self.perspective,
            RefusalReason::Gradient => &mut self.gradients,
        };
        *slot = slot.saturating_add(1);
    }

    /// Counts a kept draw whose paint's mask filter is not drawn
    /// ([`DrawOp::drops_mask_filter`]).
    pub(crate) fn count_dropped_mask_filter(&mut self) {
        self.dropped_mask_filters = self.dropped_mask_filters.saturating_add(1);
    }
}

/// Why an op was refused: the count of [`RefusedOps`] it lands in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RefusalReason {
    /// The transform it was recorded under has a non-finite element.
    Transform,
    /// The op holds a non-finite value.
    Geometry,
    /// The transform it was recorded under is finite and has a perspective
    /// row.
    Perspective,
    /// Its values are finite and a paint's gradient breaks
    /// [`Shader::check_stops`].
    Gradient,
}

/// What a list checks of a paint, once, when a canvas interns it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PaintVerdict {
    /// Every value of the paint is finite ([`paint_finite`]).
    pub(crate) finite: bool,
    /// The paint's shader, when it is a gradient, meets
    /// [`Shader::check_stops`].
    pub(crate) stops_hold: bool,
}

impl PaintVerdict {
    /// The verdict on `paint` as it stands.
    pub(crate) fn of(paint: &Paint) -> Self {
        Self {
            finite: paint_finite(paint),
            stops_hold: paint
                .shader
                .as_ref()
                .is_none_or(|shader| shader.check_stops().is_ok()),
        }
    }

    /// Whether the list records an op holding this paint.
    pub(crate) const fn admits(self) -> bool {
        self.finite && self.stops_hold
    }
}

/// Why a transform refuses every op recorded under it: what a canvas keeps
/// beside its matrix, recomputed whenever the matrix changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TransformRefusal {
    /// An element is not finite. A product with such a matrix stays non-finite
    /// until a restore or `set_transform` replaces it.
    NonFinite,
    /// The matrix is finite and has a perspective row. A later factor can
    /// clear it (`camera * camera.inverse()` may leave none), so it is read
    /// from the product, never carried over.
    Perspective,
}

impl TransformRefusal {
    /// The refusal `matrix` imposes, `None` when ops record under it. A
    /// non-finite matrix is answered first: `has_perspective_row` reads only
    /// finite ones.
    pub(crate) fn of(matrix: &Matrix4) -> Option<Self> {
        if !matrix_finite(matrix) {
            Some(Self::NonFinite)
        } else if matrix.has_perspective_row() {
            Some(Self::Perspective)
        } else {
            None
        }
    }

    /// The reason an op refused under this transform counts under.
    pub(crate) const fn reason(self) -> RefusalReason {
        match self {
            Self::NonFinite => RefusalReason::Transform,
            Self::Perspective => RefusalReason::Perspective,
        }
    }
}

/// What a list records in place of a refused op, and whether the refusal counts.
pub(crate) enum Replacement {
    /// Nothing is recorded; the refusal counts.
    Omitted,
    /// `op` is recorded under the identity; the refusal counts.
    Replaced(DrawOp),
    /// A scope marker, kept under the identity: it holds no geometry, so nothing
    /// is lost and nothing counts.
    Marker(DrawOp),
}

/// What replaces `op`, refused by its kind for `reason` (ADR-0306 §4,
/// ADR-0465 §2).
///
/// A clip of either [`ClipOp`] becomes an intersection with an empty
/// rectangle, so what follows it draws nothing until its scope's restore. A
/// save-layer opens unbounded and keeps its `RestoreLayer` paired; under a
/// perspective row its paint is transparent `SrcOver`, so its restore changes
/// no pixel whatever its blend mode, colour filter or content.
pub(crate) fn replacement(op: DrawOp, reason: RefusalReason) -> Replacement {
    match op {
        DrawOp::ClipRect { clip_behavior, .. }
        | DrawOp::ClipRRect { clip_behavior, .. }
        | DrawOp::ClipRSuperellipse { clip_behavior, .. }
        | DrawOp::ClipPath { clip_behavior, .. } => Replacement::Replaced(DrawOp::ClipRect {
            rect: Rect::ZERO,
            clip_op: ClipOp::Intersect,
            clip_behavior,
        }),
        DrawOp::SaveLayer { .. } if reason == RefusalReason::Perspective => {
            Replacement::Replaced(DrawOp::SaveLayer {
                bounds: None,
                paint: Arc::new(Paint::fill(Color::TRANSPARENT)),
            })
        }
        DrawOp::SaveLayer { bounds, paint } => {
            let bounds = if reason == RefusalReason::Gradient {
                bounds
            } else {
                None
            };
            let paint = if PaintVerdict::of(&paint).admits() {
                paint
            } else {
                Arc::new(
                    Paint::fill(paint.color)
                        .with_blend_mode(paint.blend_mode)
                        .with_anti_alias(paint.anti_alias),
                )
            };
            Replacement::Replaced(DrawOp::SaveLayer { bounds, paint })
        }
        DrawOp::Save => Replacement::Marker(DrawOp::Save),
        DrawOp::Restore => Replacement::Marker(DrawOp::Restore),
        DrawOp::RestoreLayer => Replacement::Marker(DrawOp::RestoreLayer),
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
        | DrawOp::BoxShadow { .. }
        | DrawOp::Arc { .. }
        | DrawOp::DRRect { .. }
        | DrawOp::Points { .. }
        | DrawOp::Vertices { .. }
        | DrawOp::Color { .. }
        | DrawOp::Paint { .. }
        | DrawOp::Atlas { .. }
        | DrawOp::Spatial { .. } => Replacement::Omitted,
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
            DrawOp::BoxShadow { side, offset, .. } => {
                offset_finite(offset)
                    && match side {
                        BoxShadowSide::Outer => true,
                        BoxShadowSide::Inset { spread } => spread.is_finite(),
                    }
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

    /// Whether `holds` answers `true` for every paint this op holds; an op
    /// without a paint passes.
    pub(crate) fn every_paint(&self, holds: impl Fn(&Arc<Paint>) -> bool) -> bool {
        match self {
            DrawOp::Line { paint, .. }
            | DrawOp::Rect { paint, .. }
            | DrawOp::RRect { paint, .. }
            | DrawOp::RSuperellipse { paint, .. }
            | DrawOp::Circle { paint, .. }
            | DrawOp::Oval { paint, .. }
            | DrawOp::Path { paint, .. }
            | DrawOp::Arc { paint, .. }
            | DrawOp::DRRect { paint, .. }
            | DrawOp::Points { paint, .. }
            | DrawOp::Vertices { paint, .. }
            | DrawOp::Paint { paint }
            | DrawOp::SaveLayer { paint, .. } => holds(paint),
            DrawOp::Image { paint, .. }
            | DrawOp::ImageRegion { paint, .. }
            | DrawOp::ImageRepeat { paint, .. }
            | DrawOp::ImageNineSlice { paint, .. }
            | DrawOp::ImageFiltered { paint, .. }
            | DrawOp::Atlas { paint, .. } => paint.as_ref().is_none_or(holds),
            DrawOp::ClipRect { .. }
            | DrawOp::ClipRRect { .. }
            | DrawOp::ClipRSuperellipse { .. }
            | DrawOp::ClipPath { .. }
            | DrawOp::Paragraph { .. }
            | DrawOp::ParagraphShadow { .. }
            | DrawOp::Texture { .. }
            | DrawOp::Shadow { .. }
            | DrawOp::BoxShadow { .. }
            | DrawOp::Color { .. }
            | DrawOp::Spatial { .. }
            | DrawOp::RestoreLayer
            | DrawOp::Save
            | DrawOp::Restore => true,
        }
    }

    /// Whether this op's paint holds a mask filter no engine route draws: an
    /// image, an atlas, a vertex mesh, an arc or a double rounded rectangle.
    /// ADR-0455 §2 blurs the other shapes, paths and lines; such an op draws
    /// sharp and counts in [`RefusedOps::dropped_mask_filters`].
    pub(crate) fn drops_mask_filter(&self) -> bool {
        let blurs = |paint: &Paint| paint.mask_filter.is_some();
        match self {
            DrawOp::Image { paint, .. }
            | DrawOp::ImageRegion { paint, .. }
            | DrawOp::ImageRepeat { paint, .. }
            | DrawOp::ImageNineSlice { paint, .. }
            | DrawOp::ImageFiltered { paint, .. }
            | DrawOp::Atlas { paint, .. } => paint.as_deref().is_some_and(blurs),
            DrawOp::Vertices { paint, .. }
            | DrawOp::Arc { paint, .. }
            | DrawOp::DRRect { paint, .. } => blurs(paint),
            DrawOp::ClipRect { .. }
            | DrawOp::ClipRRect { .. }
            | DrawOp::ClipRSuperellipse { .. }
            | DrawOp::ClipPath { .. }
            | DrawOp::Line { .. }
            | DrawOp::Rect { .. }
            | DrawOp::RRect { .. }
            | DrawOp::RSuperellipse { .. }
            | DrawOp::Circle { .. }
            | DrawOp::Oval { .. }
            | DrawOp::Path { .. }
            | DrawOp::Paragraph { .. }
            | DrawOp::ParagraphShadow { .. }
            | DrawOp::Texture { .. }
            | DrawOp::Shadow { .. }
            | DrawOp::BoxShadow { .. }
            | DrawOp::Points { .. }
            | DrawOp::Color { .. }
            | DrawOp::Paint { .. }
            | DrawOp::Spatial { .. }
            | DrawOp::SaveLayer { .. }
            | DrawOp::RestoreLayer
            | DrawOp::Save
            | DrawOp::Restore => false,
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
    match shader.unwrap_color_space().0 {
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
        Shader::InColorSpace { .. } => {
            unreachable!("ColorSpaceGradient holds only a flat gradient")
        }
        Shader::Fragment(fragment) => fragment.is_finite(),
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
