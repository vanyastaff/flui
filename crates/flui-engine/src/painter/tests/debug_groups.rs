//! A frame's passes are encoded inside debug groups named for what they draw,
//! nested as the frame's items nest, and closed on every exit of the replay.
use super::*;
use flui_foundation::geometry::RRect;
use flui_painting::{
    paint::{Clip, Paint},
    styling::Color,
};

use crate::{
    device::{debug_group::group_paths, encoder::FrameEncoder},
    record::command_ir::ImageFilterSpec,
};

const SIZE: u32 = 64;

/// An opacity layer, a blurred layer and two nested rounded clips over two segments,
/// which resolve a clip mask.
fn layer_filter_and_clip_mask(painter: &mut FramePainter) {
    painter.save_layer(
        Some(Rect::from_xywh(4.0, 4.0, 24.0, 24.0)),
        &Paint::fill(Color::rgba(255, 255, 255, 128)),
    );
    painter.draw_rect(
        Rect::from_xywh(4.0, 4.0, 24.0, 24.0),
        &Paint::fill(Color::RED),
    );
    painter.draw_rect(
        Rect::from_xywh(10.0, 10.0, 18.0, 18.0),
        &Paint::fill(Color::BLUE),
    );
    painter.restore_layer();
    painter.save_layer_with_image_filter(ImageFilterSpec::Blur {
        sigma_x: 2.0,
        sigma_y: 2.0,
        correlation: 0.0,
        tile_mode: flui_painting::paint::TileMode::Decal,
    });
    painter.draw_rect(
        Rect::from_xywh(32.0, 4.0, 24.0, 24.0),
        &Paint::fill(Color::BLUE),
    );
    painter.restore_layer();
    painter.save();
    for inset in [4.0, 6.0] {
        painter.clip_rrect(
            RRect::from_rect_circular(Rect::from_xywh(inset, 32.0, 64.0 - 2.0 * inset, 28.0), 10.0),
            Clip::AntiAlias,
        );
    }
    for _ in 0..2 {
        painter.draw_rect(
            Rect::from_xywh(0.0, 32.0, 64.0, 32.0),
            &Paint::fill(Color::GREEN),
        );
        painter.finish_current_segment();
    }
    painter.restore();
}

fn validation_error_of(device: &wgpu::Device, encode: impl FnOnce()) -> Option<wgpu::Error> {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    encode();
    pollster::block_on(scope.pop())
}

fn position(paths: &[String], path: &str) -> usize {
    paths
        .iter()
        .position(|opened| opened == path)
        .unwrap_or_else(|| panic!("no group {path:?} among {paths:#?}"))
}

#[test]
fn a_frames_passes_nest_in_debug_groups_named_for_what_they_draw() {
    let (device, queue) = test_device_and_queue();
    let (_target, view) = crate::tests::support::create_target(
        &device,
        "debug groups",
        SIZE,
        SIZE,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (SIZE, SIZE),
    );
    let mut encoder = FrameEncoder::new(&device, None);
    painter.begin_frame().expect("debug group frame begins");
    layer_filter_and_clip_mask(&mut painter);
    painter
        .render_to_view(&view, &mut encoder)
        .expect("the frame replays");
    let work = encoder.work();
    assert!(
        work.clip_masks >= 1,
        "the nested rounded clips resolve a mask: {work:?}"
    );

    let paths = group_paths(encoder.debug_group_trace())
        .unwrap_or_else(|| panic!("unbalanced: {:#?}", encoder.debug_group_trace()));
    assert_eq!(
        paths.first().map(String::as_str),
        Some("FLUI Frame"),
        "{paths:#?}"
    );
    assert!(
        paths.iter().all(|path| path.starts_with("FLUI Frame")),
        "every group of the frame's replay opens inside the frame's: {paths:#?}"
    );
    let layer = position(&paths, "FLUI Frame/FLUI Layer SrcOver");
    let layer_content = position(&paths, "FLUI Frame/FLUI Layer SrcOver/FLUI Segment");
    let filter = position(&paths, "FLUI Frame/FLUI Filter");
    let clip_mask = position(&paths, "FLUI Frame/FLUI Segment/FLUI Clip Mask");
    assert!(
        layer < layer_content && layer_content < filter && filter < clip_mask,
        "groups open in the order the items were recorded: {paths:#?}"
    );

    let error = validation_error_of(&device, || {
        painter.submit_encoder(encoder).expect("the frame submits");
    });
    assert!(error.is_none(), "wgpu finds the groups balanced: {error:?}");
    painter.finish_frame();
}

/// A replay that fails while its frame and segment groups are open (the clip
/// mask's admission is refused) leaves no group open, and the encoder still
/// finishes without wgpu's missing-pop error.
#[test]
fn a_replay_that_fails_inside_its_groups_leaves_none_open() {
    let (device, queue) = test_device_and_queue();
    let domain = crate::device::domain::DeviceDomain::with_limits(
        Arc::clone(&device),
        Arc::clone(&queue),
        crate::device::domain::PreparedIrLimits {
            cost: crate::device::domain::PreparedCost::objects(4),
            ..Default::default()
        },
    );
    let (_target, view) = crate::tests::support::create_target(
        &device,
        "debug groups after an error",
        SIZE,
        SIZE,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let mut painter = FramePainter::with_domain(domain, READBACK_FORMAT, (SIZE, SIZE));
    let mut encoder = FrameEncoder::new(&device, None);
    painter.begin_frame().expect("debug group frame begins");
    for inset in [4.0, 8.0] {
        painter.clip_rrect(
            RRect::from_rect_circular(
                Rect::from_xywh(inset, inset, 64.0 - 2.0 * inset, 64.0 - 2.0 * inset),
                12.0,
            ),
            Clip::AntiAlias,
        );
    }
    for _ in 0..2 {
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            &Paint::fill(Color::RED),
        );
        painter.finish_current_segment();
    }
    let error = painter
        .render_to_view(&view, &mut encoder)
        .expect_err("the clip mask does not fit the domain's prepared objects");
    let paths = group_paths(encoder.debug_group_trace()).unwrap_or_else(|| {
        panic!(
            "a group stays open after {error:?}: {:#?}",
            encoder.debug_group_trace()
        )
    });
    position(&paths, "FLUI Frame/FLUI Segment");
    let validation = validation_error_of(&device, || drop(encoder.finish()));
    assert!(
        validation.is_none(),
        "the failed frame's encoder finishes balanced: {validation:?}"
    );
    painter.finish_frame();
}
