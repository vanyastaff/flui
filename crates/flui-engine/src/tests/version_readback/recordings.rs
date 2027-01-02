//! A chunk's recording kept between frames: when it is admitted, replayed, spliced, made again
//! and dropped (ADR-0425).

use super::*;

/// Two words, the first in the text's colour and the second in a gradient of its own.
fn paint_gradient_text(canvas: &mut Canvas, word: &str, at: Offset<f64>) {
    use flui_painting::styling::LinearGradient;
    use flui_painting::typography::{TextSpan, TextStyle};

    let gradient = LinearGradient::horizontal([Color::RED, Color::GREEN, Color::BLUE]);
    let style = TextStyle::new()
        .with_font_size(14.0)
        .with_color(Color::BLACK);
    let word = TextSpan::styled(word.to_owned(), TextStyle::new().with_gradient(gradient));
    let text = TextSpan::styled("a ", style).with_child(word);
    paint_span(canvas, text, at);
}

fn paint_gradient(canvas: &mut Canvas, rect: Rect<f64>, [from, to]: [Color; 2]) {
    use flui_painting::paint::{Shader, TileMode};

    canvas.draw_rect(
        rect,
        &Paint::fill(Color::WHITE).with_shader(Shader::linear_gradient(
            Offset::new(rect.left(), rect.top()),
            Offset::new(rect.right(), rect.top()),
            [from, to],
            TileMode::Clamp,
        )),
    );
}

/// A small triangle, tessellated.
fn paint_triangle(canvas: &mut Canvas, at: Offset<f64>) {
    canvas.draw_path(
        &triangle_at(at),
        &Paint::fill(Color::GREEN).with_shared_edges(true),
    );
}

fn triangle_at(at: Offset<f64>) -> flui_painting::paint::Path {
    use flui_foundation::geometry::Point;

    let mut path = flui_painting::paint::Path::new();
    path.move_to(Point::new(at.dx, at.dy));
    path.line_to(Point::new(at.dx + 14.0, at.dy));
    path.line_to(Point::new(at.dx + 7.0, at.dy + 12.0));
    path.close();
    path
}

/// A gradient over nine points, the middle one off its even place.
fn paint_mesh_gradient(canvas: &mut Canvas, rect: Rect<f64>) {
    let row = [Color::RED, Color::GREEN, Color::BLUE];
    let mesh = flui_painting::styling::MeshGradient::try_even(3, [row; 3].as_flattened().to_vec())
        .expect("three rows of three colours")
        .with_point_at(1, 1, flui_foundation::geometry::Point::new(0.3, 0.6));
    canvas.draw_mesh_gradient(&mesh, rect, &Paint::fill(Color::WHITE));
}

/// The triangle of [`paint_triangle`] in a gradient, whose mesh lies in the arena a fill by a
/// shader draws its triangles from.
fn paint_gradient_triangle(canvas: &mut Canvas, at: Offset<f64>) {
    use flui_painting::paint::{Shader, TileMode};

    let gradient = Shader::linear_gradient(
        at,
        Offset::new(at.dx + 14.0, at.dy),
        [Color::RED, Color::BLUE],
        TileMode::Clamp,
    );
    let paint = Paint::fill(Color::WHITE)
        .with_shader(gradient)
        .with_shared_edges(true);
    canvas.draw_path(&triangle_at(at), &paint);
}

/// A 4×4 image of two colours, small enough for the shared atlas.
fn paint_image(canvas: &mut Canvas, rect: Rect<f64>) {
    let texels = [RED, BLUE].concat().repeat(8);
    canvas.draw_image(
        flui_painting::paint::Image::from_rgba8(4, 4, texels),
        rect,
        None,
    );
}

fn paint_shadow(canvas: &mut Canvas, card: Rect<f64>) {
    use flui_foundation::geometry::RRect;
    use flui_painting::{BlurSigma, BoxShadowSide};

    canvas.draw_box_shadow(
        RRect::from_rect_circular(card, 4.0),
        BoxShadowSide::Outer,
        Offset::new(1.0, 2.0),
        BlurSigma::try_new(3.0).expect("a finite sigma"),
        Color::BLACK,
    );
}

/// What a shader fills in each way it can: a box, a textured mesh and a path by an image, and a
/// stroke by a program, each path as its tiles and as its triangles.
fn paint_shader_fills(canvas: &mut Canvas, at: Offset<f64>) {
    use flui_foundation::geometry::Point;
    use flui_painting::{
        VertexMesh,
        paint::{
            FragmentProgram, Image, ImageShader, Path, Shader, TileMode, VertexBlendMode,
            VertexMode,
        },
    };

    let texels = [RED, BLUE].concat();
    let image = ImageShader::from_image(
        Image::from_rgba8(2, 1, texels),
        TileMode::Repeat,
        TileMode::Repeat,
    )
    .with_transform([[4.0, 0.0, 0.0], [0.0, 4.0, 0.0], [0.0, 0.0, 1.0]]);
    let tiled = Paint::fill(Color::WHITE).with_shader(Shader::image(image));
    canvas.draw_rect(Rect::from_xywh(at.dx, at.dy, 14.0, 10.0), &tiled);

    let corner = |x: f64, y: f64| Point::new(at.dx + x, at.dy + y);
    let mut triangle = Path::new();
    triangle.move_to(corner(16.0, 0.0));
    triangle.line_to(corner(30.0, 2.0));
    triangle.line_to(corner(20.0, 10.0));
    triangle.close();
    canvas.draw_path(&triangle, &tiled);
    let in_triangles = tiled.clone().with_shared_edges(true);
    let below = Offset::new(0.0, 4.0);
    canvas.draw_path(&triangle.translate(below), &in_triangles);

    let quad = VertexMesh::new(
        VertexMode::TriangleFan,
        vec![
            corner(0.0, 12.0),
            corner(12.0, 12.0),
            corner(14.0, 22.0),
            corner(2.0, 22.0),
        ],
        Some(vec![Color::WHITE; 4]),
        Some(
            [(0.0, 0.0), (8.0, 0.0), (8.0, 8.0), (0.0, 8.0)]
                .map(Point::from)
                .to_vec(),
        ),
        vec![0, 1, 2, 3],
    );
    canvas.draw_vertices(quad, VertexBlendMode::Modulate, &tiled);

    // The same shape in two gradients, whose stops lie one after the other's.
    for (x, end) in [(6.0, Color::GREEN), (10.0, Color::WHITE)] {
        let ramp = Shader::linear_gradient(
            Offset::ZERO,
            Offset::new(0.0, 8.0),
            [Color::RED, end],
            TileMode::Clamp,
        );
        let points = [(x, 2.0), (x + 4.0, 2.0), (x + 4.0, 8.0), (x, 8.0)];
        let mesh = VertexMesh::new(
            VertexMode::TriangleFan,
            points.map(|(x, y)| corner(x, y)).to_vec(),
            Some(vec![Color::rgba(255, 255, 255, 200); 4]),
            Some(points.map(Point::from).to_vec()),
            vec![0, 1, 2, 3],
        );
        let paint = Paint::fill(Color::WHITE).with_shader(ramp);
        canvas.draw_vertices(mesh, VertexBlendMode::Modulate, &paint);
    }

    let program = FragmentProgram::try_new(
        "kept_stroke",
        "fn flui_fragment(_at: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(uv, 0.5, 0.5);
        }",
        0,
    )
    .expect("the stroke's program is valid");
    let mut hook = Path::new();
    hook.move_to(corner(18.0, 14.0));
    hook.line_to(corner(30.0, 14.0));
    hook.line_to(corner(22.0, 22.0));
    let programmed =
        Paint::stroke(Color::WHITE, 3.0).with_shader(Shader::fragment(program.shader()));
    canvas.draw_path(&hook, &programmed);
    canvas.draw_path(&hook.translate(below), &programmed.with_shared_edges(true));
}

/// Pairs of rectangles that lie over each other, which a rounded clip at the corner cuts, each
/// pair in a mode whose coverage no pipeline folds, or none of a device with one blend source.
fn paint_overlapping_modes(canvas: &mut Canvas) {
    use flui_painting::paint::BlendMode;

    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 60.0, 60.0),
        &Paint::fill(Color::rgba(0, 128, 0, 200)),
    );
    let translucent = Color::rgba(90, 60, 200, 100);
    for (row, mode) in [BlendMode::Plus, BlendMode::DstIn, BlendMode::Modulate]
        .into_iter()
        .enumerate()
    {
        let paint = Paint::fill(translucent).with_blend_mode(mode);
        for left in [0.0, 8.0] {
            let top = 12.0 * row as f64;
            canvas.draw_rect(Rect::from_xywh(left, top, 24.0, 10.0), &paint);
        }
    }
}

/// Fills by images and programs over a green box, in modes that write where a draw covers nothing:
/// boxes that stand on whole pixels, which a rounded clip at the corner cuts, and a rounded one, with
/// a fill in the plain mode after the first two.
fn paint_replacing_fills(canvas: &mut Canvas) {
    use flui_foundation::geometry::RRect;
    use flui_painting::paint::{BlendMode, FragmentProgram, Image, ImageShader, Shader, TileMode};

    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 60.0, 60.0),
        &Paint::fill(Color::GREEN),
    );
    let program = FragmentProgram::try_new(
        "kept_replacing",
        "fn flui_fragment(_at: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(uv, 0.5, 0.5);
        }",
        0,
    )
    .expect("the fill's program is valid");
    let image = ImageShader::from_image(
        Image::from_rgba8(2, 1, [RED, BLUE].concat()),
        TileMode::Repeat,
        TileMode::Repeat,
    );
    let tiled = |mode| {
        Paint::fill(Color::WHITE)
            .with_shader(Shader::image(image.clone()))
            .with_blend_mode(mode)
    };
    let programmed = |mode| {
        Paint::fill(Color::WHITE)
            .with_shader(Shader::fragment(program.shader()))
            .with_blend_mode(mode)
    };
    canvas.draw_rect(
        Rect::from_xywh(2.0, 2.0, 12.0, 10.0),
        &tiled(BlendMode::Src),
    );
    canvas.draw_rect(
        Rect::from_xywh(16.0, 2.0, 12.0, 10.0),
        &programmed(BlendMode::Plus),
    );
    canvas.draw_rect(
        Rect::from_xywh(30.0, 2.0, 12.0, 10.0),
        &programmed(BlendMode::SrcOver),
    );
    canvas.draw_rrect(
        RRect::from_rect_circular(Rect::from_xywh(2.0, 14.0, 12.0, 10.0), 4.0),
        &tiled(BlendMode::Src),
    );
    canvas.draw_rect(
        Rect::from_xywh(16.0, 14.0, 12.0, 10.0),
        &programmed(BlendMode::DstIn),
    );
}

/// The chunks of [`mixed_scene`].
const MIXED_CHUNKS: u64 = 9;

/// A root of text, rects, a gradient, a path, an image and what shaders fill, then text, a
/// gradient and a path again, one chunk each: the later ones replay onto
/// arenas the earlier ones filled.
fn mixed_scene() -> SceneVersion {
    let mut owner = SceneOwner::new();
    let chunks = {
        let mut writer = owner.writer();
        [
            chunk_of(&mut writer, 2, |canvas| {
                paint_text(canvas, "Cached", Offset::new(4.0, 4.0));
            }),
            chunk_of(&mut writer, 3, |canvas| {
                canvas.draw_rect(
                    Rect::from_xywh(4.0, 30.0, 20.0, 10.0),
                    &Paint::fill(Color::RED),
                );
                canvas.draw_rect(
                    Rect::from_xywh(30.0, 30.0, 20.0, 10.0),
                    &Paint::fill(Color::BLUE),
                );
            }),
            chunk_of(&mut writer, 4, |canvas| {
                paint_gradient(
                    canvas,
                    Rect::from_xywh(4.0, 50.0, 60.0, 12.0),
                    [Color::RED, Color::BLUE],
                );
            }),
            chunk_of(&mut writer, 5, |canvas| {
                paint_triangle(canvas, Offset::new(70.0, 50.0));
            }),
            chunk_of(&mut writer, 6, |canvas| {
                paint_image(canvas, Rect::from_xywh(4.0, 70.0, 16.0, 16.0));
            }),
            chunk_of(&mut writer, 10, |canvas| {
                paint_shader_fills(canvas, Offset::new(90.0, 70.0));
            }),
            chunk_of(&mut writer, 7, |canvas| {
                paint_text(canvas, "again", Offset::new(30.0, 70.0));
            }),
            chunk_of(&mut writer, 8, |canvas| {
                paint_gradient(
                    canvas,
                    Rect::from_xywh(4.0, 96.0, 60.0, 12.0),
                    [Color::GREEN, Color::BLACK],
                );
            }),
            chunk_of(&mut writer, 9, |canvas| {
                paint_triangle(canvas, Offset::new(70.0, 96.0));
            }),
        ]
    };
    publish_root(&mut owner, &chunks, None)
}

