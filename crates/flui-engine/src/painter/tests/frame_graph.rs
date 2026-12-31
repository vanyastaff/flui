//! The frame lowering (ADR-0429): every image filter and path shadow of a
//! recorded draw order, nested ones included, on one aliased `RenderGraph`.
use super::*;
use flui_foundation::geometry::Point;
use flui_painting::{
    paint::{
        BlendMode, ColorMatrix, FilterAmount, FilterLength, ImageFilter, Paint, Path, TileMode,
    },
    styling::Color,
};

use crate::{
    graph::{
        TextureBacking, TextureHandle,
        compile::{LivenessInterval, Schedule},
        frame::{FrameGraph, transient_bytes},
    },
    pixel_space::AttachmentOrigin,
    record::command_ir::{
        DrawItem, DrawSegment, ExternalSource, GammaDirection, ImageFilterPass, ImageFilterSpec,
        LayerFilter, MorphOp,
    },
    record::{
        ink::PixelBox,
        layer_share::{share_all, share_targets},
        resample::ResampleFilter,
    },
    replay::items::PartialRectRun,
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

/// The filter chain both siblings record: a blur, a dilation and a colour
/// matrix.
fn chain() -> ImageFilterSpec {
    ImageFilterSpec::Chain(smallvec::smallvec![
        ImageFilterPass::Blur {
            sigma_x: 3.0,
            sigma_y: 3.0,
            correlation: 0.0,
            tile_mode: flui_painting::paint::TileMode::Decal,
        },
        ImageFilterPass::ColorMatrix(ColorMatrix::identity()),
        ImageFilterPass::Morph {
            radius: [2.0; 2],
            op: MorphOp::Dilate,
        },
    ])
}

/// Records `draw` into a painter and lowers the draw order onto its frame
/// graph.
fn lowered(draw: impl FnOnce(&mut FramePainter)) -> (FramePainter, Vec<DrawItem>) {
    lowered_onto((SIZE, SIZE), draw)
}

/// [`lowered`] on an attachment of `size`.
pub(super) fn lowered_onto(
    size: (u32, u32),
    draw: impl FnOnce(&mut FramePainter),
) -> (FramePainter, Vec<DrawItem>) {
    let (device, queue) = crate::tests::support::test_device_and_queue("Frame graph lowering");
    let mut painter = FramePainter::with_shared_device(device, queue, FORMAT, size);
    draw(&mut painter);
    painter.recording().target.close();
    let mut items = std::mem::take(&mut painter.draw_order);
    if painter.partial_rects.is_empty() {
        share_all(
            &mut items,
            crate::record::command_ir::Onto {
                pixels: PixelBox::of_size(size),
                sources: painter.blends,
            },
            &mut painter.segment_pool,
        );
    } else {
        let rects = painter
            .partial_rects
            .iter_mut()
            .map(PartialRectRun::shared_part);
        share_targets(&mut items, rects, painter.blends, &mut painter.segment_pool);
    }
    lower_onto(size, &mut painter, &mut items);
    (painter, items)
}

/// Lowers `items` onto the frame graph of `painter`, for an attachment of `size`.
pub(super) fn lower_onto(size: (u32, u32), painter: &mut FramePainter, items: &mut [DrawItem]) {
    painter
        .lower_frame_for_test(
            items,
            crate::graph::frame::FrameAttachment {
                origin: AttachmentOrigin::ROOT,
                size,
                backing: Some(size),
            },
            FORMAT,
            8192,
        )
        .expect("the frame lowering compiles");
}

/// A filter of [`chain`] over a rectangle at `origin`.
fn chained_rect(painter: &mut FramePainter, origin: f64) {
    filtered_rect(painter, origin, chain());
}

/// [`chained_rect`] seen through a map at the end, which has it draw its passes by itself.
fn mapped_rect(painter: &mut FramePainter, origin: f64) {
    let ImageFilterSpec::Chain(mut passes) = chain() else {
        panic!("a chain of passes");
    };
    passes.push(ImageFilterPass::Resample {
        map: glam::DAffine2::IDENTITY,
        filter: ResampleFilter::Linear,
    });
    filtered_rect(painter, origin, ImageFilterSpec::Chain(passes));
}

fn filtered_rect(painter: &mut FramePainter, origin: f64, filter: ImageFilterSpec) {
    painter.save_layer_with_image_filter(filter);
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
        mapped_rect(painter, 16.0);
        mapped_rect(painter, 56.0);
        painter.save_layer_with_image_filter(ImageFilterSpec::Blur {
            sigma_x: 2.0,
            sigma_y: 2.0,
            correlation: 0.0,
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
    let frame = painter.replay_resources.frame_graph();
    let (_, schedule) = frame.graph().textures_and_schedule();
    let [
        DrawItem::Filter(first),
        DrawItem::Filter(second),
        DrawItem::Filter(third),
        DrawItem::Segment(_),
    ] = items.as_slice()
    else {
        panic!(
            "three filters and a segment that shows them, got {} items",
            items.len()
        );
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
        7,
        "input, two blur, one matrix and two morphology steps, and a map"
    );
    let mut beside = slots_of(second);
    beside.sort_unstable();
    beside.dedup();
    let new = beside.iter().filter(|slot| !slots_of(first).contains(slot));
    assert!(
        new.count() <= 1,
        "the second sibling draws into the first one's slots, but for the texture held for the segment"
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
    let (_, [sheet]) = frame.path_shadows(shadow.stage, (third.fb_origin, third.fb_dim)) else {
        panic!("the shadow shows inside the filter's frame");
    };
    let [mask, across, down] = sheet.steps;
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
        .find(|pass| graph.reads_of(pass).contains(&down.texture()))
        .expect("a composite pass reads the shadow's tile");
    assert!(
        composite
            .color_writes
            .iter()
            .any(|write| write.target == third_input.texture()),
        "the shadow composites into the filter's input, the attachment of its context"
    );
    painter.release_frame_graph_for_test();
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
            let read_later = schedule.passes[position + 1..].iter().any(|later| {
                graph
                    .reads_of(graph.pass(later.id))
                    .contains(&attachment.target)
            });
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
    let written =
        assert_stored_only_for_later_readers(painter.replay_resources.frame_graph().graph());
    assert!(written >= 8, "the frame lowers its stages: {written}");
    painter.release_frame_graph_for_test();
}

/// The bar of the frame lowering: a chain of four stages (the 2D content of a
/// filter's input, a blur, a colour matrix and a dilation) declares five
/// textures of its frame's size and binds two of them, and one of the few
/// rows the blur's pass down reads, for less than half of the declared bytes;
/// a second chain of that size beside it binds one more, since a segment shows
/// what both make, and a filter
/// over a path shadow after them binds less than it declares.
#[test]
fn whole_frame_aliasing_binds_under_half_of_a_chains_declared_bytes() {
    let (mut one, items) = lowered(|painter| chained_rect(painter, 16.0));
    let [DrawItem::Filter(filter), DrawItem::Segment(_)] = items.as_slice() else {
        panic!("one filter recorded");
    };
    let frame = 4 * u64::from(filter.fb_dim.0) * u64::from(filter.fb_dim.1);
    let (declared, bound) = transient_bytes(one.replay_resources.frame_graph().graph());
    eprintln!("one chain: {declared} bytes declared, {bound} bytes bound");
    let rows = declared - 5 * frame;
    assert!(
        rows < frame,
        "the blur's pass across writes the rows it needs"
    );
    assert_eq!(
        bound,
        2 * frame + rows,
        "five textures of one size in two slots"
    );
    assert!(bound * 2 < declared, "{bound} of {declared} bytes");
    one.release_frame_graph_for_test();

    // Two that draw their passes by themselves, through a map at the end.
    let (mut apart, items) = lowered(|painter| mapped_rect(painter, 16.0));
    let [DrawItem::Filter(filter), DrawItem::Segment(_)] = items.as_slice() else {
        panic!("one filter recorded");
    };
    let steps = filter.steps().expect("the chain has frames");
    let shown = steps.last().expect("a chain of passes").output.dim;
    let shown = 4 * u64::from(shown.0) * u64::from(shown.1);
    let (declared, bound) = transient_bytes(apart.replay_resources.frame_graph().graph());
    apart.release_frame_graph_for_test();
    let (mut two, _items) = lowered(|painter| {
        mapped_rect(painter, 16.0);
        mapped_rect(painter, 56.0);
    });
    let (two_declared, two_bound) = transient_bytes(two.replay_resources.frame_graph().graph());
    eprintln!("two chains: {two_declared} bytes declared, {two_bound} bytes bound");
    assert_eq!(two_declared, 2 * declared);
    assert_eq!(
        two_bound,
        bound + shown,
        "the second chain draws into the first one's slots, but for the texture held for the segment"
    );
    two.release_frame_graph_for_test();

    let (mut frame, _items) = lowered_painter();
    let (frame_declared, frame_bound) =
        transient_bytes(frame.replay_resources.frame_graph().graph());
    eprintln!(
        "two chains and a shadowed filter: {frame_declared} bytes declared, {frame_bound} bytes bound"
    );
    assert!(frame_bound < frame_declared);
    frame.release_frame_graph_for_test();
}

/// An opacity layer over a layer of two gamma filters over a rectangle, all three on
/// `bounds`.
fn nested_layers(painter: &mut FramePainter, origin: f64) {
    let bounds = Rect::from_xywh(origin, origin, 24.0, 24.0);
    painter.save_layer(Some(bounds), &Paint::fill(Color::BLACK).with_opacity(0.5));
    // The quad that shows a layer applies the last of its filters.
    painter.save_layer_with_filter_chain(
        Some(bounds),
        smallvec::smallvec![
            LayerFilter::Gamma(GammaDirection::SrgbToLinear),
            LayerFilter::Gamma(GammaDirection::LinearToSrgb),
        ],
    );
    painter.draw_rect(bounds, &Paint::fill(Color::rgba(200, 40, 40, 255)));
    painter.restore_layer();
    painter.restore_layer();
}

/// Every layer's content and filter chain, nested layers included, and the
/// layer of a draw that reads what is under it are transients of the frame graph: a second
/// sibling layer of one size draws into the first one's slots, a nested
/// layer composites into its parent's content while that stays bound, and
/// the segment that mixes the draw reads its layer. A pane of glass between them ends the life of
/// the first layer.
#[test]
fn layers_and_a_draw_that_reads_them_lower_onto_one_aliased_graph() {
    let (mut painter, items) = lowered(|painter| {
        nested_layers(painter, 16.0);
        // A pane reads the first layer, which is composited for it before the second draws.
        let glass = ImageFilter::blur(FilterLength::new(2.0));
        let area = Rect::from_xywh(2.0, 2.0, 80.0, 80.0);
        painter
            .record_backdrop_filter(area, &glass, BlendMode::SrcOver, None, None)
            .expect("the backdrop records");
        // It lies on the first, so they share no target.
        nested_layers(painter, 30.0);
        // The segment that mixes this one draws what is under it as well.
        painter.draw_rect(
            Rect::from_xywh(18.0, 18.0, 20.0, 20.0),
            &Paint::fill(Color::rgba(40, 40, 200, 255))
                .with_anti_alias(false)
                .with_shader(flui_painting::paint::Shader::LinearGradient {
                    from: flui_foundation::geometry::Offset::new(18.0, 0.0),
                    to: flui_foundation::geometry::Offset::new(38.0, 0.0),
                    ramp: flui_painting::styling::ColorRamp::from([
                        Color::rgba(40, 40, 200, 255),
                        Color::rgba(200, 200, 40, 255),
                    ]),
                    tile_mode: flui_painting::paint::TileMode::Clamp,
                })
                .with_blend_mode(BlendMode::Darken),
        );
    });
    let frame = painter.replay_resources.frame_graph();
    let graph = frame.graph();
    let (_, schedule) = graph.textures_and_schedule();
    let [
        DrawItem::OpacityLayer(first),
        DrawItem::Segment(_),
        DrawItem::Backdrop(_),
        DrawItem::OpacityLayer(second),
        DrawItem::OpacityLayer(shape),
        DrawItem::Segment(_),
    ] = items.as_slice()
    else {
        panic!(
            "two layers and one of a draw recorded, got {:?}",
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
            .find(|pass| graph.reads_of(pass).contains(&texture))
            .expect("a composite reads the stage's last texture")
    };
    assert!(
        reader_of(gamma_step.texture())
            .color_writes
            .iter()
            .any(|write| write.target == outer_content.texture()),
        "the nested layer composites its filtered content into its parent's content"
    );

    let (foreground, _) = frame.layer(shape.stage);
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
    assert_eq!(
        written, 10,
        "two layers of three textures, the three of the pane and the layer of the draw"
    );
    painter.release_frame_graph_for_test();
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
    let mut builder = frame.begin(FORMAT, 8192);
    let attachment = builder.import_attachment("Frame Attachment");
    let content = builder.filter_input((40, 40));
    let filters: crate::record::command_ir::LayerFilterChain = smallvec::smallvec![
        LayerFilter::ColorMatrix(ColorMatrix::identity()),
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
    frame.release();

    // 17 filters (> 2 * MAX_FUSED_COLOR_FILTERS) emit 3 fused passes that
    // ping-pong four textures of one size in two physical slots.
    let mut frame = crate::graph::FrameGraph::default();
    let mut builder = frame.begin(FORMAT, 8192);
    let attachment = builder.import_attachment("Frame Attachment");
    let content = builder.filter_input((40, 40));
    let mut long_filters: crate::record::command_ir::LayerFilterChain = smallvec::SmallVec::new();
    for _ in 0..17 {
        long_filters.push(LayerFilter::ColorMatrix(ColorMatrix::identity()));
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
    frame.release();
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
        DrawItem::PathShadow(_) => "PathShadow",
        DrawItem::Filter(_) => "Filter",
        DrawItem::Spatial(_) => "Spatial",
        DrawItem::PicturePart(_) => "PicturePart",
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
            &flui_painting::paint::ImageFilter::blur(flui_painting::paint::FilterLength::new(3.0)),
            BlendMode::SrcOver,
            Some(group),
            None,
        )
        .expect("the backdrop records");
}

/// The reads of a backdrop group are stages of the frame graph: the first in an attachment copies
/// what the group reads of it and blurs that, two panes side by side show parts of one run, and a
/// pane inside a layer copies the layer's content afresh.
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
    let frame = painter.replay_resources.frame_graph();
    let graph = frame.graph();
    let (textures, _) = graph.textures_and_schedule();
    let [.., DrawItem::OpacityLayer(layer), DrawItem::Segment(_)] = items.as_slice() else {
        panic!("one segment draws the panes and the layer");
    };
    let made = |items: &[DrawItem]| {
        let reads = items.iter().filter_map(|item| match item {
            DrawItem::Backdrop(op) => Some(frame.backdrop(op.stage.expect("a lowered read")).0),
            _ => None,
        });
        reads.collect::<Vec<_>>()
    };
    assert_eq!(made(&items), [0..1, 0..0]);
    assert_eq!(
        shown_runs(frame, &items),
        [0, 0],
        "one run serves both panes"
    );
    // The layer's last segment draws the pane that ends its items.
    assert_eq!(made(&layer.items), vec![1..2; 1]);
    assert_eq!(runs_beneath(&layer.final_segment), [1]);

    let copied = |run: u32| {
        let (copy, effect) = frame.backdrop_steps(frame.backdrop_run(run));
        assert!(!effect.is_empty(), "the blur writes");
        let pass = (0..graph.pass_count())
            .map(|index| graph.pass(crate::graph::PassId(index as u32)))
            .find(|pass| {
                let mut writes = pass.color_writes.iter();
                writes.any(|write| write.target == copy.texture())
            })
            .expect("a pass writes the copy");
        assert_eq!(pass.kind, crate::graph::PassKind::Copy);
        let [read] = graph.reads_of(pass) else {
            panic!("a copy reads one texture");
        };
        *read
    };
    assert!(matches!(
        textures[copied(0).0 as usize].kind,
        TextureBacking::Imported { exported: true }
    ));
    let (layer_content, _) = frame.layer(layer.stage);
    assert_eq!(copied(1), layer_content.texture());
    assert_stored_only_for_later_readers(graph);
    painter.release_frame_graph_for_test();
}

/// The runs the panes `segment` draws show.
fn runs_beneath(segment: &DrawSegment) -> Vec<u32> {
    let shown = segment
        .external_images
        .iter()
        .filter_map(|image| match image.texture {
            ExternalSource::Backdrop(shown) => Some(shown.run),
            ExternalSource::Application(..) | ExternalSource::Content(..) => None,
        });
    shown.collect()
}

/// The runs the panes among `items` show, in a pass of their own or in a segment's.
fn shown_runs(frame: &FrameGraph, items: &[DrawItem]) -> Vec<u32> {
    let shown = items.iter().flat_map(|item| match item {
        DrawItem::Backdrop(op) => {
            let shown = op.stage.and_then(|stage| frame.backdrop(stage).2);
            Vec::from_iter(shown.map(|shown| shown.run))
        }
        DrawItem::Segment(segment) => runs_beneath(segment),
        _ => Vec::new(),
    });
    shown.collect()
}

/// The runs that serve a backdrop group's panes of `boxes` on an attachment of 1920x1080, one for
/// each pane, filtered by `filter` of its index.
fn runs_of_panes(boxes: &[Rect], filter: impl Fn(usize) -> ImageFilter) -> Vec<u32> {
    let group = flui_layer::BackdropGroupKey::new();
    let (mut painter, items) = lowered_onto((1920, 1080), |painter| {
        for (at, &pane) in boxes.iter().enumerate() {
            painter
                .record_backdrop_filter(pane, &filter(at), BlendMode::SrcOver, Some(&group), None)
                .expect("the backdrop records");
        }
    });
    let frame = painter.replay_resources.frame_graph();
    let runs = shown_runs(frame, &items);
    painter.release_frame_graph_for_test();
    runs
}

/// A page of cards takes one run, in whatever order its rows close; bars at the top and at the
/// bottom take one each, since a blur of the page between them costs more; and panes that blur
/// otherwise never share.
#[test]
fn panes_of_a_group_share_a_run_where_that_costs_less() {
    let cards: Vec<Rect> = (0..24)
        .map(|at| {
            let (column, row) = (f64::from(at % 6), f64::from(at / 6));
            Rect::from_xywh(20.0 + column * 316.0, 20.0 + row * 265.0, 300.0, 245.0)
        })
        .collect();
    let blur = |sigma: f64| ImageFilter::blur(FilterLength::new(sigma));
    assert_eq!(runs_of_panes(&cards, |_| blur(10.0)), [0; 24]);
    let bars = [
        Rect::from_xywh(0.0, 0.0, 1920.0, 64.0),
        Rect::from_xywh(0.0, 1000.0, 1920.0, 80.0),
    ];
    assert_eq!(runs_of_panes(&bars, |_| blur(10.0)), [0, 1]);
    let sigmas = [10.0, 4.0, 10.0, 4.0];
    assert_eq!(
        runs_of_panes(&cards[..4], |at| blur(sigmas[at])),
        [0, 1, 0, 1]
    );
}

/// Panes share a run of what a pixel shows alike in every frame, and take one each of what follows
/// the frame it is drawn in.
#[test]
fn panes_share_a_run_of_what_no_frame_changes() {
    let sides = [20.0, 340.0].map(|left| Rect::from_xywh(left, 20.0, 300.0, 245.0));
    let length = FilterLength::new(9.0);
    let blur = |mode| ImageFilter::blur_with_tile_mode(length, length, mode);
    let shared = [
        blur(TileMode::Clamp),
        blur(TileMode::Decal),
        ImageFilter::dilate(length),
        ImageFilter::matrix(ColorMatrix::grayscale()),
    ];
    for filter in shared {
        assert_eq!(
            runs_of_panes(&sides, |_| filter.clone()),
            [0, 0],
            "{filter:?}"
        );
    }
    let magnified = ImageFilter::try_magnify(Point::new(300.0, 120.0), 1.5);
    let magnified = magnified.expect("a finite scale");
    for filter in [blur(TileMode::Mirror), blur(TileMode::Repeat), magnified] {
        assert_eq!(
            runs_of_panes(&sides, |_| filter.clone()),
            [0, 1],
            "{filter:?}"
        );
    }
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
/// textures alias the filter's: the blurred rect is 29 px a side so that its
/// copy, 9 px of reach wider on each, is the filter's frame of 47.
#[test]
fn a_layer_over_a_backdrop_and_an_image_filter_binds_less_than_the_pool_path() {
    let (mut alone, alone_items) = lowered(|painter| chained_rect(painter, 24.0));
    let [DrawItem::Filter(alone_filter), DrawItem::Segment(_)] = alone_items.as_slice() else {
        panic!("one filter recorded");
    };
    let (_, filter_bound) = transient_bytes(alone.replay_resources.frame_graph().graph());
    let filter_dim = alone_filter.fb_dim;
    alone.release_frame_graph_for_test();

    let (mut painter, items) = lowered(|painter| {
        let bounds = Rect::from_xywh(8.0, 8.0, 64.0, 64.0);
        painter.save_layer(Some(bounds), &Paint::fill(Color::BLACK).with_opacity(0.5));
        painter.draw_rect(bounds, &Paint::fill(Color::rgba(40, 200, 40, 255)));
        painter
            .record_backdrop_filter(
                Rect::from_xywh(18.0, 18.0, 29.0, 29.0),
                &flui_painting::paint::ImageFilter::blur(flui_painting::paint::FilterLength::new(
                    3.0,
                )),
                BlendMode::SrcOver,
                None,
                None,
            )
            .expect("the backdrop records");
        chained_rect(painter, 24.0);
        painter.restore_layer();
    });
    let frame = painter.replay_resources.frame_graph();
    let graph = frame.graph();
    let Some([DrawItem::OpacityLayer(layer), DrawItem::Segment(_)]) = items.last_chunk() else {
        panic!("a segment draws the layer");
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
    let (runs, ..) = frame.backdrop(backdrop.stage.expect("a lowered read"));
    let (copy, effect) = frame.backdrop_steps(frame.backdrop_run(runs.start));
    let backdrop_bytes = std::iter::once(copy)
        .chain(effect.iter().copied())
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
    painter.release_frame_graph_for_test();
}

const ICON_4K_TRANSIENT_BYTES: u64 = 24 * 24 * 4;
const FULL_4K_TRANSIENT_BYTES: u64 = 3840 * 2160 * 4;

fn lower_4k_scene(
    scene: &flui_layer::Scene,
    partial: Option<Rect<f64>>,
) -> (FramePainter, Vec<DrawItem>, (u64, u64)) {
    let (device, queue) = crate::tests::support::noop_device_and_queue();
    let size = (3840, 2160);
    let mut painter = FramePainter::with_shared_device(device, queue, FORMAT, size);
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
                origin: AttachmentOrigin::ROOT,
                size,
                backing: Some(size),
            },
            FORMAT,
            8192,
        )
        .expect("lower_frame");
    let bytes = transient_bytes(painter.replay_resources.frame_graph().graph());
    (painter, items, bytes)
}

fn overlapping_24px_icon() -> flui_painting::DisplayList {
    let mut canvas = flui_painting::Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(100.0, 200.0, 16.0, 16.0),
        &Paint::fill(Color::rgba(220, 50, 50, 255)),
    );
    canvas.draw_rect(
        Rect::from_xywh(108.0, 208.0, 16.0, 16.0),
        &Paint::fill(Color::rgba(50, 100, 230, 255)),
    );
    canvas.finish()
}

#[test]
fn fading_24px_icon_in_4k_window_sizes_offscreen_to_content_while_src_keeps_region() {
    use flui_foundation::geometry::Offset;
    use flui_layer::{
        ColorFilterLayer, GroupComposite, ImageFilterLayer, Layer, LayerTree, OpacityLayer,
        PictureLayer, Scene,
    };
    use flui_painting::paint::{ColorAdjustment, ColorFilter, ColorLut, ColorMatrix, ImageFilter};

    // 1. 24x24 fading icon in a 3840x2160 window takes a 24x24 offscreen.
    let mut fading_tree = LayerTree::new(Layer::from(OpacityLayer::new(0.5)));
    fading_tree.push_child(
        fading_tree.root(),
        Layer::from(PictureLayer::new(overlapping_24px_icon())),
    );
    let (mut painter, items, (declared, bound)) = lower_4k_scene(&Scene::new(fading_tree), None);
    let [DrawItem::OpacityLayer(fading)] = items.as_slice() else {
        panic!("expected one OpacityLayer for overlapping fading icon");
    };
    assert_eq!(fading.bounds, Rect::from_xywh(100.0, 200.0, 24.0, 24.0));
    assert_eq!(
        (declared, bound),
        (ICON_4K_TRANSIENT_BYTES, ICON_4K_TRANSIENT_BYTES)
    );
    painter.release_frame_graph_for_test();

    // 2. BlendMode::Src of the same 24x24 icon keeps the full 3840x2160 region.
    let mut src_tree = LayerTree::new(Layer::from(OpacityLayer::group(
        GroupComposite::new(0.5, BlendMode::Src),
        Offset::ZERO,
    )));
    src_tree.push_child(
        src_tree.root(),
        Layer::from(PictureLayer::new(overlapping_24px_icon())),
    );
    let (mut src_painter, src_items, (src_declared, _)) =
        lower_4k_scene(&Scene::new(src_tree), None);
    let [DrawItem::OpacityLayer(src_layer)] = src_items.as_slice() else {
        panic!("expected one OpacityLayer for BlendMode::Src");
    };
    assert_eq!(src_layer.bounds, Rect::from_xywh(0.0, 0.0, 3840.0, 2160.0));
    assert_eq!(src_declared, FULL_4K_TRANSIENT_BYTES);
    src_painter.release_frame_graph_for_test();

    // 3. Per-pixel filters that keep transparent black transparent size to 24x24.
    let mut sepia = *ColorMatrix::identity().values();
    sepia[0] = 0.393;
    sepia[1] = 0.769;
    sepia[2] = 0.189;
    for filter in [
        ColorFilter::Matrix(ColorMatrix::new(sepia)),
        ColorFilter::Mode {
            color: Color::rgba(255, 128, 0, 200),
            blend_mode: BlendMode::SrcIn,
        },
        ColorFilter::LinearToSrgbGamma,
    ] {
        let mut tree = LayerTree::new(Layer::from(ColorFilterLayer::new(filter)));
        tree.push_child(
            tree.root(),
            Layer::from(PictureLayer::new(overlapping_24px_icon())),
        );
        let (mut p, filter_items, (filter_declared, _)) = lower_4k_scene(&Scene::new(tree), None);
        let [DrawItem::OpacityLayer(layer)] = filter_items.as_slice() else {
            panic!("expected one filtered OpacityLayer for {filter:?}");
        };
        assert_eq!(layer.bounds, Rect::from_xywh(100.0, 200.0, 24.0, 24.0));
        // Content target (24x24) + filtered target (24x24).
        assert_eq!(filter_declared, 2 * ICON_4K_TRANSIENT_BYTES);
        p.release_frame_graph_for_test();
    }

    let mut lut_bytes = [0_u8; 1024];
    for i in 0..256 {
        lut_bytes[i * 4] = i as u8;
        lut_bytes[i * 4 + 1] = i as u8;
        lut_bytes[i * 4 + 2] = i as u8;
        lut_bytes[i * 4 + 3] = i as u8;
    }
    let transparent_preserving_lut = ColorLut::try_from_1d_rgba8(lut_bytes).expect("valid 1D LUT");
    for img_filter in [
        ImageFilter::ColorAdjust(ColorAdjustment::Brightness(FilterAmount::new(0.1))),
        ImageFilter::ColorLut(transparent_preserving_lut),
    ] {
        let mut tree = LayerTree::new(Layer::from(ImageFilterLayer::new(img_filter.clone())));
        tree.push_child(
            tree.root(),
            Layer::from(PictureLayer::new(overlapping_24px_icon())),
        );
        let (mut p, _, (img_declared, _)) = lower_4k_scene(&Scene::new(tree), None);
        assert_eq!(
            img_declared,
            2 * ICON_4K_TRANSIENT_BYTES,
            "transparent-preserving {img_filter:?} must size transients to 24x24"
        );
        p.release_frame_graph_for_test();
    }

    // 4. Per-pixel filters that turn transparent black visible keep the full 4K region.
    let mut alpha_offset = *ColorMatrix::identity().values();
    alpha_offset[19] = 0.25;
    for modifying in [
        ColorFilter::Matrix(ColorMatrix::new(alpha_offset)),
        ColorFilter::Mode {
            color: Color::rgba(10, 20, 30, 128),
            blend_mode: BlendMode::SrcOver,
        },
    ] {
        let mut tree = LayerTree::new(Layer::from(ColorFilterLayer::new(modifying)));
        tree.push_child(
            tree.root(),
            Layer::from(PictureLayer::new(overlapping_24px_icon())),
        );
        let (mut p, mod_items, (mod_declared, _)) = lower_4k_scene(&Scene::new(tree), None);
        let [DrawItem::OpacityLayer(layer)] = mod_items.as_slice() else {
            panic!("expected one filtered OpacityLayer for {modifying:?}");
        };
        assert_eq!(layer.bounds, Rect::from_xywh(0.0, 0.0, 3840.0, 2160.0));
        assert_eq!(mod_declared, 2 * FULL_4K_TRANSIENT_BYTES);
        p.release_frame_graph_for_test();
    }
}

#[test]
fn blur_and_composed_filters_in_partial_frame_size_input_from_output_preimage() {
    use flui_layer::{ImageFilterLayer, Layer, LayerTree, PictureLayer, Scene};
    use flui_painting::{
        Canvas,
        paint::{FilterLength, ImageFilter, ImageSampling, ImageTransform},
    };

    let damage = Rect::from_xywh(100.0, 100.0, 80.0, 80.0);

    // 1. Small 24x24 widget blurred in a partial 4K frame allocates only its
    // preimage neighborhood, never the 3840x2160 viewport.
    let mut small = Canvas::new();
    small.draw_rect(
        Rect::from_xywh(120.0, 120.0, 24.0, 24.0),
        &Paint::fill(Color::RED),
    );
    let mut blur_tree = LayerTree::new(Layer::from(ImageFilterLayer::new(ImageFilter::blur(
        FilterLength::new(4.0),
    ))));
    blur_tree.push_child(
        blur_tree.root(),
        Layer::from(PictureLayer::new(small.finish())),
    );
    let (mut blur_painter, blur_items, (blur_declared, _)) =
        lower_4k_scene(&Scene::new(blur_tree), Some(damage));
    let blur_op = blur_items
        .iter()
        .find_map(|item| match item {
            DrawItem::Filter(op) => Some(op),
            _ => None,
        })
        .expect("FilterOp emitted for partial-frame blur");
    assert!(
        blur_op.fb_dim.0 <= 64 && blur_op.fb_dim.1 <= 64,
        "small widget blur fb_dim {:?} must stay within its local preimage, not 3840x2160",
        blur_op.fb_dim
    );
    assert!(blur_declared < 64 * 64 * 4 * 4);
    blur_painter.release_frame_graph_for_test();

    // 2. Composed `Transform(translate(12, -8))` over `Compose([Dilate(3), Blur(4)])`
    // over a full-4K child draw in a partial 80x80 damage rect sizes its input
    // offscreen from the preimage of `damage` under the composed map rather
    // than allocating 3840x2160.
    let mut wide = Canvas::new();
    wide.draw_rect(
        Rect::from_xywh(0.0, 0.0, 3840.0, 2160.0),
        &Paint::fill(Color::rgba(40, 120, 240, 255)),
    );
    let translate =
        ImageTransform::try_new(1.0, 0.0, 0.0, 1.0, 12.0, -8.0).expect("finite translation");
    let composed = ImageFilter::Compose(vec![
        ImageFilter::Transform {
            transform: translate,
            sampling: ImageSampling::Linear,
        },
        ImageFilter::Dilate {
            radius: FilterLength::new(3.0),
        },
        ImageFilter::blur(FilterLength::new(4.0)),
    ]);
    let mut composed_tree = LayerTree::new(Layer::from(ImageFilterLayer::new(composed)));
    composed_tree.push_child(
        composed_tree.root(),
        Layer::from(PictureLayer::new(wide.finish())),
    );
    let (mut comp_painter, comp_items, (comp_declared, _)) =
        lower_4k_scene(&Scene::new(composed_tree), Some(damage));
    let comp_op = comp_items
        .iter()
        .find_map(|item| match item {
            DrawItem::Filter(op) => Some(op),
            _ => None,
        })
        .expect("FilterOp emitted for partial-frame composed filter");
    // Damage 82x82 (1-px AA margin) + Dilate(3) + Blur(4) + border <= 132x132.
    assert!(
        comp_op.fb_dim.0 <= 132 && comp_op.fb_dim.1 <= 132,
        "composed partial-frame filter fb_dim {:?} must size to damage preimage, not 3840x2160",
        comp_op.fb_dim
    );
    // Input shifted by inverse of (+12, -8), so fb_origin lies near (99 - 12 - 15, 99 + 8 - 15) = (72, 92).
    assert!(
        comp_op.fb_origin.x >= 66 && comp_op.fb_origin.x <= 78,
        "preimage x-origin {} must reflect inverse translation -12",
        comp_op.fb_origin.x
    );
    assert!(
        comp_op.fb_origin.y >= 86 && comp_op.fb_origin.y <= 98,
        "preimage y-origin {} must reflect inverse translation +8",
        comp_op.fb_origin.y
    );
    assert!(comp_declared < FULL_4K_TRANSIENT_BYTES / 100);
    comp_painter.release_frame_graph_for_test();
}

/// When `GpuReplay::submit` fails during `prepare_scenes_ahead` (after
/// `lower_frame` materialized the frame graph's transients, before replay
/// begins), it still releases the frame graph's bound textures back to the
/// layer texture pool.
///
/// Red-check: remove `replay_resources.release_frame_graph(...)` on the
/// `prepared_ahead` error exit of `GpuReplay::submit` and `bound_count()`
/// stays non-zero after the failed submit.
///
/// ```diff
/// src/replay.rs
/// -            replay_resources.release_frame_graph();
///              crate::replay::scene3d::join_scenes_ahead(ahead, encoder, replay_resources);
///              return Err(error);
/// ```
#[cfg(feature = "testing")]
#[test]
fn a_frame_that_fails_before_replay_releases_the_graph_transients() {
    use std::sync::Arc;

    use flui_foundation::geometry::Matrix4;
    use flui_painting::{
        SpatialPlacement,
        scene3d::{
            Camera3d, LayerSurface, Mesh3d, MeshInstance3d, MeshSurfaceId, PbrMaterial, Scene3d,
        },
    };

    let (device, queue) = crate::tests::support::test_device_and_queue("Early-exit graph release");
    // Enough prepared objects for the viewport binding, too few for the filter that the surface of
    // the 3D scene holds: `prepare_scenes_ahead` draws that surface, after `lower_frame`.
    let domain = crate::device::domain::DeviceDomain::with_limits(
        Arc::clone(&device),
        Arc::clone(&queue),
        crate::device::domain::PreparedIrLimits {
            cost: crate::device::domain::PreparedCost::objects(3),
            ..Default::default()
        },
    );
    let (_target, view) = crate::tests::support::create_target(
        &device,
        "early-exit graph release target",
        SIZE,
        SIZE,
        FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let mut painter = FramePainter::with_domain(domain, FORMAT, (SIZE, SIZE));
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    painter.begin_frame().expect("frame begins");

    // 1. An image filter so `lower_frame` binds physical transients on `FrameGraph`.
    chained_rect(&mut painter, 16.0);

    // 2. A 3D scene over a surface that holds a filter of its own.
    let id = MeshSurfaceId::mint();
    let bounds = Rect::from_xywh(0.0, 0.0, 64.0, 64.0);
    let surface = flui_layer::MeshSurfaceLayer::new(id, bounds, bounds);
    assert!(painter.begin_mesh_surface(&surface), "the surface opens");
    chained_rect(&mut painter, 16.0);
    painter.end_mesh_surface();
    let camera =
        Camera3d::orthographic([0.0, 0.0, 2.0], [0.0, 0.0, 0.0], 1.0).with_clip_planes(0.1, 10.0);
    let scene = Arc::new(
        Scene3d::new(camera)
            .with_instance(MeshInstance3d::new(
                Mesh3d::quad(1.0, 1.0),
                PbrMaterial::from_color(Color::RED, 0.5),
                Matrix4::IDENTITY,
            ))
            .with_layer_surface(0, LayerSurface::new(id, bounds.size())),
    );
    let placement = SpatialPlacement::Scene3d(scene);
    crate::painter::scene3d::record_spatial_draw(
        &mut painter,
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &placement,
        |_, _| {},
    );
    painter.end_mesh_surfaces();

    let err = painter
        .render_to_view(&view, &mut encoder)
        .expect_err("3D scene preparation must fail under tight PreparedIrLimits");
    let _ = err;
    assert_eq!(
        painter.replay_resources.frame_graph().bound_count(),
        0,
        "frame graph transients must be released on early prepare_scenes_ahead error"
    );
}
