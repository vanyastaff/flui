//! A vertex mesh in a gradient, a colour or a fragment program (ADR-0457 §2): where the paint is
//! read, and how it combines with the vertex colours. `textured_vertices` holds the same of an
//! image.

use super::pixel_at;
use super::textured_vertices::{SIZE, painter, render};
use crate::record::{
    batches::GRADIENT_STOPS_PER_SEGMENT, budget::RecordingBudget, command_ir::DrawItem,
    effects::GradientStop,
};
use flui_foundation::geometry::{Offset, Point, Rect};
use flui_painting::{
    VertexMesh,
    paint::{BlendMode, FragmentProgram, Paint, Shader, TileMode, VertexBlendMode, VertexMode},
    styling::{Color, ColorRamp, GradientColorSpace},
};

const RED: Color = Color::rgba(255, 0, 0, 255);
const BLUE: Color = Color::rgba(0, 0, 255, 255);

/// The box the meshes fill, on whole pixels.
const BOX: Rect<f64> = Rect::from_ltrb(8.0, 8.0, 56.0, 48.0);

/// Two triangles over [`BOX`], from its left top around it.
fn mesh(colors: Option<[Color; 4]>, points: Option<[(f64, f64); 4]>) -> VertexMesh {
    let corners = [
        (BOX.left(), BOX.top()),
        (BOX.right(), BOX.top()),
        (BOX.right(), BOX.bottom()),
        (BOX.left(), BOX.bottom()),
    ];
    VertexMesh::new(
        VertexMode::TriangleFan,
        corners.map(Point::from).to_vec(),
        colors.map(|colors| colors.to_vec()),
        points.map(|points| points.map(Point::from).to_vec()),
        vec![0, 1, 2, 3],
    )
}

fn drawn(mesh: VertexMesh, mode: VertexBlendMode, paint: &Paint) -> Vec<u8> {
    render(&mut painter(), |canvas| {
        canvas.draw_vertices(mesh, mode, paint);
    })
}

fn shaded(shader: Shader) -> Paint {
    Paint::fill(Color::WHITE).with_shader(shader)
}

fn program(source: &str) -> Shader {
    let program = FragmentProgram::try_new("vertex mesh", source, 0).expect("a valid program");
    Shader::fragment(program.shader())
}

/// The gradients of each kind, one of them with stops that no texture of even points holds.
fn gradients() -> [Shader; 4] {
    let ramp = ColorRamp::from([RED, Color::rgba(0, 255, 0, 120), BLUE]);
    let centre = Offset::new(30.0, 24.0);
    [
        Shader::linear_gradient(
            Offset::new(12.0, 10.0),
            Offset::new(44.0, 40.0),
            ramp.clone(),
            TileMode::Mirror,
        ),
        Shader::linear_gradient(
            Offset::new(12.0, 0.0),
            Offset::new(40.0, 0.0),
            [(0.0, RED), (0.5, RED), (0.5, BLUE), (1.0, BLUE)],
            TileMode::Decal,
        ),
        Shader::RadialGradient {
            center: centre,
            radius: 14.0,
            ramp: ramp.clone(),
            tile_mode: TileMode::Repeat,
            focal: Some(Offset::new(34.0, 20.0)),
            focal_radius: Some(2.0),
        },
        Shader::SweepGradient {
            center: centre,
            ramp,
            tile_mode: TileMode::Clamp,
            start_angle: 0.5,
            end_angle: 5.0,
        },
    ]
}

/// The largest difference of a channel of two frames, and where.
fn furthest(a: &[u8], b: &[u8]) -> (u8, usize) {
    let differences = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b));
    differences
        .enumerate()
        .map(|(at, difference)| (difference, at / 4))
        .max()
        .expect("frames of pixels")
}

