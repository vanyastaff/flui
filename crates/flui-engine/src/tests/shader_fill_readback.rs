//! A fill by an image shader or an application's program, drawn in its segment's
//! pass between the runs around it.

use flui_foundation::{
    GpuWork,
    geometry::{Offset, Point, RRect, Rect},
};
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{BlendMode, Clip, FragmentProgram, Image, ImageShader, Paint, Path, Shader, TileMode},
    styling::{Color, ColorRamp},
};

use crate::{
    device::encoder::FrameEncoder, headless::HeadlessRenderer, painter::FramePainter,
    tests::support::Numbers,
};

const SIDE: u32 = 48;
const DESTINATION: Color = Color::rgba(200, 120, 60, 255);
const SOURCE: Color = Color::rgba(0, 220, 40, 128);

fn picture(renderer: &HeadlessRenderer, draw: impl FnOnce(&mut Canvas)) -> Vec<u8> {
    let mut canvas = Canvas::new();
    draw(&mut canvas);
    let mut scene = SceneBuilder::new();
    scene.add_picture(canvas.finish());
    renderer
        .render_scene(&scene.build(), (SIDE, SIDE))
        .expect("the scene renders")
}

/// An image shader whose every texel is `color`.
fn flat_image(color: Color) -> Shader {
    let texel = color.to_rgba8();
    Shader::image(ImageShader::from_image(
        Image::from_rgba8(2, 2, texel.repeat(4)),
        TileMode::Clamp,
        TileMode::Clamp,
    ))
}

/// A program whose every fragment is `color`.
fn flat_program(color: Color) -> Shader {
    let [r, g, b, a] = color.to_rgba_f32_array();
    let source = format!(
        "fn flui_fragment(_at: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {{
            return vec4<f32>({r:?}, {g:?}, {b:?}, {a:?});
        }}"
    );
    let program = FragmentProgram::try_new("flat", source, 0).expect("a flat program is valid");
    Shader::fragment(program.shader())
}

/// A gradient whose every stop is `color`.
fn flat_gradient(color: Color) -> Shader {
    Shader::LinearGradient {
        from: Offset::new(0.0, 0.0),
        to: Offset::new(f64::from(SIDE), 0.0),
        ramp: ColorRamp::from([color, color]),
        tile_mode: TileMode::Clamp,
    }
}

fn far_apart(a: &[u8], b: &[u8], by: u8) -> Vec<(usize, usize)> {
    a.as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .enumerate()
        .filter(|(_, (a, b))| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > by))
        .map(|(at, _)| (at % SIDE as usize, at / SIDE as usize))
        .collect()
}