/// Draws `version` in full on each frame before the one that admits its
/// chunks to the recording cache, so the next full frame captures them.
fn draw_until_admitted(capture: &mut RetainedCapture, version: &SceneVersion) {
    for _ in 1..DRAWS_TO_ADMIT {
        full_frame(capture, version, flui_layer::FullReason::FirstFrame);
    }
}

/// A chunk drawn on fewer consecutive frames than admission asks is
/// recorded on each and never captured (ADR-0304 §9): a first frame keeps
/// no recording and charges the cache nothing.
#[test]
fn a_chunk_drawn_once_is_not_captured() {
    use flui_layer::FullReason;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let version = mixed_scene();
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    capture.keep_recorded_ir();
    for frame in 1..DRAWS_TO_ADMIT {
        let frame_readback = full_frame(&mut capture, &version, FullReason::FirstFrame);
        assert_eq!(
            (
                frame_readback.counters.chunks_recorded,
                frame_readback.counters.recording_cache_hits,
                frame_readback
                    .counters
                    .memory
                    .holder(flui_foundation::MemoryHolderKind::Recordings),
            ),
            (MIXED_CHUNKS, 0, 0),
            "frame {frame} records every chunk and keeps none"
        );
        assert_eq!(capture.recording_cache_work().0, 0, "frame {frame}");
    }
}

/// A chunk whose content, transform and surroundings are unchanged replays
/// what it recorded (ADR-0304 §9, ADR-0006 §6) once it is admitted: the
/// frames before the admitting one keep nothing, the admitting full frame of
/// a version of text, rects, a gradient, a path and an image records every
/// chunk and keeps each, and the next one records none, splices every one
/// from the cache and builds the IR the admitting frame recorded, byte for
/// byte, which draws the same pixels.
#[test]
fn a_cached_chunk_replays_the_command_stream_it_recorded() {
    use flui_layer::FullReason;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let version = mixed_scene();
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    capture.keep_recorded_ir();
    for frame in 1..DRAWS_TO_ADMIT {
        full_frame(&mut capture, &version, FullReason::FirstFrame);
        assert_eq!(
            capture.recording_cache_work().0,
            0,
            "frame {frame} keeps none"
        );
    }
    let first = full_frame(&mut capture, &version, FullReason::FirstFrame);
    assert_eq!(
        (
            first.counters.chunks_recorded,
            first.counters.recording_cache_hits
        ),
        (MIXED_CHUNKS, 0),
        "the admitting frame records every chunk"
    );
    assert_eq!(
        capture.recording_cache_work().0,
        usize::try_from(MIXED_CHUNKS).expect("a handful of chunks"),
        "and keeps each"
    );
    assert!(
        first
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|&pixel| pixel != WHITE),
        "precondition: the version draws"
    );

    let second = full_frame(&mut capture, &version, FullReason::FirstFrame);
    assert_eq!(
        (
            second.counters.chunks_recorded,
            second.counters.recording_cache_hits
        ),
        (0, MIXED_CHUNKS),
        "the next frame replays every chunk"
    );
    assert!(
        second.ir == first.ir,
        "the replayed IR is the recorded one ({} and {} bytes)",
        second.ir.len(),
        first.ir.len()
    );
    assert_eq!(pixels_differing(&first.pixels, &second.pixels), 0);
}

/// A chunk holding a path draws it in a four-sample pass whether the frame
/// records it or replays it from the recording cache: both frames report the
/// same `multisample_passes` and draw the same pixels (ADR-0454 §3).
#[test]
fn a_cached_chunk_draws_its_paths_at_four_samples() {
    use flui_layer::FullReason;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let version = mixed_scene();
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    capture.keep_recorded_ir();
    draw_until_admitted(&mut capture, &version);
    let recorded = full_frame(&mut capture, &version, FullReason::FirstFrame);
    let replayed = full_frame(&mut capture, &version, FullReason::FirstFrame);
    assert_eq!(
        (
            recorded.counters.chunks_recorded,
            replayed.counters.recording_cache_hits
        ),
        (MIXED_CHUNKS, MIXED_CHUNKS),
        "precondition: the first frame records every chunk and the second replays each"
    );
    assert!(
        recorded.counters.gpu.multisample_passes > 0,
        "the recorded paths draw at four samples"
    );
    assert_eq!(
        replayed.counters.gpu.multisample_passes, recorded.counters.gpu.multisample_passes,
        "the replayed paths draw at four samples too"
    );
    assert_eq!(replayed.counters.gpu.sample_downgrades, 0);
    assert_eq!(pixels_differing(&recorded.pixels, &replayed.pixels), 0);

    // Reintegrated layer: an `OpacityLayer(1.0)` holding a path reintegrates
    // into its parent segment and still draws the path at four samples with
    // pixels identical to the path drawn directly without the wrapper.
    let build_layer_scene = |wrap_opacity_one: bool| {
        let mut canvas = Canvas::new();
        paint_triangle(&mut canvas, Offset::new(24.0, 24.0));
        let mut builder = flui_layer::SceneBuilder::new();
        if wrap_opacity_one {
            builder.push_opacity(1.0);
        }
        builder.add_picture(canvas.finish());
        if wrap_opacity_one {
            builder.pop();
        }
        builder.build()
    };
    let direct_scene = build_layer_scene(false);
    let reintegrated_scene = build_layer_scene(true);
    let mut direct_cap = renderer.retained_capture((SIDE, SIDE)).expect("direct");
    direct_cap
        .render_scene(&direct_scene)
        .expect("direct scene renders");
    let direct_pixels = direct_cap.read_rgba().expect("direct readback");
    let direct_gpu = direct_cap.counters().gpu;

    let mut reintegrated_cap = renderer
        .retained_capture((SIDE, SIDE))
        .expect("reintegrated");
    reintegrated_cap
        .render_scene(&reintegrated_scene)
        .expect("reintegrated scene renders");
    let reintegrated_pixels = reintegrated_cap.read_rgba().expect("reintegrated readback");
    let reintegrated_gpu = reintegrated_cap.counters().gpu;

    assert!(
        direct_gpu.multisample_passes > 0,
        "precondition: direct path draws at four samples"
    );
    assert_eq!(
        reintegrated_gpu.multisample_passes, direct_gpu.multisample_passes,
        "reintegrated layer draws its path at four samples"
    );
    assert_eq!(reintegrated_gpu.sample_downgrades, 0);
    assert_eq!(pixels_differing(&direct_pixels, &reintegrated_pixels), 0);
}

/// A boundary the pipeline repaints for one render object keeps the
/// recordings of the others' chunks (ADR-0304 §2), so the next full frame
/// replays every one of them from the cache, records the changed chunk alone,
/// and draws what a capture that records everything draws.
///
/// Red-check: mint a version for every chunk of a repainted boundary, and every
/// chunk records again.
/// ```diff
/// /crates/flui-rendering/src/pipeline/owner/paint/composer.rs
/// -        let chunk = if let Some(chunk) = kept {
/// +        let chunk = if let Some(chunk) = kept.filter(|_| false) {
/// ```
#[test]
fn a_repainted_boundary_replays_the_chunks_that_did_not_change() {
    use flui_foundation::geometry::Size;
    use flui_layer::{Entry, FullReason};
    use flui_objects::{RenderColoredBox, RenderFlex, RenderRepaintBoundary};
    use flui_rendering::{
        constraints::BoxConstraints,
        layout::Mounted,
        pipeline::PipelineOwner,
        testing::{SceneHost, box_node, tree, update_render_object},
    };

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let square = |rgba: [f32; 4]| box_node(RenderColoredBox::new(rgba, Size::new(16.0, 16.0)));
    let red = [1.0, 0.0, 0.0, 1.0];
    let mut pipeline = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let (root, registry) = tree::mount(
        &mut pipeline,
        box_node(Mounted::new(RenderRepaintBoundary))
            .label("root")
            .child(
                box_node(Mounted::new(RenderFlex::row()))
                    .child(square(red))
                    .child(square([0.0, 1.0, 0.0, 1.0]).label("changing"))
                    .child(square(red))
                    .child(square(red)),
            ),
    );
    pipeline.set_root_id(Some(root));
    pipeline.set_root_constraints(Some(BoxConstraints::tight(Size::new(
        f64::from(SIDE),
        f64::from(SIDE),
    ))));
    let boundary = registry.get("root").expect("labelled");
    let changing = registry.get("changing").expect("labelled");
    let mut scene = SceneHost::new();
    let frame = |scene: &mut SceneHost, pipeline: &mut flui_rendering::PipelineOwner| {
        scene.run_frame(pipeline).expect("the frame paints");
    };
    frame(&mut scene, &mut pipeline);
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    capture.keep_recorded_ir();
    draw_until_admitted(&mut capture, scene.version());
    full_frame(&mut capture, scene.version(), FullReason::FirstFrame);

    update_render_object::<RenderColoredBox>(&mut pipeline, changing, |square| {
        square.set_color([0.0, 0.0, 1.0, 1.0])
    });
    frame(&mut scene, &mut pipeline);
    let chunks = scene
        .content_of(&pipeline, boundary)
        .expect("the boundary is published")
        .entries()
        .iter()
        .filter(|entry| matches!(entry, Entry::Chunk { .. }))
        .count();
    assert_eq!(chunks, 4, "precondition: one chunk per square");

    let repainted = full_frame(&mut capture, scene.version(), FullReason::FirstFrame);
    assert_eq!(
        (
            repainted.counters.chunks_recorded,
            repainted.counters.recording_cache_hits
        ),
        (1, chunks as u64 - 1),
        "the recoloured chunk records, the clean ones replay"
    );

    let mut cold = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    cold.keep_recorded_ir();
    let recorded = full_frame(&mut cold, scene.version(), FullReason::FirstFrame);
    assert_eq!(
        recorded.counters.recording_cache_hits, 0,
        "precondition: the oracle records everything"
    );
    assert_eq!(
        pixels_differing(&repainted.pixels, &recorded.pixels),
        0,
        "the replayed frame draws what recording it draws"
    );
    let count = |pixels: &[u8], colour: [u8; 4]| {
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|&&pixel| pixel == colour)
            .count()
    };
    assert_eq!(
        count(&repainted.pixels, BLUE),
        16 * 16,
        "the recoloured square"
    );
    assert_eq!(count(&repainted.pixels, GREEN), 0, "its old colour is gone");
    assert_eq!(
        count(&repainted.pixels, RED),
        3 * 16 * 16,
        "the clean squares"
    );
}

/// A partial frame of `version` between two full ones, damaging a corner
/// none of its chunks reaches: it records and replays nothing and keeps the
/// lineage drawn before, where a frame of another owner's version (a
/// hand-built tree included) would drop that lineage's recordings. The
/// capture renders through its retained target, so the frame is partial.
fn a_frame_beside_the_chunks(capture: &mut RetainedCapture, version: &SceneVersion) {
    let corner = Rect::from_xywh(f64::from(SIDE) - 4.0, f64::from(SIDE) - 4.0, 2.0, 2.0);
    apply(
        capture,
        DamageRegion::Region(flui_layer::Region::new(
            flui_layer::DamageRect::try_covering(corner, (SIDE, SIDE))
                .expect("a finite rect")
                .expect("the corner is on the surface"),
        )),
    );
    capture
        .render_scene(&Scene::from_version(version.clone()))
        .expect("the frame beside the chunks renders");
    assert!(
        matches!(capture.last_plan(), Some(FramePlan::RetainedPartial(_))),
        "{:?}",
        capture.last_plan()
    );
    let counters = frame_readback(capture).counters;
    assert_eq!(
        (counters.chunks_recorded, counters.recording_cache_hits),
        (0, 0),
        "the frame beside the chunks draws none of them"
    );
}

