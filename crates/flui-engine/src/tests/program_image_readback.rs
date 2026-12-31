//! What a fragment program reads of an image it was given (ADR-0564): the picture an image shader
//! draws of it, or its texels.

use flui_foundation::geometry::{Point, Rect};
use flui_layer::{Layer, LayerTree, PictureLayer, Scene, SceneBuilder, ShaderMaskLayer};
use flui_painting::{
    Canvas, VertexMesh,
    paint::{
        BlendMode, FilterQuality, FragmentProgram, Image, ImageFilter, ImageShader, ImageSlot,
        Paint, Path, Shader, TileMode, VertexBlendMode, VertexMode,
    },
    styling::Color,
};

use crate::headless::HeadlessRenderer;

/// The sides of the frame and of the square filled in it. No centre of its pixels lies on the side
/// between two texels of `fine` or `coarse`, where adapters differ in the texel they read.
const FRAME: u32 = 72;
const SIDE: f64 = 48.0;

/// The texels of a picture of `side` a side with a detail of one texel, opaque and translucent in
/// turns.
fn texels(side: u32) -> Vec<u8> {
    (0..side * side)
        .flat_map(|at| {
            let (x, y) = (at % side, at / side);
            let checker = if (x + y).is_multiple_of(2) { 240 } else { 20 };
            let alpha = if (x * 9 / side + y * 7 / side).is_multiple_of(2) {
                255
            } else {
                90
            };
            [
                (x * 200 / side) as u8 + 40,
                (y * 200 / side) as u8,
                checker,
                alpha,
            ]
        })
        .collect()
}

/// A picture the square shows minified, and one it shows magnified, from bytes and half floats.
fn pictures() -> [(&'static str, u32, Image); 4] {
    let half_floats = |side| crate::tests::support::half_float_image(side, side, &texels(side));
    let bytes = |side| Image::from_rgba8(side, side, texels(side));
    [
        ("fine bytes", 62, bytes(62)),
        ("fine half floats", 62, half_floats(62)),
        ("coarse bytes", 2, bytes(2)),
        ("coarse half floats", 2, half_floats(2)),
    ]
}

fn program(body: &str, uniform_bytes: usize) -> FragmentProgram {
    let source =
        format!("fn flui_fragment(at: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {{ {body} }}");
    FragmentProgram::try_new("reads an image", source, uniform_bytes).expect("a valid program")
}

/// `program` with `image` in its first slot.
fn with_image(program: &FragmentProgram, image: ImageShader) -> Shader {
    let shader = program.shader().try_image(ImageSlot::SLOT_0, image);
    Shader::fragment(shader.expect("the first slot is there"))
}

/// Black, and what `shader` fills of the square over it, as `shape` draws it.
fn frame(renderer: &HeadlessRenderer, shape: Shape, shader: Shader) -> Vec<u8> {
    let paint = Paint::fill(Color::WHITE);
    let square = Rect::from_xywh(0.0, 0.0, SIDE, SIDE);
    let mut black = Canvas::new();
    black.draw_rect(
        Rect::from_xywh(0.0, 0.0, f64::from(FRAME), f64::from(FRAME)),
        &Paint::fill(Color::BLACK),
    );
    let mut canvas = Canvas::new();
    let scene = match shape {
        Shape::Mask => {
            let mut tree = LayerTree::new(Layer::from(PictureLayer::new(black.finish())));
            let mask = ShaderMaskLayer::new(shader, BlendMode::Modulate, square);
            let mask = tree.push_child(tree.root(), Layer::from(mask));
            canvas.draw_rect(square, &paint);
            tree.push_child(mask, Layer::from(PictureLayer::new(canvas.finish())));
            Scene::new(tree)
        }
        Shape::Filter => {
            let Shader::Fragment(program) = shader else {
                panic!("a filter is a program");
            };
            let mut scene = SceneBuilder::new();
            scene.add_picture(black.finish());
            scene.push_image_filter(
                ImageFilter::try_program(program, 0.0, 0.0).expect("no reach is valid"),
            );
            canvas.draw_rect(square, &paint);
            scene.add_picture(canvas.finish());
            scene.pop();
            scene.build()
        }
        Shape::Box | Shape::TurnedBox | Shape::Path | Shape::Mesh => {
            let paint = paint.with_shader(shader);
            let corners = [(0.0, 0.0), (SIDE, 0.0), (SIDE, SIDE), (0.0, SIDE)].map(Point::from);
            match shape {
                Shape::TurnedBox => {
                    canvas.translate(16.0, 6.0);
                    canvas.rotate(0.2);
                    canvas.draw_rect(square, &paint);
                }
                Shape::Path => {
                    let mut path = Path::new();
                    path.move_to(corners[0]);
                    path.line_to(corners[1]);
                    path.line_to(Point::new(SIDE * 0.4, SIDE));
                    path.close();
                    canvas.draw_path(&path, &paint);
                }
                Shape::Mesh => {
                    let mesh = VertexMesh::new(
                        VertexMode::TriangleFan,
                        corners.to_vec(),
                        None,
                        Some(corners.to_vec()),
                        vec![0, 1, 2, 3],
                    );
                    canvas.draw_vertices(mesh, VertexBlendMode::Modulate, &paint);
                }
                _ => canvas.draw_rect(square, &paint),
            }
            let mut scene = SceneBuilder::new();
            scene.add_picture(black.finish());
            scene.add_picture(canvas.finish());
            scene.build()
        }
    };
    renderer
        .render_scene(&scene, (FRAME, FRAME))
        .expect("the frame is drawn")
}

/// What is filled with a shader.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    Box,
    TurnedBox,
    Path,
    Mesh,
    Mask,
    Filter,
}

