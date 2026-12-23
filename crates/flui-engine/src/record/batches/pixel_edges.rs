//! Every axis-aligned pipeline lands on pixel edges (ADR-0425 §4).
//!
//! Drives `GpuStateStack` and `DrawBatcher` on a `DrawSegment` with no device and reads what
//! each carrier baked: the rect batch's instances, the vertices of a blended rectangle, the
//! scissor, the clip chain's rectangles and the analytic clip's slot.

use flui_foundation::geometry::{Offset, RRect, RSuperellipse, Radius, Rect};
use flui_layer::Motion;
use flui_painting::paint::{BlendMode, Paint, PaintStyle, StrokeCap};
use flui_painting::styling::Color;

use crate::record::budget::RecordingBudget;
use crate::record::clip_chain::ClipOp;
use crate::record::command_ir::{DrawItem, DrawSegment};
use crate::record::instancing::RectInstance;
use crate::record::state_stack::GpuStateStack;

use super::{DrawBatcher, RecordTarget, SegmentPool};

/// The surface a scissor is recorded against.
const SURFACE: (u32, u32) = (1 << 20, 1 << 20);

/// The device pixel ratios every row runs at.
const RATIOS: [f64; 4] = [1.0, 1.25, 1.5, 2.0];

/// Device origins of the drawing: three fractions, one 1/1024 below a half, where an `f64`
/// chain's last bit could decide a tie, and one far from the origin.
const ORIGINS: [f64; 5] = [0.3, 0.5, 0.75, 0.5 - 1.0 / 1024.0, 40_000.25];

/// A stack under the ratio layer and a placement at the device `origin` on both axes.
fn placed(ratio: f64, origin: f64) -> GpuStateStack {
    let mut state = GpuStateStack::new();
    state.scale(ratio as f32, ratio as f32);
    state.translate(Offset::new(origin / ratio, origin / ratio));
    state
}

fn segment() -> DrawSegment {
    DrawSegment::with_budget(RecordingBudget::new(64 * 1024 * 1024, 1 << 20))
}

/// The device rectangle a baked or affine rect instance covers.
fn covered(instance: &RectInstance) -> Rect<f64> {
    let [left, top, width, height] = instance.bounds.map(f64::from);
    let [sx, shear_y, shear_x, sy] = instance.transform.map(f64::from);
    let [tx, ty] = instance.transform_translate.map(f64::from);
    assert!(shear_x == 0.0 && shear_y == 0.0, "an axis-aligned instance");
    Rect::from_ltrb(
        sx * left + tx,
        sy * top + ty,
        sx * (left + width) + tx,
        sy * (top + height) + ty,
    )
}

/// The device rectangle a stack maps `rect` onto, unrounded.
fn true_device(state: &GpuStateStack, rect: Rect<f64>) -> Rect<f64> {
    let m = state.current_transform_matrix().m;
    Rect::from_ltrb(
        m[0] * rect.left() + m[12],
        m[5] * rect.top() + m[13],
        m[0] * rect.right() + m[12],
        m[5] * rect.bottom() + m[13],
    )
}

/// Asserts each edge of `device` is a whole pixel, within `tolerance` of a whole pixel for an
/// edge mapped back from a local rectangle, and the boundary nearest the true edge.
fn assert_on_edges(row: &str, device: Rect<f64>, truth: Rect<f64>, tolerance: f64) {
    for (edge, actual, wanted) in [
        ("left", device.left(), truth.left()),
        ("top", device.top(), truth.top()),
        ("right", device.right(), truth.right()),
        ("bottom", device.bottom(), truth.bottom()),
    ] {
        let whole = actual.round();
        assert!(
            (actual - whole).abs() <= tolerance,
            "{row}: the {edge} edge {actual} is not on a pixel boundary"
        );
        assert!(
            (whole - wanted).abs() <= 0.5,
            "{row}: the {edge} edge {whole} is not the boundary nearest {wanted}"
        );
    }
}

/// The local rectangle every row draws: fractional on each side, wider than a pixel at every
/// ratio, and the box beside it that starts where it ends.
const BOX: Rect<f64> = Rect::from_ltrb(0.4, 1.1, 7.35, 5.2);
const BESIDE: Rect<f64> = Rect::from_ltrb(7.35, 1.1, 12.0, 5.2);