/// A kept recording names glyph and image texels, so an event that moves
/// them misses the recordings that name them, and the next full frame draws
/// what a fresh renderer draws. A critical reclaim drops every recording
/// with the caches, and a switch of font source advances the recording
/// epoch (ADR-0304 §9): every chunk records anew. An image-atlas repack
/// places the image again under a new generation (ADR-0461 §3): its one
/// chunk records anew and the other seven replay. The first row, a frame
/// between that moves nothing, replays every chunk.
#[test]
fn an_atlas_reset_misses_the_recordings_that_name_its_texels() {
    use flui_foundation::memory::MemoryPressureLevel;
    use flui_layer::FullReason;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // (row, what happens between the frames, whether the second frame and
    // the fresh one draw through the plugin font source, the chunks it
    // records and replays)
    type Between = fn(&mut RetainedCapture, &SceneVersion);
    let rows: [(&str, Between, bool, (u64, u64)); 4] = [
        (
            "a frame between",
            a_frame_beside_the_chunks,
            false,
            (0, MIXED_CHUNKS),
        ),
        (
            "a critical reclaim",
            |capture, _| capture.reclaim(MemoryPressureLevel::Critical),
            false,
            (MIXED_CHUNKS, 0),
        ),
        ("a font-source switch", |_, _| {}, true, (MIXED_CHUNKS, 0)),
        (
            "an image-atlas reset",
            |capture, version| {
                capture.mark_image_atlas_full();
                a_frame_beside_the_chunks(capture, version);
            },
            false,
            (1, MIXED_CHUNKS - 1),
        ),
    ];
    let version = mixed_scene();
    let second_frame = |capture: &mut RetainedCapture, plugin: bool| {
        apply(capture, DamageRegion::Full(FullReason::FirstFrame));
        let scene = Scene::from_version(version.clone());
        if plugin {
            capture.render_plugin_frame(&scene, false)
        } else {
            capture.render_scene(&scene)
        }
        .expect("the second frame renders");
        frame_readback(capture)
    };
    for (row, between, plugin, expected) in rows {
        let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        capture.keep_recorded_ir();
        capture.require_intermediate();
        draw_until_admitted(&mut capture, &version);
        let first = full_frame(&mut capture, &version, FullReason::FirstFrame);
        assert_eq!(
            first.counters.chunks_recorded, MIXED_CHUNKS,
            "{row}: the first frame records every chunk"
        );
        between(&mut capture, &version);
        let second = second_frame(&mut capture, plugin);
        assert_eq!(
            (
                second.counters.chunks_recorded,
                second.counters.recording_cache_hits
            ),
            expected,
            "{row}: chunks recorded and replayed"
        );
        let mut fresh = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        fresh.keep_recorded_ir();
        let oracle = second_frame(&mut fresh, plugin);
        assert_eq!(
            pixels_differing(&second.pixels, &oracle.pixels),
            0,
            "{row}: the frame draws what a fresh renderer draws"
        );
    }
}

/// A frame that drew nothing on screen is retried as a full frame of the
/// version it held. After a frame that failed once begun the retry records
/// no chunk: each comes from the cache, and the pixels are a fresh
/// renderer's. After a frame that panicked once recorded it records every
/// chunk again, since a raster panic drops the recordings (ADR-0304 §10),
/// and its counters report the recordings the panic dropped with those a
/// reclaim dropped before the panicked frame. The engine has no path that
/// re-renders a held version of its own, so each retry is the forced full
/// frame the frame protocol owes after the failure.
#[test]
fn a_frame_not_shown_is_retried_without_recording() {
    use flui_foundation::memory::MemoryPressureLevel;
    use flui_layer::FullReason;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let version = mixed_scene();
    let scene = Scene::from_version(version.clone());
    let mut fresh = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    fresh.keep_recorded_ir();
    let oracle = full_frame(&mut fresh, &version, FullReason::FirstFrame);

    // A frame shown, then one that fails after it began.
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    capture.keep_recorded_ir();
    draw_until_admitted(&mut capture, &version);
    full_frame(&mut capture, &version, FullReason::FirstFrame);
    apply(&mut capture, DamageRegion::Full(FullReason::FirstFrame));
    capture.fail_next_frame_after_begin();
    assert!(
        capture.render_scene(&scene).is_err(),
        "the injected failure fails the frame"
    );
    capture.render_scene(&scene).expect("the retry renders");
    let retry = frame_readback(&capture);
    assert_eq!(
        (
            retry.counters.chunks_recorded,
            retry.counters.recording_cache_hits
        ),
        (0, MIXED_CHUNKS),
        "after a failed frame: the retry replays every chunk"
    );
    assert_eq!(
        pixels_differing(&retry.pixels, &oracle.pixels),
        0,
        "after a failed frame: the retry draws what a fresh renderer draws"
    );

    // A frame that keeps every recording, a reclaim that drops them, frames
    // that record them again and fail before they are submitted, then the
    // frame that admits them, which keeps them and panics before it is
    // submitted: no frame between reports what the reclaim dropped.
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    capture.keep_recorded_ir();
    draw_until_admitted(&mut capture, &version);
    full_frame(&mut capture, &version, FullReason::FirstFrame);
    capture.reclaim(MemoryPressureLevel::Critical);
    for _ in 1..DRAWS_TO_ADMIT {
        apply(&mut capture, DamageRegion::Full(FullReason::FirstFrame));
        capture.fail_next_frame_after_record();
        assert!(
            capture.render_scene(&scene).is_err(),
            "the injected failure fails the frame"
        );
    }
    apply(&mut capture, DamageRegion::Full(FullReason::FirstFrame));
    capture.panic_after_next_record();
    let unwound = flui_foundation::panic::catch(|| capture.render_scene(&scene));
    assert!(unwound.is_err(), "the injected panic unwinds the frame");
    capture.render_scene(&scene).expect("the retry renders");
    let retry = frame_readback(&capture);
    assert_eq!(
        (
            retry.counters.chunks_recorded,
            retry.counters.recording_cache_hits,
            retry.counters.recording_cache_evictions
        ),
        (MIXED_CHUNKS, 0, 2 * MIXED_CHUNKS),
        "after a panicked frame: the retry records every chunk and reports \
         what the reclaim and the panic dropped"
    );
    assert_eq!(
        pixels_differing(&retry.pixels, &oracle.pixels),
        0,
        "after a panicked frame: the retry draws what a fresh renderer draws"
    );
}

/// A kept recording spliced after another prefix builds the IR that
/// recording it there builds: its first element merges into what the prefix
/// left or opens its own, as recorded in place, every offset rebased, and its
/// draws take the clip they are spliced under. Each row draws a root of two
/// chunks twice, the first chunk changed between the frames and the second
/// kept: one capture reads the cache, the other draws with damage off and so
/// records both chunks each frame.
#[test]
fn a_recording_spliced_after_another_prefix_equals_one_recorded_there() {
    use flui_layer::FullReason;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    type Painting = fn(&mut Canvas);
    let rect: Painting = |canvas| {
        canvas.draw_rect(
            Rect::from_xywh(10.0, 10.0, 20.0, 10.0),
            &Paint::fill(Color::RED),
        );
    };
    let other_rect: Painting = |canvas| {
        canvas.draw_rect(
            Rect::from_xywh(40.0, 10.0, 20.0, 10.0),
            &Paint::fill(Color::BLUE),
        );
    };
    let path: Painting = |canvas| paint_triangle(canvas, Offset::new(10.0, 40.0));
    let gradient: Painting = |canvas| {
        paint_gradient(
            canvas,
            Rect::from_xywh(10.0, 60.0, 40.0, 8.0),
            [Color::RED, Color::BLUE],
        );
    };
    let text: Painting = |canvas| paint_text(canvas, "ab", Offset::new(10.0, 80.0));
    // (row, first chunk in frame one, in frame two, the kept chunk, its
    // rounded clip's radius in each frame, where there is one)
    type Radii = [Option<f64>; 2];
    let rows: [(&str, Painting, Painting, Painting, Radii); 23] = [
        (
            "a rect after a path, then after a rect",
            path,
            rect,
            other_rect,
            [None; 2],
        ),
        (
            "a rect after a rect, then after a path",
            rect,
            path,
            other_rect,
            [None; 2],
        ),
        (
            "a path, a rect and a path after a rect, then after a path",
            rect,
            path,
            |canvas| {
                paint_triangle(canvas, Offset::new(40.0, 40.0));
                canvas.draw_rect(
                    Rect::from_xywh(70.0, 40.0, 10.0, 10.0),
                    &Paint::fill(Color::RED),
                );
                paint_triangle(canvas, Offset::new(90.0, 40.0));
            },
            [None; 2],
        ),
        (
            "a path after a path, then after a rect",
            path,
            rect,
            |canvas| paint_triangle(canvas, Offset::new(40.0, 40.0)),
            [None; 2],
        ),
        (
            "a path, a rect and a path after a path, then after a rect",
            path,
            rect,
            |canvas| {
                paint_triangle(canvas, Offset::new(40.0, 40.0));
                canvas.draw_rect(
                    Rect::from_xywh(70.0, 40.0, 10.0, 10.0),
                    &Paint::fill(Color::RED),
                );
                paint_triangle(canvas, Offset::new(90.0, 40.0));
            },
            [None; 2],
        ),
        (
            "a gradient over a grid of points after a rect, then after a gradient",
            rect,
            gradient,
            |canvas| paint_mesh_gradient(canvas, Rect::from_xywh(60.0, 60.0, 40.0, 30.0)),
            [None; 2],
        ),
        (
            "a gradient after a rect, then after a gradient",
            rect,
            gradient,
            |canvas| {
                paint_gradient(
                    canvas,
                    Rect::from_xywh(60.0, 60.0, 40.0, 8.0),
                    [Color::GREEN, Color::BLACK],
                );
                canvas.draw_rect(
                    Rect::from_xywh(70.0, 70.0, 10.0, 10.0),
                    &Paint::fill(Color::GREEN),
                );
            },
            [None; 2],
        ),
        (
            "text after a rect, then after text",
            rect,
            text,
            |canvas| {
                paint_text(canvas, "cd", Offset::new(60.0, 80.0));
                canvas.draw_rect(
                    Rect::from_xywh(70.0, 100.0, 10.0, 10.0),
                    &Paint::fill(Color::GREEN),
                );
            },
            [None; 2],
        ),
        (
            "text in a gradient after a rect, then after a gradient",
            rect,
            gradient,
            |canvas| {
                paint_gradient_text(canvas, "cd", Offset::new(60.0, 80.0));
                canvas.draw_rect(
                    Rect::from_xywh(70.0, 100.0, 10.0, 10.0),
                    &Paint::fill(Color::GREEN),
                );
            },
            [None; 2],
        ),
        (
            "text in a gradient after text, then after text in a gradient",
            text,
            |canvas| paint_gradient_text(canvas, "ab", Offset::new(10.0, 80.0)),
            |canvas| {
                paint_gradient_text(canvas, "cd", Offset::new(60.0, 80.0));
                paint_gradient(
                    canvas,
                    Rect::from_xywh(60.0, 60.0, 40.0, 8.0),
                    [Color::GREEN, Color::BLACK],
                );
            },
            [None; 2],
        ),
        (
            "a rect after a gradient, then after text",
            gradient,
            text,
            other_rect,
            [None; 2],
        ),
        (
            "a rect under a rounded clip whose radius changes",
            rect,
            other_rect,
            |canvas| {
                canvas.draw_rect(
                    Rect::from_xywh(0.0, 0.0, 30.0, 30.0),
                    &Paint::fill(Color::GREEN),
                );
                paint_triangle(canvas, Offset::new(2.0, 2.0));
            },
            [Some(4.0), Some(12.0)],
        ),
        (
            "what shaders fill after a rect, then after fills of its own kind",
            rect,
            |canvas| paint_shader_fills(canvas, Offset::new(10.0, 10.0)),
            |canvas| paint_shader_fills(canvas, Offset::new(60.0, 40.0)),
            [None; 2],
        ),
        (
            "what shaders fill after a gradient's mesh, under a rounded clip whose radius changes",
            rect,
            |canvas| paint_gradient_triangle(canvas, Offset::new(10.0, 60.0)),
            |canvas| paint_shader_fills(canvas, Offset::new(1.0, 1.0)),
            [Some(4.0), Some(12.0)],
        ),
        (
            "fills that write where they cover nothing, entered as they were recorded",
            rect,
            other_rect,
            paint_replacing_fills,
            [None; 2],
        ),
        (
            "fills that write where they cover nothing, entered under a rounded clip",
            rect,
            other_rect,
            paint_replacing_fills,
            [None, Some(12.0)],
        ),
        (
            "fills that write where they cover nothing, entered from under a rounded clip",
            rect,
            other_rect,
            paint_replacing_fills,
            [Some(12.0), None],
        ),
        (
            "shadows after a rect, then after a shadow, under a rounded clip whose radius changes",
            rect,
            |canvas| paint_shadow(canvas, Rect::from_xywh(80.0, 80.0, 20.0, 20.0)),
            |canvas| {
                paint_shadow(canvas, Rect::from_xywh(2.0, 2.0, 30.0, 20.0));
                paint_shadow(canvas, Rect::from_xywh(40.0, 2.0, 30.0, 20.0));
            },
            [Some(4.0), Some(12.0)],
        ),
        (
            "shapes that lie over each other, mixed apart where a clip leaves parts of pixels, \
             entered under a rounded clip",
            rect,
            other_rect,
            paint_overlapping_modes,
            [None, Some(12.0)],
        ),
        (
            "shapes that lie over each other, entered from under a rounded clip",
            rect,
            other_rect,
            paint_overlapping_modes,
            [Some(12.0), None],
        ),
        (
            "a draw of each kind after gradients of a box and of a path, \
             under a rounded clip whose radius changes",
            rect,
            paint_gradients,
            paint_each_kind,
            [Some(4.0), Some(12.0)],
        ),
        (
            "a draw of each kind after gradients, entered under a rounded clip",
            rect,
            paint_gradients,
            paint_each_kind,
            [None, Some(12.0)],
        ),
        (
            "a path, text the clip's scissor hides whole and a path",
            rect,
            other_rect,
            |canvas| {
                paint_triangle(canvas, Offset::new(40.0, 40.0));
                paint_text(canvas, "cd", Offset::new(60.0, 126.0));
                paint_triangle(canvas, Offset::new(70.0, 40.0));
            },
            [Some(4.0), Some(4.0)],
        ),
    ];
    let one_source = pollster::block_on(renderer.without_dual_source_blending())
        .expect("a device with one blend source");
    let cases = [&renderer, &one_source]
        .into_iter()
        .flat_map(|renderer| rows.map(|row| (renderer, row)));
    for (renderer, (row, before, after, kept, [radius_one, radius_two])) in cases {
        let mut owner = SceneOwner::new();
        let (first, shared) = {
            let mut writer = owner.writer();
            (
                chunk_of(&mut writer, 2, before),
                chunk_of(&mut writer, 3, kept),
            )
        };
        let clip = |radius: Option<f64>| radius.map(|radius| (1, radius));
        let one = publish_root(&mut owner, &[first, Arc::clone(&shared)], clip(radius_one));
        let second = chunk_of(&mut owner.writer(), 2, after);
        let two = publish_root(&mut owner, &[second, shared], clip(radius_two));

        let mut cached = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        cached.keep_recorded_ir();
        let mut recorded = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        recorded.keep_recorded_ir();
        draw_until_admitted(&mut cached, &one);
        let cached_one = full_frame(&mut cached, &one, FullReason::FirstFrame);
        let recorded_one = full_frame(&mut recorded, &one, FullReason::DamageOff);
        assert_eq!(
            pixels_differing(&cached_one.pixels, &recorded_one.pixels),
            0,
            "{row}: precondition: both captures draw the first frame alike"
        );
        let cached_two = full_frame(&mut cached, &two, FullReason::FirstFrame);
        let recorded_two = full_frame(&mut recorded, &two, FullReason::DamageOff);
        assert_eq!(
            (
                cached_two.counters.chunks_recorded,
                cached_two.counters.recording_cache_hits
            ),
            (1, 1),
            "{row}: the kept chunk is spliced"
        );
        assert_eq!(
            (
                recorded_two.counters.chunks_recorded,
                recorded_two.counters.recording_cache_hits
            ),
            (2, 0),
            "{row}: with damage off the cache is not read"
        );
        assert!(
            cached_two.ir == recorded_two.ir,
            "{row}: the spliced IR is the one recorded in place ({} and {} bytes)",
            cached_two.ir.len(),
            recorded_two.ir.len()
        );
        assert_eq!(
            pixels_differing(&cached_two.pixels, &recorded_two.pixels),
            0,
            "{row}: the spliced frame draws as the recorded one"
        );
    }
}

