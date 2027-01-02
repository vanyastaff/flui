//! A draw that its clip holds whole asks nothing of it, and looks as one that asks.

use super::{clip_frames::Stage, *};
use crate::{
    record::{
        clip_chain::ClipForm, clip_slot::ClipSlot, clip_table::MAX_SEGMENT_CLIPS,
        command_ir::DrawItem,
    },
    tests::support::{Numbers, path_around, renderer_or_skip, shaped_and_filled},
};
use flui_foundation::geometry::{Offset, Point, RRect, RSuperellipse, Radius};
use flui_layer::{DamageRegion, FullReason, SceneBuilder};
use flui_painting::{
    AreaMesh, BlurSigma, BoxShadowSide, Canvas, FontCollection, LineMesh, LineWidth,
    ShapedParagraph,
    paint::{
        BlendMode, Clip, FilterQuality, FragmentProgram, Image, ImageShader, Paint, Path, Shader,
        TextureId, TileMode,
    },
    styling::{Color, LinearGradient},
    typography::{TextSpan, TextStyle},
};

pub(super) const SIZE: (u32, u32) = (160, 120);

const TEXTURE: TextureId = TextureId::new(7);

/// The most a channel of one frame is away from the other's, and the `x` and `y` of its pixel.
pub(super) fn farthest(one: &[u8], other: &[u8]) -> (u8, usize, usize) {
    let width = SIZE.0 as usize;
    let away = one.iter().zip(other).enumerate();
    away.map(|(at, (a, b))| (a.abs_diff(*b), at / 4 % width, at / 4 / width))
        .max()
        .expect("a frame has pixels")
}

/// How many pixels of one frame are more than `levels` away from the other's in some channel.
pub(super) fn pixels_apart(one: &[u8], other: &[u8], levels: u8) -> usize {
    let away = |(a, b): (&u8, &u8)| a.abs_diff(*b) > levels;
    let pixels = one.chunks(4).zip(other.chunks(4));
    pixels.filter(|(a, b)| a.iter().zip(*b).any(away)).count()
}

/// What the draws of an image, of a program and of a text show.
pub(super) struct Contents {
    image: Image,
    program: FragmentProgram,
    line: Arc<ShapedParagraph>,
    graded: (Arc<ShapedParagraph>, flui_painting::GlyphFill),
}

impl Contents {
    /// What is shown on `stage`, whose painter knows [`TEXTURE`] from here on.
    pub(super) fn new(stage: &mut Stage) -> Self {
        stage.lend(TEXTURE, [200, 90, 10, 255, 10, 60, 220, 255]);
        let line = |style: TextStyle| {
            let span = TextSpan::styled("Held", style.with_font_size(15.0));
            shaped_and_filled(&FontCollection::new(), span)
        };
        let across = LinearGradient::horizontal([Color::RED, Color::BLUE]);
        let shade = "fn flui_fragment(fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { \
                     return vec4<f32>(uv * 0.6, 0.3, 0.6); }";
        Self {
            image: Image::from_rgba8(4, 4, [200, 90, 10, 255, 10, 60, 220, 128].repeat(8)),
            program: FragmentProgram::try_new("held", shade, 0).expect("a valid program"),
            line: line(TextStyle::new()).0,
            graded: line(TextStyle::new().with_gradient(across)),
        }
    }
}

/// How many kinds of draws are drawn at random.
pub(super) const KINDS: u32 = 23;
/// The kind whose coverage is kept apart from its colour, at four samples a pixel.
const KEPT_APART: u32 = KINDS;
/// The kind that is a layer mixed with a copy of what is under it.
pub(super) const READING_LAYER: u32 = 20;
/// The kind that is an image under such a mode, which is drawn as such a layer.
const READING_IMAGE: u32 = 14;

/// Whether a draw of `kind` is a layer mixed with a copy of what is under it.
pub(super) fn reads_the_page(kind: u32) -> bool {
    matches!(kind, READING_LAYER | READING_IMAGE)
}