/// Each rectangle pipeline that bakes a rectangle parallel to the axes puts every device edge
/// on a whole pixel, the one nearest the true edge, at three fractional origins, at an origin
/// 1/1024 below a half, at 40 000.25 device pixels and at ratios 1, 1.25, 1.5 and 2; two boxes
/// that meet share their edge. A rectangle clip's scissor and its clip link cut at one
/// rectangle, hard and anti-aliased, and a rounded clip's slot holds bounds on the grid. Under a
/// rotation a hard clip's scissor covers its bounding box.
#[test]
fn every_axis_aligned_pipeline_lands_on_pixel_edges() {
    for ratio in RATIOS {
        for origin in ORIGINS {
            let at = format!("ratio {ratio}, origin {origin}");
            let state = placed(ratio, origin);
            let truth = true_device(&state, BOX);
            let mut batcher = DrawBatcher::new();
            let mut segment = Box::new(segment());
            let mut order = Vec::<DrawItem>::new();
            let mut pool = SegmentPool::new();
            let mut target = RecordTarget {
                segment: &mut segment,
                order: &mut order,
                pool: &mut pool,
            };

            // A rectangle fill, anti-aliased and not, and the box beside it.
            for anti_alias in [true, false] {
                let mut paint = Paint::fill(Color::RED);
                paint.anti_alias = anti_alias;
                batcher.draw_rect(&mut target, &state, BOX, &paint);
                batcher.draw_rect(&mut target, &state, BESIDE, &paint);
                let instances = &target.segment.rect_batch.instances;
                let (fill, beside) = (
                    covered(&instances[instances.len() - 2]),
                    covered(&instances[instances.len() - 1]),
                );
                let row = format!("{at}: a rect fill, anti-aliased {anti_alias}");
                assert_on_edges(&row, fill, truth, 0.0);
                assert_eq!(
                    fill.right(),
                    beside.left(),
                    "{row}: two boxes share their edge"
                );
            }

            // A rounded rectangle and a rounded superellipse fill: their bounds.
            let radius = Radius::circular(1.5);
            let rrect = RRect::from_rect_and_radius(BOX, radius);
            batcher.draw_rrect(&mut target, &state, rrect, &Paint::fill(Color::RED));
            let instances = &target.segment.rect_batch.instances;
            assert_on_edges(
                &format!("{at}: a rounded rect fill"),
                covered(&instances[instances.len() - 1]),
                truth,
                1e-3,
            );
            let rse = RSuperellipse::from_rect_and_radius(BOX, radius);
            batcher.draw_rsuperellipse(&mut target, &state, rse, &Paint::fill(Color::RED));
            let instances = &target.segment.rect_batch.instances;
            assert_on_edges(
                &format!("{at}: a rounded superellipse fill"),
                covered(&instances[instances.len() - 1]),
                truth,
                1e-3,
            );

            // A line parallel to an axis, with a width and butt caps: its ink.
            let mut line = Paint::fill(Color::RED);
            line.style = PaintStyle::Stroke;
            line.stroke_width = BOX.height();
            line.stroke_cap = StrokeCap::Butt;
            let middle = BOX.top() + BOX.height() * 0.5;
            batcher.draw_line(
                &mut target,
                &state,
                flui_foundation::geometry::Point::new(BOX.left(), middle),
                flui_foundation::geometry::Point::new(BOX.right(), middle),
                &line,
            );
            let instances = &target.segment.rect_batch.instances;
            assert_on_edges(
                &format!("{at}: a line"),
                covered(&instances[instances.len() - 1]),
                truth,
                1e-6,
            );

            // A blended rectangle takes the four-vertex route, which seals the segment.
            let clear = Paint::fill(Color::RED).with_blend_mode(BlendMode::Clear);
            batcher.draw_rect(&mut target, &state, BOX, &clear);
            let Some(DrawItem::Segment(sealed)) = target.order.last() else {
                panic!("{at}: a blended rect seals its segment");
            };
            let quad = &sealed.vertices[sealed.vertices.len() - 4..];
            let xs = quad.iter().map(|v| f64::from(v.position[0]));
            let ys = quad.iter().map(|v| f64::from(v.position[1]));
            let device = Rect::from_ltrb(
                xs.clone().fold(f64::INFINITY, f64::min),
                ys.clone().fold(f64::INFINITY, f64::min),
                xs.fold(f64::NEG_INFINITY, f64::max),
                ys.fold(f64::NEG_INFINITY, f64::max),
            );
            assert_on_edges(&format!("{at}: a blended rect's quad"), device, truth, 0.0);

            // A rectangle clip, hard and anti-aliased: the scissor and the link.
            for hard in [true, false] {
                let row = format!("{at}: a rect clip, hard {hard}");
                let mut clipped = placed(ratio, origin);
                let mut budget = RecordingBudget::new(1 << 20, 1 << 20);
                clipped
                    .clip_content_rect(BOX, ClipOp::Intersect, hard, &mut budget, SURFACE)
                    .expect("a finite clip records");
                let scissor = clipped.current_scissor().expect("a clip sets a scissor");
                let scissor = Rect::from_xywh(
                    scissor.x as f64,
                    scissor.y as f64,
                    f64::from(scissor.width),
                    f64::from(scissor.height),
                );
                assert_on_edges(&row, scissor, truth, 0.0);
                let [link] = clipped.clip_chain_ref().rects()[..] else {
                    panic!("{row}: one link");
                };
                for (edge, a, b) in [
                    ("left", link.left(), scissor.left()),
                    ("top", link.top(), scissor.top()),
                    ("right", link.right(), scissor.right()),
                    ("bottom", link.bottom(), scissor.bottom()),
                ] {
                    assert!(
                        (a - b).abs() <= 1e-6,
                        "{row}: the link's {edge} edge {a} is not the scissor's {b}"
                    );
                }
            }

            // A rounded clip: its slot, mapped back to the device, is on the grid.
            let mut rounded = placed(ratio, origin);
            rounded.clip_rrect(rounded.fit_rrect_bounds(rrect), SURFACE, false);
            let slot = rounded.active_clip();
            let [left, top, width, height, ..] = slot.rrect.map(f64::from);
            let [per_x, _, _, per_y, tx, ty] = slot.device_to_local.map(f64::from);
            assert_on_edges(
                &format!("{at}: a rounded clip's slot"),
                Rect::from_xywh(
                    (left - tx) / per_x,
                    (top - ty) / per_y,
                    width / per_x,
                    height / per_y,
                ),
                truth,
                1e-2,
            );
        }
    }

    // Under a rotation the hard clip's scissor covers its device bounding box.
    let mut rotated = GpuStateStack::new();
    rotated.translate(Offset::new(30.25, 30.5));
    rotated.rotate(std::f32::consts::FRAC_PI_4);
    let mut budget = RecordingBudget::new(1 << 20, 1 << 20);
    rotated
        .clip_content_rect(BOX, ClipOp::Intersect, true, &mut budget, SURFACE)
        .expect("a finite clip records");
    let scissor = rotated.current_scissor().expect("a clip sets a scissor");
    let corners = [
        (BOX.left(), BOX.top()),
        (BOX.right(), BOX.top()),
        (BOX.right(), BOX.bottom()),
        (BOX.left(), BOX.bottom()),
    ]
    .map(|(x, y)| rotated.apply_transform(flui_foundation::geometry::Point::new(x, y)));
    for corner in corners {
        assert!(
            corner.x >= scissor.x as f64
                && corner.x <= (scissor.x + i64::from(scissor.width)) as f64
                && corner.y >= scissor.y as f64
                && corner.y <= (scissor.y + i64::from(scissor.height)) as f64,
            "the rotated clip's corner {corner:?} lies outside its scissor {scissor:?}"
        );
    }
}