/// Opaque strokes that cross themselves on the arc of `publish_root`'s clip of radius 12 in the
/// corner: in a colour, in a colour that replaces what is under it, and in a gradient.
fn paint_crossing_strokes(canvas: &mut Canvas) {
    use flui_foundation::geometry::Point;
    use flui_painting::paint::{BlendMode, Path, Shader, TileMode};

    let looped = |[x, y]: [f64; 2]| {
        let mut path = Path::new();
        path.move_to(Point::new(x - 8.0, y));
        path.line_to(Point::new(x + 20.0, y));
        path.line_to(Point::new(x + 20.0, y + 20.0));
        path.line_to(Point::new(x, y + 20.0));
        path.line_to(Point::new(x, y - 8.0));
        path
    };
    let stroke = Paint::stroke(Color::RED, 4.0).with_shared_edges(true);
    let ends = [Offset::ZERO, Offset::new(40.0, 0.0)];
    let gradient =
        Shader::linear_gradient(ends[0], ends[1], [Color::RED, Color::BLUE], TileMode::Clamp);
    canvas.draw_path(&looped([5.5, 5.5]), &stroke);
    let replacing = stroke.clone().with_blend_mode(BlendMode::Src);
    canvas.draw_path(&looped([4.0, 7.4]), &replacing);
    canvas.draw_path(&looped([7.4, 4.0]), &stroke.with_shader(gradient));
}

/// An opaque stroke that crosses itself takes a depth step under a clip that cuts pixels and none
/// under another (ADR-0481 §1), so a recording with one is made again where the clip it is entered
/// under cuts pixels otherwise than its own did, and is kept for it. A recording whose strokes take
/// their steps under every clip is replayed.
///
/// Red-check: let `ChunkRecording::stands_under` always answer `true`, and the
/// crossing blends twice.
/// ```diff
/// src/record/cache/capture.rs
/// -            .is_none_or(|is_cut| is_cut == chain.has_antialias())
/// +            .is_none_or(|_| true)
/// ```
#[test]
fn a_stroke_is_recorded_again_where_its_clip_begins_to_cut_pixels() {
    use flui_foundation::geometry::Point;
    use flui_layer::FullReason;
    use flui_painting::paint::PointMode;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let crossing_lines: fn(&mut Canvas) = |canvas| {
        let ends =
            [[0.0, 5.5], [40.0, 5.5], [5.5, 0.0], [5.5, 40.0]].map(|[x, y]| Point::new(x, y));
        canvas.draw_points_with_mode(
            PointMode::Lines,
            ends.to_vec(),
            &Paint::stroke(Color::RED, 4.0),
        );
    };
    let translucent: fn(&mut Canvas) = |canvas| {
        let paint = Paint::stroke(Color::RED.with_alpha(100), 4.0).with_shared_edges(true);
        let mut path = flui_painting::paint::Path::new();
        path.move_to(Point::new(0.0, 5.5));
        path.line_to(Point::new(30.0, 5.5));
        path.line_to(Point::new(5.5, 30.0));
        path.line_to(Point::new(5.5, 0.0));
        canvas.draw_path(&path, &paint);
    };
    type Painting = fn(&mut Canvas);
    type Radii = [Option<f64>; 2];
    let rows: [(&str, Painting, Radii, bool); 5] = [
        (
            "strokes entered under a clip",
            paint_crossing_strokes,
            [None, Some(12.0)],
            true,
        ),
        (
            "strokes entered from under one",
            paint_crossing_strokes,
            [Some(12.0), None],
            true,
        ),
        (
            "strokes under another clip",
            paint_crossing_strokes,
            [Some(12.0), Some(9.0)],
            false,
        ),
        (
            "crossing lines entered under a clip",
            crossing_lines,
            [None, Some(12.0)],
            true,
        ),
        (
            "a translucent stroke entered under one",
            translucent,
            [None, Some(12.0)],
            false,
        ),
    ];
    for (row, painting, radii, is_made_again) in rows {
        let mut owner = SceneOwner::new();
        let chunk = chunk_of(&mut owner.writer(), 2, painting);
        let [one, two] = radii.map(|radius| {
            let clip = radius.map(|radius| (0, radius));
            publish_root(&mut owner, &[Arc::clone(&chunk)], clip)
        });
        let mut cached = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        cached.keep_recorded_ir();
        let mut recorded = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        recorded.keep_recorded_ir();
        draw_until_admitted(&mut cached, &one);
        full_frame(&mut cached, &one, FullReason::FirstFrame);

        let expected = full_frame(&mut recorded, &two, FullReason::DamageOff);
        let entered = full_frame(&mut cached, &two, FullReason::FirstFrame);
        let made_and_kept = |frame_readback: &FrameReadback| {
            let counters = &frame_readback.counters;
            (counters.chunks_recorded, counters.recording_cache_hits)
        };
        assert_eq!(
            pixels_differing(&entered.pixels, &expected.pixels),
            0,
            "{row}: the frame is the one recorded in place"
        );
        assert!(entered.ir == expected.ir, "{row}: and so are its draws");
        let again = if is_made_again { (1, 0) } else { (0, 1) };
        assert_eq!(made_and_kept(&entered), again, "{row}");

        draw_until_admitted(&mut cached, &two);
        let kept = full_frame(&mut cached, &two, FullReason::FirstFrame);
        assert_eq!(made_and_kept(&kept), (0, 1), "{row}: kept under its clip");
        assert_eq!(
            pixels_differing(&kept.pixels, &expected.pixels),
            0,
            "{row}: replayed"
        );
    }
}

