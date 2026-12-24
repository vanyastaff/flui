//! `DrawCommand::bounds` — the per-op geometry a recorded command
//! contributes to its [`DisplayList`](super::DisplayList)'s cached extent —
//! and `DrawCommand::damage_extent`, its conservative ink-covering sibling.

use flui_foundation::geometry::{Matrix4, Offset, Rect, Size};

use super::BlurSigma;
use super::box_shadow::BoxShadowSide;
use super::command::{DrawCommand, DrawOp};
use super::payload::{StoredPayload, resolve};

/// How far a recorded command, or a whole display list, can change pixels.
///
/// The answer a damage producer needs: [`Bounded`](Self::Bounded) covers
/// every pixel the content may touch (ink overflow, stroke joins and blur
/// included), and [`Unbounded`](Self::Unbounded) means the content can reach
/// any pixel its clip lets it — a full-canvas fill, an unbounded save-layer,
/// or a command under a perspective transform whose image this crate does
/// not bound.
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the damage planner handles bounded and unbounded content, and a `_` arm would under-report damage"
)]
pub enum DamageExtent {
    /// Every pixel the content changes lies inside `rect` mapped to the
    /// target, grown there by `spread` times the mapping's largest stretch.
    Bounded {
        /// The content's geometry, ink that scales with it included.
        rect: Rect<f64>,
        /// Ink that reaches equally far in every direction of the target,
        /// however the mapping stretches each axis: a shadow's blur, whose
        /// sigma the renderer takes from the transform's largest scale and
        /// applies isotropically, and a mask filter's blur. Growing `rect`
        /// in its own space instead falls short along an axis the transform
        /// compresses.
        spread: f64,
    },
    /// The content can change any pixel its clip allows.
    Unbounded,
}

impl DamageExtent {
    /// An extent of exactly `rect`, with no isotropic spread.
    #[must_use]
    pub fn rect(rect: Rect<f64>) -> Self {
        Self::Bounded { rect, spread: 0.0 }
    }

    /// The extent of a drawing its painter says stays in `bounds`: anywhere, where the bounds are
    /// not finite.
    pub(crate) fn of_bound(bounds: Rect<f64>) -> Self {
        if bounds.is_finite() {
            Self::rect(Rect::from_points(bounds.min, bounds.max))
        } else {
            Self::Unbounded
        }
    }

    /// [`Self::transformed`] by a translation.
    pub(crate) fn moved(self, by: Offset) -> Self {
        match self {
            Self::Bounded { rect, spread } => {
                let rect = rect.translate_offset(by);
                if rect.is_finite() {
                    Self::Bounded { rect, spread }
                } else {
                    Self::Unbounded
                }
            }
            Self::Unbounded => Self::Unbounded,
        }
    }

    /// The smallest extent covering both; `Unbounded` absorbs everything.
    ///
    /// The larger spread applies to the joined rect, which only ever widens
    /// the answer.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        match (self, other) {
            (
                Self::Bounded {
                    rect: a,
                    spread: sa,
                },
                Self::Bounded {
                    rect: b,
                    spread: sb,
                },
            ) => Self::Bounded {
                rect: a.union(&b),
                spread: sa.max(sb),
            },
            _ => Self::Unbounded,
        }
    }

    /// The extent in the space `matrix` maps into: the rect mapped as a
    /// rect, the spread multiplied by the largest factor `matrix` stretches
    /// a length by. `Unbounded` under a projective `matrix`, whose image of
    /// a rect this crate does not bound, and when the mapped rect or spread
    /// leaves the `f64` range, so no damage is published non-finite.
    #[must_use]
    pub fn transformed(self, matrix: &Matrix4) -> Self {
        match self {
            Self::Bounded { .. } if is_projective(matrix) => Self::Unbounded,
            Self::Bounded { rect, spread } => {
                let rect = matrix.transform_rect(&rect);
                let spread = spread * stretch(matrix);
                if rect.is_finite() && spread.is_finite() {
                    Self::Bounded { rect, spread }
                } else {
                    Self::Unbounded
                }
            }
            Self::Unbounded => Self::Unbounded,
        }
    }

    /// The rect covering every pixel of a bounded extent in its own space:
    /// the rect grown by the spread. `None` for `Unbounded` and for a rect
    /// grown past the `f64` range.
    #[must_use]
    pub fn covering_rect(self) -> Option<Rect<f64>> {
        match self {
            Self::Bounded { rect, spread } => Some(rect.expand(spread)).filter(Rect::is_finite),
            Self::Unbounded => None,
        }
    }
}

