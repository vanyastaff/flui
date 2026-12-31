//! What a frame may record and submit: past a limit it is refused whole, and the next one draws.

use std::sync::Arc;

use flui_foundation::geometry::Rect;

use super::{FramePainter, READBACK_FORMAT, pixel_at, test_device_and_queue};

pub(super) fn cumulative_frame_submit_limit_survives_gpu_retirement() {
    let (device, queue) = test_device_and_queue();
    let domain = crate::device::domain::DeviceDomain::with_limits(
        Arc::clone(&device),
        Arc::clone(&queue),
        crate::device::domain::PreparedIrLimits {
            frame_submissions: 64,
            ..Default::default()
        },
    );
    let mut painter = FramePainter::with_domain(domain, READBACK_FORMAT, (64, 64));
    painter.begin_frame().expect("first frame begins");
    assert!(
        matches!(painter.begin_frame(), Err(crate::Error::FrameAlreadyActive)),
        "nested begin cannot reset an active frame's submission allowance"
    );
    for _ in 0..64 {
        let encoder = crate::device::encoder::FrameEncoder::new(&device, None);
        painter
            .submit_encoder(encoder)
            .expect("within the frame's cumulative submission limit");
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("GPU retires each empty submission");
    }
    let encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    assert!(
        matches!(
            painter.submit_encoder(encoder),
            Err(crate::Error::PreparedResourceLimit {
                resource: "frame submissions",
                ..
            })
        ),
        "completed GPU work must not reset the cumulative frame limit"
    );
    painter.finish_frame();
    painter
        .begin_frame()
        .expect("next frame starts after exhausted frame is finished");
    let encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    painter
        .submit_encoder(encoder)
        .expect("next frame gets a fresh allowance");
    painter.finish_frame();
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("recovered frame retires");
}

fn recording_quota_case(bytes: usize, elements: usize, draw: fn(&mut FramePainter)) {
    recording_failure_case(bytes, elements, false, draw);
}

pub(super) fn recording_failure_case(
    bytes: usize,
    elements: usize,
    external_first: bool,
    draw: fn(&mut FramePainter),
) {
    use flui_painting::{paint::Paint, styling::Color};
    let (device, queue) = test_device_and_queue();
    let (target, view) = crate::tests::support::create_target(
        &device,
        "recording recovery",
        64,
        64,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    crate::tests::support::clear_target(&device, &queue, &view, wgpu::Color::BLACK);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (64, 64),
    );
    painter.begin_frame().expect("painter frame must begin");
    // Private admission seam, but recording/rendering are the consumer's public API.
    *painter.current_segment = crate::record::command_ir::DrawSegment::with_budget(
        crate::record::budget::RecordingBudget::new(bytes, elements),
    );
    draw(&mut painter);
    let mut failed = crate::device::encoder::FrameEncoder::new(&device, None);
    let error = painter
        .render_to_view(&view, &mut failed)
        .expect_err("recording refusal reaches render");
    if external_first {
        assert!(
            matches!(
                error,
                crate::Error::ExternalTexture(crate::ExternalTextureError::Unknown { id: 99 })
            ),
            "first missing resource remains authoritative: {error:?}"
        );
    } else {
        assert!(
            matches!(error, crate::Error::PreparedResourceLimit { .. }),
            "first quota refusal remains authoritative: {error:?}"
        );
    }
    drop(failed);
    painter.finish_frame();
    let unchanged = crate::tests::support::readback_bytes(&device, &queue, &target, 64, 64);
    assert_eq!(
        pixel_at(&unchanged, 64, 32, 32),
        [0, 0, 0, 255],
        "failed unsubmitted frame leaves target untouched"
    );
    painter.begin_frame().expect("painter frame must begin");
    painter.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::rgb(0, 255, 0)).with_anti_alias(false),
    );
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_view(&view, &mut encoder)
        .expect("next admitted frame encodes");
    painter
        .submit_encoder(encoder)
        .expect("next admitted frame submits");
    painter.finish_frame();
    let pixels = crate::tests::support::readback_bytes(&device, &queue, &target, 64, 64);
    assert_eq!(
        pixel_at(&pixels, 64, 32, 32),
        [0, 255, 0, 255],
        "next frame makes visible progress after quota refusal"
    );
}