/// A chunk moved by whole device pixels replays its recording with every
/// device position shifted, which is the IR recording it at the new position
/// builds (ADR-0304 §9). Each row draws one boundary of one chunk at one
/// offset and then at another, under a hard-edged clip or a device-pixel
/// ratio when it has one: one capture reads the cache, the other draws with
/// damage off and so records the chunk each frame. No scissor is in the key:
/// the splice applies the entry's and culls the glyphs outside it (ADR-0306
/// §2), so a chunk cut by a clip that moves with it and one moved under a
/// fixed clip both replay, and a chunk moved by a fraction of a pixel records
/// again. Text placed across 0, at a tie between subpixel bins and far from
/// 0 replays as it records. The frame that captures a chunk records every
/// glyph, the ones its scissor would cull too, so its IR can differ from the
/// frame drawn with damage off; its pixels do not.
#[test]
fn a_chunk_moved_by_whole_pixels_hits_the_recording_cache() {
    use flui_foundation::geometry::{Matrix4, Point, RRect, Radius};
    use flui_layer::{ClipRectLayer, EffectLayer, FullReason, TransformLayer};
    use flui_painting::paint::{Clip, Path, Shader, TileMode};
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    type Painting = fn(&mut Canvas);
    // A hard-edged clip of the chunk: in the root, so the chunk moves under
    // it, or in the boundary, so it moves with the chunk.
    #[derive(Clone, Copy)]
    enum Cut {
        None,
        Fixed(Rect<f64>),
        Moving(Rect<f64>),
    }
    type Move = (f64, f64);
    struct MoveRow {
        row: &'static str,
        painting: Painting,
        cut: Cut,
        /// The boundary's offset in frame one and in frame two.
        before: Move,
        after: Move,
        /// Whether frame two replays the chunk.
        hits: bool,
        /// The device-pixel ratio the root scales by.
        ratio: f64,
        target: (u32, u32),
    }
    let row = |row, painting, before, after| MoveRow {
        row,
        painting,
        cut: Cut::None,
        before,
        after,
        hits: true,
        ratio: 1.0,
        target: (SIDE, SIDE),
    };
    let text: Painting = |canvas| paint_text(canvas, "Moved", Offset::new(2.0, 2.0));
    let shapes: Painting = |canvas| {
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 20.0, 10.0),
            &Paint::fill(Color::RED),
        );
        canvas.draw_rrect(
            RRect::from_rect_and_radius(
                Rect::from_xywh(0.0, 14.0, 20.0, 10.0),
                Radius::circular(4.0),
            ),
            &Paint::fill(Color::BLUE),
        );
        canvas.draw_circle(Point::new(30.0, 10.0), 6.0, &Paint::fill(Color::GREEN));
    };
    let rows = [
        row("text", text, (10.0, 20.0), (13.0, 17.0)),
        row(
            "a rect, a rounded rect and a circle",
            shapes,
            (10.0, 20.0),
            (14.0, 25.0),
        ),
        row(
            "a rotated rect and circle",
            |canvas| {
                canvas.save();
                canvas.translate(8.0, 4.0);
                canvas.rotate(0.5);
                canvas.draw_rect(
                    Rect::from_xywh(0.0, 0.0, 20.0, 10.0),
                    &Paint::fill(Color::RED),
                );
                canvas.draw_circle(Point::new(0.0, 0.0), 4.0, &Paint::fill(Color::BLUE));
                canvas.restore();
            },
            (20.0, 20.0),
            (17.0, 26.0),
        ),
        row(
            "rotated text",
            |canvas| {
                canvas.save();
                canvas.translate(8.0, 4.0);
                canvas.rotate(0.5);
                paint_text(canvas, "Moved", Offset::ZERO);
                canvas.restore();
            },
            (20.0, 20.0),
            (17.0, 26.0),
        ),
        row(
            "a gradient over a grid of points",
            |canvas| paint_mesh_gradient(canvas, Rect::from_xywh(0.0, 0.0, 40.0, 30.0)),
            (10.0, 20.0),
            (12.0, 29.0),
        ),
        row(
            "a gradient",
            |canvas| {
                paint_gradient(
                    canvas,
                    Rect::from_xywh(0.0, 0.0, 40.0, 8.0),
                    [Color::RED, Color::BLUE],
                );
            },
            (10.0, 20.0),
            (12.0, 29.0),
        ),
        row(
            "text in a gradient",
            |canvas| paint_gradient_text(canvas, "Moved", Offset::new(2.0, 2.0)),
            (10.0, 20.0),
            (13.0, 17.0),
        ),
        row(
            "rotated text in a gradient",
            |canvas| {
                canvas.save();
                canvas.translate(8.0, 4.0);
                canvas.rotate(0.5);
                paint_gradient_text(canvas, "Moved", Offset::ZERO);
                canvas.restore();
            },
            (20.0, 20.0),
            (17.0, 26.0),
        ),
        row(
            "a gradient on a rounded rect and on a path",
            |canvas| {
                let rect = Rect::from_xywh(0.0, 0.0, 40.0, 12.0);
                let shader = Shader::linear_gradient(
                    Offset::new(0.0, 0.0),
                    Offset::new(40.0, 0.0),
                    [Color::RED, Color::BLUE],
                    TileMode::Clamp,
                );
                canvas.draw_rrect(
                    RRect::from_rect_and_radius(rect, Radius::circular(5.0)),
                    &Paint::fill(Color::WHITE).with_shader(shader.clone()),
                );
                let mut path = Path::new();
                path.move_to(Point::new(0.0, 16.0));
                path.line_to(Point::new(30.0, 16.0));
                path.line_to(Point::new(15.0, 34.0));
                path.close();
                let paint = Paint::fill(Color::WHITE).with_shader(shader);
                canvas.draw_path(&path, &paint);
                // From triangles, which one that shares its edges is drawn from.
                canvas.translate(4.0, 3.0);
                canvas.draw_path(&path, &paint.with_shared_edges(true));
            },
            (10.0, 20.0),
            (13.0, 26.0),
        ),
        row(
            "a radial and a sweep gradient",
            |canvas| {
                canvas.draw_rect(
                    Rect::from_xywh(0.0, 0.0, 24.0, 24.0),
                    &Paint::fill(Color::WHITE).with_shader(Shader::radial_gradient(
                        Offset::new(12.0, 12.0),
                        12.0,
                        [Color::RED, Color::BLUE],
                        TileMode::Clamp,
                        None,
                        None,
                    )),
                );
                canvas.draw_rect(
                    Rect::from_xywh(30.0, 0.0, 24.0, 24.0),
                    &Paint::fill(Color::WHITE).with_shader(Shader::sweep_gradient(
                        Offset::new(42.0, 12.0),
                        [Color::RED, Color::GREEN, Color::BLUE],
                        TileMode::Clamp,
                        0.0,
                        std::f64::consts::TAU,
                    )),
                );
            },
            (10.0, 20.0),
            (15.0, 17.0),
        ),
        row(
            "two shadows and an arc",
            |canvas| {
                // A rectangle and a rounded rect each take the analytic
                // shadow instance, which a moved chunk shifts.
                canvas.draw_shadow(
                    &Path::rectangle(Rect::from_xywh(4.0, 4.0, 20.0, 12.0)),
                    Color::BLACK,
                    4.0,
                );
                let rounded = Path::from_rrect(RRect::from_rect_and_radius(
                    Rect::from_xywh(4.0, 24.0, 20.0, 12.0),
                    Radius::circular(3.0),
                ));
                canvas.draw_shadow(&rounded, Color::BLACK, 4.0);
                canvas.draw_arc(
                    Rect::from_xywh(30.0, 0.0, 20.0, 20.0),
                    0.0,
                    2.0,
                    true,
                    &Paint::fill(Color::GREEN),
                );
            },
            (10.0, 20.0),
            (14.0, 27.0),
        ),
        row(
            "a path",
            |canvas| paint_triangle(canvas, Offset::new(2.0, 2.0)),
            (10.0, 20.0),
            (7.0, 21.0),
        ),
        row(
            "an image",
            |canvas| paint_image(canvas, Rect::from_xywh(0.0, 0.0, 8.0, 8.0)),
            (10.0, 20.0),
            (15.0, 18.0),
        ),
        row(
            "text at a fractional offset",
            text,
            (10.25, 20.5),
            (13.25, 17.5),
        ),
        row(
            "shapes at a fractional offset",
            shapes,
            (10.375, 20.75),
            (6.375, 23.75),
        ),
        row(
            "shapes moved up and left",
            shapes,
            (30.0, 30.0),
            (25.0, 24.0),
        ),
        row("text up across 0", text, (10.0, -1.5), (10.0, -3.5)),
        row("text down across 0", text, (10.0, -3.5), (10.0, -1.5)),
        row("text left across 0", text, (-1.125, 20.0), (-2.125, 20.0)),
        row(
            "text left across 0 at a tie",
            text,
            (-1.375, 20.0),
            (-2.375, 20.0),
        ),
        MoveRow {
            target: (4224, 32),
            ..row(
                "text moved far right",
                text,
                (6.374_877_929_687_5, 4.0),
                (4_102.374_877_929_687_5, 4.0),
            )
        },
        MoveRow {
            target: (64, 1088),
            ..row(
                "text just above a row, moved far down",
                // Its offset would round onto the row at 1044 pixels.
                |canvas| {
                    let y = 3.0 - 2.0_f64.powi(-25) - 2.0_f64.powi(-45);
                    paint_text(canvas, "Moved", Offset::new(2.0, y));
                },
                (10.0, 20.0),
                (10.0, 1_044.0),
            )
        },
        MoveRow {
            target: (1152, 32),
            ..row(
                "text just below a bin edge, moved far right",
                // Its offset would round onto the bin edge at 1024 pixels.
                |canvas| {
                    let x = 2.125 - 2.0_f64.powi(-28) - 2.0_f64.powi(-45);
                    paint_text(canvas, "Moved", Offset::new(x, 2.0));
                },
                (10.0, 4.0),
                (1_034.0, 4.0),
            )
        },
        MoveRow {
            ratio: 2.0,
            ..row("text at a ratio of 2", text, (10.0, 20.0), (13.0, 17.0))
        },
        MoveRow {
            ratio: 1.25,
            ..row(
                "shapes at a ratio of 1.25",
                shapes,
                (8.0, 16.0),
                (12.0, 12.0),
            )
        },
        MoveRow {
            ratio: 1.25,
            ..row("text at a ratio of 1.25", text, (8.0, 16.0), (12.0, 12.0))
        },
        MoveRow {
            cut: Cut::Fixed(Rect::from_xywh(4.0, 4.0, 120.0, 120.0)),
            ..row(
                "text under a clip that holds it",
                text,
                (24.0, 20.0),
                (27.0, 17.0),
            )
        },
        MoveRow {
            cut: Cut::Fixed(Rect::from_xywh(0.0, 0.0, 40.0, 128.0)),
            ..row("text a fixed clip cuts", text, (24.0, 20.0), (27.0, 17.0))
        },
        MoveRow {
            cut: Cut::Moving(Rect::from_xywh(0.0, 0.0, 30.0, 40.0)),
            ..row(
                "text a clip moving with it cuts",
                text,
                (24.0, 20.0),
                (27.0, 17.0),
            )
        },
        MoveRow {
            hits: false,
            ..row(
                "text moved by half a pixel",
                text,
                (10.0, 20.0),
                (10.5, 20.0),
            )
        },
        // A path no analytic shadow fits is a draw item of its own, which
        // seals the segment the cache captures from, so its chunk records
        // again, as a chunk holding any other draw item does (ADR-0428).
        MoveRow {
            hits: false,
            ..row(
                "a blurred path shadow",
                |canvas| {
                    let mut path = Path::new();
                    path.add_rect(Rect::from_xywh(4.0, 4.0, 20.0, 12.0));
                    canvas.draw_shadow(&path, Color::BLACK, 4.0);
                },
                (10.0, 20.0),
                (14.0, 27.0),
            )
        },
    ];
    for MoveRow {
        row,
        painting,
        cut,
        before,
        after,
        hits,
        ratio,
        target,
    } in rows
    {
        let surface = SurfaceKey::new(target, flui_foundation::SurfaceGeneration::ZERO);
        let place = |writer: &mut SceneWriter<'_>, node, (x, y): Move| {
            writer.push(SceneOp::Place {
                node,
                placement: Placement::try_new(Offset::new(x, y)).expect("a finite offset"),
            });
        };
        let clipped = |content: &mut flui_layer::ContentBuilder, rect| {
            content.push_effect(
                EffectLayer::from(ClipRectLayer::new(rect, Clip::HardEdge)),
                RenderId::new(1),
                0,
            );
        };
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let node = writer.mint_node();
        let mut content = BoundaryContent::builder();
        if let Cut::Moving(rect) = cut {
            clipped(&mut content, rect);
        }
        content.chunk(chunk_of(&mut writer, 2, painting));
        if let Cut::Moving(_) = cut {
            content.pop_effect();
        }
        writer.push(SceneOp::Publish {
            node,
            content: Arc::new(content.finish()),
        });
        let mut top = BoundaryContent::builder();
        let scaled = ratio != 1.0;
        if scaled {
            top.push_effect(
                EffectLayer::from(TransformLayer::at_rest(Matrix4::scaling(ratio, ratio, 1.0))),
                RenderId::new(3),
                0,
            );
        }
        if let Cut::Fixed(rect) = cut {
            clipped(&mut top, rect);
        }
        top.slot(node);
        if let Cut::Fixed(_) = cut {
            top.pop_effect();
        }
        if scaled {
            top.pop_effect();
        }
        writer.push(SceneOp::Publish {
            node: root,
            content: Arc::new(top.finish()),
        });
        place(&mut writer, node, before);
        owner.apply(surface).expect("the boundary applies");
        let one = owner.current().clone();
        place(&mut owner.writer(), node, after);
        owner.apply(surface).expect("the move applies");
        let two = owner.current().clone();

        let mut cached = renderer.retained_capture(target).expect("capture");
        cached.keep_recorded_ir();
        let mut recorded = renderer.retained_capture(target).expect("capture");
        recorded.keep_recorded_ir();
        draw_until_admitted(&mut cached, &one);
        let cached_one = full_frame(&mut cached, &one, FullReason::FirstFrame);
        let recorded_one = full_frame(&mut recorded, &one, FullReason::DamageOff);
        assert_eq!(
            pixels_differing(&cached_one.pixels, &recorded_one.pixels),
            0,
            "{row}: precondition: both captures draw the first frame alike"
        );
        let cached_two = full_frame(&mut cached, &two, FullReason::FirstFrame);
        let recorded_two = full_frame(&mut recorded, &two, FullReason::DamageOff);
        assert_eq!(
            (
                cached_two.counters.chunks_recorded,
                cached_two.counters.recording_cache_hits
            ),
            if hits { (0, 1) } else { (1, 0) },
            "{row}: the moved chunk replays only when its key holds"
        );
        assert_eq!(
            recorded_two.counters.recording_cache_hits, 0,
            "{row}: with damage off the cache is not read"
        );
        assert!(
            cached_two.ir == recorded_two.ir,
            "{row}: the replayed IR is the one recorded at the new position ({} and {} bytes)",
            cached_two.ir.len(),
            recorded_two.ir.len()
        );
        assert_eq!(
            pixels_differing(&cached_two.pixels, &recorded_two.pixels),
            0,
            "{row}: the replayed frame draws as the recorded one"
        );
        assert_ne!(
            pixels_differing(&cached_one.pixels, &cached_two.pixels),
            0,
            "{row}: precondition: the move shows"
        );
    }
}

