//! The frame lowering (ADR-0429): every image filter and path shadow of a
//! recorded draw order, nested ones included, on one aliased `RenderGraph`.
use super::*;
use flui_foundation::geometry::Point;
use flui_painting::{
    paint::{BlendMode, Paint, Path},
    styling::Color,
};

use crate::{
    graph::{
        TextureBacking, TextureHandle,
        compile::{LivenessInterval, Schedule},
        frame::transient_bytes,
    },
    pixel_space::AttachmentOrigin,
    record::command_ir::{
        DrawItem, GammaDirection, ImageFilterPass, ImageFilterSpec, LayerFilter, MorphOp,
    },
};

const SIZE: u32 = 128;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

fn star() -> Path {
    let mut path = Path::new();
    for index in 0..10 {
        let radius = if index % 2 == 0 { 20.0 } else { 8.0 };
        let angle = std::f64::consts::PI * f64::from(index) / 5.0 - std::f64::consts::FRAC_PI_2;
        let point = Point::new(48.3 + radius * angle.cos(), 45.7 + radius * angle.sin());
        if index == 0 {
            path.move_to(point);
        } else {
            path.line_to(point);
        }
    }
    path.close();
    path
}

fn identity_matrix() -> [f32; 20] {
    let mut matrix = [0.0; 20];
    for row in 0..4 {
        matrix[row * 5 + row] = 1.0;
    }
    matrix
}

/// The filter chain both siblings record: a blur, a dilation and a colour
/// matrix.
fn chain() -> ImageFilterSpec {
    ImageFilterSpec::Chain(smallvec::smallvec![
        ImageFilterPass::Blur {
            sigma_x: 3.0,
            sigma_y: 3.0,
            tile_mode: flui_painting::paint::TileMode::Decal,
        },
        ImageFilterPass::Morph {
            radius: 2.0,
            op: MorphOp::Dilate,
        },
        ImageFilterPass::ColorMatrix(identity_matrix()),
    ])
}

/// Records `draw` into a painter and lowers the draw order onto its frame
/// graph.
fn lowered(draw: impl FnOnce(&mut FramePainter)) -> (FramePainter, Vec<DrawItem>) {
    let (device, queue) = crate::tests::support::test_device_and_queue("Frame graph lowering");
    let mut painter = FramePainter::with_shared_device(device, queue, FORMAT, (SIZE, SIZE));
    draw(&mut painter);
    painter.finish_current_segment();
    let mut items = std::mem::take(&mut painter.draw_order);
    painter
        .resources
        .lower_frame(
            &mut items,
            crate::graph::frame::FrameAttachment {
                origin: AttachmentOrigin::ROOT,
                size: (SIZE, SIZE),
                backing: Some((SIZE, SIZE)),
            },
            FORMAT,
            8192,
        )
        .expect("the frame lowering compiles");
    (painter, items)
}

/// A filter of [`chain`] over a rectangle at `origin`.
fn chained_rect(painter: &mut FramePainter, origin: f64) {
    painter.save_layer_with_image_filter(chain());
    painter.draw_rect(
        Rect::from_xywh(origin, origin, 24.0, 24.0),
        &Paint::fill(Color::rgba(200, 40, 40, 255)),
    );
    painter.restore_layer();
}

/// Two sibling filters of [`chain`] over rectangles of one size, whole
/// multiples of 8 pixels apart, then a blur over a path shadow and a
/// rectangle.
fn lowered_painter() -> (FramePainter, Vec<DrawItem>) {
    lowered(|painter| {
        chained_rect(painter, 16.0);
        chained_rect(painter, 56.0);
        painter.save_layer_with_image_filter(ImageFilterSpec::Blur {
            sigma_x: 2.0,
            sigma_y: 2.0,
            tile_mode: flui_painting::paint::TileMode::Decal,
        });
        painter.draw_shadow(&star(), Color::BLACK, 4.0);
        painter.draw_rect(
            Rect::from_xywh(40.0, 40.0, 16.0, 16.0),
            &Paint::fill(Color::rgba(40, 200, 40, 255)),
        );
        painter.restore_layer();
    })
}