/// Holds two frames to `within` codes a channel, and to a picture that is not one colour.
#[track_caller]
fn assert_close(case: &str, actual: &[u8], expected: &[u8], within: u8) {
    let shown = expected.chunks(4).filter(|pixel| **pixel != [0, 0, 0, 255]);
    assert!(shown.count() > 300, "{case}: the image shader draws");
    let furthest = actual
        .iter()
        .zip(expected)
        .map(|(actual, expected)| actual.abs_diff(*expected))
        .max();
    assert!(furthest <= Some(within), "{case}: {furthest:?} codes apart");
}

/// An [`ImageShader`] is one picture as a paint and as a slot, at every quality and tile mode,
/// minified and magnified.
///
/// Red-check: leave the levels out of the bits of `FragmentProgramSlot::of`, or
/// bind the clamped `linear_sampler` for each slot in `program_textures`.
/// ```diff
/// src/pipelines/fragment_program.rs
/// -                Self::BOUND | TiledRead::of(shader, loaded).bits(),
/// +                Self::BOUND | (TiledRead::of(shader, loaded).bits() & 0xffff),
/// ```
/// ```diff
/// src/filters/program.rs
/// -        Some(image) => pipelines.tiling_sampler(device, image.tiling).clone(),
/// +        Some(_) => pipelines.linear_sampler.clone(),
/// ```
#[test]
fn flui_image_matches_an_image_shader_under_every_filter_quality_and_tile_mode() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let reads = program("return flui_image(0u, uv - vec2<f32>(0.25));", 0);
    for (name, side, image) in pictures() {
        let scale = SIDE / f64::from(side);
        let placed = [
            [scale, 0.0, SIDE * 0.25],
            [0.0, scale, SIDE * 0.25],
            [0.0, 0.0, 1.0],
        ];
        for quality in [
            FilterQuality::None,
            FilterQuality::Low,
            FilterQuality::Medium,
            FilterQuality::High,
        ] {
            for mode in [
                TileMode::Clamp,
                TileMode::Repeat,
                TileMode::Mirror,
                TileMode::Decal,
            ] {
                let image =
                    ImageShader::from_image(image.clone(), mode, mode).with_filter_quality(quality);
                let paint = Shader::Image(image.clone().with_transform(placed));
                assert_close(
                    &format!("{name}, {quality:?}, {mode:?}"),
                    &frame(&renderer, Shape::Box, with_image(&reads, image)),
                    &frame(&renderer, Shape::Box, paint),
                    2,
                );
            }
        }
    }
}