/// The device sizes of the boxes drawn under a translation at `offset` device pixels,
/// stating `motion`, at `ratio`.
fn sizes_under(ratio: f64, offset: f64, motion: Motion) -> Vec<(f64, f64)> {
    let mut state = placed(ratio, 0.3);
    let translation =
        flui_foundation::geometry::Matrix4::translation(offset / ratio, offset / ratio, 0.0);
    state.concat(&translation, motion);
    let mut batcher = DrawBatcher::new();
    let mut segment = Box::new(segment());
    let mut order = Vec::<DrawItem>::new();
    let mut pool = SegmentPool::new();
    let mut target = RecordTarget {
        segment: &mut segment,
        order: &mut order,
        pool: &mut pool,
    };
    for rect in [BOX, BESIDE, Rect::from_ltrb(2.2, 6.15, 9.7, 11.05)] {
        batcher.draw_rect(&mut target, &state, rect, &Paint::fill(Color::RED));
        let rrect = RRect::from_rect_and_radius(rect, Radius::circular(1.0));
        batcher.draw_rrect(&mut target, &state, rrect, &Paint::fill(Color::RED));
    }
    target
        .segment
        .rect_batch
        .instances
        .iter()
        .map(|instance| {
            let device = covered(instance);
            (device.width(), device.height())
        })
        .collect()
}