fn interval(schedule: &Schedule, texture: TextureHandle) -> LivenessInterval {
    *schedule
        .transients
        .iter()
        .find(|interval| interval.texture == texture)
        .expect("a lowered transient has an interval")
}

/// The textures of every image filter and path shadow, nested ones included,
/// are transients of one graph: the second of two sibling filters of one size
/// draws into the first one's slots, a filter's input stays bound while the
/// shadow drawn into it runs, and the frame binds at most half the bytes its
/// stages declare.
#[test]
fn a_frame_lowers_every_filter_and_shadow_onto_one_aliased_graph() {
    let (mut painter, items) = lowered_painter();
    let frame = painter.resources.frame_graph();
    let (_, schedule) = frame.graph().textures_and_schedule();
    let [
        DrawItem::Filter(first),
        DrawItem::Filter(second),
        DrawItem::Filter(third),
    ] = items.as_slice()
    else {
        panic!("three filters recorded, got {} items", items.len());
    };
    assert_eq!(
        first.fb_dim, second.fb_dim,
        "the siblings' frames are one size"
    );

    let steps_of = |op: &crate::record::command_ir::FilterOp| {
        let (input, steps) = frame.filter(op.stage);
        std::iter::once(input)
            .chain((0..op.passes.len()).flat_map(|index| steps.pass(index).to_vec()))
            .collect::<Vec<_>>()
    };
    let slots_of = |op| {
        steps_of(op)
            .into_iter()
            .map(|step| interval(schedule, step.texture()).physical_slot)
            .collect::<Vec<usize>>()
    };
    assert_eq!(
        steps_of(first).len(),
        6,
        "input, two blur, two morphology and one matrix step"
    );
    assert_eq!(
        slots_of(first),
        slots_of(second),
        "the second sibling draws into the first one's slots"
    );

    let shadow = third
        .items
        .iter()
        .find_map(|item| match item {
            DrawItem::PathShadow(op) => Some(op),
            _ => None,
        })
        .expect("the star's shadow is drawn inside the third filter");
    let (third_input, _) = frame.filter(third.stage);
    let (_, [mask, across, down]) = frame
        .path_shadow(shadow.stage, (third.fb_origin, third.fb_dim))
        .expect("the shadow shows inside the filter's frame");
    let input = interval(schedule, third_input.texture());
    for step in [mask, across, down] {
        let nested = interval(schedule, step.texture());
        assert!(
            input.first_step < nested.first_step && nested.last_step < input.last_step,
            "the filter input {input:?} stays bound across the shadow drawn into it {nested:?}"
        );
        assert_ne!(input.physical_slot, nested.physical_slot);
    }
    let graph = frame.graph();
    let composite = (0..graph.pass_count())
        .map(|index| {
            graph.pass(crate::graph::PassId(
                u32::try_from(index).expect("BUG: a test frame has few passes"),
            ))
        })
        .find(|pass| pass.reads.contains(&down.texture()))
        .expect("a composite pass reads the shadow's tile");
    assert!(
        composite
            .color_writes
            .iter()
            .any(|write| write.target == third_input.texture()),
        "the shadow composites into the filter's input, the attachment of its context"
    );
    painter.resources.release_frame_graph();
}

/// Asserts that every transient write of `graph`'s schedule is stored only
/// when a later pass reads it and that its first write clears, and returns
/// the number of transients written.
fn assert_stored_only_for_later_readers(graph: &crate::graph::RenderGraph) -> usize {
    let (textures, schedule) = graph.textures_and_schedule();
    let mut written = std::collections::BTreeSet::new();
    for (position, pass) in schedule.passes.iter().enumerate() {
        for attachment in &pass.color_attachments {
            let TextureBacking::Transient(_) = textures[attachment.target.0 as usize].kind else {
                continue;
            };
            let read_later = schedule.passes[position + 1..]
                .iter()
                .any(|later| graph.pass(later.id).reads.contains(&attachment.target));
            let expected = if read_later {
                wgpu::StoreOp::Store
            } else {
                wgpu::StoreOp::Discard
            };
            assert_eq!(
                attachment.store, expected,
                "{} on {:?}",
                pass.label, attachment.target
            );
            if written.insert(attachment.target) {
                assert_eq!(
                    attachment.load,
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    "{} first writes {:?}",
                    pass.label,
                    attachment.target
                );
            }
        }
    }
    written.len()
}