/// Whether `matrix` maps the plane projectively rather than affinely.
///
/// `Matrix4::transform_rect` divides by `w`, which is sound only while every
/// corner stays in front of the viewer; a damage extent never relies on it
/// then.
fn is_projective(matrix: &Matrix4) -> bool {
    let m = &matrix.m;
    m[3].abs() > f64::EPSILON || m[7].abs() > f64::EPSILON || (m[15] - 1.0).abs() > f64::EPSILON
}

/// The largest factor the plane part of `matrix` stretches any length by:
/// the spectral norm of its 2x2 linear part.
///
/// Not less than the longer basis column the renderer scales a shadow's
/// sigma by, and submultiplicative, so a spread mapped through a command's
/// transform and then a layer's still covers the blur the renderer draws
/// under their product.
fn stretch(matrix: &Matrix4) -> f64 {
    let [xx, xy, _, _, yx, yy, ..] = matrix.m;
    // The part of the map that turns and scales, and the part that mirrors as well: a length grows
    // the most where the two point one way. No difference of squares here cancels.
    let turns = (xx + yy).hypot(xy - yx);
    let mirrors = (xx - yy).hypot(xy + yx);
    f64::midpoint(turns, mirrors)
}

impl DrawCommand<'_> {
    /// The command's conservative damage extent in the display list's
    /// coordinate space — see [`DrawOp::damage_bounds`]. `None` for ops that
    /// draw nothing (clips and scope markers).
    pub(crate) fn damage_extent(&self) -> Option<DamageExtent> {
        Some(
            self.op
                .damage_bounds(self.payloads)?
                .transformed(self.transform),
        )
    }

    /// The bounding rectangle of this command in the display list's
    /// coordinate space: the op's local bounds mapped through the
    /// command's transform.
    ///
    /// Used to calculate the DisplayList's overall bounds. `None` for ops
    /// that draw nothing or draw everywhere (clips, scope markers, `Color`,
    /// `Paint`).
    pub(crate) fn bounds(&self) -> Option<Rect<f64>> {
        self.op
            .local_bounds(self.payloads)
            .map(|local| self.transform.transform_rect(&local))
    }
}

/// Smallest-enclosing axis-aligned box of a point set, `None` when empty.
fn point_bounds<'a>(
    mut points: impl Iterator<Item = &'a flui_foundation::geometry::Point<f64>>,
) -> Option<Rect<f64>> {
    let first = points.next()?;
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (first.x, first.y, first.x, first.y);
    for point in points {
        min_x = min_x.min(point.x);
        min_y = min_y.min(point.y);
        max_x = max_x.max(point.x);
        max_y = max_y.max(point.y);
    }
    Some(Rect::from_ltrb(min_x, min_y, max_x, max_y))
}

/// The width a line or a point is drawn at: the paint's raw `stroke_width`,
/// whatever its style, and at least one pixel, as the renderer draws it.
fn line_width(paint: &crate::paint::Paint) -> f64 {
    paint.stroke_width.max(1.0)
}

/// How far a stroke `width` wide reaches past a geometry that may turn a
/// corner: two widths (a square cap on top of a corner), or `limit / 2`
/// widths when the joins are mitred under a larger limit, the length of a
/// miter just before it is bevelled (ADR-0455 §3).
fn cornered_stroke_reach(paint: &crate::paint::Paint, width: f64) -> f64 {
    let miter = match paint.stroke_join {
        crate::paint::StrokeJoin::Miter => paint.stroke_miter_limit * 0.5,
        crate::paint::StrokeJoin::Round | crate::paint::StrokeJoin::Bevel => 0.0,
    };
    width * miter.max(2.0)
}

