//! Device-pixel bounding-box helpers and content-aware offscreen sizing for
//! recorded 2D primitive batches and compositing layers (ADR-0102 §6).

use flui_foundation::geometry::Rect;
use flui_painting::paint::{BlendMode, TileMode};

use crate::record::command_ir::{
    DrawItem, DrawSegment, ImageFilterPass, LayerFilter, LayerFilterChain, ShaderFillMesh,
};
use crate::record::ink::{
    Reach, points_aabb, quad_corners_aabb, scaled_unit_rect, sdf_box_bounds, transform_quad_aabb,
};

/// Conservative device-space extent of recorded content inside a layer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum ContentBounds {
    /// No draw produces any pixel.
    Empty,
    /// Every drawn pixel lies inside this finite device-space rectangle.
    Bounded(Rect<f64>),
    /// A coordinate is non-finite or an inner periodic effect addresses its
    /// attachment edge, so callers fall back to the full layer region.
    Unbounded,
}

impl ContentBounds {
    fn union(self, other: Self) -> Self {
        match (self, other) {
            (Self::Unbounded, _) | (_, Self::Unbounded) => Self::Unbounded,
            (Self::Empty, rest) | (rest, Self::Empty) => rest,
            (Self::Bounded(a), Self::Bounded(b)) => {
                let joined = a.union(&b);
                if joined.is_finite() {
                    Self::Bounded(joined)
                } else {
                    Self::Unbounded
                }
            }
        }
    }
}

/// The box a unit-square mesh takes in a box of `size` under the affine.
fn shader_mesh_bounds(
    points: impl Iterator<Item = [f32; 2]>,
    size: [f32; 2],
    transform: [f32; 4],
    translate: [f32; 2],
) -> ContentBounds {
    let mut points = points.peekable();
    if points.peek().is_none() {
        return ContentBounds::Empty;
    }
    points_aabb(points)
        .and_then(|unit| scaled_unit_rect([0.0, 0.0], size, unit))
        .and_then(|local| transform_quad_aabb(local, transform, translate))
        .map_or(ContentBounds::Unbounded, box_to_bounds)
}

/// Union of the boxes `reach` names over every draw of `segment`.
fn segment_bounds(segment: &DrawSegment, reach: Reach) -> ContentBounds {
    let mut held: Option<[f32; 4]> = None;
    for run in &segment.runs {
        let known = segment.visit_boxes(&run.kind, reach, &mut |drawn, _| {
            held = Some(held.map_or(drawn, |held| {
                [
                    held[0].min(drawn[0]),
                    held[1].min(drawn[1]),
                    held[2].max(drawn[2]),
                    held[3].max(drawn[3]),
                ]
            }));
        });
        if known.is_none() {
            return ContentBounds::Unbounded;
        }
    }
    held.map_or(ContentBounds::Empty, |held| {
        ContentBounds::Bounded(rect_of(held))
    })
}

fn box_to_bounds(ltrb: [f32; 4]) -> ContentBounds {
    rect_to_bounds(rect_of(ltrb))
}

fn rect_of(ltrb: [f32; 4]) -> Rect<f64> {
    let [left, top, right, bottom] = ltrb.map(f64::from);
    Rect::from_ltrb(left, top, right, bottom)
}

fn rect_to_bounds(rect: Rect<f64>) -> ContentBounds {
    if !rect.is_finite() {
        ContentBounds::Unbounded
    } else if rect.width() <= 0.0 || rect.height() <= 0.0 {
        ContentBounds::Empty
    } else {
        ContentBounds::Bounded(rect)
    }
}

