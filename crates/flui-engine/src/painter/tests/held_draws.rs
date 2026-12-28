//! A draw that its clip holds whole asks nothing of it, and looks as one that asks.

use super::{
    clip_frames::Stage,
    external_texture::{external_descriptor, external_pixels},
    *,
};
use crate::{
    record::command_ir::DrawItem,
    resources::external_textures::{ExternalAlpha, ExternalSampling},
    tests::support::{Numbers, renderer_or_skip, shaped_paragraph},
};
use flui_foundation::geometry::{Offset, Point, RRect, RSuperellipse, Radius};
use flui_layer::{DamageRegion, FullReason, SceneBuilder};
use flui_painting::{
    BlurSigma, BoxShadowSide, Canvas, FontCollection, ShapedParagraph,
    paint::{
        BlendMode, Clip, FilterQuality, FragmentProgram, Image, ImageShader, Paint, Path, Shader,
        TextureId, TileMode,
    },
    styling::{Color, LinearGradient},
    typography::{TextSpan, TextStyle},
};

const SIZE: (u32, u32) = (160, 120);

const TEXTURE: TextureId = TextureId::new(7);

/// The most a channel of one frame is away from the other's, and the `x` and `y` of its pixel.
fn farthest(one: &[u8], other: &[u8]) -> (u8, usize, usize) {
    let width = SIZE.0 as usize;
    let away = one.iter().zip(other).enumerate();
    away.map(|(at, (a, b))| (a.abs_diff(*b), at / 4 % width, at / 4 / width))
        .max()
        .expect("a frame has pixels")
}

/// What the draws of an image, of a program and of a text show.
struct Contents {
    image: Image,
    program: FragmentProgram,
    line: Arc<ShapedParagraph>,
    graded: Arc<ShapedParagraph>,
}

impl Contents {
    /// What is shown on `stage`, whose painter knows [`TEXTURE`] from here on.
    fn new(stage: &mut Stage) -> Self {
        let (device, queue) = test_device_and_queue();
        let texels = [200, 90, 10, 255, 10, 60, 220, 255];
        let texture = external_pixels(&device, &queue, 2, &texels);
        stage
            .frame(|painter| {
                let read = external_descriptor(ExternalAlpha::Straight, ExternalSampling::Linear);
                let registry = painter.external_texture_registry_mut();
                registry
                    .register(TEXTURE, texture, read)
                    .expect("a texture");
            })
            .expect("an empty frame renders");
        let line = |style: TextStyle| {
            let span = TextSpan::styled("Held", style.with_font_size(15.0));
            shaped_paragraph(&FontCollection::new(), span)
        };
        let across = LinearGradient::horizontal([Color::RED, Color::BLUE]);
        let shade = "fn flui_fragment(fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { \
                     return vec4<f32>(uv * 0.6, 0.3, 0.6); }";
        Self {
            image: Image::from_rgba8(4, 4, [200, 90, 10, 255, 10, 60, 220, 128].repeat(8)),
            program: FragmentProgram::try_new("held", shade, 0).expect("a valid program"),
            line: line(TextStyle::new()),
            graded: line(TextStyle::new().with_gradient(across)),
        }
    }
}

/// How many kinds of draws are drawn at random.
const KINDS: u32 = 21;
/// The kind whose coverage is kept apart from its colour, at four samples a pixel.
const KEPT_APART: u32 = KINDS;

/// One draw at random of any kind, within the frame or across its clip.
fn draw_any(painter: &mut FramePainter, random: &mut Numbers, contents: &Contents) {
    let byte = |random: &mut Numbers| random.below(256) as u8;
    let color = Color::rgba(
        byte(random),
        byte(random),
        byte(random),
        [255, 140][random.below(2) as usize],
    );
    let mut place = |bound: u32| f64::from(random.below(bound * 4)) / 4.0;
    let area = Rect::from_xywh(place(130), place(90), 3.0 + place(60), 3.0 + place(50));
    draw(painter, random.below(KINDS), area, color, contents);
}