/// `rect` grown by a stroke's `reach`. A reach or a grown edge past the `f64`
/// range leaves an infinite edge, which [`DamageExtent::transformed`] turns
/// into `Unbounded` before the extent leaves the command.
fn stroked_extent(rect: Rect<f64>, reach: f64) -> DamageExtent {
    DamageExtent::rect(rect.expand(reach))
}

/// `extent` spread by the blur of `paint`'s mask filter, for a draw an engine
/// route blurs (ADR-0455 §2): three sigma and a pixel past the ink. The
/// renderer scales `sigma` along each device axis by that axis's row norm of
/// the linear part, which is at most the transform's largest stretch, so the
/// reach is a [`DamageExtent::Bounded`] spread, which the stretch scales.
fn mask_blurred(extent: Option<DamageExtent>, paint: &crate::paint::Paint) -> Option<DamageExtent> {
    match (extent, paint.mask_filter) {
        (Some(DamageExtent::Bounded { rect, spread }), Some(filter)) => {
            Some(DamageExtent::Bounded {
                rect,
                spread: spread + 3.0 * filter.sigma() + 1.0,
            })
        }
        (extent, _) => extent,
    }
}

/// The laid-out box, `size`, of a paragraph or a shadow of one drawn at `offset`.
pub(crate) fn paragraph_box(size: Size<f64>, offset: Offset<f64>) -> Rect<f64> {
    Rect::from_xywh(offset.dx, offset.dy, size.width, size.height)
}

/// How far a paragraph drawn at `offset` reaches: its laid-out box, `size`, with
/// the box its glyphs ink within, `ink`; anywhere when a face gave no bounds to take
/// the ink from.
pub(crate) fn paragraph_extent(
    size: Size<f64>,
    ink: Option<Rect<f64>>,
    offset: Offset<f64>,
) -> DamageExtent {
    ink.map_or(DamageExtent::Unbounded, |ink| {
        let laid_out = paragraph_box(size, offset);
        DamageExtent::rect(laid_out.union(&ink.translate_offset(offset)))
    })
}

/// How far the shadow, blurred by `sigma`, of the glyphs of a paragraph drawn at
/// `offset` reaches: what [`paragraph_extent`] says of them, grown by the blur.
pub(crate) fn paragraph_shadow_extent(
    size: Size<f64>,
    ink: Option<Rect<f64>>,
    offset: Offset<f64>,
    sigma: BlurSigma,
) -> DamageExtent {
    match paragraph_extent(size, ink, offset) {
        DamageExtent::Bounded { rect, .. } => DamageExtent::Bounded {
            rect,
            spread: sigma.reach(),
        },
        DamageExtent::Unbounded => DamageExtent::Unbounded,
    }
}

/// How many elevations a shadow's ink reaches past its path. The GPU's
/// shadow, the analytic instance (`flui-engine`'s
/// `try_draw_analytic_elevation`) and the blurred path alike (ADR-0428),
/// blurs with a sigma of one elevation out to three sigma, around a copy of
/// the shape offset half an elevation down, both scaled by the transform's
/// largest basis scale and applied the same on both axes. The reach is
/// therefore a [`DamageExtent::Bounded`] spread, not a growth of the path's
/// rect.
const SHADOW_REACH: f64 = 3.5;

