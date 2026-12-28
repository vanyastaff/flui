//! Offscreen pass elision for zero-alpha destination-preserving layers and
//! plain `SrcOver` opacity layers whose recorded primitives are
//! pairwise-disjoint and whole in the clip the layer is composited under.

use flui_foundation::geometry::Rect;
use flui_layer::GroupComposite;
use flui_painting::paint::BlendMode;
use smallvec::SmallVec;

use crate::record::command_ir::{
    DrawItem, DrawRun, DrawSegment, GroupClip, LayerFilterChain, ScissorRect, ScissorRegion,
};
use crate::record::ink::{PixelBox, sdf_box_bounds, transform_quad_aabb};

fn items_recording_ok(items: &[DrawItem]) -> bool {
    items.iter().all(|item| match item {
        DrawItem::Segment(seg) => seg.recording_result().is_ok(),
        DrawItem::PathShadow(op) => op.record_error.is_none(),
        DrawItem::OpacityLayer(layer) => {
            layer.final_segment.recording_result().is_ok() && items_recording_ok(&layer.items)
        }
        DrawItem::Filter(op) => {
            op.input.recording_result().is_ok() && items_recording_ok(&op.items)
        }
        DrawItem::AdvancedShape(op) => op.segment.recording_result().is_ok(),
        DrawItem::Backdrop(_) | DrawItem::Spatial(_) => true,
    })
}

fn clamp_scissors(regions: &mut [ScissorRegion], parent: crate::pixel_space::RootRect) {
    for region in regions {
        region.scissor = Some(match region.scissor {
            Some(existing) => existing.intersection(parent),
            None => parent,
        });
    }
}

/// Composite parameters of an open layer evaluated for opacity elision.
#[derive(Clone, Copy)]
pub(super) struct OpacityGroup<'a> {
    pub(super) composite: GroupComposite,
    pub(super) filters: &'a LayerFilterChain,
    pub(super) composite_clip: Option<&'a GroupClip>,
    pub(super) offscreen_items: &'a [DrawItem],
    pub(super) composite_bounds: Rect<f64>,
    pub(super) parent_scissor: ScissorRect,
}