/// The draw number `kind` over `area`: a shape, a shader, a shadow, an image, a text or a layer.
fn draw(painter: &mut FramePainter, kind: u32, area: Rect<f64>, color: Color, contents: &Contents) {
    let fill = Paint::fill(color);
    let centre = Offset::new(area.center().x, area.center().y);
    let shaded = |shader: Shader| Paint::fill(color).with_shader(shader);
    match kind {
        0 => painter.draw_rect(area, &fill),
        1 => painter.draw_rrect(RRect::from_rect_circular(area, 5.0), &fill),
        2 => painter.draw_rrect(RRect::from_rect_elliptical(area, 2.0, 1.0), &fill),
        3 => painter.draw_circle(area.center(), (area.width() / 2.0) as f32, &fill),
        4 => painter.draw_rect(area, &Paint::stroke(color, 3.0)),
        5 => painter.draw_arc(area, 0.4, 4.1, true, &fill),
        6 => {
            let mut path = Path::new();
            path.move_to(Point::new(area.left(), area.bottom()));
            path.line_to(area.center());
            path.line_to(Point::new(area.right(), area.top()));
            path.close();
            painter.draw_path(&path, &fill);
        }
        7 => painter.draw_box_shadow(
            RRect::from_rect_circular(area, 4.0),
            BoxShadowSide::Outer,
            Offset::new(1.0, 2.0),
            BlurSigma::try_new(2.0).expect("two pixels"),
            color,
        ),
        8 => {
            let last = Offset::new(area.right(), area.bottom());
            let first = Offset::new(area.left(), area.top());
            let ramp = [color, Color::WHITE];
            let across = Shader::linear_gradient(first, last, ramp, TileMode::Clamp);
            painter.draw_rect(area, &shaded(across));
        }
        9 => {
            let ramp = [color, Color::WHITE];
            let around = Shader::radial_gradient(centre, 30.0, ramp, TileMode::Clamp, None, None);
            painter.draw_rect(area, &shaded(around));
        }
        10 => {
            let ramp = [color, Color::WHITE];
            let turn = std::f64::consts::TAU;
            let about = Shader::sweep_gradient(centre, ramp, TileMode::Clamp, 0.0, turn);
            painter.draw_rect(area, &shaded(about));
        }
        11 => {
            let image = contents.image.clone();
            let tiled = ImageShader::from_image(image, TileMode::Repeat, TileMode::Repeat);
            painter.draw_rect(area, &shaded(Shader::image(tiled)));
        }
        12 => painter.draw_rect(area, &shaded(Shader::Fragment(contents.program.shader()))),
        13 => painter.draw_image(&contents.image, area, BlendMode::SrcOver),
        // Images, which are fitted to whole pixels: a rectangle of these modes is [`KEPT_APART`].
        14 => painter.draw_image(&contents.image, area, BlendMode::Overlay),
        15 => painter.draw_image(&contents.image, area, BlendMode::Src),
        16 => painter.draw_texture(TEXTURE, area, None, FilterQuality::Low, 0.8),
        17 => painter.draw_paragraph(&contents.line, area.min, color),
        18 => painter.draw_paragraph(&contents.graded, area.min, color),
        19 => {
            painter.save_layer(None, &Paint::fill(Color::rgba(255, 255, 255, 200)));
            painter.draw_rect(area, &fill);
            painter.restore_layer();
        }
        20 => {
            painter.save_layer(
                None,
                &Paint::fill(color).with_blend_mode(BlendMode::Overlay),
            );
            painter.draw_rect(area, &fill);
            painter.restore_layer();
        }
        KEPT_APART => painter.draw_rect(area, &fill.with_blend_mode(BlendMode::Src)),
        _ => unreachable!("a kind past the last"),
    }
}

