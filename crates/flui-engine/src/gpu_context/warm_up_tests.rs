//! The pipelines a context builds ahead of its frames, and the count of the
//! ones a frame builds itself (ADR-0419).
//!
//! Each test draws offscreen slots of one context and reads
//! `RasterCounters::pipeline_builds` from the frame's report. An offscreen
//! slot orders only its format's first set, so a test that wants a window's
//! warm-up asks for it with `GpuContext::warm_every_key`.

use flui_foundation::geometry::{Offset, Point, RRect, Rect};
use flui_layer::{DamageRegion, FullReason, Scene, SceneBuilder};
use flui_painting::{
    Canvas,
    paint::{Clip, ClipOp, FragmentProgram, Image, ImageShader, Paint, Path, Shader, TileMode},
    scene3d::{Card3d, CardScene3d},
    styling::Color,
};

use super::GpuContext;
use super::tests::{context_or_skip, drawn_frame};
use crate::executor::{RasterBackend, SlotId, SlotMint};
use crate::pipelines::variants::PORTER_DUFF_MODES;

const SIDE: u32 = 96;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

fn full() -> DamageRegion {
    DamageRegion::Full(FullReason::FirstFrame)
}

/// A program an application compiles ahead of the frame that draws it.
fn program() -> FragmentProgram {
    FragmentProgram::try_new(
        "compiled_ahead",
        "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(0.0, 0.5, 0.0, 1.0);
        }",
        0,
    )
    .expect("a constant colour is a valid fragment program")
}

fn picture(draw: impl FnOnce(&mut Canvas)) -> Scene {
    let mut canvas = Canvas::new();
    draw(&mut canvas);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// One square, which the set a first frame draws with holds.
fn plain_scene() -> Scene {
    picture(|canvas| {
        canvas.draw_rect(
            Rect::from_xywh(4.0, 4.0, 8.0, 8.0),
            &Paint::fill(Color::RED),
        );
    })
}

/// A square under an anti-aliased rounded clip: the clip mask's pipeline for
/// curved geometry.
fn clipped_scene() -> Scene {
    picture(|canvas| {
        canvas.save();
        canvas.clip_rrect_with(
            RRect::from_rect_circular(Rect::from_xywh(8.0, 8.0, 48.0, 48.0), 12.0),
            ClipOp::Intersect,
            Clip::AntiAlias,
        );
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            &Paint::fill(Color::RED),
        );
        canvas.restore();
    })
}

/// Two intersecting cards: the 3D pipelines.
fn card_scene() -> Scene {
    let card = |color: Color, turn: f64| {
        let mut canvas = Canvas::new();
        canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 32.0, 32.0), &Paint::fill(color));
        Card3d::try_from_picture(
            std::sync::Arc::new(canvas.finish()),
            32.0,
            32.0,
            flui_foundation::geometry::Matrix4::rotation_y(turn.to_radians()),
        )
        .expect("a card of a positive size")
    };
    picture(|canvas| {
        canvas.draw_card_scene3d(
            Rect::from_xywh(0.0, 0.0, 48.0, 48.0),
            CardScene3d::new()
                .with_perspective_distance(220.0)
                .with_card(card(Color::RED, 38.0))
                .with_card(card(Color::BLUE, -38.0)),
        );
    })
}

fn gradients() -> [Shader; 3] {
    let colors = vec![Color::RED, Color::BLUE];
    let stops = Some(vec![0.0, 1.0]);
    [
        Shader::LinearGradient {
            from: Offset::new(0.0, 0.0),
            to: Offset::new(16.0, 0.0),
            colors: colors.clone(),
            stops: stops.clone(),
            tile_mode: TileMode::Clamp,
        },
        Shader::RadialGradient {
            center: Offset::new(8.0, 8.0),
            radius: 16.0,
            colors: colors.clone(),
            stops: stops.clone(),
            tile_mode: TileMode::Clamp,
            focal: None,
            focal_radius: None,
        },
        Shader::SweepGradient {
            center: Offset::new(8.0, 8.0),
            colors,
            stops,
            tile_mode: TileMode::Clamp,
            start_angle: 0.0,
            end_angle: f64::from(std::f32::consts::TAU),
        },
    ]
}

