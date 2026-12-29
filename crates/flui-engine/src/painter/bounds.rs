//! Device-pixel bounding-box helpers and content-aware offscreen sizing for
//! recorded 2D primitive batches and compositing layers (ADR-0102 §6).

use flui_foundation::geometry::Rect;
use flui_layer::GroupComposite;
use flui_painting::paint::TileMode;

use crate::record::command_ir::{
    DrawItem, DrawSegment, GroupClip, ImageFilterPass, LayerFilter, LayerFilterChain, ScissorRect,
};
use crate::record::ink::{PixelBox, Reach, quad_corners_aabb};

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

    /// The part a draw under `scissor` may write.
    fn within(self, scissor: ScissorRect) -> Self {
        let Some(scissor) = scissor else {
            return self;
        };
        match self {
            Self::Empty => Self::Empty,
            Self::Bounded(rect) => rect
                .intersect(&scissor.bounds())
                .map_or(Self::Empty, rect_to_bounds),
            Self::Unbounded => rect_to_bounds(scissor.bounds()),
        }
    }
}

/// Union over every draw of `segment` of the boxes `reach` names: of the pixels
/// a draw may change, those the clips it is under admit, and of its shape, all
/// of it.
fn segment_bounds(segment: &DrawSegment, reach: Reach) -> ContentBounds {
    let mut held = PixelBox::EMPTY;
    for run in &segment.runs {
        let known = segment.visit_boxes(&run.kind, reach, &mut |drawn, scissor| {
            let drawn = PixelBox::from(drawn);
            held = held.union(match reach {
                Reach::Geometry => drawn,
                Reach::Ink => drawn.within(scissor),
            });
        });
        if known.is_none() {
            return ContentBounds::Unbounded;
        }
    }
    if held == PixelBox::EMPTY {
        return ContentBounds::Empty;
    }
    ContentBounds::Bounded(rect_of([held.left, held.top, held.right, held.bottom]))
}