impl DrawOp {
    /// Whether replaying this op changes the state the ops after it see: a
    /// clip narrows it, a save, a restore or a layer scope opens or closes
    /// one. Every other op only draws.
    pub(crate) fn scopes_replay(&self) -> bool {
        match self {
            Self::ClipRect { .. }
            | Self::ClipRRect { .. }
            | Self::ClipRSuperellipse { .. }
            | Self::ClipPath { .. }
            | Self::SaveLayer { .. }
            | Self::RestoreLayer
            | Self::Save
            | Self::Restore => true,
            Self::Line { .. }
            | Self::Rect { .. }
            | Self::RRect { .. }
            | Self::RSuperellipse { .. }
            | Self::Circle { .. }
            | Self::Oval { .. }
            | Self::Path { .. }
            | Self::Paragraph { .. }
            | Self::ParagraphShadow { .. }
            | Self::Image { .. }
            | Self::ImageRegion { .. }
            | Self::ImageRepeat { .. }
            | Self::ImageNineSlice { .. }
            | Self::ImageFiltered { .. }
            | Self::Texture { .. }
            | Self::Shadow { .. }
            | Self::BoxShadow { .. }
            | Self::Arc { .. }
            | Self::DRRect { .. }
            | Self::Points { .. }
            | Self::Vertices { .. }
            | Self::Color { .. }
            | Self::Paint { .. }
            | Self::Atlas { .. }
            | Self::Spatial { .. } => false,
        }
    }

    /// Whether dropping this op can run a caller's code: a paragraph's font bytes may be a
    /// caller's `Arc<dyn AsRef<[u8]>>`, and a scene's materials hold lists recorded elsewhere.
    /// Every other value an op holds is the framework's own data.
    pub(crate) fn holds_callers_value(&self) -> bool {
        match self {
            Self::Paragraph { .. } | Self::ParagraphShadow { .. } | Self::Spatial { .. } => true,
            Self::ClipRect { .. }
            | Self::ClipRRect { .. }
            | Self::ClipRSuperellipse { .. }
            | Self::ClipPath { .. }
            | Self::SaveLayer { .. }
            | Self::RestoreLayer
            | Self::Save
            | Self::Restore
            | Self::Line { .. }
            | Self::Rect { .. }
            | Self::RRect { .. }
            | Self::RSuperellipse { .. }
            | Self::Circle { .. }
            | Self::Oval { .. }
            | Self::Path { .. }
            | Self::Image { .. }
            | Self::ImageRegion { .. }
            | Self::ImageRepeat { .. }
            | Self::ImageNineSlice { .. }
            | Self::ImageFiltered { .. }
            | Self::Texture { .. }
            | Self::Shadow { .. }
            | Self::BoxShadow { .. }
            | Self::Arc { .. }
            | Self::DRRect { .. }
            | Self::Points { .. }
            | Self::Vertices { .. }
            | Self::Color { .. }
            | Self::Paint { .. }
            | Self::Atlas { .. } => false,
        }
    }