/// A coordinate that is scaled reads as an image shader that scales the image, once the program
/// says how far it steps, in every shape a program fills and to the edge of each.
///
/// Red-check: take the steps of the clamped `programUv`, and those at the edge of
/// a turned box differ.
/// ```diff
/// src/shaders/fragment_program_host.wgsl
/// -    flui_uv_step_x = dpdx(in.uv);
/// -    flui_uv_step_y = dpdy(in.uv);
/// +    flui_uv_step_x = dpdx(programUv(in));
/// +    flui_uv_step_y = dpdy(programUv(in));
/// ```
#[test]
fn a_program_names_the_steps_of_its_own_coordinate() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let named = program(
        "let n = flui_uniform(0u).x;
         return flui_image_grad(0u, uv * n, flui_uv_dx() * n, flui_uv_dy() * n);",
        16,
    );
    let image = Image::from_rgba8(62, 62, texels(62));
    let shader = || {
        ImageShader::from_image(image.clone(), TileMode::Mirror, TileMode::Mirror)
            .with_filter_quality(FilterQuality::High)
    };
    // Mirrored, since `uv` ends with the square, half a pixel before the smooth edge of a turned one:
    // a repeated image would show its other side there.
    // Minified between two levels, and magnified, where the cubic reads.
    for times in [2.6, 0.2] {
        let scale = SIDE / (62.0 * times);
        let paint = || {
            let placed = [[scale, 0.0, 0.0], [0.0, scale, 0.0], [0.0, 0.0, 1.0]];
            Shader::Image(shader().with_transform(placed))
        };
        for shape in [
            Shape::Box,
            Shape::TurnedBox,
            Shape::Path,
            Shape::Mesh,
            Shape::Mask,
            Shape::Filter,
        ] {
            // White under a filter or a mask is the box a paint fills.
            let drawn = if matches!(shape, Shape::Filter | Shape::Mask) {
                Shape::Box
            } else {
                shape
            };
            let expected = frame(&renderer, drawn, paint());
            // The program scales its coordinate alone, or the slot does half of it.
            for (by_slot, slot) in [
                (1.0, shader()),
                (2.0, {
                    let half = [[0.5, 0.0, 0.0], [0.0, 0.5, 0.0], [0.0, 0.0, 1.0]];
                    shader().with_transform(half)
                }),
            ] {
                let steps = named
                    .shader()
                    .try_vec4(0, [(times / by_slot) as f32, 0.0, 0.0, 0.0])
                    .expect("the row is there")
                    .try_image(ImageSlot::SLOT_0, slot)
                    .expect("the first slot is there");
                assert_close(
                    &format!("{shape:?}, {times} times, {by_slot} of them by the slot"),
                    &frame(&renderer, shape, Shader::fragment(steps)),
                    &expected,
                    2,
                );
            }
        }
    }
}

/// Steps of zero, and those that are not finite, read level zero, which a table asks for.
///
/// Red-check: answer `true` for `is_bounded` in `footprintOf`.
/// ```diff
/// src/shaders/include/tiled_read.wgsl
/// -    let is_bounded = isBoundedStep(dpx_dx) && isBoundedStep(dpx_dy);
/// +    let is_bounded = true;
/// ```
#[test]
fn steps_of_zero_and_not_finite_read_level_zero() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let image = ImageShader::from_image(
        Image::from_rgba8(62, 62, texels(62)),
        TileMode::Clamp,
        TileMode::Clamp,
    );
    let scale = SIDE / 62.0;
    let placed = [[scale, 0.0, 0.0], [0.0, scale, 0.0], [0.0, 0.0, 1.0]];
    let paint = image.clone().with_filter_quality(FilterQuality::Low);
    let level_zero = frame(
        &renderer,
        Shape::Box,
        Shader::Image(paint.with_transform(placed)),
    );
    let image = image.with_filter_quality(FilterQuality::Medium);
    // A row past the program's own is zero, which no compiler folds. The step that is no number is
    // made of its bits: Metal may answer one for a value divided by itself.
    let infinite = "vec2<f32>(0.0, 1.0 / flui_uniform(9u).x)";
    let no_number =
        "bitcast<vec2<f32>>(bitcast<vec2<u32>>(flui_uniform(9u).xy) | vec2<u32>(0x7fc00000u))";
    for (across, down) in [
        ("vec2<f32>(0.0)", "vec2<f32>(0.0)"),
        (infinite, infinite),
        (no_number, no_number),
        ("flui_uv_dx()", infinite),
        ("flui_uv_dx()", no_number),
        (infinite, "flui_uv_dy()"),
        (no_number, "flui_uv_dy()"),
    ] {
        let body = format!("return flui_image_grad(0u, uv, {across}, {down});");
        let read = with_image(&program(&body, 0), image.clone());
        assert_close(
            &format!("{across} across and {down} down"),
            &frame(&renderer, Shape::Box, read),
            &level_zero,
            2,
        );
    }
}

