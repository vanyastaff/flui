//! What a frame drawn through the frame protocol reports: the sum of its
//! passes, and the painter's context-wide work (the pipelines compiled on the
//! frame path, the recordings the cache evicted) since the previous committed
//! report, a scene lent outside the frames adding to the next.
//!
//! Each test drives [`RetainedCapture`](crate::headless::RetainedCapture),
//! which runs a window slot's `FrameProtocol` and reports through the
//! `PainterReports` a `GpuContext` keeps. A pipeline compiled on the frame
//! path (a fragment program no frame drew before) is the build each test
//! follows.

use std::sync::Arc;

use flui_foundation::{RenderId, SurfaceGeneration, geometry::Rect};
use flui_layer::{
    BoundaryContent, Chunk, DamageRegion, FullReason, Scene, SceneBuilder, SceneOp, SceneOwner,
};
use flui_painting::{
    Canvas,
    paint::{FragmentProgram, Paint, Shader},
    styling::Color,
};

use crate::headless::{RetainedCapture, SecondPass};

const SIDE: u32 = 32;

/// A scene of one quad drawn with `paint`.
fn quad(paint: &Paint) -> Scene {
    let mut canvas = Canvas::new();
    canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 16.0, 16.0), paint);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// A fill whose fragment program returns `green`: a program no frame drew
/// before, whose pipeline the frame that first draws it compiles.
fn fragment_paint(green: f32) -> Paint {
    let program = FragmentProgram::try_new(
        "compiled_on_the_frame_path",
        format!(
            "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {{
                return vec4<f32>(0.0, {green:.2}, 0.0, 1.0);
            }}"
        ),
        0,
    )
    .expect("a constant colour is a valid fragment program");
    Paint::fill(Color::WHITE).with_shader(Shader::fragment(program.shader()))
}

/// A quad drawn with the fragment program of [`fragment_paint`].
fn fragment_scene(green: f32) -> Scene {
    quad(&fragment_paint(green))
}

/// A version of `owner` whose root holds one chunk of a square drawn with
/// `paint`: a scene the recording cache keeps once it is drawn on enough
/// frames.
fn chunk_version(owner: &mut SceneOwner, paint: &Paint) -> Scene {
    {
        let mut writer = owner.writer();
        let mut canvas = Canvas::new();
        canvas.draw_rect(Rect::from_xywh(4.0, 4.0, 8.0, 8.0), paint);
        let mut content = BoundaryContent::builder();
        content.chunk(Arc::new(Chunk::new(
            RenderId::new(2),
            0,
            writer.next_content_version().expect("a content version"),
            canvas.finish(),
        )));
        writer.push(SceneOp::Publish {
            node: writer.current().root(),
            content: Arc::new(content.finish()),
        });
    }
    owner
        .apply(flui_layer::SurfaceKey {
            size: (SIDE, SIDE),
            generation: SurfaceGeneration::ZERO,
        })
        .expect("the scene applies");
    Scene::from_version(owner.current().clone())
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
/// pipeline it compiled is reported by the next frame that reports, once.
///
/// Red-check: let `WindowReport::of` report a lent scene as `Managed` and
/// the next frame reports no build.
#[test]
fn a_lent_scenes_pipeline_builds_reach_the_next_report() {
    let Some((mut capture, plain)) = warm_capture() else {
        return;
    };
    capture
        .render_unmanaged(&fragment_scene(1.0))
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
        "a report carries the work since the previous report once"
    );
}