pub(super) fn recording_quota_refuses_then_next_frame_renders() {
    recording_quota_case(0, 0, |painter| {
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            &flui_painting::paint::Paint::fill(flui_painting::styling::Color::RED),
        );
    });
}
pub(super) fn recording_quota_is_shared_by_isolated_layers() {
    recording_quota_case(1024 * 1024, 3, |painter| {
        use flui_painting::{paint::Paint, styling::Color};
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 24.0, 64.0),
            &Paint::fill(Color::RED).with_anti_alias(false),
        );
        painter.save_layer(None, &Paint::fill(Color::rgba(255, 255, 255, 128)));
        painter.draw_rect(
            Rect::from_xywh(40.0, 0.0, 24.0, 64.0),
            &Paint::fill(Color::BLUE).with_anti_alias(false),
        );
        painter.restore_layer();
    });
}
pub(super) fn draws_that_are_mixed_charge_one_frame_budget() {
    use flui_foundation::geometry::{Matrix4, Offset};
    use flui_painting::{
        paint::{BlendMode, Image, ImageRepeat, Paint, Shader, TileMode},
        styling::Color,
    };

    use crate::record::{budget::RecordingBudget, command_ir::DrawSegment};

    let (device, queue) = test_device_and_queue();
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (64, 64),
    );
    let rect = Rect::from_xywh(0.0, 0.0, 32.0, 32.0);
    let gradient = Paint::fill(Color::WHITE)
        .with_shader(Shader::linear_gradient(
            Offset::new(0.0, 0.0),
            Offset::new(32.0, 0.0),
            [Color::RED, Color::BLUE],
            TileMode::Clamp,
        ))
        .with_blend_mode(BlendMode::Darken);
    let limited = |painter: &mut FramePainter, elements: usize| {
        painter.begin_frame().expect("painter frame must begin");
        *painter.current_segment =
            DrawSegment::with_budget(RecordingBudget::new(1024 * 1024, elements));
    };
    let refused = |painter: &FramePainter| {
        matches!(
            painter.current_segment.recording_result(),
            Err(crate::Error::PreparedResourceLimit { .. })
        )
    };

    // Each such gradient records into a layer of its own, and every layer
    // charges the one frame budget.
    limited(&mut painter, 1_000_000);
    painter.draw_rect(rect, &gradient);
    let one = painter.current_segment.budget.used_elements();
    assert!(one > 0, "an advanced gradient charges the frame budget");
    painter.draw_rect(rect, &gradient);
    assert_eq!(
        painter.current_segment.budget.used_elements(),
        2 * one,
        "a second advanced gradient adds its charge to the first"
    );
    painter.finish_frame();

    limited(&mut painter, one);
    painter.draw_rect(rect, &gradient);
    assert!(
        !refused(&painter),
        "one advanced gradient fits its own charge"
    );
    painter.draw_rect(rect, &gradient);
    assert!(
        refused(&painter),
        "the second advanced gradient exceeds the frame cap and fails the frame"
    );
    painter.finish_frame();

    // Under a mode the blender mixes, an image, a 9-patch and an atlas are draws of the
    // open segment, and under another of a layer. Both charge the frame.
    let image = Image::from_rgba8(4, 4, vec![255; 64]);
    let multiply = Paint::fill(Color::WHITE).with_blend_mode(BlendMode::Multiply);
    let sprite = Rect::from_xywh(0.0, 0.0, 4.0, 4.0);
    let overlay = Paint::fill(Color::WHITE).with_blend_mode(BlendMode::Overlay);
    let draw = |painter: &mut FramePainter, (kind, paint): (&str, &Paint)| match kind {
        "image" => painter.draw_image_region(
            &image,
            sprite,
            rect,
            None,
            ImageRepeat::NoRepeat,
            None,
            Some(paint),
        ),
        "9-patch" => painter.draw_image_nine_slice_painted(
            &image,
            Rect::from_xywh(1.0, 1.0, 2.0, 2.0),
            rect,
            Some(paint),
        ),
        _ => painter.draw_atlas_painted(
            &image,
            &[sprite],
            &[Matrix4::IDENTITY],
            None,
            BlendMode::Modulate,
            Some(paint),
        ),
    };
    let kinds = ["image", "9-patch", "atlas"];
    for kind in (kinds.iter()).flat_map(|kind| [(*kind, &multiply), (*kind, &overlay)]) {
        limited(&mut painter, 1_000_000);
        draw(&mut painter, kind);
        let one = painter.current_segment.budget.used_elements();
        assert!(
            one > 0,
            "{kind:?}: an advanced draw charges the frame budget"
        );
        draw(&mut painter, kind);
        assert_eq!(
            painter.current_segment.budget.used_elements(),
            2 * one,
            "{kind:?}: a second advanced draw adds its charge to the first"
        );
        painter.finish_frame();

        limited(&mut painter, one);
        draw(&mut painter, kind);
        assert!(!refused(&painter), "{kind:?}: one draw fits its own charge");
        draw(&mut painter, kind);
        assert!(
            refused(&painter),
            "{kind:?}: the second draw exceeds the frame cap and fails the frame"
        );
        painter.finish_frame();
    }

    // An atlas that is discarded (its second sprite has no finite
    // placement) charges the frame nothing, and fails nothing.
    limited(&mut painter, 1_000_000);
    painter.draw_atlas_painted(
        &image,
        &[sprite, sprite],
        &[Matrix4::IDENTITY, Matrix4::translation(f64::NAN, 0.0, 0.0)],
        None,
        BlendMode::Modulate,
        Some(&multiply),
    );
    assert_eq!(
        painter.current_segment.budget.used_elements(),
        0,
        "the discarded atlas's first sprite is not charged"
    );
    assert!(!refused(&painter), "a discarded draw fails nothing");
    painter.finish_frame();

    // An image draw discarded on a refused append still hands its
    // failure back.
    limited(&mut painter, 0);
    painter.draw_image_nine_slice_painted(
        &image,
        Rect::from_xywh(1.0, 1.0, 2.0, 2.0),
        rect,
        Some(&multiply),
    );
    assert!(
        refused(&painter),
        "a refused advanced 9-patch fails the frame"
    );
    painter.finish_frame();

    limited(&mut painter, 0);
    painter.draw_atlas_painted(
        &image,
        &[Rect::from_xywh(0.0, 0.0, 4.0, 4.0)],
        &[Matrix4::IDENTITY],
        None,
        BlendMode::Modulate,
        Some(&multiply),
    );
    assert!(
        refused(&painter),
        "a refused advanced atlas fails the frame"
    );
    painter.finish_frame();
}