/// A scene that draws through every cache a pipeline set fills on first
/// use: under each fixed-function blend mode a mesh, an anti-aliased path,
/// the three gradients, a decoded image and an image shader over a quad and
/// over a mesh; the three kinds of clip mask; a 3D card scene; and `program`.
fn every_cache_scene(program: &FragmentProgram) -> Scene {
    let image = Image::from_rgba8(4, 4, vec![255; 4 * 4 * 4]);
    let triangle = || {
        vec![
            Point::new(2.0, 2.0),
            Point::new(14.0, 2.0),
            Point::new(8.0, 14.0),
        ]
    };
    let mut path = Path::new();
    path.move_to(Point::new(2.0, 2.0));
    path.line_to(Point::new(14.0, 3.0));
    path.line_to(Point::new(7.0, 14.0));
    path.close();
    let mut builder = SceneBuilder::new();
    let mut canvas = Canvas::new();
    for mode in PORTER_DUFF_MODES {
        let fill = Paint::fill(Color::rgba(255, 0, 0, 128)).with_blend_mode(mode);
        canvas.draw_vertices(triangle(), None, None, vec![0, 1, 2], &fill);
        canvas.draw_path(&path, &fill);
        canvas.draw_rect(Rect::from_xywh(0.25, 0.25, 12.5, 12.5), &fill);
        for gradient in gradients() {
            canvas.draw_rect(
                Rect::from_xywh(0.25, 0.25, 12.5, 12.5),
                &fill.clone().with_shader(gradient),
            );
        }
        canvas.draw_image(
            image.clone(),
            Rect::from_xywh(0.25, 0.25, 12.5, 12.5),
            Some(&fill),
        );
        let shader = || {
            Shader::image(ImageShader::from_image(
                image.clone(),
                TileMode::Repeat,
                TileMode::Repeat,
            ))
        };
        canvas.draw_rect(
            Rect::from_xywh(0.25, 0.25, 12.5, 12.5),
            &fill.clone().with_shader(shader()),
        );
        canvas.draw_vertices(
            triangle(),
            None,
            Some(triangle()),
            vec![0, 1, 2],
            &fill.clone().with_shader(shader()),
        );
    }
    let clips: [fn(&mut Canvas); 3] = [
        |canvas| {
            canvas.clip_rect_with(
                Rect::from_xywh(8.5, 8.5, 40.0, 40.0),
                ClipOp::Intersect,
                Clip::AntiAlias,
            );
        },
        |canvas| {
            canvas.clip_rrect_with(
                RRect::from_rect_circular(Rect::from_xywh(8.0, 8.0, 48.0, 48.0), 12.0),
                ClipOp::Intersect,
                Clip::AntiAlias,
            );
        },
        |canvas| {
            let mut clip = Path::new();
            clip.move_to(Point::new(4.0, 4.0));
            clip.line_to(Point::new(60.0, 10.0));
            clip.line_to(Point::new(30.0, 60.0));
            clip.close();
            canvas.clip_path(&clip);
        },
    ];
    for clip in clips {
        canvas.save();
        clip(&mut canvas);
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            &Paint::fill(Color::RED),
        );
        canvas.restore();
    }
    canvas.draw_rect(
        Rect::from_xywh(64.0, 64.0, 16.0, 16.0),
        &Paint::fill(Color::WHITE).with_shader(Shader::fragment(program.shader())),
    );
    builder.add_picture(canvas.finish());
    builder.build()
}

/// A context with one offscreen slot of [`FORMAT`], or `None` without a GPU.
fn context_and_slot() -> Option<(GpuContext, SlotId, SlotMint)> {
    let mut context = context_or_skip()?;
    let mut mint = SlotMint::default();
    let slot = mint.mint().expect("a slot id");
    context
        .attach_offscreen(slot, (SIDE, SIDE), FORMAT)
        .expect("the slot attaches");
    Some((context, slot, mint))
}

fn builds_of(context: &mut GpuContext, slot: SlotId, scene: &Scene) -> u32 {
    context
        .render(slot, drawn_frame(), scene, full())
        .expect("the slot draws");
    context.slot_counters(slot).pipeline_builds
}

/// Once a format's whole key space is warmed, the first frame that draws
/// through every cache of the set builds no pipeline: clips, gradients,
/// every blend mode, 3D and a precompiled program are all ahead of it.
///
/// Red-check: order `WarmupScope::FirstFrame` in `warm_every_key` and the
/// frame builds the pipelines itself, as the unwarmed context below does;
/// drop a variant from `PipelineSet::deferred` and the frame builds that one.
#[test]
fn a_warmed_formats_first_frame_through_every_cache_builds_no_pipeline() {
    let Some((mut warmed, slot, _mint)) = context_and_slot() else {
        return;
    };
    let program = program();
    warmed.warm_every_key(FORMAT);
    warmed
        .precompile_fragment_program(&program)
        .expect("the program compiles");
    assert_eq!(
        builds_of(&mut warmed, slot, &every_cache_scene(&program)),
        0,
        "every pipeline the frame drew with was built ahead of it"
    );
    assert_eq!(
        builds_of(&mut warmed, slot, &card_scene()),
        0,
        "the 3D pipelines were built ahead of the frame"
    );

    // The same frames on a context that warmed only the first set build
    // what they draw with, so the scene does reach the caches.
    let (mut cold, slot, _mint) =
        context_and_slot().expect("the adapter that made the first context makes a second");
    let unwarmed = builds_of(&mut cold, slot, &every_cache_scene(&program));
    assert!(
        unwarmed >= 40,
        "an unwarmed frame of the scene builds its pipelines: {unwarmed}"
    );
}