/// A mesh without texture coordinates or colours shows the picture a rectangle of the same paint
/// does, under the paint's alpha too, whatever the vertex blend mode.
///
/// Red-check: read `clip_position` for `place` in `mesh_gradient.wgsl`, leave
/// `mesh.box_and_opacity.z` out of it, or take the bounds without their room in
/// `draw_shaded_vertices` for the origin of the places. Take the paint's own alpha for a solid shader
/// there, and the colour of the last row fades.
///
/// ```diff
/// src/shaders/mesh_gradient.wgsl
/// -let straight = gradientColorAt(gradient, in.place, in.world_pos);
/// +let straight = gradientColorAt(gradient, in.clip_position.xy, in.world_pos);
/// ```
///
/// ```diff
/// src/shaders/mesh_gradient.wgsl
/// -return ShadedFragment(color * mesh.box_and_opacity.z, clip_alpha);
/// +return ShadedFragment(color, clip_alpha);
/// ```
///
/// ```diff
/// src/record/batches/vertices.rs
/// -_ => (sampled, [1.0; 2]),
/// +_ => (bounds, [1.0; 2]),
/// ```
///
/// ```diff
/// src/record/batches/vertices.rs
/// -Shader::Solid { .. } => &whole,
/// +Shader::Solid { .. } => paint,
/// ```
#[test]
fn a_mesh_without_coordinates_shows_what_a_rectangle_shows() {
    let program = program(
        "fn flui_fragment(at: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(uv, fract(at.x / 16.0), 0.75);
        }",
    );
    let shaders = gradients().into_iter().chain([
        program,
        Shader::Solid {
            color: Color::rgba(90, 60, 200, 150),
        },
    ]);
    for (index, shader) in shaders.enumerate() {
        for alpha in [255, 100] {
            let paint = Paint::fill(Color::rgba(255, 255, 255, alpha)).with_shader(shader.clone());
            let rectangle = render(&mut painter(), |canvas| canvas.draw_rect(BOX, &paint));
            let meshed = drawn(mesh(None, None), VertexBlendMode::Dst, &paint);
            assert!(
                rectangle
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|pixel| pixel[3] > 60),
                "shader {index}: the rectangle is drawn"
            );
            let (difference, pixel) = furthest(&rectangle, &meshed);
            assert!(
                difference <= 1,
                "shader {index}, alpha {alpha}: {difference} at pixel {pixel}"
            );
        }
    }
}

/// Texture coordinates move and scale what the mesh reads: a corner of the mesh shows the paint's
/// point its vertex names, and the middle the point halfway.
///
/// Red-check: pass `vertices` for `shader_points` in `DrawBatcher::draw_vertices`, or clamp the
/// `uv` in `programUv` of `fragment_program_vertices.wgsl`.
///
/// ```diff
/// src/record/batches/vertices.rs
/// -shader_points: tex_coords.unwrap_or(vertices),
/// +shader_points: vertices,
/// ```
///
/// ```diff
/// src/shaders/fragment_program_vertices.wgsl
///  fn programUv(in: VertexOutput) -> vec2<f32> {
/// -return in.uv;
/// +return clamp(in.uv, vec2<f32>(0.0), vec2<f32>(1.0));
/// ```
#[test]
fn a_mesh_reads_its_paint_at_the_texture_coordinates() {
    // The ramp runs over x from 1000 to 1100, and the mesh shows it backwards.
    let ramp = shaded(Shader::linear_gradient(
        Offset::new(1000.0, 0.0),
        Offset::new(1100.0, 0.0),
        ColorRamp::from([RED, BLUE]).in_color_space(GradientColorSpace::Srgb),
        TileMode::Clamp,
    ));
    let backwards = [(1100.0, 5.0), (1000.0, 5.0), (1000.0, 5.0), (1100.0, 5.0)];
    let pixels = drawn(mesh(None, Some(backwards)), VertexBlendMode::Src, &ramp);
    for x in 8..56 {
        let along = 1.0 - (f64::from(x - 8) + 0.5) / 48.0;
        let [red, _, blue, alpha] = pixel_at(&pixels, SIZE, x, 30);
        let expected = [255.0 * (1.0 - along), 255.0 * along];
        for (channel, expected) in [red, blue].into_iter().zip(expected) {
            assert!(
                (f64::from(channel) - expected).abs() <= 1.5,
                "at {x}: {channel}, expected {expected:.1}"
            );
        }
        assert_eq!(alpha, 255);
    }

    // A program's `uv` goes over the mesh's bounds, twice across and once back down here.
    let grid = shaded(program(
        "fn flui_fragment(_at: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(uv.x / 4.0, uv.y + 0.5, 0.0, 1.0);
        }",
    ));
    let (left, top, width, height) = (BOX.left(), BOX.top(), BOX.width(), BOX.height());
    let at = |u: f64, v: f64| (left + u * width, top + v * height);
    let points = [at(1.0, 0.5), at(3.0, 0.5), at(3.0, -0.5), at(1.0, -0.5)];
    let pixels = drawn(mesh(None, Some(points)), VertexBlendMode::Src, &grid);
    for (x, y) in [(8, 8), (55, 8), (30, 28), (9, 47), (55, 47)] {
        let u = 1.0 + 2.0 * (f64::from(x - 8) + 0.5) / width;
        let v = 0.5 - (f64::from(y - 8) + 0.5) / height;
        let [red, green, ..] = pixel_at(&pixels, SIZE, x, y);
        let expected = [u / 4.0, v + 0.5].map(|channel| channel * 255.0);
        for (channel, expected) in [red, green].into_iter().zip(expected) {
            assert!(
                (f64::from(channel) - expected).abs() <= 1.5,
                "({x}, {y}): {channel}, expected {expected:.1}"
            );
        }
    }
}

