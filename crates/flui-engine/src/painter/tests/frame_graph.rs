//! The frame lowering (ADR-0429): every image filter and path shadow of a
//! recorded draw order, nested ones included, on one aliased `RenderGraph`.
use super::*;
use flui_foundation::geometry::Point;
use flui_painting::{
    paint::{Paint, Path},
    styling::Color,
};

use crate::{
    graph::{
        TextureBacking, TextureHandle,
        compile::{LivenessInterval, Schedule},
        frame::transient_bytes,
    },
    pixel_space::AttachmentOrigin,
    record::command_ir::{DrawItem, ImageFilterPass, ImageFilterSpec, MorphOp},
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
            AttachmentOrigin::ROOT,
            (SIZE, SIZE),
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

/// A transient's write is stored only when a later pass reads it, and its
/// first write clears: no intermediate is written back that nothing reads,
/// and none carries an earlier frame's texels.
#[test]
fn an_intermediate_is_stored_only_for_a_later_reader() {
    let (mut painter, _items) = lowered_painter();
    let graph = painter.resources.frame_graph().graph();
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
    assert!(
        written.len() >= 8,
        "the frame lowers its stages: {written:?}"
    );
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