/// Attempts to elide an opacity offscreen layer.
///
/// Zero-alpha layers whose blend mode preserves the destination under a
/// transparent source composite an identity regardless of filters, clips or
/// child items, and drop on the first check without splicing.
///
/// Non-zero `SrcOver` layers without filters or nested items elide by
/// multiplying the alpha directly into every instance's alpha when the layer
/// holds at most 64 pairwise-disjoint `Rect`/`Circle`/`Glyph` draws contained
/// within `composite_bounds` and whole in any `composite_clip`, which is upright
/// rectangles and shapes that each have a slot.
pub(super) fn try_elide_opacity_segment(
    segment: &mut DrawSegment,
    group: OpacityGroup<'_>,
) -> bool {
    const MAX_DISJOINT_INSTANCES: usize = 64;
    const AA_FRINGE_PX: f32 = 2.0;

    let OpacityGroup {
        composite,
        filters,
        composite_clip,
        offscreen_items,
        composite_bounds,
        parent_scissor,
    } = group;

    if segment.recording_result().is_err() || !items_recording_ok(offscreen_items) {
        return false;
    }

    if composite.alpha() <= 0.0 {
        return composite.is_hidden();
    }

    // An isolated group has a target of its own because something in it reads that target.
    if composite.is_isolated()
        || composite.blend() != BlendMode::SrcOver
        || !filters.is_empty()
        || !offscreen_items.is_empty()
    {
        return false;
    }

    let (allowed, shapes) = match composite_clip {
        None => (composite_bounds, SmallVec::new()),
        Some(clip) if clip.chain.is_unclipped() => (composite_bounds, SmallVec::new()),
        Some(clip) => {
            let (interior, shapes) = match clip.chain.axis_aligned_interior() {
                Some(interior) => (interior, SmallVec::new()),
                // A scissor holds what the shapes leave of the chain.
                None => match (clip.chain.shapes(), clip.chain.root_pixels()) {
                    (Some(shapes), Ok(Some(pixels))) => (pixels, shapes),
                    _ => return false,
                },
            };
            let allowed = composite_bounds.intersect(&interior);
            (allowed.unwrap_or(Rect::ZERO), shapes)
        }
    };

    if !segment.runs.iter().all(|r| {
        matches!(
            r.kind,
            DrawRun::Rect(_) | DrawRun::Glyph(_) | DrawRun::GradientGlyph(_)
        )
    }) {
        return false;
    }

    let total = segment.rect_batch.len() + segment.glyph_batch.len();
    if total == 0 {
        return true;
    }
    if total > MAX_DISJOINT_INSTANCES || allowed.width() <= 0.0 || allowed.height() <= 0.0 {
        return false;
    }

    let has_group_clip = composite_clip.is_some_and(|c| !c.chain.is_unclipped());
    let cb_left = allowed.left() as f32;
    let cb_top = allowed.top() as f32;
    let cb_right = allowed.right() as f32;
    let cb_bottom = allowed.bottom() as f32;

    let mut boxes = [[0.0f32; 4]; MAX_DISJOINT_INSTANCES];
    let mut count = 0usize;

    let mut push_checked = |raw_aabb: [f32; 4], ink_aabb: [f32; 4]| -> bool {
        let clip_aabb = if has_group_clip { ink_aabb } else { raw_aabb };
        if clip_aabb[0] < cb_left
            || clip_aabb[1] < cb_top
            || clip_aabb[2] > cb_right
            || clip_aabb[3] > cb_bottom
            || shapes
                .iter()
                .any(|shape| !shape.holds(PixelBox::from(clip_aabb).rounded_out()))
        {
            return false;
        }
        let aabb = [
            ink_aabb[0].min(raw_aabb[0] - AA_FRINGE_PX),
            ink_aabb[1].min(raw_aabb[1] - AA_FRINGE_PX),
            ink_aabb[2].max(raw_aabb[2] + AA_FRINGE_PX),
            ink_aabb[3].max(raw_aabb[3] + AA_FRINGE_PX),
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
        let Some((raw_aabb, ink_aabb)) = sdf_box_bounds(
            inst.bounds,
            inst.transform,
            inst.transform_translate,
            inst.stroke_width,
        ) else {
            return false;
        };
        if !push_checked(raw_aabb, ink_aabb) {
            return false;
        }
    }

    for inst in &segment.glyph_batch.instances {
        let Some(raw_aabb) = transform_quad_aabb(
            inst.dst_rect,
            inst.transform,
            [inst.origin[0], inst.origin[1]],
        ) else {
            return false;
        };
        let ink_aabb = if raw_aabb.iter().all(|v| v.fract() == 0.0) {
            raw_aabb
        } else {
            [
                raw_aabb[0] - 0.01,
                raw_aabb[1] - 0.01,
                raw_aabb[2] + 0.01,
                raw_aabb[3] + 0.01,
            ]
        };
        if !push_checked(raw_aabb, ink_aabb) {
            return false;
        }
    }

    let opacity = composite.alpha() as f32;
    for inst in &mut segment.rect_batch.instances {
        inst.color[3] *= opacity;
    }
    for inst in &mut segment.glyph_batch.instances {
        inst.color[3] *= opacity;
    }
    if let Some(parent) = parent_scissor {
        clamp_scissors(&mut segment.rect_scissors, parent);
        clamp_scissors(&mut segment.glyph_scissors, parent);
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
                crate::record::instancing::GlyphPage::new(
                    crate::record::instancing::GlyphPageKind::Mask,
                ),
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
        assert_eq!(segment.rect_batch.len(), 2);
        assert_eq!(segment.glyph_batch.len(), 1);
        assert!((segment.rect_batch.instances[0].color[3] - 0.5).abs() < 1e-5);
        assert!((segment.rect_batch.instances[1].color[3] - (200.0 / 255.0) * 0.5).abs() < 1e-4);
        assert!((segment.glyph_batch.instances[0].color[3] - 0.4).abs() < 1e-5);
    }

    /// Red-check: ask the innermost shape alone, and the layer the outer one cuts is elided.
    #[test]
    fn a_layer_under_two_rounded_clips_elides_where_both_hold_its_draws() {
        let elides = |area: Rect<f64>| {
            let mut painter = noop_painter();
            painter.begin_frame().expect("begin_frame");
            for shape in [
                Rect::from_ltrb(10.0, 10.0, 130.0, 130.0),
                Rect::from_ltrb(30.0, 10.0, 200.0, 130.0),
            ] {
                painter.clip_rrect(
                    flui_foundation::geometry::RRect::from_rect_circular(shape, 20.0),
                    flui_painting::paint::Clip::AntiAlias,
                );
            }
            painter.save_layer(None, &Paint::fill(Color::BLACK).with_opacity(0.5));
            painter.draw_rect(area, &Paint::fill(Color::RED));
            painter.restore_layer();
            !painter
                .draw_order
                .iter()
                .any(|item| matches!(item, DrawItem::OpacityLayer(_)))
        };
        assert!(
            elides(Rect::from_ltrb(60.0, 40.0, 90.0, 90.0)),
            "both hold it"
        );
        let of_the_outer = Rect::from_ltrb(100.0, 10.0, 130.0, 40.0);
        assert!(!elides(of_the_outer), "the outer clip cuts a corner of it");
        let of_the_inner = Rect::from_ltrb(30.0, 10.0, 60.0, 40.0);
        assert!(!elides(of_the_inner), "the inner clip cuts a corner of it");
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

    pub(crate) const SUB_EPSILON_BELOW_ONE: f32 = 1.0_f32 - f32::EPSILON / 2.0;

    fn lower_scene_in_4k(
        scene: &flui_layer::Scene,
        partial: Option<Rect<f64>>,
    ) -> (FramePainter, Vec<DrawItem>, (u64, u64)) {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let size = (3840, 2160);
        let mut painter = FramePainter::with_shared_device(device, queue, format, size);
        painter.begin_frame().expect("begin_frame");
        let region = partial.map(|r| {
            let rect = flui_layer::DamageRect::try_covering(r, size)
                .expect("finite damage")
                .expect("damage inside surface");
            flui_layer::Region::new(rect)
        });
        crate::frame::protocol::record_frame_content(
            &mut painter,
            scene,
            region.as_ref(),
            crate::record::cache::CachePolicy::Enabled,
            crate::device::clear::ClearColor::default(),
        )
        .expect("record_frame_content");
        painter.finish_current_segment();
        let mut items = std::mem::take(&mut painter.draw_order);
        painter
            .lower_frame_for_test(
                &mut items,
                crate::graph::frame::FrameAttachment {
                    origin: crate::pixel_space::AttachmentOrigin::ROOT,
                    size,
                    backing: Some(size),
                },
                format,
                8192,
            )
            .expect("lower_frame");
        let bytes =
            crate::graph::frame::transient_bytes(painter.replay_resources.frame_graph().graph());
        painter.release_frame_graph_for_test();
        (painter, items, bytes)
    }

    #[test]
    fn disjoint_rects_under_scroll_clip_and_damage_scissor_allocate_zero_offscreens() {
        use flui_layer::{ClipRectLayer, Layer, LayerTree, OpacityLayer, PictureLayer, Scene};
        use flui_painting::{Canvas, paint::Clip};

        let scroll_rect = Rect::from_xywh(40.0, 60.0, 300.0, 400.0);
        for clip_behavior in [Clip::HardEdge, Clip::AntiAlias] {
            let mut canvas = Canvas::new();
            for (index, color) in [
                Color::rgba(220, 40, 40, 255),
                Color::rgba(40, 180, 60, 255),
                Color::rgba(40, 80, 220, 255),
            ]
            .into_iter()
            .enumerate()
            {
                canvas.draw_rect(
                    Rect::from_xywh(60.0, 80.0 + (index as f64) * 70.0, 160.0, 48.0),
                    &Paint::fill(color),
                );
            }
            let mut tree =
                LayerTree::new(Layer::from(ClipRectLayer::new(scroll_rect, clip_behavior)));
            let opacity_id = tree.push_child(tree.root(), Layer::from(OpacityLayer::new(0.5)));
            tree.push_child(opacity_id, Layer::from(PictureLayer::new(canvas.finish())));
            let scene = Scene::new(tree);

            for partial in [None, Some(Rect::from_xywh(40.0, 60.0, 260.0, 320.0))] {
                let (_painter, items, (declared, bound)) = lower_scene_in_4k(&scene, partial);
                let opacity_layers = items
                    .iter()
                    .filter(|item| matches!(item, DrawItem::OpacityLayer(_)))
                    .count();
                assert_eq!(
                    opacity_layers, 0,
                    "3 disjoint rects under {clip_behavior:?} scroll clip (partial={partial:?}) must allocate 0 offscreens"
                );
                assert_eq!((declared, bound), (0, 0));
                let rects: usize = items
                    .iter()
                    .filter_map(|item| match item {
                        DrawItem::Segment(seg) => Some(seg),
                        _ => None,
                    })
                    .map(|seg| {
                        for inst in &seg.rect_batch.instances {
                            assert!((inst.color[3] - 0.5).abs() < 1e-5);
                        }
                        if partial.is_some() {
                            for region in &seg.rect_scissors {
                                assert!(
                                    region.scissor.is_some(),
                                    "spliced draws in a partial frame must carry the damage scissor"
                                );
                            }
                        }
                        seg.rect_batch.len()
                    })
                    .sum();
                assert_eq!(rects, 3);
            }
        }

        // A draw straddling the scroll clip boundary cannot splice without
        // dropping the clip edge, so it keeps its offscreen layer.
        let mut straddling = Canvas::new();
        straddling.draw_rect(
            Rect::from_xywh(60.0, 48.0, 120.0, 40.0),
            &Paint::fill(Color::RED),
        );
        let mut tree = LayerTree::new(Layer::from(ClipRectLayer::new(scroll_rect, Clip::HardEdge)));
        let opacity_id = tree.push_child(tree.root(), Layer::from(OpacityLayer::new(0.5)));
        tree.push_child(
            opacity_id,
            Layer::from(PictureLayer::new(straddling.finish())),
        );
        let (_, items, (declared, _)) = lower_scene_in_4k(&Scene::new(tree), None);
        assert_eq!(
            items
                .iter()
                .filter(|item| matches!(item, DrawItem::OpacityLayer(_)))
                .count(),
            1
        );
        assert!(declared > 0);
    }

    /// A layer in a rounded clip is drawn without a target where the clip holds its draw, and
    /// keeps one where a corner cuts it.
    ///
    /// Red-check: leave `ClipSlot::holds` out of the box check, and the draw at the corner loses
    /// its target and shows the corner.
    #[test]
    fn a_layer_in_a_rounded_clip_takes_a_target_where_the_clip_cuts_it() {
        use flui_foundation::geometry::RRect;
        use flui_layer::{ClipRRectLayer, Layer, LayerTree, OpacityLayer, PictureLayer, Scene};
        use flui_painting::{Canvas, paint::Clip};

        let card = RRect::from_rect_circular(Rect::from_xywh(40.0, 60.0, 300.0, 400.0), 16.0);
        let within = Rect::from_xywh(80.0, 100.0, 60.0, 40.0);
        let at_a_corner = Rect::from_xywh(42.0, 62.0, 60.0, 40.0);
        for clip in [Clip::HardEdge, Clip::AntiAlias] {
            for (drawn, targets) in [(within, 0), (at_a_corner, 1)] {
                let mut canvas = Canvas::new();
                canvas.draw_rect(drawn, &Paint::fill(Color::BLUE));
                let mut tree = LayerTree::new(Layer::from(ClipRRectLayer::new(card, clip)));
                let opacity = tree.push_child(tree.root(), Layer::from(OpacityLayer::new(0.5)));
                tree.push_child(opacity, Layer::from(PictureLayer::new(canvas.finish())));
                let (_, items, (declared, _)) = lower_scene_in_4k(&Scene::new(tree), None);
                let layers = items
                    .iter()
                    .filter(|item| matches!(item, DrawItem::OpacityLayer(_)))
                    .count();
                assert_eq!(layers, targets, "{drawn:?} under {clip:?}");
                assert_eq!(declared > 0, targets > 0, "{drawn:?} under {clip:?}");
            }
        }
    }

    #[test]
    fn zero_alpha_under_clip_records_nothing_and_sub_epsilon_below_one_takes_a_layer() {
        use flui_foundation::geometry::Offset;
        use flui_layer::{
            ClipRectLayer, GroupComposite, Layer, LayerTree, OpacityLayer, PictureLayer, Scene,
        };
        use flui_painting::{Canvas, paint::BlendMode, paint::Clip};

        let clip_rect = Rect::from_xywh(20.0, 30.0, 80.0, 60.0);
        let overlapping_picture = || {
            let mut canvas = Canvas::new();
            canvas.draw_rect(
                Rect::from_xywh(24.0, 34.0, 40.0, 40.0),
                &Paint::fill(Color::RED),
            );
            canvas.draw_rect(
                Rect::from_xywh(40.0, 44.0, 40.0, 40.0),
                &Paint::fill(Color::BLUE),
            );
            canvas.finish()
        };

        // Alpha 0 in SrcOver under a clip records zero items and zero transients.
        let mut zero_tree =
            LayerTree::new(Layer::from(ClipRectLayer::new(clip_rect, Clip::HardEdge)));
        let zero_opacity =
            zero_tree.push_child(zero_tree.root(), Layer::from(OpacityLayer::new(0.0)));
        zero_tree.push_child(
            zero_opacity,
            Layer::from(PictureLayer::new(overlapping_picture())),
        );
        let (_, zero_items, zero_bytes) = lower_scene_in_4k(&Scene::new(zero_tree), None);
        assert!(
            zero_items.is_empty(),
            "alpha 0 SrcOver layer under clip must record nothing, got {} items",
            zero_items.len()
        );
        assert_eq!(zero_bytes, (0, 0));

        // Alpha 0 in BlendMode::Src replaces destination pixels inside its clip,
        // so it keeps its offscreen sized to the full 80x60 clipped region.
        let mut src_zero_tree =
            LayerTree::new(Layer::from(ClipRectLayer::new(clip_rect, Clip::HardEdge)));
        let src_zero = src_zero_tree.push_child(
            src_zero_tree.root(),
            Layer::from(OpacityLayer::group(
                GroupComposite::new(0.0, BlendMode::Src),
                Offset::ZERO,
            )),
        );
        src_zero_tree.push_child(
            src_zero,
            Layer::from(PictureLayer::new(overlapping_picture())),
        );
        let (_, src_items, (src_declared, _)) = lower_scene_in_4k(&Scene::new(src_zero_tree), None);
        let [DrawItem::OpacityLayer(src_layer)] = src_items.as_slice() else {
            panic!("alpha 0 BlendMode::Src under clip must retain its OpacityLayer");
        };
        assert_eq!(src_layer.bounds, clip_rect);
        assert_eq!(src_declared, 80 * 60 * 4);

        // `1.0 - f32::EPSILON / 2.0` (`0.99999994_f32`) is strictly less than
        // `1.0_f32` and must take a compositing layer rather than reintegrating.
        const { assert!(SUB_EPSILON_BELOW_ONE < 1.0_f32) };
        let mut near_one_tree = LayerTree::new(Layer::from(OpacityLayer::new(f64::from(
            SUB_EPSILON_BELOW_ONE,
        ))));
        near_one_tree.push_child(
            near_one_tree.root(),
            Layer::from(PictureLayer::new(overlapping_picture())),
        );
        let (_, near_one_items, (near_one_declared, _)) =
            lower_scene_in_4k(&Scene::new(near_one_tree), None);
        assert_eq!(
            near_one_items
                .iter()
                .filter(|item| matches!(item, DrawItem::OpacityLayer(_)))
                .count(),
            1,
            "alpha = 1.0 - f32::EPSILON / 2.0 must take an OpacityLayer"
        );
        assert!(near_one_declared > 0);

        // Exact `1.0` reintegrates with zero offscreens.
        let mut exact_one_tree = LayerTree::new(Layer::from(OpacityLayer::new(1.0)));
        exact_one_tree.push_child(
            exact_one_tree.root(),
            Layer::from(PictureLayer::new(overlapping_picture())),
        );
        let (_, exact_one_items, exact_one_bytes) =
            lower_scene_in_4k(&Scene::new(exact_one_tree), None);
        assert_eq!(
            exact_one_items
                .iter()
                .filter(|item| matches!(item, DrawItem::OpacityLayer(_)))
                .count(),
            0
        );
        assert_eq!(exact_one_bytes, (0, 0));
    }
}
