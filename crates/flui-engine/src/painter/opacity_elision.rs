//! Offscreen pass elision for plain `SrcOver` opacity layers whose recorded
//! primitives are pairwise-disjoint and stay inside the layer's crop bounds.

use flui_foundation::geometry::Rect;
use flui_painting::paint::BlendMode;

use super::bounds::{transform_quad_aabb, transformed_circle_aabb};
use crate::record::command_ir::{DrawItem, DrawRun, DrawSegment, GroupClip, LayerFilterChain};

/// Attempts to elide a plain `SrcOver` opacity offscreen layer by multiplying
/// `opacity` directly into every instance's alpha when the layer holds only
/// pairwise-disjoint `Rect`/`Circle`/`Glyph` draws that fit inside
/// `composite_bounds`.
///
/// Returns `true` when elision succeeded (and instance alphas have been scaled);
/// returns `false` without mutating `segment` when an offscreen group is
/// required (overlap, non-`SrcOver` blend, filters, tint, group clip, nested
/// items, layer-bounds crop, or unsupported draw kinds).
#[expect(
    clippy::too_many_arguments,
    reason = "opacity elision checks each independent layer property before mutating the segment"
)]
pub(super) fn try_elide_opacity_segment(
    segment: &mut DrawSegment,
    opacity: f32,
    tint_rgb: [f32; 3],
    blend: BlendMode,
    filters: &LayerFilterChain,
    composite_clip: Option<&GroupClip>,
    offscreen_items: &[DrawItem],
    composite_bounds: Rect<f64>,
) -> bool {
    const MAX_DISJOINT_INSTANCES: usize = 64;
    const AA_FRINGE_PX: f32 = 2.0;

    if blend != BlendMode::SrcOver
        || !filters.is_empty()
        || tint_rgb != [1.0, 1.0, 1.0]
        || composite_clip.is_some()
        || !offscreen_items.is_empty()
        || segment.recording_result().is_err()
        || !opacity.is_finite()
        || !(0.0..=1.0).contains(&opacity)
    {
        return false;
    }

    if opacity <= 0.0 {
        return true;
    }

    if !segment.runs.iter().all(|r| {
        matches!(
            r.kind,
            DrawRun::Rect(_) | DrawRun::Circle(_) | DrawRun::Glyph(_)
        )
    }) {
        return false;
    }

    let total = segment.rect_batch.len() + segment.circle_batch.len() + segment.glyph_batch.len();
    if total == 0 {
        return true;
    }
    if total > MAX_DISJOINT_INSTANCES {
        return false;
    }

    let cb_left = composite_bounds.left() as f32;
    let cb_top = composite_bounds.top() as f32;
    let cb_right = composite_bounds.right() as f32;
    let cb_bottom = composite_bounds.bottom() as f32;

    let mut boxes = [[0.0f32; 4]; MAX_DISJOINT_INSTANCES];
    let mut count = 0usize;

    let mut push_checked = |crop_aabb: [f32; 4]| -> bool {
        if crop_aabb[0] < cb_left
            || crop_aabb[1] < cb_top
            || crop_aabb[2] > cb_right
            || crop_aabb[3] > cb_bottom
        {
            return false;
        }
        let aabb = [
            crop_aabb[0] - AA_FRINGE_PX,
            crop_aabb[1] - AA_FRINGE_PX,
            crop_aabb[2] + AA_FRINGE_PX,
            crop_aabb[3] + AA_FRINGE_PX,
        ];
        for existing in &boxes[..count] {
            let disjoint = aabb[2] <= existing[0]
                || existing[2] <= aabb[0]
                || aabb[3] <= existing[1]
                || existing[3] <= aabb[1];
            if !disjoint {
                return false;
            }
        }
        boxes[count] = aabb;
        count += 1;
        true
    };

    for inst in &segment.rect_batch.instances {
        // `RectInstance::bounds` already encloses the outer edge of a stroked
        // band (`-w <= d <= 0`, ADR-0427 §1); reject only non-finite widths.
        if !inst.stroke_width.is_finite() {
            return false;
        }
        let Some(crop_aabb) =
            transform_quad_aabb(inst.bounds, inst.transform, inst.transform_translate)
        else {
            return false;
        };
        if !push_checked(crop_aabb) {
            return false;
        }
    }

    for inst in &segment.circle_batch.instances {
        let Some(crop_aabb) = transformed_circle_aabb(
            inst.transform_translate,
            inst.transform,
            inst.center_radius[2],
        ) else {
            return false;
        };
        if !push_checked(crop_aabb) {
            return false;
        }
    }

    for inst in &segment.glyph_batch.instances {
        let Some(crop_aabb) = transform_quad_aabb(
            inst.dst_rect,
            inst.transform,
            [inst.origin[0], inst.origin[1]],
        ) else {
            return false;
        };
        if !push_checked(crop_aabb) {
            return false;
        }
    }

    for inst in &mut segment.rect_batch.instances {
        inst.color[3] *= opacity;
    }
    for inst in &mut segment.circle_batch.instances {
        inst.color[3] *= opacity;
    }
    for inst in &mut segment.glyph_batch.instances {
        inst.color[3] *= opacity;
    }
    true
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use flui_foundation::geometry::{Point, Rect};
    use flui_painting::{paint::Paint, styling::Color};

    use crate::{painter::FramePainter, record::command_ir::DrawItem};

    fn noop_painter() -> FramePainter {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        FramePainter::with_shared_device(
            device,
            queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            (256, 256),
        )
    }

    #[test]
    fn disjoint_opacity_layer_elides_offscreen_and_scales_alpha() {
        let mut painter = noop_painter();
        painter.begin_frame().expect("begin_frame");
        painter.save_layer(None, &Paint::fill(Color::BLACK).with_opacity(0.5));
        painter.draw_rect(
            Rect::from_xywh(10.0, 10.0, 40.0, 40.0),
            &Paint::fill(Color::rgba(200, 100, 50, 255)),
        );
        painter.draw_circle(
            Point::new(120.0, 120.0),
            20.0,
            &Paint::fill(Color::rgba(50, 100, 200, 200)),
        );
        let _ = painter.current_segment.glyph_batch.add_budgeted(
            &mut painter.current_segment.budget,
            crate::record::instancing::GlyphInstance::with_rgba(
                [180.0, 180.0, 20.0, 24.0],
                [0, 0],
                false,
                [1.0, 1.0, 1.0, 0.8],
            ),
        );
        painter.current_segment.record_run(
            crate::record::command_ir::DrawRun::Glyph(0..1),
            painter.state.clip_chain_ref(),
        );
        painter.restore_layer();

        assert!(
            !painter
                .draw_order
                .iter()
                .any(|item| matches!(item, DrawItem::OpacityLayer(_))),
            "disjoint SrcOver opacity layer must elide DrawItem::OpacityLayer"
        );
        let segment = painter
            .draw_order
            .iter()
            .find_map(|item| match item {
                DrawItem::Segment(seg) => Some(seg),
                _ => None,
            })
            .expect("reintegrated segment must be present");
        assert_eq!(segment.rect_batch.len(), 1);
        assert_eq!(segment.circle_batch.len(), 1);
        assert_eq!(segment.glyph_batch.len(), 1);
        assert!((segment.rect_batch.instances[0].color[3] - 0.5).abs() < 1e-5);
        assert!((segment.circle_batch.instances[0].color[3] - (200.0 / 255.0) * 0.5).abs() < 1e-4);
        assert!((segment.glyph_batch.instances[0].color[3] - 0.4).abs() < 1e-5);
    }

    #[test]
    fn tight_bounded_stroked_rect_opacity_layer_elides_without_double_stroke_expansion() {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        // Viewport `(120, 54)` tightly bounds the vertical outer band `[0, 54]`
        // of `RRect(4, 4, 46, 46)` stroked with `stroke_width = 8.0`, and places
        // a second stroked `RRect(63, 4, 46, 46)` whose outer band `[59, 113]`
        // sits `5 px` (> `2 * AA_FRINGE_PX = 4 px`) to the right of `[0, 54]`.
        let mut painter = FramePainter::with_shared_device(
            device,
            queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            (120, 54),
        );
        painter.begin_frame().expect("begin_frame");
        painter.save_layer(None, &Paint::fill(Color::BLACK).with_opacity(0.5));
        let stroke = Paint::stroke(Color::rgba(255, 255, 255, 255), 8.0);
        painter.draw_rrect(
            flui_foundation::geometry::RRect::from_rect_circular(
                Rect::from_xywh(4.0, 4.0, 46.0, 46.0),
                6.0,
            ),
            &stroke,
        );
        painter.draw_rrect(
            flui_foundation::geometry::RRect::from_rect_circular(
                Rect::from_xywh(63.0, 4.0, 46.0, 46.0),
                6.0,
            ),
            &stroke,
        );
        painter.restore_layer();

        assert!(
            !painter
                .draw_order
                .iter()
                .any(|item| matches!(item, DrawItem::OpacityLayer(_))),
            "disjoint stroked RRect concentric bands fitting the viewport must elide DrawItem::OpacityLayer"
        );
        let segment = painter
            .draw_order
            .iter()
            .find_map(|item| match item {
                DrawItem::Segment(seg) => Some(seg),
                _ => None,
            })
            .expect("reintegrated segment must be present");
        assert_eq!(segment.rect_batch.len(), 2);
        assert_eq!(segment.rect_batch.instances[0].stroke_width, 8.0);
        assert!((segment.rect_batch.instances[0].color[3] - 0.5).abs() < 1e-5);
    }

    #[test]
    fn overlapping_and_cropping_opacity_layers_preserve_offscreen() {
        let mut painter = noop_painter();
        painter.begin_frame().expect("begin_frame");
        painter.save_layer(None, &Paint::fill(Color::BLACK).with_opacity(0.5));
        painter.draw_rect(
            Rect::from_xywh(10.0, 10.0, 50.0, 50.0),
            &Paint::fill(Color::rgba(255, 0, 0, 255)),
        );
        painter.draw_rect(
            Rect::from_xywh(30.0, 30.0, 50.0, 50.0),
            &Paint::fill(Color::rgba(0, 0, 255, 255)),
        );
        painter.restore_layer();
        assert!(
            painter
                .draw_order
                .iter()
                .any(|item| matches!(item, DrawItem::OpacityLayer(_))),
            "overlapping primitives must preserve DrawItem::OpacityLayer"
        );

        let mut painter = noop_painter();
        painter.begin_frame().expect("begin_frame");
        painter.save_layer(
            Some(Rect::from_xywh(10.0, 10.0, 30.0, 30.0)),
            &Paint::fill(Color::BLACK).with_opacity(0.5),
        );
        painter.draw_rect(
            Rect::from_xywh(10.0, 10.0, 80.0, 80.0),
            &Paint::fill(Color::rgba(0, 255, 0, 255)),
        );
        painter.restore_layer();
        assert!(
            painter
                .draw_order
                .iter()
                .any(|item| matches!(item, DrawItem::OpacityLayer(_))),
            "bounds-cropping save_layer must preserve DrawItem::OpacityLayer"
        );
        // Unclipped `save_layer(None, ..)` whose primitive extends past the
        // `256x256` viewport exercises the `composite_bounds` crop rejection
        // when `composite_clip` is `None`.
        let mut painter = noop_painter();
        painter.begin_frame().expect("begin_frame");
        painter.save_layer(None, &Paint::fill(Color::BLACK).with_opacity(0.5));
        painter.draw_rect(
            Rect::from_xywh(220.0, 10.0, 60.0, 40.0),
            &Paint::fill(Color::rgba(0, 255, 0, 255)),
        );
        painter.restore_layer();
        assert!(
            painter
                .draw_order
                .iter()
                .any(|item| matches!(item, DrawItem::OpacityLayer(_))),
            "primitive extending past composite_bounds must preserve DrawItem::OpacityLayer"
        );
    }
}