/// Frames of draws of every kind at random under rounded clips are the same whether the draws
/// their clip holds name it or not.
///
/// Red-check: have `ClipSlot::holds` answer for the box of the shape alone, without its corners,
/// and draws keep the corners the clip cuts.
#[test]
fn a_draw_its_clip_holds_looks_as_one_that_asks_for_the_clip() {
    let mut stage = Stage::new(SIZE);
    let contents = Contents::new(&mut stage);
    for seed in 1..=40 {
        let mut frame = |asks: bool| {
            let mut random = Numbers::new(seed);
            stage
                .frame(|painter| {
                    painter.segment_pool.keep_every_slot(asks);
                    painter.draw_rect(
                        Rect::from_xywh(0.0, 0.0, 160.0, 120.0),
                        &Paint::fill(Color::rgba(40, 90, 70, 255)),
                    );
                    for _ in 0..2 {
                        let corner = f64::from(random.below(96)) / 4.0;
                        let hard = random.below(3) == 0;
                        let clip = if hard {
                            Clip::HardEdge
                        } else {
                            Clip::AntiAlias
                        };
                        let turn = [0.0, 0.0, 0.3, -0.8][random.below(4) as usize];
                        let half = Rect::from_ltrb(-70.0, -50.0, 70.25, 50.5);
                        painter.save();
                        painter.translate(Offset::new(80.0, 60.0));
                        painter.rotate(turn);
                        if random.below(3) == 0 {
                            let corner = Radius::circular(corner);
                            let shape = RSuperellipse::from_rect_and_corners(
                                half, corner, corner, corner, corner,
                            );
                            painter.clip_rsuperellipse(shape, clip);
                        } else {
                            painter.clip_rrect(RRect::from_rect_circular(half, corner), clip);
                        }
                        painter.rotate(-turn);
                        painter.translate(Offset::new(-80.0, -60.0));
                        for _ in 0..8 {
                            draw_any(painter, &mut random, &contents);
                        }
                        painter.restore();
                    }
                })
                .expect("the frame renders")
        };
        let (asked, held) = (frame(true), frame(false));
        // The rasterizer of the tests draws a pixel past the first sides of a scissor at four samples.
        assert_eq!(held.work.multisample_passes, 0, "seed {seed}");
        let worst = farthest(&asked.pixels, &held.pixels);
        assert!(worst.0 <= 2, "seed {seed}: {worst:?} levels off, x, y");
        assert!(
            held.work.clip_masks <= asked.work.clip_masks,
            "seed {seed}: {} masks where {} were cut",
            held.work.clip_masks,
            asked.work.clip_masks
        );
    }
}

/// A draw its rounded clip holds is drawn with the work of one under no clip, whatever its kind
/// is: in the passes, with the pipelines and in the groups of that one, and through no mask.
///
/// Red-check: leave `DrawSegment::uncut_held_draws` out, and a rectangle takes the pipeline
/// that reads slots.
#[test]
fn a_draw_its_clip_holds_takes_the_work_of_one_under_no_clip() {
    let mut stage = Stage::new(SIZE);
    let contents = Contents::new(&mut stage);
    let area = Rect::from_xywh(40.25, 30.5, 60.0, 40.0);
    for kind in 0..=KEPT_APART {
        let mut work = |clipped: bool| {
            let rendered = stage
                .frame(|painter| {
                    if clipped {
                        let card = Rect::from_ltrb(4.0, 4.0, 156.0, 116.0);
                        painter.clip_rrect(RRect::from_rect_circular(card, 20.0), Clip::AntiAlias);
                    }
                    let translucent = Color::rgba(200, 40, 90, 140);
                    draw(painter, kind, area, translucent, &contents);
                })
                .expect("the frame renders");
            // The table of the segment's clips is written, though nothing reads it.
            rendered.work.uploaded_bytes(0)
        };
        // Once for the textures and the groups both keep.
        let _ = (work(false), work(true));
        assert_eq!(work(true), work(false), "a draw of the kind {kind}");
    }
}