/// Under a moving translation every rectangle instance keeps its device width and height at
/// 16 offsets a third of a pixel apart, at ratios 1, 1.25 and 1.5: the translation is carried
/// in whole device pixels and edges fit in the rest frame (ADR-0425 §3). The same offsets at
/// rest change a size, which is what the statement is for.
#[test]
fn a_moving_translation_keeps_every_device_size() {
    for ratio in [1.0, 1.25, 1.5] {
        let offsets = (0..16).map(|step| f64::from(step) / 3.0);
        let first = sizes_under(ratio, 0.0, Motion::Moving);
        for offset in offsets.clone() {
            assert_eq!(
                sizes_under(ratio, offset, Motion::Moving),
                first,
                "ratio {ratio}: a box changed its device size at a moving offset of {offset}"
            );
        }
        assert!(
            offsets
                .into_iter()
                .any(|offset| sizes_under(ratio, offset, Motion::AtRest) != first),
            "ratio {ratio}: at rest the same offsets refit each edge and change a size"
        );
    }
}

/// A ring's inner edge and the edge of a box inset by the ring's width are one boundary on
/// every side at ratios 1.25, 1.5 and 1.75 and three fractional origins, and every side of a
/// ring with a width covers at least one device pixel, a side thinner than a pixel included
/// (ADR-0425 §4).
#[test]
fn a_ring_and_an_inset_box_share_their_edge() {
    let outer = Rect::from_ltrb(0.4, 1.1, 9.35, 7.2);
    for width in [1.0, 0.3, 1.7] {
        let inner = Rect::from_ltrb(
            outer.left() + width,
            outer.top() + width,
            outer.right() - width,
            outer.bottom() - width,
        );
        for ratio in [1.25, 1.5, 1.75] {
            for origin in [0.3, 0.5, 0.75] {
                let at = format!("width {width}, ratio {ratio}, origin {origin}");
                let state = placed(ratio, origin);
                let (ring_outer, ring_inner) = state
                    .fit_ring(outer, inner)
                    .expect("a ring on the grid fits");
                let (fill, inset) = (
                    state.fit_edges(outer).expect("the box under the ring fits"),
                    state.fit_edges(inner).expect("the inset box fits"),
                );
                assert_eq!(ring_outer.device(), fill.device(), "{at}: the outer edge");
                let (ring, inset) = (ring_inner.device(), inset.device());
                let sides = [
                    (ring.left() - ring_outer.device().left(), inset.left()),
                    (ring.top() - ring_outer.device().top(), inset.top()),
                    (ring_outer.device().right() - ring.right(), inset.right()),
                    (ring_outer.device().bottom() - ring.bottom(), inset.bottom()),
                ];
                for (side, ((band, inset_edge), ring_edge)) in sides
                    .into_iter()
                    .zip([ring.left(), ring.top(), ring.right(), ring.bottom()])
                    .enumerate()
                {
                    assert!(band >= 1.0, "{at}: side {side} covers {band} device pixels");
                    if width * ratio >= 1.0 {
                        assert_eq!(ring_edge, inset_edge, "{at}: side {side} leaves a strip");
                    }
                }
            }
        }
    }
}