/// Every Porter-Duff mode leaves what lies out of a round fill alone, and mixes its edge by
/// the share the shape covers, as the same shape in a gradient of one colour does.
#[test]
fn a_shader_fill_blends_under_every_mode_as_a_gradient_does() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut failures = Vec::new();
    for mode in crate::shaders::ALL_BLEND_MODES {
        let round = |shader: Shader| {
            picture(&renderer, |canvas| {
                canvas.draw_rect(
                    Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
                    &Paint::fill(DESTINATION),
                );
                canvas.draw_rrect(
                    RRect::from_rect_circular(Rect::from_xywh(6.0, 8.0, 34.0, 30.0), 12.0),
                    &Paint::fill(Color::WHITE)
                        .with_shader(shader)
                        .with_blend_mode(mode),
                );
            })
        };
        let expected = round(flat_gradient(SOURCE));
        for (name, shader) in [
            ("image", flat_image(SOURCE)),
            ("program", flat_program(SOURCE)),
        ] {
            let off = far_apart(&round(shader), &expected, 6);
            if !off.is_empty() {
                failures.push((mode, name, off.len(), off[0]));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// A painter that draws frames of [`SIDE`] by [`SIDE`] and says what each took.
struct Frames {
    painter: FramePainter,
    texture: wgpu::Texture,
}

impl Frames {
    fn new() -> Option<Self> {
        let (device, queue) = crate::tests::support::try_test_device_and_queue("shader fills")?;
        let (texture, _view) = crate::tests::support::create_sampleable_target(
            &device,
            "shader fills",
            SIDE,
            SIDE,
            FORMAT,
        );
        Some(Self {
            painter: FramePainter::with_shared_device(device, queue, FORMAT, (SIDE, SIDE)),
            texture,
        })
    }

    /// Draws a frame over white.
    fn draw(&mut self, draw: impl FnOnce(&mut FramePainter)) -> (GpuWork, Vec<[u8; 4]>) {
        let painter = &mut self.painter;
        painter.begin_frame().expect("the frame begins");
        draw(painter);
        let mut encoder = FrameEncoder::new(painter.device(), None);
        painter
            .render_to_texture_with_load(
                &self.texture,
                wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                &mut encoder,
            )
            .expect("the frame renders");
        let work = encoder.work();
        painter.submit_encoder(encoder).expect("the frame submits");
        painter.finish_frame();
        let pixels = crate::tests::support::readback_pixels(
            painter.device(),
            painter.queue(),
            &self.texture,
            SIDE,
            SIDE,
        );
        (work, pixels)
    }
}

fn at(pixels: &[[u8; 4]], x: u32, y: u32) -> [u8; 4] {
    pixels[(y * SIDE + x) as usize]
}

fn white_paint(shader: &Shader) -> Paint {
    Paint::fill(Color::WHITE).with_shader(shader.clone())
}

/// Fills of images and of programs between plain boxes, under one rounded clip, lie in the order
/// they were drawn in, take one pass with them and no clip mask, and a second frame binds the
/// groups the first one made.
///
/// Red-check: say in `run_clip` that a fill reads no slot and the clip takes a mask.
/// ```diff
/// src/replay/flush/run_clip.rs
/// -        DrawRun::ShaderFill(_) => true,
/// +        DrawRun::ShaderFill(_) => false,
/// ```
/// Red-check: make `PassKind::beside` refuse `Fills` beside `Any` and each fill takes a pass.
/// ```diff
/// src/replay/flush/ordered.rs
/// -            (Self::SteppedFills, _) | (_, Self::SteppedFills) => None,
/// +            (Self::SteppedFills, _) | (_, Self::SteppedFills) => None,
/// +            (Self::Fills, Self::Any) | (Self::Any, Self::Fills) => None,
/// ```
/// Red-check: drop `keep_tiled` and the second frame makes groups.
/// ```diff
/// src/replay/flush/shader_fills.rs
/// -        self.image_bindings
/// -            .keep_tiled(read, loaded.generation, textures.clone());
/// ```
/// Red-check: drop `keep_of_program` and it makes them too.
/// ```diff
/// src/replay/flush/shader_fills.rs
/// -        self.image_bindings.keep_of_program(read, textures.clone());
/// ```
#[test]
fn fills_between_boxes_share_a_pass_read_the_clip_in_place_and_keep_their_groups() {
    let Some(mut frames) = Frames::new() else {
        return;
    };
    let image = flat_image(Color::GREEN);
    let program = flat_program(Color::BLUE);
    let list = |painter: &mut FramePainter| {
        painter.save();
        painter.clip_rrect(
            RRect::from_rect_circular(Rect::from_xywh(0.0, 0.0, 48.0, 48.0), 12.0),
            Clip::AntiAlias,
        );
        for row in 0..4 {
            let top = f64::from(row) * 12.0;
            painter.draw_rect(
                Rect::from_xywh(0.0, top, 48.0, 12.0),
                &Paint::fill(Color::RED),
            );
            painter.draw_rect(Rect::from_xywh(12.0, top, 36.0, 12.0), &white_paint(&image));
            painter.draw_rrect(
                RRect::from_rect_circular(Rect::from_xywh(24.0, top, 24.0, 12.0), 2.0),
                &white_paint(&program),
            );
            painter.draw_rect(
                Rect::from_xywh(36.0, top, 12.0, 12.0),
                &Paint::fill(Color::BLACK),
            );
        }
        painter.restore();
    };
    let (first, pixels) = frames.draw(list);
    for y in [6, 18, 30, 42] {
        for (x, color) in [
            (8, Color::RED),
            (18, Color::GREEN),
            (30, Color::BLUE),
            (40, Color::BLACK),
        ] {
            assert_eq!(at(&pixels, x, y), color.to_rgba8(), "({x}, {y})");
        }
    }
    assert_eq!(at(&pixels, 1, 1), [255; 4], "the clip cuts the corner");
    assert_eq!((first.render_passes, first.clip_masks), (1, 0), "{first:?}");

    let (second, again) = frames.draw(list);
    assert!(again == pixels, "the second frame draws what the first did");
    assert_eq!(
        (
            second.render_passes,
            second.bind_group_creations,
            second.texture_creations
        ),
        (1, 0, 0),
        "{second:?}"
    );
}

/// A box on the device grid whose blend writes where its colour is empty leaves the pixels
/// beside it alone, and takes no pass of its own.
///
/// Red-check: leave the scissor uncut in `ShaderFill::under` and the ring about the box, which its
/// quad reaches into, is erased.
/// ```diff
/// src/record/command_ir/shader_fills.rs
/// -            self.scissor = Some(self.scissor.map_or(pixels, |cut| cut.intersection(pixels)));
/// +            let _ = pixels;
/// ```
#[test]
fn a_fill_that_replaces_leaves_the_pixels_beside_its_box() {
    let Some(mut frames) = Frames::new() else {
        return;
    };
    let mut failures = Vec::new();
    for (name, shader) in [
        ("image", flat_image(SOURCE)),
        ("program", flat_program(SOURCE)),
    ] {
        for mode in [
            BlendMode::Src,
            BlendMode::Clear,
            BlendMode::SrcIn,
            BlendMode::SrcOut,
            BlendMode::DstIn,
            BlendMode::DstAtop,
            BlendMode::Plus,
        ] {
            let (work, pixels) = frames.draw(|painter| {
                painter.draw_rect(
                    Rect::from_xywh(0.0, 0.0, 48.0, 48.0),
                    &Paint::fill(DESTINATION),
                );
                painter.draw_rect(
                    Rect::from_xywh(12.0, 16.0, 20.0, 10.0),
                    &white_paint(&shader).with_blend_mode(mode),
                );
            });
            let within = |x: u32, y: u32| (12..32).contains(&x) && (16..26).contains(&y);
            let changed = |x: u32, y: u32| at(&pixels, x, y) != DESTINATION.to_rgba8();
            let wrong = (0..SIDE)
                .flat_map(|y| (0..SIDE).map(move |x| (x, y)))
                .find(|&(x, y)| changed(x, y) != within(x, y));
            if wrong.is_some() || work.render_passes != 1 {
                failures.push((name, mode, wrong, work.render_passes));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

/// A rounded clip cuts a fill in its own shader as the coverage mask of the same clip does,
/// under a blend that goes with the pass, one that keeps the coverage apart and one that reads
/// the destination.
///
/// Red-check: leave `clip` out of the uniforms an image's fill writes and its corners are filled.
/// ```diff
/// src/replay/flush/shader_fills.rs
/// -                .bits(),
/// -            ],
/// -            clip: fill.clip,
/// +                .bits(),
/// +            ],
/// +            clip: crate::record::clip_slot::ClipSlot::NONE,
/// ```
/// Red-check: leave it out of a program's and its corners are.
/// ```diff
/// src/replay/flush/shader_fills.rs
/// -        host.clip = fill.clip;
/// ```
#[test]
fn a_fill_is_cut_by_a_slot_as_by_a_mask() {
    let Some(mut frames) = Frames::new() else {
        return;
    };
    let clip = RRect::from_rect_circular(Rect::from_xywh(5.0, 7.0, 36.0, 30.0), 11.0);
    for shader in [flat_image(SOURCE), flat_program(SOURCE)] {
        for mode in [BlendMode::SrcOver, BlendMode::Src, BlendMode::Multiply] {
            let mut clipped = |masked: bool| {
                frames.draw(|painter| {
                    painter.draw_rect(
                        Rect::from_xywh(0.0, 0.0, 48.0, 48.0),
                        &Paint::fill(DESTINATION),
                    );
                    painter.save();
                    if masked {
                        painter.clip_path(&crate::tests::support::path_around());
                    }
                    painter.clip_rrect(clip, Clip::AntiAlias);
                    painter.draw_rrect(
                        RRect::from_rect_circular(Rect::from_xywh(3.0, 3.0, 40.0, 25.0), 5.0),
                        &white_paint(&shader).with_blend_mode(mode),
                    );
                    painter.restore();
                })
            };
            let (slot, by_slot) = clipped(false);
            let (mask, by_mask) = clipped(true);
            assert_eq!(slot.clip_masks, 0, "{mode:?}: one clip is read in place");
            assert_eq!(
                mask.clip_masks, 1,
                "{mode:?}: precondition, a path takes a mask"
            );
            let off = by_slot
                .iter()
                .zip(&by_mask)
                .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 3))
                .count();
            assert_eq!(off, 0, "{mode:?}: pixels that differ");
        }
    }
}

/// A stroke by a shader that crosses itself covers each pixel once, over the fill before it and
/// under the fill after it, all three recorded side by side.
///
/// Red-check: let `DrawSegment::record_measured_run` join runs whose `fill_pass` differs, and the
/// crossing is covered twice.
/// ```diff
/// src/record/command_ir.rs
/// -            self.fill_pass(&previous.kind) == self.fill_pass(&run)
/// -                && self.edge_blend(&previous.kind) == self.edge_blend(&run)
/// +            self.edge_blend(&previous.kind) == self.edge_blend(&run)
/// ```
/// Red-check: let `PassKind::beside` put `SteppedFills` beside `Fills`, and it is too.
/// ```diff
/// src/replay/flush/ordered.rs
/// -            (Self::SteppedFills, _) | (_, Self::SteppedFills) => None,
/// +            (Self::SteppedFills, Self::Fills) | (Self::Fills, Self::SteppedFills) => Some(Self::Fills),
/// +            (Self::SteppedFills, _) | (_, Self::SteppedFills) => None,
/// ```
#[test]
fn a_shaders_stroke_covers_once_between_two_fills() {
    let Some(mut frames) = Frames::new() else {
        return;
    };
    let mut crossed = Path::new();
    crossed.move_to(Point::new(4.0, 24.0));
    crossed.line_to(Point::new(44.0, 24.0));
    crossed.line_to(Point::new(44.0, 4.0));
    crossed.line_to(Point::new(24.0, 4.0));
    crossed.line_to(Point::new(24.0, 44.0));
    let shaders = [flat_image(SOURCE), flat_program(SOURCE)];
    // In triangles, which overlap, and in tiles, which do not.
    for (stroked, in_triangles) in shaders.iter().flat_map(|it| [(it, true), (it, false)]) {
        let (_, pixels) = frames.draw(|painter| {
            painter.draw_rect(
                Rect::from_xywh(0.0, 0.0, 48.0, 48.0),
                &white_paint(&flat_image(Color::BLACK)),
            );
            let paint = Paint::stroke(Color::WHITE, 8.0)
                .with_shader(stroked.clone())
                .with_shared_edges(in_triangles);
            painter.draw_path(&crossed, &paint);
            painter.draw_rect(
                Rect::from_xywh(0.0, 32.0, 48.0, 16.0),
                &white_paint(&flat_image(Color::RED)),
            );
        });
        let once = at(&pixels, 12, 24);
        assert!(
            once[1].abs_diff(110) <= 2 && once[3] == 255,
            "precondition: half of the green over black: {once:?}"
        );
        assert_eq!(at(&pixels, 24, 24), once, "where the stroke crosses itself");
        assert_eq!(at(&pixels, 24, 12), once, "on its other arm");
        assert_eq!(at(&pixels, 12, 12), [0, 0, 0, 255], "beside the stroke");
        assert_eq!(at(&pixels, 24, 40), [255, 0, 0, 255], "under the last fill");
    }
}

/// A program masks a layer as a gradient of its colour does, the edges of a box between pixels
/// among them, and in a pass over the layer alone: no copy of what the layer holds.
///
/// Red-check: leave the mask out of `whole_pixels` in `ShaderFill::under` and each mode that keeps its
/// coverage apart copies the layer.
/// ```diff
/// src/record/command_ir/shader_fills.rs
/// -        if self.is_mask() {
/// +        if self.is_mask() && false {
/// ```
#[test]
fn a_program_masks_a_layer_as_a_gradient_does_without_a_copy() {
    let Some(mut frames) = Frames::new() else {
        return;
    };
    let bounds = Rect::from_ltrb(6.5, 8.25, 39.75, 37.5);
    let mut failures = Vec::new();
    for mode in [
        BlendMode::DstIn,
        BlendMode::SrcIn,
        BlendMode::Modulate,
        BlendMode::SrcAtop,
        BlendMode::DstOut,
    ] {
        let mut masked = |shader: Shader| {
            frames.draw(|painter| {
                painter
                    .begin_shader_mask(bounds, &shader)
                    .expect("the mask begins");
                painter.draw_rect(
                    Rect::from_xywh(0.0, 0.0, 48.0, 48.0),
                    &Paint::fill(DESTINATION),
                );
                painter
                    .end_shader_mask(bounds, &shader, mode)
                    .expect("the mask ends");
            })
        };
        let (_, expected) = masked(flat_gradient(SOURCE));
        let (work, pixels) = masked(flat_program(SOURCE));
        let off = pixels
            .iter()
            .zip(&expected)
            .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 3))
            .count();
        if off > 0 || work.texture_copies > 0 {
            failures.push((mode, off, work.texture_copies));
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

/// A program that asks for a row past those its draw was given reads zero, not what the draw
/// after it wrote.
///
/// Red-check: take the bound out of `flui_uniform` in `fragment_program_host.wgsl` and the program
/// reads the box of the second fill.
/// ```diff
/// src/shaders/fragment_program_host.wgsl
/// -    if (index >= flui_host.flags.y) {
/// +    if (index >= 100000u) {
/// ```
#[test]
fn a_program_reads_zero_past_its_own_uniforms() {
    let Some(mut frames) = Frames::new() else {
        return;
    };
    let reads_on = FragmentProgram::try_new(
        "reads_on",
        "fn flui_fragment(_at: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            let row = 1u + u32(uv.y * 40.0);
            return vec4<f32>(abs(flui_uniform(row).xyz), 1.0);
        }",
        16,
    )
    .expect("a program that reads by a computed index is valid");
    let (_, pixels) = frames.draw(|painter| {
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 48.0, 40.0),
            &white_paint(&Shader::fragment(reads_on.shader())),
        );
        painter.draw_rect(
            Rect::from_xywh(3.0, 41.0, 40.0, 5.0),
            &white_paint(&flat_program(Color::BLUE)),
        );
    });
    let lit = (0..40)
        .filter(|&y| at(&pixels, 24, y) != [0, 0, 0, 255])
        .collect::<Vec<_>>();
    assert!(lit.is_empty(), "rows that read another draw: {lit:?}");
}

/// Frames of flat fills under modes, clips and boxes drawn at random look the same whether an
/// image, a program or a gradient gives the colour.
///
/// Red-check: say of a fill with round corners that it covers whole pixels, and frames differ.
/// ```diff
/// src/record/command_ir/shader_fills.rs
/// -        if !square || !matches!(self.geometry, ShaderFillGeometry::Box) {
/// +        let _ = square;
/// +        if !matches!(self.geometry, ShaderFillGeometry::Box) {
/// ```
/// Red-check: give a program's box the bounds it was recorded with, and they differ too.
/// ```diff
/// src/record/batches/gradients/dispatch.rs
/// -                Self::dispatch_shader_fill(target.segment, state, bounds, paint, geometry, fill);
/// +                let bounds = match fill {
/// +                    ShaderFillPaint::Program { .. } => recorded,
/// +                    _ => bounds,
/// +                };
/// +                Self::dispatch_shader_fill(target.segment, state, bounds, paint, geometry, fill);
/// ```
#[test]
fn fills_drawn_at_random_look_as_gradients_do() {
    let Some(mut frames) = Frames::new() else {
        return;
    };
    for seed in 1..=24 {
        let mut frame = |fill: fn(Color) -> Shader| {
            let mut random = Numbers::new(seed);
            frames.draw(|painter| {
                painter.draw_rect(
                    Rect::from_xywh(0.0, 0.0, 48.0, 48.0),
                    &Paint::fill(DESTINATION),
                );
                for _ in 0..12 {
                    let mut place = |bound: u32| f64::from(random.below(bound * 4)) / 4.0;
                    let area =
                        Rect::from_xywh(place(30), place(30), 6.0 + place(20), 6.0 + place(20));
                    let round = RRect::from_rect_circular(area, place(5));
                    let byte = |random: &mut Numbers| random.below(256) as u8;
                    let color = Color::rgba(
                        byte(&mut random),
                        byte(&mut random),
                        byte(&mut random),
                        byte(&mut random),
                    );
                    let modes = crate::shaders::ALL_BLEND_MODES;
                    let mode = if random.below(3) == 0 {
                        modes[random.below(modes.len() as u32) as usize]
                    } else {
                        BlendMode::SrcOver
                    };
                    let clipped = random.below(3) == 0;
                    painter.save();
                    if clipped {
                        painter.clip_rrect(
                            RRect::from_rect_circular(Rect::from_xywh(4.0, 4.0, 40.0, 40.0), 9.0),
                            Clip::AntiAlias,
                        );
                    }
                    painter.draw_rrect(round, &white_paint(&fill(color)).with_blend_mode(mode));
                    painter.restore();
                }
            })
        };
        let (_, expected) = frame(flat_gradient);
        for (name, fill) in [
            ("image", flat_image as fn(Color) -> Shader),
            ("program", flat_program),
        ] {
            let (_, pixels) = frame(fill);
            let worst = pixels
                .iter()
                .zip(&expected)
                .flat_map(|(a, b)| a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)))
                .max();
            assert!(worst <= Some(12), "seed {seed}, {name}: off by {worst:?}");
        }
    }
}

/// A program fills the pixels its box is fitted to, as a gradient of its colour does, while its
/// `uv` stays over the box that was drawn.
///
/// Red-check: hand `dispatch_shader_fill` the recorded bounds for a program and the sides of the box
/// are half covered.
/// ```diff
/// src/record/batches/gradients/dispatch.rs
/// -                Self::dispatch_shader_fill(target.segment, state, bounds, paint, geometry, fill);
/// +                let bounds = match fill {
/// +                    ShaderFillPaint::Program { .. } => recorded,
/// +                    _ => bounds,
/// +                };
/// +                Self::dispatch_shader_fill(target.segment, state, bounds, paint, geometry, fill);
/// ```
/// Red-check: leave `uv_box` at the whole of the bounds and `uv` moves with them.
/// ```diff
/// src/record/batches/gradients/dispatch.rs
/// -            Shader::Fragment(program) => Some(program_over(bounds, recorded, program)),
/// +            Shader::Fragment(program) => Some(program_over(bounds, bounds, program)),
/// ```
#[test]
fn a_programs_box_is_fitted_to_the_grid_and_its_uv_is_not() {
    let Some(mut frames) = Frames::new() else {
        return;
    };
    let area = Rect::from_xywh(6.25, 6.75, 20.5, 20.0);
    let mut filled = |shader: &Shader| {
        let (_, pixels) = frames.draw(|painter| {
            painter.draw_rrect(RRect::from_rect_circular(area, 3.0), &white_paint(shader));
        });
        pixels
    };
    let expected = filled(&flat_gradient(SOURCE));
    let off = (filled(&flat_program(SOURCE)).iter())
        .zip(&expected)
        .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 2))
        .count();
    assert_eq!(
        off, 0,
        "pixels of a flat program that are not the gradient's"
    );

    let shows_uv = FragmentProgram::try_new(
        "shows_uv",
        "fn flui_fragment(_at: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { return vec4<f32>(uv, 0.0, 1.0); }",
        0,
    )
    .expect("a valid program");
    let pixels = filled(&Shader::fragment(shows_uv.shader()));
    for (x, y) in [(10, 12), (16, 20), (22, 24)] {
        let across =
            |at: u32, from: f64, size: f64| ((f64::from(at) + 0.5 - from) / size * 255.0).round();
        let want = [
            across(x, area.left(), area.width()) as u8,
            across(y, area.top(), area.height()) as u8,
        ];
        let [red, green, ..] = at(&pixels, x, y);
        assert!(
            red.abs_diff(want[0]) <= 1 && green.abs_diff(want[1]) <= 1,
            "({x}, {y}): {red}, {green} where {want:?} was recorded"
        );
    }
}