/// A gradient and a program combine with the vertex colours, which are interpolated premultiplied,
/// by the mode's formula, as `vertex_blend_mode_combines_colours_with_the_shader` holds of an
/// image; the paint's alpha then scales the two together.
///
/// Red-check: leave `mesh.box_and_opacity.z` out of `mesh_gradient.wgsl`, or the paint's alpha out
/// after `withVertexColor` in `fragment_program_host.wgsl`.
///
/// ```diff
/// src/shaders/mesh_gradient.wgsl
/// -return ShadedFragment(color * mesh.box_and_opacity.z, clip_alpha);
/// +return ShadedFragment(color, clip_alpha);
/// ```
///
/// ```diff
/// src/shaders/fragment_program_host.wgsl
/// -user_color.a = user_color.a * flui_host.paint_meta.x;
/// ```
#[test]
fn a_paint_combines_with_the_vertex_colours_by_the_mode() {
    let source = Color::rgba(0, 0, 255, 64);
    let same = |color| {
        Shader::linear_gradient(
            Offset::ZERO,
            Offset::new(9.0, 0.0),
            [color; 2],
            TileMode::Clamp,
        )
    };
    let paints = [
        ("gradient", same(source)),
        ("colour", Shader::Solid { color: source }),
        (
            "program",
            program(
                "fn flui_fragment(_at: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {
                    return vec4<f32>(0.0, 0.0, 1.0, 64.0 / 255.0);
                }",
            ),
        ),
    ];
    // The colour halfway down the mesh is the mean of the two, premultiplied.
    let ends = [Color::rgba(0, 255, 0, 255), Color::rgba(255, 0, 0, 51)];
    let colors = Some([ends[0], ends[0], ends[1], ends[1]]);
    let (s, d) = ([0.0, 0.0, 64.0 / 255.0, 64.0 / 255.0], [0.1, 0.5, 0.0, 0.6]);
    let modes = [
        VertexBlendMode::Clear,
        VertexBlendMode::Src,
        VertexBlendMode::Dst,
        VertexBlendMode::SrcOver,
        VertexBlendMode::DstOver,
        VertexBlendMode::SrcIn,
        VertexBlendMode::DstIn,
        VertexBlendMode::SrcOut,
        VertexBlendMode::DstOut,
        VertexBlendMode::SrcAtop,
        VertexBlendMode::DstAtop,
        VertexBlendMode::Xor,
        VertexBlendMode::Plus,
        VertexBlendMode::Modulate,
    ];
    for (name, shader) in paints {
        for mode in modes {
            let [source_alpha, color_alpha] = [s[3], d[3]];
            let (source_share, color_share) = match mode {
                VertexBlendMode::Clear | VertexBlendMode::Modulate => (0.0, 0.0),
                VertexBlendMode::Src => (1.0, 0.0),
                VertexBlendMode::Dst => (0.0, 1.0),
                VertexBlendMode::SrcOver => (1.0, 1.0 - source_alpha),
                VertexBlendMode::DstOver => (1.0 - color_alpha, 1.0),
                VertexBlendMode::SrcIn => (color_alpha, 0.0),
                VertexBlendMode::DstIn => (0.0, source_alpha),
                VertexBlendMode::SrcOut => (1.0 - color_alpha, 0.0),
                VertexBlendMode::DstOut => (0.0, 1.0 - source_alpha),
                VertexBlendMode::SrcAtop => (color_alpha, 1.0 - source_alpha),
                VertexBlendMode::DstAtop => (1.0 - color_alpha, source_alpha),
                VertexBlendMode::Xor => (1.0 - color_alpha, 1.0 - source_alpha),
                VertexBlendMode::Plus => (1.0, 1.0),
            };
            let product = f64::from(u8::from(mode == VertexBlendMode::Modulate));
            // A solid shader supplies its whole colour.
            let opacity = if name == "colour" { 1.0 } else { 200.0 / 255.0 };
            let paint = Paint::fill(Color::rgba(0, 0, 0, 200)).with_shader(shader.clone());
            let pixels = drawn(mesh(colors, None), mode, &paint);
            // Between the rows 27 and 28, whose mean the middle is.
            let rows = [27, 28].map(|y| pixel_at(&pixels, SIZE, 30, y));
            for channel in 0..4 {
                let (s, d) = (s[channel], d[channel]);
                let mixed = s * source_share + d * color_share + s * d * product;
                let expected = mixed * opacity * 255.0;
                let shown = f64::midpoint(rows[0][channel].into(), rows[1][channel].into());
                assert!(
                    (shown - expected).abs() <= 2.0,
                    "{name}, {mode:?}, channel {channel}: {shown}, expected {expected:.1}"
                );
            }
        }
    }
}