/// Two consecutive reports count each build and each eviction once: a frame
/// that compiles reports its builds, the frames after it none; and a report
/// after a lent scene that compiled carries the lent scene's builds and the
/// eviction with its own builds, the report after it nothing.
///
/// Red-check: in `PainterReports::report`, report `totals` instead of
/// `totals.since(reported)`, or leave `reported` where it was, and the
/// second report counts the first's builds again; count only the work since
/// the last gather (not since the last report) and the lent scene's builds
/// are missing from the report after it.
#[test]
fn consecutive_reports_count_each_build_and_eviction_once() {
    let Some((mut capture, plain)) = warm_capture() else {
        return;
    };
    // The first program a painter draws also builds the image-shader
    // pipelines its program cache is made with; a later one builds its own.
    draw(&mut capture, &fragment_scene(0.125));
    assert!(
        capture.counters().pipeline_builds >= 1,
        "the first program compiles"
    );
    // A frame that compiles reports its builds.
    draw(&mut capture, &fragment_scene(0.25));
    let per_program = capture.counters().pipeline_builds;
    assert!(per_program >= 1, "a new fragment program compiles");

    // The frames after it report none of them, while the cache keeps the
    // chunk they draw.
    let mut owner = SceneOwner::new();
    let kept = chunk_version(&mut owner, &Paint::fill(Color::RED));
    for _ in 0..crate::record::cache::admission::DRAWS_TO_ADMIT {
        draw(&mut capture, &kept);
        let counters = capture.counters();
        assert_eq!(
            (counters.pipeline_builds, counters.recording_cache_evictions),
            (0, 0),
            "a frame after a report counts none of its work: {counters:?}"
        );
    }
    assert_eq!(
        capture.recording_cache_work().0,
        1,
        "the chunk's recording is kept"
    );

    // A lent version of the same owner compiles a program and keeps the
    // chunk's recording; the frame after it compiles another and, drawing
    // another owner, evicts that recording.
    capture
        .render_unmanaged(&chunk_version(&mut owner, &fragment_paint(0.5)))
        .expect("the lent scene renders");
    assert_eq!(
        capture.recording_cache_work().0,
        1,
        "the lent scene left the chunk's recording kept"
    );
    draw(&mut capture, &fragment_scene(0.75));
    let counters = capture.counters();
    assert_eq!(
        (counters.pipeline_builds, counters.recording_cache_evictions),
        (2 * per_program, 1),
        "the report after the lent scene carries its builds with the frame's own and the \
         frame's eviction: {counters:?}"
    );

    draw(&mut capture, &plain);
    let counters = capture.counters();
    assert_eq!(
        (counters.pipeline_builds, counters.recording_cache_evictions),
        (0, 0),
        "the report after it counts nothing again: {counters:?}"
    );
}

/// A frame presented twice (a re-present after a suboptimal present) reports
/// the sum of its two passes: the walk, the recording and the GPU work of
/// each.
///
/// A headless capture has no surface to answer `Suboptimal`, so the second
/// pass is asked for by `RetainedCapture::present_again_next_frame`, which
/// draws it through the same `FrameProtocol::run` a window slot's re-present
/// does, after the same reconfigure.
///
/// Red-check: make `FrameProtocol::run` replace the frame's counters
/// instead of adding to them, or open the frame in `plan` (which the second
/// pass calls again), and the frame reports one pass.
#[test]
fn a_frame_presented_twice_reports_both_passes() {
    let Some((mut capture, plain)) = warm_capture() else {
        return;
    };
    capture.resize(SIDE, SIDE);
    draw(&mut capture, &plain);
    let once = capture.counters();
    assert!(once.gpu.draws > 0, "a pass draws: {once:?}");

    capture.resize(SIDE, SIDE);
    capture.present_again_next_frame(SecondPass::Drawn);
    draw(&mut capture, &plain);
    let mut both = once;
    both += once;
    assert_eq!(
        capture.counters(),
        both,
        "the frame reports each pass's work"
    );
}

/// A frame whose first pass committed and whose re-present was not shown
/// reports nothing: the executor delivers no counters for it, so a report
/// would move the baseline past work no owner sees. The pipeline its first
/// pass compiled is in the next delivered report.
///
/// A headless capture has no surface to refuse a texture, so the second
/// pass is ended not shown by `RetainedCapture::present_again_next_frame`
/// with `SecondPass::NotShown`; the capture decides its report by
/// `WindowReport::of`, which `GpuContext::draw_window` calls, over
/// `PresentOutcome::delivers_counters`, which the executor asks.
///
/// Red-check: let `PresentOutcome::delivers_counters` answer `true` for
/// `NotShown` and the next report counts no build.
#[test]
fn a_frame_not_shown_after_its_first_pass_leaves_its_work_to_the_next_report() {
    let Some((mut capture, plain)) = warm_capture() else {
        return;
    };
    capture.present_again_next_frame(SecondPass::NotShown);
    capture.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    assert_eq!(
        capture
            .render_scene(&fragment_scene(1.0))
            .expect("the frame renders"),
        crate::executor::PresentOutcome::NotShown,
        "the re-present was not shown"
    );
    assert_eq!(
        capture.counters(),
        flui_foundation::RasterCounters::default(),
        "a frame not shown reports nothing"
    );
    draw(&mut capture, &plain);
    let counters = capture.counters();
    assert!(
        counters.pipeline_builds >= 1,
        "the next delivered report carries the build: {counters:?}"
    );
}