/// A fill of the whole target records the target's size, so a chunk drawn
/// at one size and then at another records again at the second and fills
/// it, as a fresh renderer does.
#[test]
fn a_target_fill_drawn_at_a_new_size_fills_the_new_size() {
    use flui_painting::paint::BlendMode;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut owner = SceneOwner::new();
    let fill = chunk_of(&mut owner.writer(), 2, |canvas| {
        canvas.draw_color(Color::RED, BlendMode::SrcOver);
    });
    let scene = Scene::from_version(publish_root(&mut owner, &[fill], None));
    renderer
        .render_scene(&scene, (32, 32))
        .expect("the small frame renders");
    let large = renderer
        .render_scene(&scene, (64, 64))
        .expect("the large frame renders");
    let fresh = crate::tests::support::renderer_or_skip()
        .expect("a second renderer on the same device")
        .render_scene(&scene, (64, 64))
        .expect("the fresh frame renders");
    let corner = ((63 * 64 + 63) * 4) as usize;
    assert_eq!(&large[corner..corner + 4], &RED, "the far corner is filled");
    assert_eq!(pixels_differing(&large, &fresh), 0);
}

/// A chunk drawn on the frame that admits it while the glyph atlas was too
/// full to place a glyph it
/// asked for is not kept: the next frame records it again, with its glyphs,
/// replays the other chunks, and draws what a fresh renderer draws.
#[test]
fn a_chunk_drawn_without_a_glyph_is_recorded_again() {
    use flui_layer::FullReason;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // The two chunks of the mixed scene that draw text.
    const TEXT_CHUNKS: u64 = 2;
    let version = mixed_scene();
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    capture.keep_recorded_ir();
    capture.hold_glyph_atlas_full(true);
    draw_until_admitted(&mut capture, &version);
    let first = full_frame(&mut capture, &version, FullReason::FirstFrame);
    assert_eq!(first.counters.chunks_recorded, MIXED_CHUNKS);
    capture.hold_glyph_atlas_full(false);
    let second = full_frame(&mut capture, &version, FullReason::FirstFrame);
    assert_eq!(
        (
            second.counters.chunks_recorded,
            second.counters.recording_cache_hits
        ),
        (TEXT_CHUNKS, MIXED_CHUNKS - TEXT_CHUNKS),
        "the text chunks record again, the others replay"
    );
    let mut fresh = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    fresh.keep_recorded_ir();
    let oracle = full_frame(&mut fresh, &version, FullReason::FirstFrame);
    assert_ne!(
        pixels_differing(&first.pixels, &oracle.pixels),
        0,
        "precondition: the first frame drew without its glyphs"
    );
    assert_eq!(pixels_differing(&second.pixels, &oracle.pixels), 0);
}

/// A cache over its budget evicts, in each frame, what that frame's
/// recordings push out and touches nothing else: with 1 000 and with 10 000
/// recordings kept, the frames that recolour one box and admit its new
/// version evict and touch as
/// many entries of the cache at both sizes, counted by the cache's index and
/// recency list themselves, so no walk of what it keeps goes uncounted.
#[test]
fn a_cache_over_its_budget_looks_only_at_what_each_frame_evicts() {
    use flui_layer::FullReason;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    const UPDATES: usize = 4;
    // Per size, each update's (entries looked at, evictions of its last
    // frame).
    let mut work = Vec::new();
    for kept in [1_000, 10_000] {
        let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let cell = writer.mint_node();
        let mut content = BoundaryContent::builder();
        for index in 0..kept {
            content.chunk(chunk_of(&mut writer, index + 2, |canvas| {
                canvas.draw_rect(
                    Rect::from_xywh(0.0, 0.0, 4.0, 4.0),
                    &Paint::fill(Color::GREEN),
                );
            }));
        }
        content.slot(cell);
        writer.push(SceneOp::Publish {
            node: root,
            content: Arc::new(content.finish()),
        });
        publish(&mut writer, cell, kept, Color::RED);
        writer.push(SceneOp::Place {
            node: cell,
            placement: Placement::try_new(Offset::new(64.0, 64.0)).expect("a finite offset"),
        });
        owner.apply(SURFACE).expect("the scene applies");

        // Full frames until every chunk is kept: a frame tracks at most
        // `CANDIDATES` keys, so the larger scene takes more of them.
        let mut first = None;
        for _ in 0..8 {
            apply(&mut capture, DamageRegion::Full(FullReason::FirstFrame));
            capture
                .render_scene(&Scene::from_version(owner.current().clone()))
                .expect("the first frames render");
            if capture.recording_cache_work().0 == kept + 1 {
                first = Some(capture.counters());
                break;
            }
        }
        let first = first.expect("every chunk is kept within a few frames");
        // Full from here on: each recording the cell adds pushes one out.
        // The budget bounds every class, the frame's own targets included:
        // the first frames' bytes and the two retained images the frames
        // from the warm-up on keep, which no order evicts.
        let retained_images = 2 * u64::from(SIDE) * u64::from(SIDE) * 4;
        capture.set_memory_budget(first.memory.total() + retained_images);
        capture.mark_dirty(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0));
        capture
            .render_scene(&Scene::from_version(owner.current().clone()))
            .expect("the warm-up renders");
        let _ = capture.recording_cache_work();

        let frames: Vec<(u64, u64)> = (0..UPDATES)
            .map(|update| {
                let mut writer = owner.writer();
                let color = [Color::BLUE, Color::RED][update % 2];
                publish(&mut writer, cell, kept, color);
                owner.apply(SURFACE).expect("a recolour applies");
                // The cell is drawn on the frames that admit its new
                // version, the last of which keeps it and evicts.
                let damage = owner.patch_damage();
                let mut visits = 0;
                let mut evictions = 0;
                for _ in 0..DRAWS_TO_ADMIT {
                    apply(&mut capture, damage);
                    capture
                        .render_scene(&Scene::from_version(owner.current().clone()))
                        .expect("the update renders");
                    let counters = capture.counters();
                    assert_eq!(counters.chunks_recorded, 1, "only the cell records");
                    visits += capture.recording_cache_work().1;
                    evictions = counters.recording_cache_evictions;
                }
                (visits, evictions)
            })
            .collect();
        for &(visits, evictions) in &frames {
            assert!(evictions > 0, "the cache is over its budget: {frames:?}");
            assert!(
                visits < 64,
                "a frame touches a few entries of the cache, at {kept}: {frames:?}"
            );
        }
        work.push(frames);
    }
    assert_eq!(work[0], work[1], "the work is the same at both sizes");
}

/// A slot that draws another scene owner's version drops, in that frame, the
/// recordings of the owner it drew before: a tree that was unmounted does not
/// keep its recordings until the budget evicts them. A new version of the
/// same owner keeps the recordings of its unchanged chunks.
#[test]
fn a_slot_that_draws_another_owners_version_drops_the_first_owners_recordings() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // Each version is drawn on the frames that admit its chunks.
    let draw = |version: SceneVersion| {
        for _ in 0..DRAWS_TO_ADMIT {
            renderer
                .render_scene(&Scene::from_version(version.clone()), (SIDE, SIDE))
                .expect("the frame renders");
        }
        renderer.context().kept_recordings()
    };
    let first = Row::new([Color::RED; 4]);
    assert_eq!(draw(first.version()), Some(4), "the first owner's boxes");
    let mut second = Row::new([Color::BLUE; 4]);
    assert_eq!(
        draw(second.version()),
        Some(4),
        "the second owner's boxes, and none of the first's"
    );
    let _ = second.recolor(1, Color::GREEN);
    assert_eq!(
        draw(second.version()),
        Some(4),
        "recolouring one box evicts its old content version on admission"
    );
    renderer.detach_slot();
    assert_eq!(
        renderer.context().kept_recordings(),
        Some(0),
        "a detached slot's owner is drawn by no slot"
    );
    drop(first);
}

/// The capture, which owns its painter, plans its frames as a target that
/// owns one must: a frame of another scene owner's version drops the
/// recordings of the owner drawn before.
#[test]
fn a_renderer_frame_of_another_owners_version_drops_the_first_owners_recordings() {
    use flui_layer::FullReason;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    for (row, colors) in [("the first owner", Color::RED), ("the second", Color::BLUE)] {
        let owner = Row::new([colors; 4]);
        for _ in 0..DRAWS_TO_ADMIT {
            apply(&mut capture, DamageRegion::Full(FullReason::FirstFrame));
            capture
                .render_scene(&Scene::from_version(owner.version()))
                .expect("the frame renders");
        }
        assert_eq!(capture.recording_cache_work().0, 4, "{row}'s boxes alone");
    }
}

/// One chunk drawn under two clips, each cutting its text on another side,
/// is kept once and spliced under each: its recording holds every glyph of a text this short,
/// and each splice culls the ones outside its own scissor, which is the IR
/// and the pixels a frame that records the chunk twice builds (ADR-0306 §2).
///
/// Red-check: cull a captured chunk by the scissor it is entered under, and the
/// glyphs the first clip hides are missing under the second; cull nothing at the
/// splice, and the IR keeps them.
/// ```diff
/// src/painter.rs
/// -                Some(window) => window.cull(shown),
/// +                Some(_) => shown,
/// ```
/// ```diff
/// src/record/cache/splice.rs
/// -    if !leaves_out {
/// +    if true {
/// ```
#[test]
fn a_chunk_under_two_clips_draws_each_from_one_recording() {
    use flui_layer::{ClipRectLayer, EffectLayer, FullReason};
    use flui_painting::paint::Clip;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let chunk = chunk_of(&mut writer, 2, |canvas| {
        paint_text(canvas, "Clipped", Offset::new(2.0, 2.0));
    });
    let nodes = [writer.mint_node(), writer.mint_node()];
    let mut top = BoundaryContent::builder();
    // The text spans about 10 to 60 pixels across: the first clip keeps its
    // left part, the second its right part.
    for (index, (&node, clip)) in nodes
        .iter()
        .zip([
            Rect::from_xywh(0.0, 0.0, 30.0, 50.0),
            Rect::from_xywh(30.0, 50.0, 98.0, 78.0),
        ])
        .enumerate()
    {
        let mut content = BoundaryContent::builder();
        content.chunk(Arc::clone(&chunk));
        writer.push(SceneOp::Publish {
            node,
            content: Arc::new(content.finish()),
        });
        writer.push(SceneOp::Place {
            node,
            placement: Placement::try_new(Offset::new(8.0, 8.0 + 52.0 * index as f64))
                .expect("a finite offset"),
        });
        top.push_effect(
            EffectLayer::from(ClipRectLayer::new(clip, Clip::HardEdge)),
            RenderId::new(10 + index),
            0,
        );
        top.slot(node);
        top.pop_effect();
    }
    writer.push(SceneOp::Publish {
        node: root,
        content: Arc::new(top.finish()),
    });
    owner.apply(SURFACE).expect("the root applies");
    let version = owner.current().clone();

    let mut cached = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    cached.keep_recorded_ir();
    let mut recorded = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    recorded.keep_recorded_ir();
    draw_until_admitted(&mut cached, &version);
    full_frame(&mut cached, &version, FullReason::FirstFrame);
    assert_eq!(
        cached.recording_cache_work().0,
        1,
        "one recording serves both clips"
    );
    let spliced = full_frame(&mut cached, &version, FullReason::FirstFrame);
    let fresh = full_frame(&mut recorded, &version, FullReason::DamageOff);
    assert_eq!(
        (
            spliced.counters.chunks_recorded,
            spliced.counters.recording_cache_hits
        ),
        (0, 2),
        "the chunk is spliced under each clip"
    );
    assert!(
        spliced.ir == fresh.ir,
        "each splice culls as recording under its clip does ({} and {} bytes)",
        spliced.ir.len(),
        fresh.ir.len()
    );
    assert_eq!(pixels_differing(&spliced.pixels, &fresh.pixels), 0);
    let inked = |pixels: &[u8], rows: std::ops::Range<u32>, columns: std::ops::Range<u32>| {
        rows.flat_map(|y| columns.clone().map(move |x| (x, y)))
            .any(|(x, y)| px(pixels, x, y) != WHITE)
    };
    assert!(
        inked(&fresh.pixels, 8..30, 10..30) && inked(&fresh.pixels, 60..82, 30..70),
        "precondition: each clip shows a part of the text"
    );
}