/// One draw at random of the first `kinds`, within the frame or across its clip.
fn draw_any(painter: &mut FramePainter, random: &mut Numbers, kinds: u32, contents: &Contents) {
    let byte = |random: &mut Numbers| random.below(256) as u8;
    let color = Color::rgba(
        byte(random),
        byte(random),
        byte(random),
        [255, 140][random.below(2) as usize],
    );
    let mut place = |bound: u32| f64::from(random.below(bound * 4)) / 4.0;
    let area = Rect::from_xywh(place(130), place(90), 3.0 + place(60), 3.0 + place(50));
    draw(painter, random.below(kinds), area, color, contents);
}

/// The draw number `kind` over `area`: a shape, a shader, a shadow, an image, a text or a layer.
pub(super) fn draw(
    painter: &mut FramePainter,
    kind: u32,
    area: Rect<f64>,
    color: Color,
    contents: &Contents,
) {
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
        READING_IMAGE => painter.draw_image(&contents.image, area, BlendMode::Overlay),
        15 => painter.draw_image(&contents.image, area, BlendMode::Src),
        16 => painter.draw_texture(TEXTURE, area, None, FilterQuality::Low, 0.8),
        17 => painter.draw_paragraph(&contents.line, area.min, color),
        18 => {
            let (text, gradient) = &contents.graded;
            painter.draw_paragraph(text, area.min, gradient.clone());
        }
        19 => {
            painter.save_layer(None, &Paint::fill(Color::rgba(255, 255, 255, 200)));
            painter.draw_rect(area, &fill);
            painter.restore_layer();
        }
        READING_LAYER => {
            painter.save_layer(
                None,
                &Paint::fill(color).with_blend_mode(BlendMode::Overlay),
            );
            painter.draw_rect(area, &fill);
            painter.restore_layer();
        }
        21 => {
            let [left, top, right, bottom] =
                [area.left(), area.top(), area.right(), area.bottom()].map(|side| side as f32);
            let mut lines = LineMesh::builder();
            lines.line([[left, bottom], [right, top], [right, bottom], [left, top]]);
            let mesh = lines.finish().expect("points within reach");
            painter.draw_line_mesh(&mesh, &LineWidth::Local(3.0).into(), color);
        }
        22 => {
            let [left, top, right, bottom] =
                [area.left(), area.top(), area.right(), area.bottom()].map(|side| side as f32);
            let mut areas = AreaMesh::builder();
            let middle = f32::midpoint(left, right);
            let notched = [
                [left, top],
                [right, top],
                [middle, bottom],
                [middle, top + 1.0],
            ];
            areas.area(&[notched]).expect("points within reach");
            painter.draw_area_mesh(&areas.finish(), color);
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
/// ```diff
/// src/record/clip_slot.rs
/// -        if radii[0] <= 0.0 || past[0] <= 0.0 || past[1] <= 0.0 {
/// +        if true || radii[0] <= 0.0 || past[0] <= 0.0 || past[1] <= 0.0 {
/// ```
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
                            draw_any(painter, &mut random, KINDS, &contents);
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
/// Red-check: leave `DrawSegment::name_what_cuts` out, and a rectangle takes the pipeline
/// that reads slots.
/// ```diff
/// src/record/run_order.rs
/// -        segment.name_what_cuts(&mut self.drawn);
/// ```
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
/// ```diff
/// src/record/command_ir/shared_scissors.rs
/// -        } else if !self.cuts && !next.cuts {
/// +        } else if !self.cuts || !next.cuts {
/// ```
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
/// ```diff
/// src/record/run_order.rs
/// -        segment.share_scissors(&mut self.shares);
/// ```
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
/// Red-check: have the spans of different runs taken for one run's, so that
/// `join_spans` joins them.
/// ```diff
/// src/record/command_ir/shared_scissors.rs
/// -        if end <= first + 1 {
/// +        if end <= first {
/// @@
/// -                run: Some(place),
/// +                run: Some(0),
/// ```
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
    painter
        .segment_pool
        .join_runs(&mut painter.draw_order, painter.size);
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
/// Red-check: leave the draws of a run the clip cuts as they were recorded, and
/// the box within and the row name the clip.
/// ```diff
/// src/record/command_ir/clip_slots.rs
/// -            let by_draw = if is_told_by_draw && !matches!(clip_subset, ClipSubset::By(None)) {
/// +            let by_draw = if false && is_told_by_draw && !matches!(clip_subset, ClipSubset::By(None)) {
/// ```
/// Measure them without their scissor, and the row still names the clip.
/// ```diff
/// src/record/ink.rs
/// -            each.push(PixelBox::from(drawn).within(scissor).rounded_out());
/// +            each.push(PixelBox::from(drawn).rounded_out());
/// ```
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
    painter
        .segment_pool
        .join_runs(&mut painter.draw_order, painter.size);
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
/// ```diff
/// src/replay/flush/run_clip.rs
/// -    let form = run.form;
/// +    let form = run.clip.form();
/// ```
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

/// Clips to `area` by a shape at random, which may be `turned`: a rounded box, a rounded
/// superellipse or a rectangle, with a hard edge or a smooth one.
fn clip_any(painter: &mut FramePainter, random: &mut Numbers, area: Rect<f64>, turned: bool) {
    let corner = f64::from(random.below(96)) / 4.0;
    let clip = [Clip::AntiAlias, Clip::AntiAlias, Clip::HardEdge][random.below(3) as usize];
    let turn = [0.0, 0.2, -0.1][random.below(3) as usize * usize::from(turned)];
    let (x, y) = (area.center().x, area.center().y);
    painter.translate(Offset::new(x, y));
    painter.rotate(turn);
    let about = Rect::from_xywh(area.left() - x, area.top() - y, area.width(), area.height());
    match random.below(4) {
        0 => {
            let corner = Radius::circular(corner);
            let shape = RSuperellipse::from_rect_and_corners(about, corner, corner, corner, corner);
            painter.clip_rsuperellipse(shape, clip);
        }
        1 => painter.clip_rect(about, clip),
        _ => painter.clip_rrect(RRect::from_rect_circular(about, corner), clip),
    }
    painter.rotate(-turn);
    painter.translate(Offset::new(-x, -y));
}

/// Frames of draws of every kind under two and three clips, one in another, look as through masks.
///
/// Red-check: have `what_cuts` answer the first shape that cuts a draw though another does too, and
/// draws show past the corner of the other.
/// ```diff
/// src/record/clip_chain.rs
/// -        (cut, None) => ClipSubset::By(cut),
/// -        (_, Some(_)) => ClipSubset::BySeveral,
/// +        (cut, _) => ClipSubset::By(cut),
/// ```
#[test]
fn draws_under_nested_rounded_clips_look_as_through_a_mask() {
    let mut stage = Stage::new(SIZE);
    let contents = Contents::new(&mut stage);
    for seed in 1..=60 {
        let mut frame = |masked: bool| {
            let mut random = Numbers::new(seed);
            stage
                .frame(|painter| {
                    for _ in 0..3 {
                        painter.save();
                        if masked {
                            painter.clip_path(&path_around());
                        }
                        let turned = random.below(3) == 0;
                        let mut area = Rect::from_ltrb(6.0, 5.0, 153.25, 116.5);
                        for _ in 0..2 + random.below(2) {
                            clip_any(painter, &mut random, area, turned);
                            let mut side = || f64::from(random.below(64)) / 2.0;
                            area = Rect::from_ltrb(
                                area.left() + side(),
                                area.top() + side() / 2.0,
                                area.right() - side(),
                                area.bottom() - side() / 2.0,
                            );
                        }
                        // What a turned clip leaves off the grid has sides of its own, which an
                        // image and a triangle smooth by the samples of the pass alone.
                        let kinds = if turned { 13 } else { KINDS + 1 };
                        for _ in 0..9 {
                            draw_any(painter, &mut random, kinds, &contents);
                        }
                        painter.restore();
                    }
                })
                .expect("the frame renders")
        };
        let (masked, named) = (frame(true), frame(false));
        // A mask samples a side to within 16 levels, a slot gives its area. A hard side that passes
        // a pixel's centre by less than the grid of a mask is on either side of it.
        let apart = pixels_apart(&masked.pixels, &named.pixels, 16);
        let worst = farthest(&masked.pixels, &named.pixels);
        assert!(apart <= 1, "seed {seed}: {apart} pixels off, {worst:?}");
    }
}

/// A dialog of rounded cards, each with a picture that fills it, a box and a name, and a faded card
/// and a blended group among them, is drawn without a mask: the dialog's corners cut none of it.
///
/// Red-check: leave `DrawSegment::name_what_cuts` out, or have `ClipChain::cut_over` answer for all
/// the shapes of a chain and not for those that cut the group, and masks are cut.
/// ```diff
/// src/record/run_order.rs
/// -        segment.name_what_cuts(&mut self.drawn);
/// ```
/// ```diff
/// src/record/clip_chain.rs
/// -        match (self.form(), self.shapes()) {
/// +        match (self.form(), self.shapes().filter(|shapes| shapes.len() < 2)) {
/// ```
#[test]
fn rounded_cards_in_a_rounded_dialog_take_no_mask() {
    let mut stage = Stage::new(SIZE);
    let contents = Contents::new(&mut stage);
    let rendered = stage
        .frame(|painter| {
            let dialog = Rect::from_ltrb(2.0, 2.0, 158.0, 118.0);
            painter.clip_rrect(RRect::from_rect_circular(dialog, 16.0), Clip::AntiAlias);
            for at in 0..12 {
                let (column, row) = (f64::from(at % 4), f64::from(at / 4));
                let card = Rect::from_xywh(column * 36.0 + 9.0, row * 36.0 + 7.0, 33.0, 33.0);
                painter.save();
                painter.clip_rrect(RRect::from_rect_circular(card, 9.0), Clip::AntiAlias);
                for (kind, area) in [(13, card), (0, card.inflate(0.0, -12.0)), (8, card)] {
                    draw(
                        painter,
                        kind,
                        area,
                        Color::rgba(20, 90, 200, 140),
                        &contents,
                    );
                }
                let mode = [BlendMode::SrcOver, BlendMode::Screen][usize::from(at == 5)];
                if at == 5 || at == 6 {
                    let layer = Paint::fill(Color::rgba(0, 0, 0, 120)).with_blend_mode(mode);
                    painter.save_layer(Some(card), &layer);
                    // Two that meet, so the layer takes a target of its own.
                    draw(painter, 0, card, Color::RED, &contents);
                    draw(painter, 0, card.inflate(-9.0, -9.0), Color::BLUE, &contents);
                    painter.restore_layer();
                }
                painter.restore();
            }
            // A card past the dialog's corner: neither shape holds the other, and the group meets a
            // corner of the card alone.
            let card = Rect::from_ltrb(120.0, 60.0, 176.0, 134.0);
            painter.clip_rrect(RRect::from_rect_circular(card, 9.0), Clip::AntiAlias);
            painter.save_layer(Some(card), &Paint::fill(Color::rgba(0, 0, 0, 120)));
            for side in [20.0, 12.0] {
                let area = Rect::from_xywh(120.0, 60.0, side, side);
                draw(painter, 0, area, Color::RED, &contents);
            }
            painter.restore_layer();
        })
        .expect("the frame renders");
    assert_eq!(rendered.work.clip_masks, 0);
}

/// Each draw of a run names the shape that cuts it, of two one in the other, and none where both
/// hold it. A draw at a corner of both leaves the run to a mask, and so does a full table.
///
/// Red-check: ask the shapes of the whole run alone, and it keeps its mask.
/// ```diff
/// src/record/command_ir/clip_slots.rs
/// -            let by_draw = if is_told_by_draw && !matches!(clip_subset, ClipSubset::By(None)) {
/// +            let by_draw = if false && is_told_by_draw && !matches!(clip_subset, ClipSubset::By(None)) {
/// ```
#[test]
fn a_draw_names_the_one_of_two_shapes_that_cuts_it() {
    let named_beside = |held: usize, areas: &[Rect<f64>]| {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let mut painter = FramePainter::with_shared_device(device, queue, READBACK_FORMAT, SIZE);
        painter.begin_frame().expect("a frame begins");
        let outer = Rect::from_ltrb(4.0, 4.0, 124.0, 116.0);
        let inner = Rect::from_ltrb(24.0, 4.0, 156.0, 116.0);
        for at in 0..held {
            let other = Rect::from_xywh(200.0 + at as f64, 0.0, 30.0, 30.0);
            let slot = ClipSlot::rrect(RRect::from_rect(other), &glam::DMat4::IDENTITY, false);
            let table = &mut painter.current_segment.clip_table;
            let _ = table.intern(slot.expect("a square has a slot"));
        }
        for shape in [outer, inner] {
            painter.clip_rrect(RRect::from_rect_circular(shape, 12.0), Clip::AntiAlias);
        }
        for &area in areas {
            painter.draw_rect(area, &Paint::fill(Color::RED));
        }
        painter.finish_current_segment();
        painter
            .segment_pool
            .join_runs(&mut painter.draw_order, painter.size);
        let [DrawItem::Segment(segment)] = &painter.draw_order[..] else {
            panic!("one segment holds them");
        };
        let sides = segment.rect_batch.instances.iter().map(|draw| {
            let slot = segment.clip_table.get(draw.clip_id)?;
            Some(slot.upright_box().left())
        });
        let names = sides.collect::<Vec<_>>();
        (segment.runs[0].form, names, segment.clip_table.len())
    };
    let form_and_names = |areas: &[Rect<f64>]| {
        let (form, names, _) = named_beside(0, areas);
        (form, names)
    };
    let of_the_inner = Rect::from_xywh(24.0, 4.0, 20.0, 9.0);
    let of_the_outer = Rect::from_xywh(100.0, 4.0, 30.0, 9.0);
    let within = Rect::from_xywh(50.0, 40.0, 30.0, 30.0);
    let of_both = Rect::from_xywh(20.0, 4.0, 110.0, 9.0);
    assert_eq!(
        form_and_names(&[of_the_inner, of_the_outer, within]),
        (ClipForm::Slot, vec![Some(24.0), Some(4.0), None])
    );
    assert_eq!(
        form_and_names(&[within, of_both]),
        (ClipForm::Mask, vec![None, None])
    );
    assert_eq!(form_and_names(&[within]), (ClipForm::Scissor, vec![None]));
    let below_the_corner = Rect::from_xywh(24.0, 30.0, 10.0, 10.0);
    let beside_the_corner = Rect::from_xywh(50.0, 4.0, 10.0, 9.0);
    assert_eq!(
        form_and_names(&[below_the_corner, beside_the_corner]),
        (ClipForm::Scissor, vec![None, None]),
        "no draw meets the corner the box around both does"
    );
    // Entry 0 is no clip, so one is left where the draws ask for two.
    let held = MAX_SEGMENT_CLIPS - 2;
    assert_eq!(
        named_beside(held, &[of_the_inner, of_the_outer]),
        (ClipForm::Mask, vec![None, None], held + 1),
        "a table without room for both takes neither"
    );
    let (form, names, _) = named_beside(held, &[of_the_inner, within]);
    assert_eq!((form, names), (ClipForm::Slot, vec![Some(24.0), None]));
}

/// A path holds the slot it is cut by, so it asks a full table for no entry and needs no mask.
#[test]
fn a_path_under_two_shapes_takes_no_entry_of_the_table() {
    let (device, queue) = crate::tests::support::noop_device_and_queue();
    let mut painter = FramePainter::with_shared_device(device, queue, READBACK_FORMAT, SIZE);
    painter.begin_frame().expect("a frame begins");
    for at in 1..MAX_SEGMENT_CLIPS {
        let other = Rect::from_xywh(200.0 + at as f64, 0.0, 30.0, 30.0);
        let slot = ClipSlot::rrect(RRect::from_rect(other), &glam::DMat4::IDENTITY, false);
        let table = &mut painter.current_segment.clip_table;
        let _ = table.intern(slot.expect("a square has a slot"));
    }
    for left in [4.0, 24.0] {
        let shape = Rect::from_ltrb(left, 4.0, left + 120.0, 116.0);
        painter.clip_rrect(RRect::from_rect_circular(shape, 12.0), Clip::AntiAlias);
    }
    let mut path = Path::new();
    path.move_to(Point::new(24.0, 4.0));
    path.line_to(Point::new(50.0, 4.0));
    path.line_to(Point::new(30.0, 40.0));
    path.close();
    painter.draw_path(&path, &Paint::fill(Color::RED));
    painter.finish_current_segment();
    painter
        .segment_pool
        .join_runs(&mut painter.draw_order, painter.size);
    let [DrawItem::Segment(segment)] = &painter.draw_order[..] else {
        panic!("one segment holds it");
    };
    assert_eq!(segment.clip_table.len(), MAX_SEGMENT_CLIPS);
    let forms = segment.runs.iter().map(|run| run.form).collect::<Vec<_>>();
    assert_eq!(forms, [ClipForm::Slot]);
}