/// A mesh in a gradient takes each blend mode of its paint: over whole pixels it shows what a
/// rectangle does.
///
/// Red-check: build every pipeline of `mesh_gradient` for `BlendMode::SrcOver`.
///
/// ```diff
/// src/pipelines/fragment_program.rs
/// +let output = FillOutput::Folded(BlendMode::SrcOver);
///  self.mesh_gradient_pipelines
///  .entry(output)
/// ```
#[test]
fn a_mesh_in_a_gradient_blends_as_a_rectangle_does() {
    let gradient = gradients()[0].clone();
    for mode in [
        BlendMode::Src,
        BlendMode::DstIn,
        BlendMode::Plus,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Luminosity,
    ] {
        let paint = shaded(gradient.clone()).with_blend_mode(mode);
        let frame = |meshed: bool| {
            render(&mut painter(), |canvas| {
                let under = Rect::from_xywh(0.0, 0.0, 64.0, 30.0);
                canvas.draw_rect(under, &Paint::fill(Color::rgba(200, 120, 40, 180)));
                if meshed {
                    canvas.draw_vertices(mesh(None, None), VertexBlendMode::Modulate, &paint);
                } else {
                    canvas.draw_rect(BOX, &paint);
                }
            })
        };
        let (difference, pixel) = furthest(&frame(false), &frame(true));
        assert!(difference <= 2, "{mode:?}: {difference} at pixel {pixel}");
    }
}

/// A mesh whose segment has no room for its stops seals it, and shows in the next what it shows in
/// the first.
///
/// Red-check: leave the seal out of `place_mesh_gradient`.
///
/// ```diff
/// src/record/batches/gradients.rs
///  if held + ramp.len() > GRADIENT_STOPS_PER_SEGMENT {
/// -target.seal();
/// ```
#[test]
fn a_mesh_goes_on_in_the_next_segment_where_its_stops_find_no_room() {
    let paint = shaded(gradients()[0].clone());
    let shown = |taken: usize| {
        let mut sealed = 0;
        let mut stage = super::clip_frames::Stage::new((64, 64));
        let frame = stage.next_frame(|painter| {
            let corner = Rect::from_ltrb(60.0, 60.0, 64.0, 64.0);
            painter.draw_rect(corner, &Paint::fill(Color::GREEN));
            let segment = &mut *painter.current_segment;
            segment.budget = RecordingBudget::new(usize::MAX, usize::MAX);
            let stops: Vec<GradientStop> = vec![bytemuck::Zeroable::zeroed(); taken];
            segment
                .current_gradient_stops
                .extend_from_slice(&mut segment.budget, &stops);
            painter.draw_vertices(&mesh(None, None), VertexBlendMode::Src, &paint);
            let segments = painter.draw_order.iter();
            sealed = segments
                .filter(|item| matches!(item, DrawItem::Segment(_)))
                .count();
        });
        (sealed, frame.expect("the frame draws").pixels)
    };
    let (sealed, whole) = shown(0);
    assert_eq!(sealed, 0, "an empty table has room for the mesh");
    assert!(whole.as_chunks::<4>().0.iter().any(|pixel| pixel[0] > 200));
    let (sealed, pixels) = shown(GRADIENT_STOPS_PER_SEGMENT);
    assert_eq!(sealed, 1);
    assert!(pixels == whole, "other pixels in the next segment");
}