    /// Whether this op and `other` draw one paragraph, held in common, in the same way.
    pub(crate) fn shares_paragraph(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Paragraph { paragraph, .. },
                Self::Paragraph {
                    paragraph: held, ..
                },
            )
            | (
                Self::ParagraphShadow { paragraph, .. },
                Self::ParagraphShadow {
                    paragraph: held, ..
                },
            ) => std::sync::Arc::ptr_eq(paragraph, held),
            _ => false,
        }
    }

    /// Every pixel this op may change, in its own (pre-transform) coordinate
    /// space; `None` for an op that draws nothing.
    ///
    /// Starts from `local_bounds` and widens it wherever that box is
    /// the layout answer rather than the ink:
    ///
    /// - a stroke reaches past its geometry farther than the half width
    ///   `local_bounds` adds: a full width around a rectangle, an oval or a
    ///   rounded box, and around a path, an arc or a polygon of points,
    ///   which turn corners, two widths (a square cap on top of a corner)
    ///   or `limit / 2` widths for joins mitred under a larger limit
    ///   (`cornered_stroke_reach`); a line or a point is stroked whatever
    ///   the paint's style (the renderer reads `stroke_width` as is, at least
    ///   one pixel), so a fill-style line reaches as far as a stroked one;
    /// - an atlas sprite lands where the renderer places it: the sprite's
    ///   size at its transform's translation, joined with the sprite's size
    ///   mapped by the whole transform, not the source rect's position in
    ///   the image (and `Unbounded` when any sprite transform is projective);
    /// - a paragraph's glyphs overflow its laid-out box (ascenders under a
    ///   tight line height, italic overhang, swashes, combining marks), so
    ///   it covers the box joined with the layout's glyph ink bounds, and is
    ///   unbounded when a face gives no bounds to take them from;
    /// - a shadow reaches [`SHADOW_REACH`] elevations past its path in every
    ///   direction of the target, a spread;
    /// - a box's outer shadow reaches `BlurSigma::reach` past its silhouette at
    ///   its offset, a spread; an inner one stays inside its box;
    /// - a rectangle, an oval, a rounded rectangle or superellipse, a circle,
    ///   a line, a set of points or a path whose paint holds a mask filter
    ///   reaches three sigma of its blur and a pixel past its ink, a spread
    ///   (`mask_blurred`);
    /// - a paragraph's shadow covers what the paragraph would at its offset,
    ///   spread by three sigmas of its blur plus one pixel for the
    ///   renderer's whole-pixel kernel;
    /// - a full-canvas fill (`Color`, `Paint`), an unbounded `SaveLayer` and
    ///   a filtered image (whose filter can spread arbitrarily) are
    ///   [`DamageExtent::Unbounded`].
    pub(crate) fn damage_bounds(&self, payloads: &[StoredPayload]) -> Option<DamageExtent> {
        let stroke = |paint: &crate::paint::Paint| paint.effective_stroke_width();
        let bounded = |rect: Rect<f64>| Some(DamageExtent::rect(rect));
        match self {
            DrawOp::Rect { rect, paint } | DrawOp::Oval { rect, paint } => {
                mask_blurred(bounded(rect.expand(stroke(paint))), paint)
            }
            DrawOp::Arc { rect, paint, .. } => Some(stroked_extent(
                *rect,
                cornered_stroke_reach(paint, stroke(paint)),
            )),
            DrawOp::RRect { rrect, paint } => mask_blurred(
                bounded(
                    resolve(payloads, *rrect)
                        .bounding_rect()
                        .expand(stroke(paint)),
                ),
                paint,
            ),
            DrawOp::RSuperellipse {
                rsuperellipse,
                paint,
            } => mask_blurred(
                bounded(
                    resolve(payloads, *rsuperellipse)
                        .outer_rect()
                        .expand(stroke(paint)),
                ),
                paint,
            ),
            DrawOp::DRRect { rrects, paint } => bounded(
                resolve(payloads, *rrects)
                    .outer
                    .bounding_rect()
                    .expand(stroke(paint)),
            ),
            DrawOp::Circle {
                center,
                radius,
                paint,
            } => {
                let reach = *radius + stroke(paint);
                mask_blurred(
                    bounded(Rect::from_center_size(
                        *center,
                        Size::new(reach * 2.0, reach * 2.0),
                    )),
                    paint,
                )
            }
            DrawOp::Line { p1, p2, paint } => mask_blurred(
                point_bounds([p1, p2].into_iter())
                    .and_then(|b| bounded(b.expand(line_width(paint) * 2.0))),
                paint,
            ),
            DrawOp::Path { path, paint } => mask_blurred(
                Some(stroked_extent(
                    resolve(payloads, *path).compute_bounds(),
                    cornered_stroke_reach(paint, stroke(paint)),
                )),
                paint,
            ),
            DrawOp::Points {
                mode,
                points,
                paint,
            } => {
                let reach = match mode {
                    crate::paint::PointMode::Polygon => {
                        cornered_stroke_reach(paint, line_width(paint))
                    }
                    crate::paint::PointMode::Points | crate::paint::PointMode::Lines => {
                        line_width(paint) * 2.0
                    }
                };
                mask_blurred(
                    point_bounds(points.iter()).map(|b| stroked_extent(b, reach)),
                    paint,
                )
            }
            DrawOp::Shadow {
                path, elevation, ..
            } => Some(DamageExtent::Bounded {
                rect: resolve(payloads, *path).compute_bounds(),
                spread: *elevation * SHADOW_REACH,
            }),
            DrawOp::BoxShadow {
                silhouette,
                side,
                offset,
                sigma,
                ..
            } => {
                let silhouette = resolve(payloads, *silhouette).bounding_rect();
                Some(match side {
                    BoxShadowSide::Outer => DamageExtent::Bounded {
                        rect: silhouette.translate_offset(*offset),
                        spread: sigma.reach(),
                    },
                    BoxShadowSide::Inset { .. } => DamageExtent::rect(silhouette),
                })
            }
            DrawOp::Paragraph {
                paragraph, offset, ..
            } => Some(paragraph_extent(
                paragraph.size(),
                paragraph.ink_bounds(),
                *offset,
            )),
            DrawOp::ParagraphShadow {
                paragraph,
                offset,
                sigma,
                ..
            } => Some(paragraph_shadow_extent(
                paragraph.size(),
                paragraph.ink_bounds(),
                *offset,
                *sigma,
            )),
            DrawOp::SaveLayer { bounds: None, .. }
            | DrawOp::Color { .. }
            | DrawOp::Paint { .. }
            | DrawOp::ImageFiltered { .. } => Some(DamageExtent::Unbounded),
            DrawOp::SaveLayer {
                bounds: Some(bounds),
                ..
            } => bounded(*bounds),
            DrawOp::ImageRegion { .. }
            | DrawOp::Image { .. }
            | DrawOp::ImageRepeat { .. }
            | DrawOp::ImageNineSlice { .. }
            | DrawOp::Texture { .. }
            | DrawOp::Spatial { .. }
            | DrawOp::Vertices { .. } => self.local_bounds(payloads).map(DamageExtent::rect),
            DrawOp::Atlas { atlas, .. } => {
                let atlas = resolve(payloads, *atlas);
                if atlas.transforms.iter().any(is_projective) {
                    return Some(DamageExtent::Unbounded);
                }
                atlas
                    .sprites
                    .iter()
                    .zip(atlas.transforms.iter())
                    .map(|(sprite, transform)| {
                        let size = Rect::from_xywh(0.0, 0.0, sprite.width(), sprite.height());
                        let placed = Rect::from_xywh(
                            transform.m[12],
                            transform.m[13],
                            sprite.width(),
                            sprite.height(),
                        );
                        placed.union(&transform.transform_rect(&size))
                    })
                    .reduce(|acc, rect| acc.union(&rect))
                    .map(DamageExtent::rect)
            }
            DrawOp::ClipRect { .. }
            | DrawOp::ClipRRect { .. }
            | DrawOp::ClipRSuperellipse { .. }
            | DrawOp::ClipPath { .. }
            | DrawOp::RestoreLayer
            | DrawOp::Save
            | DrawOp::Restore => None,
        }
    }

    /// The op's bounds in its own (pre-transform) coordinate space, with
    /// half the stroke width added where the paint strokes.
    #[expect(
        clippy::match_same_arms,
        reason = "one arm per `DrawOp` variant family keeps each op's bounds rule beside its fields"
    )]
    pub(crate) fn local_bounds(&self, payloads: &[StoredPayload]) -> Option<Rect<f64>> {
        match self {
            DrawOp::Rect { rect, paint } | DrawOp::Oval { rect, paint } => {
                let outset = paint.effective_stroke_width() * 0.5;
                Some(rect.expand(outset))
            }
            DrawOp::Arc { rect, paint, .. } => {
                let outset = paint.effective_stroke_width() * 0.5;
                Some(rect.expand(outset))
            }
            DrawOp::RRect { rrect, paint } => {
                let outset = paint.effective_stroke_width() * 0.5;
                Some(resolve(payloads, *rrect).bounding_rect().expand(outset))
            }
            DrawOp::RSuperellipse {
                rsuperellipse,
                paint,
            } => {
                let outset = paint.effective_stroke_width() * 0.5;
                Some(
                    resolve(payloads, *rsuperellipse)
                        .outer_rect()
                        .expand(outset),
                )
            }
            DrawOp::DRRect { rrects, paint } => {
                let outset = paint.effective_stroke_width() * 0.5;
                Some(
                    resolve(payloads, *rrects)
                        .outer
                        .bounding_rect()
                        .expand(outset),
                )
            }
            DrawOp::Circle {
                center,
                radius,
                paint,
            } => {
                let effective_radius = *radius + (paint.effective_stroke_width() * 0.5);
                let size = Size::new(effective_radius * 2.0, effective_radius * 2.0);
                Some(Rect::from_center_size(*center, size))
            }
            DrawOp::ImageRegion { region, .. } => Some(resolve(payloads, *region).dst),
            DrawOp::Image { dst, .. }
            | DrawOp::ImageRepeat { dst, .. }
            | DrawOp::ImageFiltered { dst, .. }
            | DrawOp::Spatial { dst, .. } => Some(*dst),
            DrawOp::ImageNineSlice { placement, .. } => Some(resolve(payloads, *placement).dst),
            DrawOp::Texture { placement, .. } => Some(resolve(payloads, *placement).dst),
            DrawOp::Line { p1, p2, paint } => {
                let stroke_half = paint.effective_stroke_width() * 0.5;
                point_bounds([p1, p2].into_iter()).map(|b| b.expand(stroke_half))
            }
            DrawOp::Path { path, paint } => {
                let outset = paint.effective_stroke_width() * 0.5;
                Some(resolve(payloads, *path).compute_bounds().expand(outset))
            }
            DrawOp::Shadow {
                path, elevation, ..
            } => Some(resolve(payloads, *path).compute_bounds().expand(*elevation)),
            DrawOp::BoxShadow {
                silhouette,
                side,
                offset,
                sigma,
                ..
            } => {
                let silhouette = resolve(payloads, *silhouette).bounding_rect();
                Some(match side {
                    BoxShadowSide::Outer => {
                        silhouette.translate_offset(*offset).expand(sigma.reach())
                    }
                    BoxShadowSide::Inset { .. } => silhouette,
                })
            }
            DrawOp::Points { points, paint, .. } => {
                let stroke_half = paint.effective_stroke_width() * 0.5;
                point_bounds(points.iter()).map(|b| b.expand(stroke_half))
            }
            DrawOp::Vertices { mesh, .. } => point_bounds(resolve(payloads, *mesh).vertices.iter()),
            DrawOp::Atlas { atlas, .. } => {
                let atlas = resolve(payloads, *atlas);
                atlas
                    .sprites
                    .iter()
                    .zip(atlas.transforms.iter())
                    .map(|(sprite_rect, sprite_transform)| {
                        let local =
                            Rect::from_xywh(0.0, 0.0, sprite_rect.width(), sprite_rect.height());
                        sprite_transform.transform_rect(&local)
                    })
                    .reduce(|acc, r| acc.union(&r))
            }
            // The box of the lines the recorder laid out, not the ink extent
            // of the glyphs. A text op that contributed nothing here would
            // silently drop visible text from every bounds computation built
            // on this.
            // A shadow's box is the paragraph's at the shadow's offset.
            DrawOp::Paragraph {
                paragraph, offset, ..
            }
            | DrawOp::ParagraphShadow {
                paragraph, offset, ..
            } => Some(paragraph_box(paragraph.size(), *offset)),
            DrawOp::SaveLayer { bounds, .. } => *bounds,
            // Full-target fills, clips, and scope markers contribute no
            // bounds of their own.
            DrawOp::Color { .. }
            | DrawOp::Paint { .. }
            | DrawOp::ClipRect { .. }
            | DrawOp::ClipRRect { .. }
            | DrawOp::ClipRSuperellipse { .. }
            | DrawOp::ClipPath { .. }
            | DrawOp::RestoreLayer
            | DrawOp::Save
            | DrawOp::Restore => None,
        }
    }
}