/// A skipped frame (no damage owed) reports that it drew nothing and leaves
/// the painter's work to the next report: a reclaim that evicted the kept
/// recording between two frames is counted by the next frame that draws.
///
/// Red-check: let `WindowReport::of` map a delivered frame with no committed
/// pass to `Committed` and the skipped frame reports the eviction.
#[test]
fn a_skipped_frame_leaves_the_painters_work_to_the_next_report() {
    use flui_foundation::memory::MemoryPressureLevel;

    let Some((mut capture, plain)) = warm_capture() else {
        return;
    };
    let mut owner = SceneOwner::new();
    let kept = chunk_version(&mut owner, &Paint::fill(Color::RED));
    for _ in 0..crate::record::cache::admission::DRAWS_TO_ADMIT {
        draw(&mut capture, &kept);
    }
    assert_eq!(
        capture.recording_cache_work().0,
        1,
        "the chunk's recording is kept"
    );
    capture.reclaim(MemoryPressureLevel::Critical);

    assert_eq!(
        capture.render_scene(&kept).expect("the frame renders"),
        crate::executor::PresentOutcome::NoDamage,
        "nothing is owed"
    );
    assert_eq!(
        capture.counters(),
        flui_foundation::RasterCounters::default(),
        "a skipped frame reports that it drew nothing"
    );
    draw(&mut capture, &plain);
    assert_eq!(
        capture.counters().recording_cache_evictions,
        1,
        "the next frame that draws reports the reclaim's eviction"
    );
}

/// An 8 by 8 `KTX2` image of `format` with two levels, every block of each `block`.
fn ktx2_image(
    format: flui_painting::paint::Ktx2Format,
    block: &[u8],
) -> flui_painting::paint::Image {
    use flui_painting::paint::{Image, Ktx2Image};

    let (block_width, block_height) = format.block_dimensions();
    let level = |side: u32| block.repeat((side / block_width * (side / block_height)) as usize);
    let encoded = Ktx2Image::encode(format, 8, 8, &[level(8), level(4)]).expect("encodes");
    Image::from_ktx2_bytes(&encoded).expect("parses")
}

/// A frame reports the `KTX2` levels its uploads decoded and the images they
/// refused, and the frame after it neither. A `BC1` RGB image with a
/// 3-colour block decodes on the CPU on every device; an `ASTC` image is
/// refused on a device without `ASTC` in a build without
/// `ktx2-software-decode`.
///
/// Red-check: leave `ktx2_levels_decoded` or `ktx2_images_refused` out of
/// `PainterReports::report` and the frame reports none.
#[test]
fn a_frame_reports_the_ktx2_levels_it_decoded_and_the_images_it_refused() {
    use flui_painting::paint::Ktx2Format;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let astc_on_the_device = renderer
        .context()
        .features()
        .contains(wgpu::Features::TEXTURE_COMPRESSION_ASTC);
    // Without `ASTC` on the device, its two levels decode with the feature
    // and are refused without it.
    let (astc_decoded, astc_refused) =
        match (astc_on_the_device, cfg!(feature = "ktx2-software-decode")) {
            (true, _) => (0, 0),
            (false, true) => (2, 0),
            (false, false) => (0, 1),
        };
    let mut capture = renderer
        .retained_capture((SIDE, SIDE))
        .expect("a capture of a positive size");
    let decoded = ktx2_image(
        Ktx2Format::Bc1RgbUnorm,
        &[0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
    );
    let refused = ktx2_image(Ktx2Format::Astc4x4RgbaUnorm, &[0_u8; 16]);
    let mut canvas = Canvas::new();
    canvas.draw_image(decoded, Rect::from_xywh(0.0, 0.0, 8.0, 8.0), None);
    canvas.draw_image(refused, Rect::from_xywh(8.0, 0.0, 8.0, 8.0), None);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let scene = builder.build();

    draw(&mut capture, &scene);
    let counters = capture.counters();
    assert_eq!(
        (counters.ktx2_levels_decoded, counters.ktx2_images_refused),
        (2 + astc_decoded, astc_refused),
        "{counters:?}"
    );
    draw(&mut capture, &scene);
    let counters = capture.counters();
    assert_eq!(
        (counters.ktx2_levels_decoded, counters.ktx2_images_refused),
        (0, 0),
        "the texture is kept and the refusal stands: {counters:?}"
    );
}