/// A transient's write is stored only when a later pass reads it, and its
/// first write clears: no intermediate is written back that nothing reads,
/// and none carries an earlier frame's texels.
#[test]
fn an_intermediate_is_stored_only_for_a_later_reader() {
    let (mut painter, _items) = lowered_painter();
    let written = assert_stored_only_for_later_readers(painter.resources.frame_graph().graph());
    assert!(written >= 8, "the frame lowers its stages: {written}");
    painter.resources.release_frame_graph();
}

/// The bar of the frame lowering: a chain of four stages (the 2D content of a
/// filter's input, a blur, a dilation and a colour matrix) declares six
/// textures of one size and binds two, a third of their bytes; a second chain
/// of that size beside it binds nothing more, and a filter over a path shadow
/// after them binds less than it declares.
#[test]
fn whole_frame_aliasing_binds_a_third_of_a_chains_declared_bytes() {
    let (mut one, _items) = lowered(|painter| chained_rect(painter, 16.0));
    let (declared, bound) = transient_bytes(one.resources.frame_graph().graph());
    eprintln!("one chain: {declared} bytes declared, {bound} bytes bound");
    assert_eq!(bound * 3, declared, "six textures of one size in two slots");
    one.resources.release_frame_graph();

    let (mut two, _items) = lowered(|painter| {
        chained_rect(painter, 16.0);
        chained_rect(painter, 56.0);
    });
    let (two_declared, two_bound) = transient_bytes(two.resources.frame_graph().graph());
    eprintln!("two chains: {two_declared} bytes declared, {two_bound} bytes bound");
    assert_eq!(two_declared, 2 * declared);
    assert_eq!(
        two_bound, bound,
        "the second chain draws into the first one's slots"
    );
    two.resources.release_frame_graph();

    let (mut frame, _items) = lowered_painter();
    let (frame_declared, frame_bound) = transient_bytes(frame.resources.frame_graph().graph());
    eprintln!(
        "two chains and a shadowed filter: {frame_declared} bytes declared, {frame_bound} bytes bound"
    );
    assert!(frame_bound < frame_declared);
    frame.resources.release_frame_graph();
}

/// An opacity layer over a gamma filter layer over a rectangle, all three on
/// `bounds`.
fn nested_layers(painter: &mut FramePainter, origin: f64) {
    let bounds = Rect::from_xywh(origin, origin, 24.0, 24.0);
    painter.save_layer(Some(bounds), &Paint::fill(Color::BLACK).with_opacity(0.5));
    painter.save_layer_with_filter(
        Some(bounds),
        LayerFilter::Gamma(GammaDirection::SrgbToLinear),
    );
    painter.draw_rect(bounds, &Paint::fill(Color::rgba(200, 40, 40, 255)));
    painter.restore_layer();
    painter.restore_layer();
}