/// What fills a chunk.
type Painting = fn(&mut Canvas);

/// Three hundred lines, each its number and `rest`.
fn numbered_lines(rest: &str) -> String {
    use std::fmt::Write;

    (0..300).fold(String::new(), |mut lines, line| {
        writeln!(lines, "{line}{rest}").expect("a string takes every line");
        lines
    })
}

/// Three hundred numbered lines, far taller than the target.
fn paint_long_text(canvas: &mut Canvas) {
    paint_text(canvas, &numbered_lines(" long"), Offset::ZERO);
}

/// [`paint_long_text`] in a colour under a shadow of another, so far to its right that the two do
/// not meet.
fn paint_long_shadowed_text(canvas: &mut Canvas) {
    use flui_painting::styling::Shadow;
    use flui_painting::typography::{TextSpan, TextStyle};

    let shadow = Shadow::new(Color::RED, Offset::new(60.0, 0.0), 0.0);
    let style = TextStyle::new()
        .with_font_size(14.0)
        .with_color(Color::BLUE);
    let text = TextSpan::styled(numbered_lines(""), style.with_shadow(shadow));
    paint_span(canvas, text, Offset::ZERO);
}

/// Texts of a line each, three targets apart, so that the ones beside the one that shows lie
/// wholly outside the window.
fn paint_scattered_texts(canvas: &mut Canvas) {
    for (index, word) in ["first", "second", "third"].into_iter().enumerate() {
        let down = 3.0 * f64::from(SIDE) * index as f64;
        paint_text(canvas, word, Offset::new(0.0, down));
    }
}

/// A text of a line under a shadow three targets below it, which alone lies outside the window.
fn paint_text_over_a_far_shadow(canvas: &mut Canvas) {
    use flui_painting::styling::Shadow;
    use flui_painting::typography::{TextSpan, TextStyle};

    let shadow = Shadow::new(Color::RED, Offset::new(0.0, 3.0 * f64::from(SIDE)), 0.0);
    let style = TextStyle::new()
        .with_font_size(14.0)
        .with_color(Color::BLUE);
    let text = TextSpan::styled("first", style.with_shadow(shadow));
    paint_span(canvas, text, Offset::ZERO);
}

/// What a chunk of [`publish_scrolled`] stands in.
#[derive(Clone, Copy)]
enum Within {
    Root,
    Clip(Rect<f64>),
    Opacity,
    /// In an opacity in a layer the filter of which this builds, for a target with that many rows above.
    Filter(fn(f64) -> flui_painting::paint::ImageFilter, f64),
}

/// A root that draws `chunk` once at each of `places`, moved down, one of `nodes` at each. The
/// first call mints the nodes.
fn publish_scrolled(
    owner: &mut SceneOwner,
    nodes: &mut Vec<SceneNodeId>,
    chunk: &Arc<Chunk>,
    places: &[(f64, Within)],
) -> SceneVersion {
    use flui_layer::{ClipRectLayer, EffectLayer, ImageFilterLayer, OpacityLayer};
    use flui_painting::paint::Clip;

    let mut writer = owner.writer();
    let root = writer.current().root();
    nodes.resize_with(places.len(), || writer.mint_node());
    let mut top = BoundaryContent::builder();
    for (index, (&node, &(down, within))) in nodes.iter().zip(places).enumerate() {
        let mut content = BoundaryContent::builder();
        content.chunk(Arc::clone(chunk));
        writer.push(SceneOp::Publish {
            node,
            content: Arc::new(content.finish()),
        });
        writer.push(SceneOp::Place {
            node,
            placement: Placement::try_new(Offset::new(4.0, down)).expect("a finite offset"),
        });
        let effect = match within {
            Within::Root => None,
            Within::Clip(clip) => Some(EffectLayer::from(ClipRectLayer::new(clip, Clip::HardEdge))),
            Within::Opacity => Some(EffectLayer::from(OpacityLayer::new(0.5))),
            Within::Filter(of, above) => Some(EffectLayer::from(ImageFilterLayer::new(of(above)))),
        };
        let is_within = effect.is_some();
        if let Some(effect) = effect {
            top.push_effect(effect, RenderId::new(10 + index), 0);
        }
        let is_filtered = matches!(within, Within::Filter(..));
        if is_filtered {
            let opacity = EffectLayer::from(OpacityLayer::new(0.5));
            top.push_effect(opacity, RenderId::new(20 + index), 0);
        }
        top.slot(node);
        if is_filtered {
            top.pop_effect();
        }
        if is_within {
            top.pop_effect();
        }
    }
    writer.push(SceneOp::Publish {
        node: root,
        content: Arc::new(top.finish()),
    });
    owner.apply(SURFACE).expect("the root applies");
    owner.current().clone()
}

/// A text far taller than the target is kept over what shows of it and a margin (ADR-0562):
/// scrolled within the margin it is replayed, scrolled past it it is recorded again once, and on
/// every frame its draws and pixels are those of a frame that records it in place. What is recorded
/// for the cache is a few times what shows, however long the text, in a layer too.
///
/// Red-check: let `ChunkRecording::shows` always answer `true`, and the text ends
/// where the window does.
/// ```diff
/// src/record/cache/capture.rs
/// -        shown.is_some_and(|shown| shown.is_empty() || window.intersection(shown) == shown)
/// +        let _ = (window, shown);
/// +        true
/// ```
#[test]
fn a_long_text_is_kept_where_it_shows() {
    use flui_layer::FullReason;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // The clip shows the rows 10 to 110 of a target of 128, whose margin is 64: the window reaches
    // from 64 rows above the target to 64 below it.
    let clip = Within::Clip(Rect::from_xywh(0.0, 10.0, 128.0, 100.0));
    let blur = Within::Filter(blurred, 0.0);
    let steps = [
        ("captured", -1000.0, clip, (1, 0)),
        ("in place", -1000.0, clip, (0, 1)),
        ("down within the margin", -1082.0, clip, (0, 1)),
        ("up within the margin", -926.0, clip, (0, 1)),
        ("a row past it", -925.0, clip, (1, 0)),
        ("in place again", -925.0, clip, (0, 1)),
        ("within the new margin", -1007.0, clip, (0, 1)),
        ("past the new margin", -1008.0, clip, (1, 0)),
        ("far away", -3000.0, clip, (1, 0)),
        ("under no clip", -3000.0, Within::Root, (0, 1)),
        (
            "past the margin under no clip",
            -2900.0,
            Within::Root,
            (1, 0),
        ),
        ("in a layer", -2900.0, Within::Opacity, (0, 1)),
        (
            "past the margin in a layer",
            -2800.0,
            Within::Opacity,
            (1, 0),
        ),
        ("in a layer in place", -2800.0, Within::Opacity, (0, 1)),
        ("in a blur", -2800.0, blur, (0, 1)),
        ("past the margin in a blur", -2700.0, blur, (1, 0)),
        ("far away under a clip", -200.0, clip, (1, 0)),
    ];
    let paintings: [(&str, Painting); 2] = [
        ("a text", paint_long_text),
        ("a text and its shadow", paint_long_shadowed_text),
    ];
    for (painting, paint) in paintings {
        let mut owner = SceneOwner::new();
        let chunk = chunk_of(&mut owner.writer(), 2, paint);
        let mut nodes = Vec::new();
        let mut cached = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        cached.keep_recorded_ir();
        let mut recorded = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        recorded.keep_recorded_ir();
        let first = publish_scrolled(&mut owner, &mut nodes, &chunk, &[(-1000.0, clip)]);
        draw_until_admitted(&mut cached, &first);
        for (row, down, within, counts) in steps {
            let version = publish_scrolled(&mut owner, &mut nodes, &chunk, &[(down, within)]);
            let kept = full_frame(&mut cached, &version, FullReason::FirstFrame);
            let fresh = full_frame(&mut recorded, &version, FullReason::DamageOff);
            let made = &kept.counters;
            assert_eq!(
                (made.chunks_recorded, made.recording_cache_hits),
                counts,
                "{painting}, {row}: recorded and replayed"
            );
            if counts == (0, 1) {
                assert!(
                    kept.ir == fresh.ir,
                    "{painting}, {row}: the draws of a fresh recording"
                );
            } else {
                assert!(
                    kept.ir.len() < 4 * fresh.ir.len(),
                    "{painting}, {row}: {} bytes are recorded where {} show",
                    kept.ir.len(),
                    fresh.ir.len()
                );
            }
            assert_eq!(
                pixels_differing(&kept.pixels, &fresh.pixels),
                0,
                "{painting}, {row}"
            );
            assert!(shows_ink(&fresh), "{painting}, {row}: precondition");
        }
    }
}

/// A blur that reads eight rows and more past what shows of it.
fn blurred(_: f64) -> flui_painting::paint::ImageFilter {
    use flui_painting::paint::{FilterLength, ImageFilter};

    ImageFilter::blur(FilterLength::new(4.0))
}

/// What shows of a long text in a layer is what shows of it in the middle of a target three times as
/// tall, which records lines a target's height further out: none a filter reads is left out, and a
/// blur that carries the edges of its input on, or a program, finds them where the whole text has them. The lines past
/// those are not recorded.
///
/// Red-check: take a layer under a filter to read no more than the layer around it, and the lines a
/// blur spreads into the target are missing.
/// ```diff
/// src/painter/layer.rs
/// -        let reads = (image_filter.as_ref()).map_or(around, |filter| filter.reads(around?));
/// +        let reads = around;
/// ```
#[test]
fn a_long_text_in_a_layer_shows_what_its_filter_reads() {
    use flui_foundation::geometry::Point;
    use flui_layer::FullReason;
    use flui_painting::paint::{FilterLength, FragmentProgram, ImageFilter, TileMode};

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let shrunk = |above: f64| {
        let middle = Point::new(64.0, above + 64.0);
        ImageFilter::try_magnify(middle, 0.5).expect("a finite scale")
    };
    let grown = |_: f64| ImageFilter::dilate(FilterLength::new(3.0));
    let thinned = |_: f64| ImageFilter::erode(FilterLength::new(0.5));
    let smeared = |_: f64| {
        let sigma = FilterLength::new(12.0);
        ImageFilter::blur_with_tile_mode(sigma, sigma, TileMode::Clamp)
    };
    let shrunk_blur = |above: f64| {
        let middle = Point::new(64.0, above + 64.0);
        let shrunk = ImageFilter::try_magnify(middle, 0.5).expect("a finite scale");
        ImageFilter::Compose(vec![ImageFilter::blur(FilterLength::new(4.0)), shrunk])
    };
    // Its colour says where in the whole text a pixel lies.
    let placed = |_: f64| {
        let body = "fn flui_fragment(at: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(uv.x, fract(uv.y * 16.0), 0.0, 1.0);
        }";
        let program = FragmentProgram::try_new("placed", body, 0).expect("a valid program");
        ImageFilter::try_program(program.shader(), 0.0, 0.0).expect("no reach")
    };
    type Filter = fn(f64) -> ImageFilter;
    let layers: [(&str, Option<Filter>, bool); 8] = [
        ("an opacity", None, true),
        ("a blur", Some(blurred), true),
        ("a dilation", Some(grown), true),
        ("an erosion", Some(thinned), true),
        ("a transform", Some(shrunk), true),
        ("a blur under a transform", Some(shrunk_blur), true),
        ("a blur of its edges", Some(smeared), false),
        ("a program", Some(placed), false),
    ];
    for (layer, filter, leaves_out) in layers {
        // At the top the lines that show are narrower than the widest of the text.
        for down in [0.0, -1000.0] {
            let draw = |above: u32, height: u32| {
                let above = f64::from(above);
                let mut owner = SceneOwner::new();
                let chunk = chunk_of(&mut owner.writer(), 2, paint_long_text);
                let within = filter.map_or(Within::Opacity, |of| Within::Filter(of, above));
                let places = [(down + above, within)];
                let version = publish_scrolled(&mut owner, &mut Vec::new(), &chunk, &places);
                let mut capture = renderer.retained_capture((SIDE, height)).expect("capture");
                capture.keep_recorded_ir();
                full_frame(&mut capture, &version, FullReason::DamageOff)
            };
            let shown = draw(0, SIDE);
            let taller = draw(SIDE, 3 * SIDE);
            let target = shown.pixels.len();
            let middle = &taller.pixels[target..2 * target];
            assert!(shows_ink(&shown), "{layer} at {down}: precondition");
            // The frame of a blur is as wide as the lines recorded, and its passes round by it. Letters that an
            // edge of the target cuts are read a little off their texels by WARP, 6 levels.
            let is_software = renderer.adapter_info().device_type == wgpu::DeviceType::Cpu;
            let most = if is_software { 6 } else { 1 };
            let furthest = (shown.pixels.iter().zip(middle))
                .map(|(a, b)| a.abs_diff(*b))
                .max();
            assert!(
                furthest <= Some(most),
                "{layer} at {down}: {furthest:?} levels apart"
            );
            assert_eq!(
                shown.ir.len() * 5 < taller.ir.len() * 4,
                leaves_out,
                "{layer} at {down}: {} bytes are recorded, and {} in the taller target",
                shown.ir.len(),
                taller.ir.len()
            );
        }
    }
}