/// A slot of `FilterQuality::None` answers the bytes of a texel, those of a clear one too.
///
/// Red-check: load `TextureKey::standalone` for it in `resolve_program_slots`.
/// ```diff
/// src/filters/program.rs
/// -            TextureKey::as_given(image, false)
/// +            TextureKey::standalone(image, false)
/// ```
#[test]
fn a_slot_at_none_answers_the_texels_as_given() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let table = [
        [10, 200, 31, 0],
        [77, 5, 250, 8],
        [1, 2, 3, 128],
        [255, 254, 253, 255],
    ];
    let image = Image::from_rgba8(2, 2, table.concat());
    let slot = || {
        ImageShader::from_image(image.clone(), TileMode::Clamp, TileMode::Clamp)
            .with_filter_quality(FilterQuality::None)
    };
    let read = |body: &str| {
        let shader = with_image(&program(body, 0), slot());
        frame(&renderer, Shape::Box, shader)
    };
    let colours = read("return vec4<f32>(flui_image(0u, uv).rgb, 1.0);");
    let alphas = read("return vec4<f32>(flui_image(0u, uv).aaa, 1.0);");
    for (texel, [red, green, blue, alpha]) in table.into_iter().enumerate() {
        let (x, y) = (12 + 24 * (texel as u32 % 2), 12 + 24 * (texel as u32 / 2));
        let at = ((y * FRAME + x) * 4) as usize;
        assert_eq!(colours[at..at + 3], [red, green, blue], "texel {texel}");
        assert_eq!(alphas[at..at + 3], [alpha; 3], "alpha of texel {texel}");
    }
}

/// A read whose level the program's branches and loops decide nothing of.
///
/// Red-check: take `dpdx(uv)` and `dpdy(uv)` in `flui_image`.
/// ```diff
/// src/shaders/fragment_program_host.wgsl
/// -    return flui_image_grad(slot, uv, flui_uv_step_x, flui_uv_step_y);
/// +    return flui_image_grad(slot, uv, dpdx(uv), dpdy(uv));
/// ```
#[test]
fn a_read_under_a_branch_is_the_read_outside_it() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let image = ImageShader::from_image(
        Image::from_rgba8(62, 62, texels(62)),
        TileMode::Clamp,
        TileMode::Clamp,
    )
    .with_filter_quality(FilterQuality::Medium);
    let read = |body: &str| {
        let shader = with_image(&program(body, 0), image.clone());
        frame(&renderer, Shape::Box, shader)
    };
    let outside = read("return flui_image(0u, uv);");
    let inside = read(
        // The coordinates of two neighbours are far apart, and what each reads is its own `uv`.
        "let is_odd = u32(at.x) % 2u;
         let place = uv + 7.0 * f32(1u - is_odd);
         if (is_odd == 1u) {
             return flui_image(0u, place);
         }
         var last = vec4<f32>(0.0);
         for (var turn = 0; turn < 1 + i32(at.y) % 2; turn = turn + 1) {
             last = flui_image(0u, place - vec2<f32>(7.0));
         }
         return last;",
    );
    assert_close("under a branch", &inside, &outside, 1);
}

/// The levels a filter's slot asks for are made in the frame that first asks, before its pass.
///
/// Red-check: leave `encode_pending_mipmaps` out of `apply_program_filter`.
/// ```diff
/// src/filters/program.rs
/// -    resources
/// -        .texture_cache_mut()
/// -        .encode_pending_mipmaps(encoder);
/// ```
#[test]
fn the_first_frame_of_a_program_filter_reads_the_levels_of_its_slot() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let image = ImageShader::from_image(
        Image::from_rgba8(248, 248, texels(248)),
        TileMode::Clamp,
        TileMode::Clamp,
    )
    .with_filter_quality(FilterQuality::Medium);
    let reads = program("return flui_image(0u, uv);", 0);
    let filtered = frame(&renderer, Shape::Filter, with_image(&reads, image.clone()));
    let filled = frame(&renderer, Shape::Box, with_image(&reads, image));
    assert_close("a filter's first frame", &filtered, &filled, 2);
}