/// Every layer's content and filter chain, nested layers included, and an
/// advanced shape's foreground are transients of the frame graph: a second
/// sibling layer of one size draws into the first one's slots, a nested
/// layer composites into its parent's content while that stays bound, and
/// the blend composite reads the foreground.
#[test]
fn layers_and_advanced_shape_foregrounds_lower_onto_one_aliased_graph() {
    let (mut painter, items) = lowered(|painter| {
        nested_layers(painter, 16.0);
        nested_layers(painter, 56.0);
        painter.draw_rect(
            Rect::from_xywh(90.0, 90.0, 20.0, 20.0),
            &Paint::fill(Color::rgba(40, 40, 200, 255))
                .with_anti_alias(false)
                .with_shader(flui_painting::paint::Shader::LinearGradient {
                    from: flui_foundation::geometry::Offset::new(90.0, 0.0),
                    to: flui_foundation::geometry::Offset::new(110.0, 0.0),
                    colors: vec![
                        Color::rgba(40, 40, 200, 255),
                        Color::rgba(200, 200, 40, 255),
                    ],
                    stops: None,
                    tile_mode: flui_painting::paint::TileMode::Clamp,
                })
                .with_blend_mode(BlendMode::Multiply),
        );
    });
    let frame = painter.resources.frame_graph();
    let graph = frame.graph();
    let (_, schedule) = graph.textures_and_schedule();
    let [
        DrawItem::OpacityLayer(first),
        DrawItem::OpacityLayer(second),
        DrawItem::AdvancedShape(shape),
    ] = items.as_slice()
    else {
        panic!(
            "two layers and an advanced shape recorded, got {:?}",
            items.iter().map(item_kind).collect::<Vec<_>>()
        );
    };
    let steps_of = |layer: &crate::record::command_ir::PendingOpacityLayer| {
        let inner = nested_layer(layer);
        let (outer_content, outer_filters) = frame.layer(layer.stage);
        let (inner_content, inner_filters) = frame.layer(inner.stage);
        assert!(outer_filters.is_empty(), "the opacity layer has no filter");
        assert_eq!(inner_filters.len(), 1, "the gamma filter is one step");
        [outer_content, inner_content, inner_filters[0]]
    };
    let slots_of =
        |layer| steps_of(layer).map(|step| interval(schedule, step.texture()).physical_slot);
    assert_eq!(
        slots_of(first),
        slots_of(second),
        "the second sibling layer draws into the first one's slots"
    );

    let [outer, inner, gamma] = steps_of(first).map(|step| interval(schedule, step.texture()));
    for nested in [inner, gamma] {
        assert!(
            outer.first_step < nested.first_step && nested.last_step < outer.last_step,
            "the parent's content {outer:?} stays bound across the nested layer {nested:?}"
        );
        assert_ne!(outer.physical_slot, nested.physical_slot);
    }
    let [outer_content, _, gamma_step] = steps_of(first);
    let reader_of = |texture: TextureHandle| {
        (0..graph.pass_count())
            .map(|index| {
                graph.pass(crate::graph::PassId(
                    u32::try_from(index).expect("BUG: a test frame has few passes"),
                ))
            })
            .find(|pass| pass.reads.contains(&texture))
            .expect("a composite reads the stage's last texture")
    };
    assert!(
        reader_of(gamma_step.texture())
            .color_writes
            .iter()
            .any(|write| write.target == outer_content.texture()),
        "the nested layer composites its filtered content into its parent's content"
    );

    let foreground = frame.foreground(shape.stage);
    let composite = reader_of(foreground.texture());
    let (textures, _) = graph.textures_and_schedule();
    assert!(
        composite.color_writes.iter().any(|write| matches!(
            textures[write.target.0 as usize].kind,
            TextureBacking::Imported { exported: true }
        )),
        "the blend composite writes the frame's attachment"
    );
    let written = assert_stored_only_for_later_readers(graph);
    assert_eq!(written, 7, "two layers of three textures and a foreground");
    painter.resources.release_frame_graph();
}