/// Frames of draws of every kind [`draw_any`] knows, each few under a clip of their own, have the same
/// pixels whether neighbours share a scissor or not, and fewer calls where they do.
///
/// Red-check: have `SharedScissor::with` take the scissor around two of which one cuts its draw,
/// and draws show past their clips.
#[test]
fn draws_that_share_a_scissor_look_as_under_their_own() {
    let mut stage = Stage::new(SIZE);
    let contents = Contents::new(&mut stage);
    let (mut own_calls, mut shared_calls) = (0, 0);
    for seed in 1..=60 {
        let mut frame = |keeps: bool| {
            let mut random = Numbers::new(seed);
            // One kind a frame at times, so that long rows of it lie together.
            let only = (random.below(3) != 0).then(|| random.below(KINDS));
            stage
                .frame(|painter| {
                    painter.segment_pool.keep_every_scissor(keeps);
                    for _ in 0..14 {
                        let mut place = |bound: u32| f64::from(random.below(bound * 2)) / 2.0;
                        let clip = Rect::from_xywh(
                            place(130),
                            place(90),
                            9.0 + place(50),
                            9.0 + place(40),
                        );
                        painter.save();
                        match random.below(6) {
                            0 => {}
                            1 => painter.clip_rect(clip, Clip::HardEdge),
                            2 => painter.clip_rect(clip, Clip::AntiAlias),
                            3 => {
                                let mut path = Path::new();
                                path.move_to(Point::new(clip.left(), clip.top()));
                                path.line_to(Point::new(clip.right(), clip.center().y));
                                path.line_to(Point::new(clip.left(), clip.bottom()));
                                path.close();
                                painter.clip_path(&path);
                            }
                            _ => painter
                                .clip_rrect(RRect::from_rect_circular(clip, 8.0), Clip::AntiAlias),
                        }
                        if random.below(5) == 0 {
                            painter.rotate(0.02);
                        }
                        for _ in 0..=random.below(2) {
                            let kind = only.unwrap_or_else(|| random.below(KINDS));
                            let grown = [-2.0, 0.0, 0.0, 4.0][random.below(4) as usize];
                            let alpha = [255, 140][random.below(2) as usize];
                            let color = Color::rgba(random.below(256) as u8, 90, 200, alpha);
                            draw(painter, kind, clip.inflate(grown, grown), color, &contents);
                        }
                        painter.restore();
                    }
                })
                .expect("the frame renders")
        };
        let (own, shared) = (frame(true), frame(false));
        // A GPU may round a box in a call with others one level apart: an Apple M1 does, in one pixel.
        let worst = farthest(&own.pixels, &shared.pixels);
        assert!(worst.0 <= 1, "seed {seed}: {worst:?} levels off, x, y");
        assert!(shared.work.draws <= own.work.draws, "seed {seed}");
        own_calls += own.work.draws;
        shared_calls += shared.work.draws;
    }
    assert!(
        shared_calls < own_calls,
        "{shared_calls} calls where {own_calls} were"
    );
}

/// Pictures, circles, frames, gradients and names that each fill a rounded clip of their own take the
/// calls of ones under no clip, whose twelve take one, but for what the names' pages add.
///
/// Red-check: leave `DrawSegment::share_scissors` out, and the last column is the calls of each
/// kind: a box, a circle among them, and a letter carry their scissors where early-Z draws them.
#[test]
fn draws_that_fill_a_clip_each_take_one_call() {
    let mut stage = Stage::new(SIZE);
    let contents = Contents::new(&mut stage);
    let mut calls = |kind: u32, clipped: bool, keeps: bool| {
        let rendered = stage
            .frame(|painter| {
                painter.segment_pool.keep_every_scissor(keeps);
                for at in 0..12 {
                    let (column, row) = (f64::from(at % 4), f64::from(at / 4));
                    let area = Rect::from_xywh(column * 40.0 + 2.0, row * 40.0 + 2.0, 36.0, 36.0);
                    painter.save();
                    if clipped {
                        painter.clip_rrect(RRect::from_rect_circular(area, 18.0), Clip::AntiAlias);
                    }
                    // What a soft edge or a stroke reaches lies within the clip too.
                    let within = area.inflate(-3.0, -3.0);
                    let drawn = if kind == 13 { area } else { within };
                    let translucent = Color::rgba(200, 40, 90, 140);
                    draw(painter, kind, drawn, translucent, &contents);
                    painter.restore();
                }
            })
            .expect("the frame renders");
        rendered.work.draws
    };
    for (kind, apart) in [
        (2, 12),
        (3, 1),
        (5, 12),
        (8, 12),
        (9, 12),
        (10, 12),
        (13, 12),
    ] {
        let found = [
            calls(kind, false, false),
            calls(kind, true, false),
            calls(kind, true, true),
        ];
        assert_eq!(
            found,
            [1, 1, apart],
            "kind {kind}: free, clipped, each its own"
        );
    }
}

