//! Which report carries the painter's tallies of a frame drawn through the
//! frame protocol: the frame's own when it commits, the presentation's next
//! frame's for a scene lent outside its frames, and none for a frame that
//! fails.
//!
//! Each test drives [`RetainedCapture`](crate::headless::RetainedCapture),
//! which runs a window slot's `FrameProtocol` and its cleanup. A pipeline
//! compiled on the frame path (a fragment program no frame drew before) is
//! the tally each test follows.

use flui_foundation::geometry::Rect;
use flui_layer::{DamageRegion, FullReason, Scene, SceneBuilder};
use flui_painting::{
    Canvas,
    paint::{FragmentProgram, Paint, Shader},
    styling::Color,
};

use crate::headless::RetainedCapture;

const SIDE: u32 = 32;

/// A scene of one quad drawn with `paint`.
fn quad(paint: &Paint) -> Scene {
    let mut canvas = Canvas::new();
    canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 16.0, 16.0), paint);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// A quad drawn with a fragment program, whose pipeline the frame that first
/// draws it compiles.
fn fragment_scene() -> Scene {
    let program = FragmentProgram::try_new(
        "compiled_on_the_frame_path",
        "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(0.0, 1.0, 0.0, 1.0);
        }",
        0,
    )
    .expect("a constant colour is a valid fragment program");
    quad(&Paint::fill(Color::WHITE).with_shader(Shader::fragment(program.shader())))
}

/// A capture whose plain quad was drawn twice, so a frame of it compiles
/// nothing; `None` without a GPU.
fn warm_capture() -> Option<(RetainedCapture, Scene)> {
    let renderer = crate::tests::support::renderer_or_skip()?;
    let mut capture = renderer
        .retained_capture((SIDE, SIDE))
        .expect("a capture of a positive size");
    let plain = quad(&Paint::fill(Color::RED));
    for _ in 0..2 {
        draw(&mut capture, &plain);
    }
    assert_eq!(
        capture.counters().pipeline_builds,
        0,
        "a frame of the plain quad compiles nothing once it was drawn"
    );
    Some((capture, plain))
}

/// Draws `scene` in full as a frame of the presentation.
fn draw(capture: &mut RetainedCapture, scene: &Scene) {
    capture.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    capture.render_scene(scene).expect("the frame renders");
}

/// A scene lent outside the presentation's frames has no report: the
/// pipeline it compiled is reported by the presentation's next frame.
///
/// Red-check: let `RetainedCapture::render_unmanaged` (the twin of
/// `WindowSlot::render_immediate`) run its frame with
/// `TallyReport::ThisFrame`, or let `FrameTallies::commit` drop what it
/// holds, and the next frame reports no build.
#[test]
fn a_lent_scenes_pipeline_builds_reach_the_next_frames_report() {
    let Some((mut capture, plain)) = warm_capture() else {
        return;
    };
    capture
        .render_unmanaged(&fragment_scene())
        .expect("the lent scene renders");
    draw(&mut capture, &plain);
    let counters = capture.counters();
    assert!(
        counters.pipeline_builds >= 1,
        "the frame after the lent scene reports the pipeline it compiled: {counters:?}"
    );
    draw(&mut capture, &plain);
    assert_eq!(
        capture.counters().pipeline_builds,
        0,
        "a report carries what it took once"
    );
}

/// A frame that compiles a pipeline and whose submission is refused reports
/// nothing, and the presentation's next frame does not report the build.
///
/// Red-check: drop the `FrameTallies::discard_failed_frame` call from
/// `FrameCleanup::drop` and the next frame reports the failed frame's build.
#[test]
fn a_failed_frames_pipeline_builds_are_not_reported_by_the_next_frame() {
    let Some((mut capture, plain)) = warm_capture() else {
        return;
    };
    capture.fail_next_submit();
    capture.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    assert!(
        capture.render_scene(&fragment_scene()).is_err(),
        "the frame fails at its submission"
    );
    draw(&mut capture, &plain);
    assert_eq!(
        capture.counters().pipeline_builds,
        0,
        "the failed frame's build is not the next frame's"
    );
}