/// A layer's filter chain fuses up to `MAX_FUSED_COLOR_FILTERS` stages into
/// one pass, and multi-chunk chains ping-pong on the frame graph in two slots.
#[test]
fn a_layer_filter_chain_binds_two_textures_of_its_size() {
    let (device, queue) = crate::tests::support::test_device_and_queue("Layer filter chain");
    let mut painter = FramePainter::with_shared_device(device, queue, FORMAT, (SIZE, SIZE));
    let pool = painter.resources.layer_texture_pool_mut();

    // 3 filters (<= MAX_FUSED_COLOR_FILTERS) collapse into a single fused pass.
    let mut frame = crate::graph::FrameGraph::default();
    let mut builder = frame.begin(FORMAT, 8192, pool);
    let attachment = builder.import_attachment("Frame Attachment");
    let content = builder.filter_input((40, 40));
    let filters: crate::record::command_ir::LayerFilterChain = smallvec::smallvec![
        LayerFilter::ColorMatrix(identity_matrix()),
        LayerFilter::Mode {
            color: [1.0, 0.0, 0.0, 0.5],
            blend_mode: BlendMode::Multiply,
        },
        LayerFilter::Gamma(GammaDirection::LinearToSrgb),
    ];
    let stage = builder.layer_chain(content, &filters, (40, 40), attachment);
    frame.finish(pool).expect("the fused layer chain compiles");
    let (_, steps) = frame.layer(Some(stage));
    assert_eq!(steps.len(), 1, "3 filters must fuse into 1 pass");
    assert_stored_only_for_later_readers(frame.graph());
    frame.release(pool);

    // 17 filters (> 2 * MAX_FUSED_COLOR_FILTERS) emit 3 fused passes that
    // ping-pong four textures of one size in two physical slots.
    let mut frame = crate::graph::FrameGraph::default();
    let mut builder = frame.begin(FORMAT, 8192, pool);
    let attachment = builder.import_attachment("Frame Attachment");
    let content = builder.filter_input((40, 40));
    let mut long_filters: crate::record::command_ir::LayerFilterChain = smallvec::SmallVec::new();
    for _ in 0..17 {
        long_filters.push(LayerFilter::ColorMatrix(identity_matrix()));
    }
    let stage = builder.layer_chain(content, &long_filters, (40, 40), attachment);
    frame
        .finish(pool)
        .expect("the chunked layer chain compiles");
    let (_, steps) = frame.layer(Some(stage));
    assert_eq!(steps.len(), 3);
    let (declared, bound) = transient_bytes(frame.graph());
    assert_eq!(
        bound * 2,
        declared,
        "four textures of one size in two slots"
    );
    assert_stored_only_for_later_readers(frame.graph());
    frame.release(pool);
}

/// The one layer `layer` holds.
fn nested_layer(
    layer: &crate::record::command_ir::PendingOpacityLayer,
) -> &crate::record::command_ir::PendingOpacityLayer {
    match layer.items.as_slice() {
        [DrawItem::OpacityLayer(inner)] => inner,
        other => panic!(
            "the filter layer is nested in the opacity layer, got {} items",
            other.len()
        ),
    }
}

/// The name of `item`'s kind, for a failure message.
fn item_kind(item: &DrawItem) -> &'static str {
    match item {
        DrawItem::Backdrop(_) => "Backdrop",
        DrawItem::Segment(_) => "Segment",
        DrawItem::OpacityLayer(_) => "OpacityLayer",
        DrawItem::AdvancedShape(_) => "AdvancedShape",
        DrawItem::SsaaPath(_) => "SsaaPath",
        DrawItem::PathShadow(_) => "PathShadow",
        DrawItem::Filter(_) => "Filter",
        DrawItem::ShaderFill(_) => "ShaderFill",
        DrawItem::Spatial(_) => "Spatial",
    }
}

/// A grouped backdrop blur over `bounds`.
fn grouped_backdrop(
    painter: &mut FramePainter,
    bounds: Rect,
    group: &flui_layer::BackdropGroupKey,
) {
    painter
        .record_backdrop_filter(
            bounds,
            &flui_painting::paint::ImageFilter::blur(3.0),
            BlendMode::SrcOver,
            Some(group),
        )
        .expect("the backdrop records");
}