/// A letter, and two touching ones below the target, in the margin of a window.
fn paint_letters_that_touch_below(canvas: &mut Canvas) {
    paint_text(canvas, "a", Offset::new(0.0, 20.0));
    for x in [0.0, 1.0] {
        paint_text(canvas, "b", Offset::new(x, f64::from(SIDE) + 20.0));
    }
}

/// A faded text whose letters lie apart where it shows takes no target, in the frame that captures
/// it with the margin of its window as in the ones that replay it: letters that touch in the margin
/// show nowhere.
///
/// Red-check: hold the letters of the margin against each other, and the frame that captures them
/// takes a target the next one does not.
/// ```diff
/// src/painter/opacity_elision.rs
/// -    (letters.iter()).filter(move |&letter| !outside_scissor(letter, reads))
/// +    (letters.iter()).filter(move |_| reads.is_some() || reads.is_none())
/// ```
#[test]
fn a_faded_text_is_drawn_by_one_route_while_it_is_captured() {
    use flui_layer::FullReason;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut owner = SceneOwner::new();
    let chunk = chunk_of(&mut owner.writer(), 2, paint_letters_that_touch_below);
    let places = [(0.0, Within::Opacity)];
    let version = publish_scrolled(&mut owner, &mut Vec::new(), &chunk, &places);
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    capture.keep_recorded_ir();
    let frames: Vec<FrameReadback> = (0..DRAWS_TO_ADMIT + 2)
        .map(|_| full_frame(&mut capture, &version, FullReason::FirstFrame))
        .collect();
    assert!(
        (frames.iter()).any(|frame| frame.counters.recording_cache_hits == 1),
        "precondition: the text is kept"
    );
    for (at, frame) in frames.iter().enumerate() {
        let takes_a_target = frame.ir.windows(6).any(|bytes| bytes == b"<item>");
        assert!(!takes_a_target, "frame {at}");
        assert_eq!(pixels_differing(&frame.pixels, &frames[0].pixels), 0);
    }
}

/// Whether a pixel of the middle rows of `frame` is drawn on.
fn shows_ink(frame: &FrameReadback) -> bool {
    (10..110).any(|y| (0..SIDE).any(|x| px(&frame.pixels, x, y) != WHITE))
}

/// A chunk of several texts kept while one of them shows draws another once it scrolls into view:
/// a text, or a shadow, the window holds none of is left out as one it cuts is.
///
/// Red-check: answer `Whole` for a paragraph the cull rect misses, and only the
/// first text ever shows.
/// ```diff
/// src/record/batches/text.rs
///          let Some((drawn, runs)) = visible_text.runs(paragraph) else {
/// -            return ParagraphDrawn::Part;
/// +            return ParagraphDrawn::Whole;
/// ```
#[test]
fn a_text_outside_the_window_shows_once_scrolled_to() {
    use flui_layer::FullReason;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let paintings: [(&str, Painting, &[f64]); 2] = [
        ("texts", paint_scattered_texts, &[0.0, 1.0, 2.0, 0.0]),
        ("a shadow", paint_text_over_a_far_shadow, &[0.0, 1.0, 0.0]),
    ];
    let clip = Within::Clip(Rect::from_xywh(0.0, 10.0, 128.0, 100.0));
    for (painting, paint, shown) in paintings {
        let mut owner = SceneOwner::new();
        let chunk = chunk_of(&mut owner.writer(), 2, paint);
        let mut nodes = Vec::new();
        let mut cached = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        cached.keep_recorded_ir();
        let mut recorded = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        recorded.keep_recorded_ir();
        let first = publish_scrolled(&mut owner, &mut nodes, &chunk, &[(40.0, clip)]);
        draw_until_admitted(&mut cached, &first);
        full_frame(&mut cached, &first, FullReason::FirstFrame);
        for text in shown {
            let down = 40.0 - 3.0 * f64::from(SIDE) * text;
            let version = publish_scrolled(&mut owner, &mut nodes, &chunk, &[(down, clip)]);
            let kept = full_frame(&mut cached, &version, FullReason::FirstFrame);
            let fresh = full_frame(&mut recorded, &version, FullReason::DamageOff);
            assert!(shows_ink(&fresh), "{painting}: precondition: {text} shows");
            let differing = pixels_differing(&kept.pixels, &fresh.pixels);
            assert_eq!(differing, 0, "{painting}: the one at {text}");
        }
    }
}

/// A long text drawn at two places of one frame, further apart than its window, is kept for the
/// first and recorded for the second: neither draw pushes the other's recording out, so no frame
/// captures it again.
///
/// Red-check: never say that this frame drew the recording already, and each
/// frame captures the chunk again.
/// ```diff
/// src/record/cache.rs
/// -                drawn: entry.last_rastered == frame,
/// +                drawn: false,
/// ```
#[test]
fn a_long_text_at_two_places_keeps_one_recording() {
    use flui_layer::FullReason;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut owner = SceneOwner::new();
    let chunk = chunk_of(&mut owner.writer(), 2, paint_long_text);
    let mut nodes = Vec::new();
    let half = |top: f64| Within::Clip(Rect::from_xywh(0.0, top, 128.0, 60.0));
    let places = [(-400.0, half(0.0)), (-2400.0, half(64.0))];
    let version = publish_scrolled(&mut owner, &mut nodes, &chunk, &places);
    let mut cached = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    cached.keep_recorded_ir();
    let mut recorded = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    recorded.keep_recorded_ir();
    draw_until_admitted(&mut cached, &version);
    full_frame(&mut cached, &version, FullReason::FirstFrame);
    let fresh = full_frame(&mut recorded, &version, FullReason::DamageOff);
    for _ in 0..3 {
        let kept = full_frame(&mut cached, &version, FullReason::FirstFrame);
        let made = &kept.counters;
        assert_eq!((made.chunks_recorded, made.recording_cache_hits), (1, 1));
        assert_eq!(made.recording_cache_evictions, 0, "the recording stays");
        assert_eq!(pixels_differing(&kept.pixels, &fresh.pixels), 0);
    }
}

/// A draw of each kind that names its clip, its stops or its triangles by an
/// index: shapes, gradients over a box and over a path, text in a gradient, a
/// shadow and an image of a texture of its own.
fn paint_each_kind(canvas: &mut Canvas) {
    use flui_foundation::geometry::RRect;
    use flui_painting::paint::{Image, Shader, TileMode};

    let fill = Paint::fill(Color::GREEN);
    let at = |x: f64, y: f64| Rect::from_xywh(x, y, 14.0, 10.0);
    canvas.draw_rect(at(1.0, 1.0), &fill);
    canvas.draw_rrect(RRect::from_rect_elliptical(at(17.0, 1.0), 6.0, 3.0), &fill);
    canvas.draw_oval(Rect::from_xywh(33.0, 1.0, 10.0, 10.0), &fill);
    canvas.draw_arc(at(49.0, 1.0), 0.3, 2.0, true, &fill);
    paint_shadow(canvas, at(65.0, 1.0));

    let ramp = [Color::RED, Color::BLUE];
    let over = |shader: Shader| Paint::fill(Color::WHITE).with_shader(shader);
    let (radial, sweep) = (Offset::new(24.0, 20.0), Offset::new(40.0, 20.0));
    paint_gradient(canvas, at(1.0, 15.0), ramp);
    canvas.draw_rect(
        at(17.0, 15.0),
        &over(Shader::radial_gradient(
            radial,
            8.0,
            ramp,
            TileMode::Clamp,
            None,
            None,
        )),
    );
    canvas.draw_rect(
        at(33.0, 15.0),
        &over(Shader::sweep_gradient(
            sweep,
            ramp,
            TileMode::Clamp,
            0.0,
            6.0,
        )),
    );
    paint_gradient_triangle(canvas, Offset::new(49.0, 15.0));
    paint_gradient_text(canvas, "cd", Offset::new(1.0, 40.0));

    let texels = GREEN.repeat(600 * 600);
    let image = Image::from_rgba8(600, 600, texels);
    canvas.draw_image(image, at(1.0, 60.0), None);
}

/// A gradient over a path and one over a box, which leave stops and triangles
/// before what follows them.
fn paint_gradients(canvas: &mut Canvas) {
    paint_gradient_triangle(canvas, Offset::new(80.0, 80.0));
    let below = Rect::from_xywh(60.0, 60.0, 40.0, 8.0);
    paint_gradient(canvas, below, [Color::GREEN, Color::BLACK]);
}

/// A chunk that begins with a shape of the kind the chunk before it ended with, both kept as
/// meshes, and goes on with triangles of its own draws the shape too where it is replayed after
/// something else.
///
/// Red-check: let `splice_runs` ask the tessellated batches for the first batch
/// first, and the shape is in no run and is not drawn.
/// ```diff
/// src/record/cache/splice/runs.rs
/// -        if mesh_grew || !tess.lead(self, at, &mut first) {
/// +        if !tess.lead(self, at, &mut first) {
/// ```
#[test]
fn a_kept_shape_that_joined_the_chunk_before_is_drawn_after_another() {
    use flui_foundation::geometry::Point;
    use flui_layer::FullReason;
    use flui_painting::paint::Path;

    /// Corners enough for a mesh of its own, once it is drawn a second time.
    fn shape(canvas: &mut Canvas, x: f64) {
        let mut path = Path::new();
        path.move_to(Point::new(10.0, 0.0));
        for corner in 1..300 {
            let angle = std::f64::consts::TAU * f64::from(corner) / 300.0;
            path.line_to(Point::new(10.0 * angle.cos(), 10.0 * angle.sin()));
        }
        path.close();
        canvas.save();
        canvas.translate(x, 60.0);
        canvas.draw_path(&path, &Paint::fill(Color::RED).with_shared_edges(true));
        canvas.restore();
    }

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut owner = SceneOwner::new();
    let (first, kept) = {
        let mut writer = owner.writer();
        let first = chunk_of(&mut writer, 2, |canvas| shape(canvas, 20.0));
        let kept = chunk_of(&mut writer, 3, |canvas| {
            shape(canvas, 60.0);
            paint_triangle(canvas, Offset::new(80.0, 50.0));
        });
        (first, kept)
    };
    let one = publish_root(&mut owner, &[first, Arc::clone(&kept)], None);
    let second = chunk_of(&mut owner.writer(), 2, |canvas| {
        canvas.draw_rect(
            Rect::from_xywh(10.0, 10.0, 20.0, 10.0),
            &Paint::fill(Color::BLUE),
        );
    });
    let two = publish_root(&mut owner, &[second, kept], None);

    let mut cached = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    cached.keep_recorded_ir();
    draw_until_admitted(&mut cached, &one);
    full_frame(&mut cached, &one, FullReason::FirstFrame);
    let replayed = full_frame(&mut cached, &two, FullReason::FirstFrame);
    assert_eq!(replayed.counters.recording_cache_hits, 1);
    let mut fresh = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    fresh.keep_recorded_ir();
    let recorded = full_frame(&mut fresh, &two, FullReason::FirstFrame);
    assert_eq!(pixels_differing(&replayed.pixels, &recorded.pixels), 0);
}