/// The clip mask and effect sampling work a frame admits is that
/// frame's: each frame, whichever way it begins, starts from none, so frames
/// that each fit never add up to a refusal.
///
/// Red-check: drop `reset_frame_work` from `FramePainter::reset_frame_state`
/// and the second frame's admission is refused.
///
/// ```diff
/// src/painter.rs
/// -        self.resources.reset_frame_work();
/// ```
pub(super) fn clip_and_effect_work_restart_each_frame() {
    let (device, queue) = test_device_and_queue();
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (64, 64),
    );
    // All the clip work a frame admits and over half of the effect work, so
    // two frames' work does not fit in one.
    let (clips, effects) = (painter.resources.clip_work_left(), 600_000_000);
    let admit = |painter: &mut FramePainter, frame: &str| {
        assert_eq!(painter.resources.clip_work_left(), clips, "{frame}");
        painter.resources.charge_clip_work(clips);
        painter
            .resources
            .admit_effect_work(effects)
            .unwrap_or_else(|error| panic!("{frame}: effect work refused: {error}"));
    };
    painter.begin_frame().expect("the first frame begins");
    admit(&mut painter, "first frame");
    assert_eq!(painter.resources.clip_work_left(), 0);
    assert!(
        painter.resources.admit_effect_work(effects).is_err(),
        "one frame's work is capped"
    );
    painter.finish_frame();
    painter.begin_frame().expect("the second frame begins");
    admit(&mut painter, "a frame begun by begin_frame");
    painter.finish_frame();
    painter.begin_frame_in_scope();
    admit(&mut painter, "a frame begun in an outer scope");
    painter.finish_frame();
}

pub(super) fn foreground_filter_renders_within_recording_allowance() {
    use flui_painting::{paint::Paint, styling::Color};
    let (device, queue) = test_device_and_queue();
    let (target, view) = crate::tests::support::create_sampleable_target(
        &device,
        "bounded foreground recording",
        64,
        64,
        READBACK_FORMAT,
    );
    crate::tests::support::clear_target(&device, &queue, &view, wgpu::Color::BLACK);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (64, 64),
    );
    painter
        .begin_frame()
        .expect("bounded foreground frame begins");
    *painter.current_segment = crate::record::command_ir::DrawSegment::with_budget(
        crate::record::budget::RecordingBudget::new(1024 * 1024, 3),
    );
    painter.save_layer_with_image_filter(crate::record::command_ir::ImageFilterSpec::Blur {
        sigma_x: 1.0,
        sigma_y: 1.0,
        correlation: 0.0,
        tile_mode: flui_painting::paint::TileMode::Decal,
    });
    painter.draw_rect(
        Rect::from_xywh(16.0, 16.0, 24.0, 24.0),
        &Paint::fill(Color::RED).with_anti_alias(false),
    );
    painter.restore_layer();
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_texture(&target, &mut encoder)
        .expect("the filter must fit the same recording allowance as its recorded source");
    painter
        .submit_encoder(encoder)
        .expect("bounded filter submits");
    painter.finish_frame();
    let pixels = crate::tests::support::readback_bytes(&device, &queue, &target, 64, 64);
    assert_eq!(
        pixel_at(&pixels, 64, 28, 28),
        [255, 0, 0, 255],
        "admitted filter source must visibly render"
    );
    painter.begin_frame().expect("next bounded frame begins");
    painter.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::GREEN).with_anti_alias(false),
    );
    let mut next = crate::device::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_texture(&target, &mut next)
        .expect("following frame encodes");
    painter
        .submit_encoder(next)
        .expect("following frame submits");
    painter.finish_frame();
    let next_pixels = crate::tests::support::readback_bytes(&device, &queue, &target, 64, 64);
    assert_eq!(
        pixel_at(&next_pixels, 64, 28, 28),
        [0, 255, 0, 255],
        "following frame must remain deliverable"
    );
}