/// Every backdrop read is a stage of the frame graph: the first member of a
/// group in an attachment captures the group's snapshot by a copy pass of the
/// attachment, every member copies the rect it samples from that snapshot,
/// blurs it into transients and composites the last into the attachment; a
/// second member of one size draws into the first one's slots, and a member
/// inside a layer captures the layer's content afresh.
#[test]
fn backdrop_reads_lower_onto_one_aliased_graph() {
    let group = flui_layer::BackdropGroupKey::new();
    let (mut painter, items) = lowered(|painter| {
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 128.0, 128.0),
            &Paint::fill(Color::rgba(40, 200, 40, 255)),
        );
        grouped_backdrop(painter, Rect::from_xywh(16.0, 16.0, 32.0, 32.0), &group);
        grouped_backdrop(painter, Rect::from_xywh(72.0, 16.0, 32.0, 32.0), &group);
        let bounds = Rect::from_xywh(16.0, 64.0, 48.0, 48.0);
        painter.save_layer(Some(bounds), &Paint::fill(Color::BLACK).with_opacity(0.5));
        grouped_backdrop(painter, Rect::from_xywh(24.0, 72.0, 32.0, 32.0), &group);
        painter.restore_layer();
    });
    let frame = painter.resources.frame_graph();
    let graph = frame.graph();
    let (textures, schedule) = graph.textures_and_schedule();
    let backdrops = items
        .iter()
        .filter_map(|item| match item {
            DrawItem::Backdrop(op) => Some(op),
            _ => None,
        })
        .collect::<Vec<_>>();
    let [first, second] = backdrops.as_slice() else {
        panic!(
            "two backdrops at the root, got {:?}",
            items.iter().map(item_kind).collect::<Vec<_>>()
        );
    };
    let Some(DrawItem::OpacityLayer(layer)) = items.last() else {
        panic!("the layer is recorded last");
    };
    let [DrawItem::Backdrop(nested)] = layer.items.as_slice() else {
        panic!(
            "the layer holds one backdrop, got {:?}",
            layer.items.iter().map(item_kind).collect::<Vec<_>>()
        );
    };

    let (Some((snapshot, true)), Some(first_steps)) = frame.backdrop(first.stage) else {
        panic!("the group's first member captures its snapshot and writes");
    };
    let (Some((second_snapshot, false)), Some(second_steps)) = frame.backdrop(second.stage) else {
        panic!("the group's second member reads the snapshot and writes");
    };
    assert_eq!(
        snapshot, second_snapshot,
        "one snapshot per group and attachment"
    );
    let pass_of = |texture: TextureHandle| {
        (0..graph.pass_count())
            .map(|index| {
                graph.pass(crate::graph::PassId(
                    u32::try_from(index).expect("BUG: a test frame has few passes"),
                ))
            })
            .find(|pass| {
                pass.color_writes
                    .iter()
                    .any(|write| write.target == texture)
            })
            .expect("a pass writes the stage's texture")
    };
    let capture = pass_of(snapshot.texture());
    assert_eq!(capture.kind, crate::graph::PassKind::Copy);
    let [root] = capture.reads.as_slice() else {
        panic!("the capture copies one texture");
    };
    assert!(matches!(
        textures[root.0 as usize].kind,
        TextureBacking::Imported { exported: true }
    ));
    for steps in [first_steps, second_steps] {
        let copy = pass_of(steps.copy.texture());
        assert_eq!(copy.kind, crate::graph::PassKind::Copy);
        assert_eq!(
            copy.reads.as_slice(),
            &[snapshot.texture()],
            "a member copies from the group's snapshot"
        );
        assert!(!frame.backdrop_effect(steps).is_empty(), "the blur writes");
    }
    let slots_of = |steps: crate::graph::frame::BackdropSteps| {
        std::iter::once(steps.copy)
            .chain(frame.backdrop_effect(steps).iter().copied())
            .map(|step| interval(schedule, step.texture()).physical_slot)
            .collect::<Vec<usize>>()
    };
    assert_eq!(
        slots_of(first_steps),
        slots_of(second_steps),
        "the second member draws into the first one's slots"
    );

    let (Some((nested_snapshot, true)), Some(_)) = frame.backdrop(nested.stage) else {
        panic!("the member inside the layer captures the layer afresh");
    };
    let (layer_content, _) = frame.layer(layer.stage);
    assert_eq!(
        pass_of(nested_snapshot.texture()).reads.as_slice(),
        &[layer_content.texture()],
        "the layer's snapshot copies the layer's content"
    );
    let written = assert_stored_only_for_later_readers(graph);
    assert!(written >= 9, "the frame lowers its backdrops: {written}");
    painter.resources.release_frame_graph();
}