/// A box in a small clip within a path keeps the scissor its mask is made to, though a box
/// before it, of no clip, has none.
///
/// Red-check: have `join_spans` join spans of two runs.
#[test]
fn a_draw_under_a_mask_keeps_its_scissor() {
    let (device, queue) = crate::tests::support::noop_device_and_queue();
    let mut painter = FramePainter::with_shared_device(device, queue, READBACK_FORMAT, SIZE);
    painter.begin_frame().expect("a frame begins");
    let red = Paint::fill(Color::RED);
    painter.draw_rect(Rect::from_xywh(0.0, 0.0, 160.0, 120.0), &red);
    let mut path = Path::new();
    path.move_to(Point::new(80.0, 0.0));
    path.line_to(Point::new(160.0, 120.0));
    path.line_to(Point::new(0.0, 120.0));
    path.close();
    painter.clip_path(&path);
    let small = Rect::from_xywh(60.0, 70.0, 30.0, 20.0);
    let beside = Rect::from_xywh(62.0, 94.0, 30.0, 20.0);
    for clip in [small, beside] {
        painter.save();
        painter.clip_rect(clip, Clip::HardEdge);
        painter.draw_rect(clip, &red);
        painter.restore();
    }
    painter.finish_current_segment();
    painter.segment_pool.join_runs(&mut painter.draw_order);
    let [DrawItem::Segment(segment)] = &painter.draw_order[..] else {
        panic!("one segment holds the three");
    };
    let bounds = |region: &crate::record::command_ir::ScissorRegion| {
        region.scissor.map(crate::pixel_space::RootRect::bounds)
    };
    let scissors: Vec<_> = segment.rect_scissors.iter().map(bounds).collect();
    assert_eq!(scissors, [None, Some(small), Some(beside)]);
}

/// Of a run its clip cuts, the draws that the clip holds name no slot, one that passes the
/// clip's sides between its corners among them: its scissor cuts it there.
///
/// Red-check: leave the draws of a run the clip cuts as they were recorded, or measure them
/// without their scissor, and the box within or the row still names the clip.
#[test]
fn a_draw_held_beside_one_its_clip_cuts_names_no_slot() {
    let (device, queue) = crate::tests::support::noop_device_and_queue();
    let mut painter = FramePainter::with_shared_device(device, queue, READBACK_FORMAT, SIZE);
    painter.begin_frame().expect("a frame begins");
    let card = Rect::from_ltrb(4.0, 4.0, 156.0, 116.0);
    painter.clip_rrect(RRect::from_rect_circular(card, 20.0), Clip::AntiAlias);
    let at_a_corner = Rect::from_xywh(4.0, 4.0, 40.0, 12.0);
    let within = Rect::from_xywh(40.0, 30.0, 60.0, 10.0);
    let row = Rect::from_xywh(-10.0, 60.0, 180.0, 10.0);
    for area in [at_a_corner, within, row] {
        painter.draw_rect(area, &Paint::fill(Color::RED));
    }
    painter.finish_current_segment();
    painter.segment_pool.join_runs(&mut painter.draw_order);
    let [DrawItem::Segment(segment)] = &painter.draw_order[..] else {
        panic!("one segment holds the three");
    };
    let draws = &segment.rect_batch.instances;
    let names: Vec<bool> = draws.iter().map(|draw| draw.clip_id != 0).collect();
    assert_eq!(names, [true, false, false]);
}

/// On a device without a second blend source a gradient under `Src` keeps its coverage apart in
/// passes of its own, which read a clip through a mask: none where the clip holds the gradient.
///
/// Red-check: have `run_clip` answer for the chain of a run its clip holds, and a mask is cut.
#[test]
fn a_gradient_its_clip_holds_keeps_its_coverage_apart_without_a_mask() {
    let Some(native) = renderer_or_skip() else {
        return;
    };
    let device = pollster::block_on(native.without_dual_source_blending());
    let device = device.expect("a device with one blend source");
    let area = Rect::from_xywh(40.25, 30.5, 60.0, 40.0);
    let across = Shader::linear_gradient(
        Offset::new(40.0, 0.0),
        Offset::new(100.0, 0.0),
        [Color::RED, Color::rgba(0, 0, 255, 120)],
        TileMode::Clamp,
    );
    let paint = Paint::fill(Color::BLACK).with_shader(across);
    let masks = |left: f64, top: f64| {
        let mut canvas = Canvas::new();
        let card = Rect::from_ltrb(left, top, 156.0, 116.0);
        canvas.clip_rrect(RRect::from_rect_circular(card, 20.0));
        canvas.draw_rect(area, &paint.clone().with_blend_mode(BlendMode::Src));
        let mut scene = SceneBuilder::new();
        scene.add_picture(canvas.finish());
        let mut capture = device.retained_capture(SIZE).expect("a capture");
        capture.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
        let rendered = capture.render_scene(&scene.build());
        rendered.expect("the gradient renders");
        capture.counters().gpu.clip_masks
    };
    assert_eq!(masks(4.0, 4.0), 0, "the clip holds the gradient");
    assert_eq!(masks(60.0, 25.0), 1, "a corner cuts the gradient");
}