/// A frame that builds a clip mask's pipeline or a 3D scene's pipelines
/// reports them: no site creates a pipeline outside the count.
///
/// Red-check: hand `ClipMaskPipeline::prepare` or `Scene3dPipelines::try_new`
/// a `PipelineDevice::ahead` in place of `PipelineSet::frame_device` and the
/// frame reports none.
#[test]
fn a_frame_reports_the_clip_mask_and_3d_pipelines_it_builds() {
    let Some((mut context, slot, _mint)) = context_and_slot() else {
        return;
    };
    assert_eq!(
        builds_of(&mut context, slot, &plain_scene()),
        0,
        "the first set was built ahead of the frame"
    );
    let clip = builds_of(&mut context, slot, &clipped_scene());
    assert!(
        clip >= 1,
        "the frame built the clip mask's pipeline: {clip}"
    );
    assert_eq!(
        builds_of(&mut context, slot, &clipped_scene()),
        0,
        "and the next frame of it builds none"
    );
    let cards = builds_of(&mut context, slot, &card_scene());
    assert!(cards >= 5, "the frame built the 3D pipelines: {cards}");
}

/// A second format's set is ordered at the attach that names it and built by
/// the worker: the first frame of the format waits for it and builds none.
///
/// Red-check: return from `GpuContext::warm_pipelines` when the context
/// holds a library and the frame builds the second format's set itself.
#[test]
fn a_second_formats_set_is_built_ahead_of_its_first_frame() {
    let Some((mut context, rgba, mut mint)) = context_and_slot() else {
        return;
    };
    assert_eq!(builds_of(&mut context, rgba, &plain_scene()), 0);
    let bgra = mint.mint().expect("a slot id");
    context
        .attach_offscreen(bgra, (SIDE, SIDE), wgpu::TextureFormat::Bgra8Unorm)
        .expect("the second slot attaches");
    assert!(
        context.is_warming_up(),
        "the attach orders the second format's set"
    );
    assert_eq!(
        builds_of(&mut context, bgra, &plain_scene()),
        0,
        "the frame took the worker's set"
    );
    assert!(!context.is_warming_up(), "the frame took it");
}

/// A library no warm-up built is the frame's own work, and the frame
/// reports every pipeline of it.
///
/// Red-check: build the library in `GpuContext::take_painter` through
/// `PipelineDevice::ahead` and the frame reports none.
#[test]
fn a_frame_that_builds_its_own_library_reports_every_pipeline_of_it() {
    let Some((mut context, slot, _mint)) = context_and_slot() else {
        return;
    };
    // The worker's library goes with the worker.
    context.join_warmup();
    let built = builds_of(&mut context, slot, &plain_scene());
    assert!(
        built >= 20,
        "the frame reports the set and the mipmap downsampler it built: {built}"
    );
    assert_eq!(builds_of(&mut context, slot, &plain_scene()), 0);
}

/// The worker saves the pipeline cache again when it runs out of work, so
/// the stored cache holds what it built after a format's first set.
///
/// Red-check: drop the save the worker makes before it waits for its next
/// order and the value written over the first save stays.
#[test]
fn the_worker_saves_the_pipeline_cache_again_once_the_key_space_is_built() {
    use crate::pipelines::store::{PIPELINE_CACHE, decode};

    const OVERWRITTEN: &[u8] = b"written over the first save";
    let storage = flui_platform::testing::MemoryStorage::new();
    let Some((mut context, key)) = super::tests::cached_context_or_skip(&storage) else {
        return;
    };
    context.warm_pipelines(FORMAT, crate::pipelines::WarmupScope::FirstFrame);
    context.finish_warmup();
    assert!(
        storage.contents(&PIPELINE_CACHE).is_some(),
        "the first set's save"
    );
    storage.put(&PIPELINE_CACHE, OVERWRITTEN);

    context.warm_every_key(FORMAT);
    let stored = storage
        .contents(&PIPELINE_CACHE)
        .expect("the storage keeps a value");
    assert_ne!(stored, OVERWRITTEN, "the worker saved again");
    decode(&key, &stored)
        .expect("the stored value is an envelope for this adapter")
        .expect("the envelope holds the cache's data");
}