/// Bytes of the transient `texture` of `graph`.
fn texture_bytes(graph: &crate::graph::RenderGraph, texture: TextureHandle) -> u64 {
    let (textures, _) = graph.textures_and_schedule();
    let TextureBacking::Transient(desc) = textures[texture.0 as usize].kind else {
        panic!("BUG: a stage writes a transient");
    };
    u64::from(desc.width)
        * u64::from(desc.height)
        * u64::from(desc.format.block_copy_size(None).unwrap_or(4))
}

/// The chain of a layer over a backdrop blur and an image filter binds less
/// than its pool path held at its peak. On the pool path the image filter's
/// slots were bound for the whole frame, and the layer's content, the
/// backdrop's copy and each of its blur targets were pool textures live
/// together while the backdrop composited; on the frame graph the backdrop's
/// textures alias the filter's.
#[test]
fn a_layer_over_a_backdrop_and_an_image_filter_binds_less_than_the_pool_path() {
    let (mut alone, alone_items) = lowered(|painter| chained_rect(painter, 24.0));
    let [DrawItem::Filter(alone_filter)] = alone_items.as_slice() else {
        panic!("one filter recorded");
    };
    let (_, filter_bound) = transient_bytes(alone.resources.frame_graph().graph());
    let filter_dim = alone_filter.fb_dim;
    alone.resources.release_frame_graph();

    let (mut painter, items) = lowered(|painter| {
        let bounds = Rect::from_xywh(8.0, 8.0, 64.0, 64.0);
        painter.save_layer(Some(bounds), &Paint::fill(Color::BLACK).with_opacity(0.5));
        painter.draw_rect(bounds, &Paint::fill(Color::rgba(40, 200, 40, 255)));
        painter
            .record_backdrop_filter(
                Rect::from_xywh(16.0, 16.0, 40.0, 40.0),
                &flui_painting::paint::ImageFilter::blur(3.0),
                BlendMode::SrcOver,
                None,
            )
            .expect("the backdrop records");
        chained_rect(painter, 24.0);
        painter.restore_layer();
    });
    let frame = painter.resources.frame_graph();
    let graph = frame.graph();
    let Some(DrawItem::OpacityLayer(layer)) = items.last() else {
        panic!("the layer is recorded last");
    };
    let backdrop = layer
        .items
        .iter()
        .find_map(|item| match item {
            DrawItem::Backdrop(op) => Some(op),
            _ => None,
        })
        .expect("the backdrop is inside the layer");
    let filter = layer
        .items
        .iter()
        .find_map(|item| match item {
            DrawItem::Filter(op) => Some(op),
            _ => None,
        })
        .expect("the image filter is inside the layer");
    assert_eq!(
        filter.fb_dim, filter_dim,
        "the filter's frame is the lone chain's"
    );

    let (content, _) = frame.layer(layer.stage);
    let (None, Some(steps)) = frame.backdrop(backdrop.stage) else {
        panic!("an ungrouped backdrop writes and captures nothing");
    };
    let backdrop_bytes = std::iter::once(steps.copy)
        .chain(frame.backdrop_effect(steps).iter().copied())
        .map(|step| texture_bytes(graph, step.texture()))
        .sum::<u64>();
    let pool_peak = filter_bound + texture_bytes(graph, content.texture()) + backdrop_bytes;
    let (declared, bound) = transient_bytes(graph);
    eprintln!(
        "layer, backdrop and image filter: pool path peak {pool_peak} bytes; frame graph {bound} bytes bound of {declared} declared"
    );
    assert!(
        bound < pool_peak,
        "the frame graph binds {bound} bytes, the pool path held {pool_peak}"
    );
    painter.resources.release_frame_graph();
}