fn item_bounds(item: &DrawItem, reach: Reach) -> ContentBounds {
    match item {
        DrawItem::Segment(seg) => segment_bounds(seg, reach),
        DrawItem::OpacityLayer(layer) => rect_to_bounds(layer.bounds),
        DrawItem::Filter(op) => rect_to_bounds(op.output_support),
        DrawItem::AdvancedShape(op) => {
            if !op.device_bounds.is_finite() {
                ContentBounds::Unbounded
            } else if op.device_bounds.width() <= 0.0 || op.device_bounds.height() <= 0.0 {
                ContentBounds::Empty
            } else if reach == Reach::Ink {
                rect_to_bounds(op.device_bounds.expand(1.0))
            } else {
                rect_to_bounds(op.device_bounds)
            }
        }
        DrawItem::PathShadow(op) => {
            let [sx, sy] = op.sigma.map(f64::from);
            let [dx, dy] = op.offset.map(f64::from);
            if !(sx.is_finite()
                && sy.is_finite()
                && sx >= 0.0
                && sy >= 0.0
                && dx.is_finite()
                && dy.is_finite()
                && op.device_bounds.is_finite())
            {
                return ContentBounds::Unbounded;
            }
            if op.device_bounds.width() <= 0.0 || op.device_bounds.height() <= 0.0 {
                return ContentBounds::Empty;
            }
            let reach_x = (3.0 * sx).ceil() + 1.0;
            let reach_y = (3.0 * sy).ceil() + 1.0;
            let shadow = Rect::from_ltrb(
                op.device_bounds.left() + dx - reach_x,
                op.device_bounds.top() + dy - reach_y,
                op.device_bounds.right() + dx + reach_x,
                op.device_bounds.bottom() + dy + reach_y,
            );
            rect_to_bounds(shadow.union(&op.device_bounds))
        }
        DrawItem::ShaderFill(op) => {
            let translate = [op.transform_translate[0], op.transform_translate[1]];
            let size = [op.bounds[2], op.bounds[3]];
            match &op.mesh {
                None => {
                    match sdf_box_bounds([0.0, 0.0, size[0], size[1]], op.transform, translate, 0.0)
                    {
                        Some(boxes) => box_to_bounds(reach.of(boxes)),
                        None => ContentBounds::Unbounded,
                    }
                }
                Some(ShaderFillMesh::PastBox(positions)) => {
                    shader_mesh_bounds(positions.iter().copied(), size, op.transform, translate)
                }
                Some(ShaderFillMesh::Positions { positions, .. }) => {
                    shader_mesh_bounds(positions.iter().copied(), size, op.transform, translate)
                }
                Some(ShaderFillMesh::Textured { vertices, .. }) => shader_mesh_bounds(
                    vertices.iter().map(|vertex| vertex.unit),
                    size,
                    op.transform,
                    translate,
                ),
            }
        }
        DrawItem::Spatial(op) => {
            let [ox, oy, xx, xy] = op.origin_and_x;
            let [yx, yy] = op.axis_y;
            let corners = [
                [ox, oy],
                [ox + xx, oy + xy],
                [ox + xx + yx, oy + xy + yy],
                [ox + yx, oy + yy],
            ];
            quad_corners_aabb(corners).map_or(ContentBounds::Unbounded, box_to_bounds)
        }
        DrawItem::Backdrop(op) => {
            if !op.output_bounds.is_finite()
                || op.chain.iter().any(|pass| {
                    matches!(
                        pass,
                        ImageFilterPass::Blur {
                            tile_mode: TileMode::Repeat | TileMode::Mirror,
                            ..
                        }
                    )
                })
            {
                return ContentBounds::Unbounded;
            }
            if op.output_bounds.width() <= 0.0 || op.output_bounds.height() <= 0.0 {
                return ContentBounds::Empty;
            }
            let Ok(read) = op
                .chain
                .iter()
                .rev()
                .try_fold(op.output_bounds, |demand, pass| pass.required_input(demand))
            else {
                return ContentBounds::Unbounded;
            };
            rect_to_bounds(op.output_bounds.union(&read))
        }
    }
}

/// Union of unpadded geometric device-pixel bounds across `final_segment` and
/// `items`, before SDF anti-aliasing fringe expansion. Used as the tile/clamp
/// domain (`u.content_rect_uv`) of `TileMode::Clamp`, `Repeat` and `Mirror`
/// blurs so edge clamping and period wrapping never sample transparent AA
/// padding outside the drawn shape.
pub(super) fn layer_geometric_bounds(
    final_segment: &DrawSegment,
    items: &[DrawItem],
) -> ContentBounds {
    items.iter().fold(
        segment_bounds(final_segment, Reach::Geometry),
        |acc, item| acc.union(item_bounds(item, Reach::Geometry)),
    )
}

/// Union of unpadded, damage-independent geometric bounds across
/// `final_segment` and `items`, recursing into nested `OpacityLayer` and
/// `Filter` subtrees so `ImageFilter::Program`'s `uv` never shifts on partial
/// frames (ADR-0467 §2).
pub(super) fn unclipped_geometric_bounds(
    final_segment: &DrawSegment,
    items: &[DrawItem],
) -> ContentBounds {
    items.iter().fold(
        segment_bounds(final_segment, Reach::Geometry),
        |acc, item| {
            let bounds = match item {
                DrawItem::OpacityLayer(layer) => {
                    unclipped_geometric_bounds(&layer.final_segment, &layer.items)
                }
                DrawItem::Filter(op) => rect_to_bounds(op.content_bounds),
                other => item_bounds(other, Reach::Geometry),
            };
            acc.union(bounds)
        },
    )
}

/// Union of conservative rasterized device-pixel bounds (including SDF vertex
/// quad and subpixel coverage fringes) across `final_segment` and `items`.
pub(super) fn layer_content_bounds(
    final_segment: &DrawSegment,
    items: &[DrawItem],
) -> ContentBounds {
    items
        .iter()
        .fold(segment_bounds(final_segment, Reach::Ink), |acc, item| {
            acc.union(item_bounds(item, Reach::Ink))
        })
}

/// Single offscreen sizing rule within a layer's `ADR-0102 §6` `region`
/// (already cut by ancestor clips and partial-frame damage).
///
/// Modes that preserve the destination under a transparent source, with
/// per-pixel filters that keep transparent black transparent, composite an
/// identity outside the recorded content and shrink to `content ∩ region`.
/// Destructive modes and filters that turn transparent black visible keep
/// the full `region`.
pub(super) fn offscreen_layer_bounds(
    region: Rect<f64>,
    blend: BlendMode,
    filters: &LayerFilterChain,
    final_segment: &DrawSegment,
    items: &[DrawItem],
) -> Rect<f64> {
    if region.width() <= 0.0 || region.height() <= 0.0 {
        return Rect::ZERO;
    }
    if !blend.keeps_destination_under_transparent_source()
        || filters.iter().any(LayerFilter::modifies_transparent_black)
    {
        return region;
    }
    match layer_content_bounds(final_segment, items) {
        ContentBounds::Empty => Rect::ZERO,
        ContentBounds::Bounded(content) => content
            .expand_to_int()
            .intersect(&region)
            .unwrap_or(Rect::ZERO),
        ContentBounds::Unbounded => region,
    }
}