#[cfg(all(test, feature = "testing"))]
impl super::FramePainter {
    /// The pixels each draw of the open segment may change, `[left, top, right, bottom]`.
    pub(crate) fn drawn_ink(&self) -> Vec<[f32; 4]> {
        let segment = &self.current_segment;
        let mut boxes = Vec::new();
        for run in &segment.runs {
            segment
                .visit_boxes(&run.kind, Reach::Ink, &mut |ink, _| boxes.push(ink))
                .expect("the box of a draw is known");
        }
        boxes
    }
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

/// The box `reach` names of `item`: of the pixels it may change, those the clips
/// it is under admit, and of its shape, all of it.
fn item_bounds(item: &DrawItem, reach: Reach) -> ContentBounds {
    let admitted = |bounds: ContentBounds, scissor: ScissorRect| match reach {
        Reach::Geometry => bounds,
        Reach::Ink => bounds.within(scissor),
    };
    let composited = |bounds: Rect<f64>, clip: &Option<GroupClip>| {
        let shown = match reach {
            Reach::Geometry => None,
            // Replay reports a clip whose bounds are refused.
            Reach::Ink => clip
                .as_ref()
                .and_then(|clip| clip.chain.root_pixels().ok().flatten()),
        };
        shown
            .map_or(Some(bounds), |shown| bounds.intersect(&shown))
            .map_or(ContentBounds::Empty, rect_to_bounds)
    };
    match item {
        DrawItem::Segment(seg) => segment_bounds(seg, reach),
        DrawItem::OpacityLayer(layer) => composited(layer.content, &layer.composite_clip),
        DrawItem::Filter(op) => composited(op.output_support, &op.composite_clip),
        DrawItem::AdvancedShape(op) => {
            let shape = if op.device_bounds.is_finite() {
                rect_to_bounds(op.device_bounds)
            } else {
                ContentBounds::Unbounded
            };
            match (shape, reach) {
                (ContentBounds::Bounded(_), Reach::Ink) => segment_bounds(&op.segment, reach),
                _ => shape,
            }
        }
        DrawItem::PathShadow(op) => {
            let [sx, sy] = op.blur.lengths();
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
            admitted(rect_to_bounds(shadow.union(&op.device_bounds)), op.scissor)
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
            let quad = quad_corners_aabb(corners).map_or(ContentBounds::Unbounded, box_to_bounds);
            admitted(quad, op.scissor)
        }
        DrawItem::Backdrop(op) => match reach {
            Reach::Geometry => rect_to_bounds(op.output_bounds),
            Reach::Ink => op.written().map_or(ContentBounds::Empty, rect_to_bounds),
        },
    }
}

/// The box the backdrop filters among `items`, and in their groups, read what is under them in: an
/// attachment that is to hold `items` holds it too, and nothing is drawn there.
pub(super) fn backdrop_reads(items: &[DrawItem]) -> ContentBounds {
    items.iter().fold(ContentBounds::Empty, |held, item| {
        let op = match item {
            DrawItem::Backdrop(op) => op,
            // Its texture is cut to the attachment it is composited onto.
            DrawItem::OpacityLayer(layer) if layer.bounds != layer.content => {
                return held.union(rect_to_bounds(layer.bounds));
            }
            _ => return held,
        };
        let periodic = op.chain.iter().any(|pass| {
            matches!(
                pass,
                ImageFilterPass::Blur {
                    tile_mode: TileMode::Repeat | TileMode::Mirror,
                    ..
                }
            )
        });
        if periodic || !op.output_bounds.is_finite() {
            return ContentBounds::Unbounded;
        }
        let read = (op.chain.iter().rev())
            .try_fold(op.output_bounds, |demand, pass| pass.required_input(demand));
        held.union(read.map_or(ContentBounds::Unbounded, rect_to_bounds))
    })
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

/// The boxes of an offscreen layer.
pub(super) struct OffscreenLayer {
    /// What its texture holds and its composite covers.
    pub(super) bounds: Rect<f64>,
    /// The part of `bounds` its composite may change.
    pub(super) content: Rect<f64>,
}

/// Single offscreen sizing rule within a layer's `ADR-0102 §6` `region`
/// (already cut by ancestor clips and partial-frame damage).
///
/// Modes that preserve the destination under a transparent source, with
/// per-pixel filters that keep transparent black transparent, composite an
/// identity outside the recorded content and shrink to `content ∩ region`,
/// with room for what a backdrop filter in the layer reads.
/// Destructive modes and filters that turn transparent black visible keep
/// the full `region`.
pub(super) fn offscreen_layer(
    region: Rect<f64>,
    composite: GroupComposite,
    filters: &LayerFilterChain,
    final_segment: &DrawSegment,
    items: &[DrawItem],
) -> OffscreenLayer {
    let whole = OffscreenLayer {
        bounds: region,
        content: region,
    };
    if region.width() <= 0.0 || region.height() <= 0.0 {
        return OffscreenLayer {
            bounds: Rect::ZERO,
            content: Rect::ZERO,
        };
    }
    if composite.reaches_past_its_content()
        || filters.iter().any(LayerFilter::modifies_transparent_black)
    {
        return whole;
    }
    let within = |bounds: ContentBounds| match bounds {
        ContentBounds::Empty => Rect::ZERO,
        ContentBounds::Bounded(bounds) => (bounds.expand_to_int())
            .intersect(&region)
            .unwrap_or(Rect::ZERO),
        ContentBounds::Unbounded => region,
    };
    let drawn = layer_content_bounds(final_segment, items);
    let content = within(drawn);
    if content.is_empty() {
        return OffscreenLayer {
            bounds: Rect::ZERO,
            content,
        };
    }
    OffscreenLayer {
        bounds: within(drawn.union(backdrop_reads(items))),
        content,
    }
}
