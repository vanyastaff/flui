//! A vertex mesh with `u32` indices, its strip and fan modes, and a mesh whose paint is an
//! image shader sampled at each vertex's texture coordinate and combined with its colour by
//! the vertex blend mode (ADR-0457 §2).
use super::*;
use flui_foundation::geometry::Point;
use flui_painting::{
    Canvas, VertexMesh,
    paint::{
        FilterQuality, Image, ImageShader, Paint, Shader, TileMode, VertexBlendMode, VertexMode,
    },
    styling::Color,
};
use std::sync::atomic::{AtomicUsize, Ordering};

const SIZE: u32 = 64;

fn render(painter: &mut FramePainter, draw: impl FnOnce(&mut Canvas)) -> Vec<u8> {
    let (device, queue) = test_device_and_queue();
    let (target, _view) = crate::tests::support::create_target(
        &device,
        "textured vertices",
        SIZE,
        SIZE,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let mut canvas = Canvas::new();
    draw(&mut canvas);
    let list = canvas.finish();
    painter.begin_frame().expect("mesh frame begins");
    {
        let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(painter);
        crate::layers::routing::dispatch_commands(&list, &mut dispatcher);
    }
    let mut encoder = crate::frame::encoder::FrameEncoder::new(&device, None);
    // Rendered to the texture, not its view, so a `Multiply` paint can copy its backdrop.
    painter
        .render_to_texture_with_load(
            &target,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            &mut encoder,
        )
        .expect("mesh frame renders");
    painter.submit_encoder(encoder).expect("mesh frame submits");
    painter.finish_frame();
    crate::tests::support::readback_bytes(&device, &queue, &target, SIZE, SIZE)
}

fn painter() -> FramePainter {
    let (device, queue) = test_device_and_queue();
    FramePainter::with_shared_device(device, queue, READBACK_FORMAT, (SIZE, SIZE))
}

/// A 4x4 image, every texel a distinct opaque colour.
fn quadrants() -> (Image, impl Fn(u32, u32) -> [u8; 4]) {
    let texel = |x: u32, y: u32| [(x * 80) as u8, (y * 80) as u8, 200, 255];
    let bytes = (0..4)
        .flat_map(|y| (0..4).map(move |x| texel(x, y)))
        .flatten()
        .collect();
    (Image::from_rgba8(4, 4, bytes), texel)
}

fn image_paint(image: Image, quality: FilterQuality) -> Paint {
    Paint::fill(Color::WHITE).with_shader(Shader::image(
        ImageShader::from_image(image, TileMode::Clamp, TileMode::Clamp)
            .with_filter_quality(quality),
    ))
}

/// A parallelogram drawn by the triangles `(0, 1, 2)` and `(0, 2, 3)` of its corners
/// `origin`, `origin + x`, `origin + x + y`, `origin + y`: the target point of the unit
/// point `(s, t)` and back.
struct Parallelogram {
    origin: [f64; 2],
    x: [f64; 2],
    y: [f64; 2],
}

impl Parallelogram {
    fn corners(&self) -> [Point<f64>; 4] {
        let at = |s: f64, t: f64| {
            Point::new(
                self.origin[0] + s * self.x[0] + t * self.y[0],
                self.origin[1] + s * self.x[1] + t * self.y[1],
            )
        };
        [at(0.0, 0.0), at(1.0, 0.0), at(1.0, 1.0), at(0.0, 1.0)]
    }

    fn unit(&self, px: f64, py: f64) -> (f64, f64) {
        let determinant = self.x[0] * self.y[1] - self.x[1] * self.y[0];
        let (dx, dy) = (px - self.origin[0], py - self.origin[1]);
        (
            (self.y[1] * dx - self.y[0] * dy) / determinant,
            (self.x[0] * dy - self.x[1] * dx) / determinant,
        )
    }
}

/// A rotated parallelogram, wider than tall.
const SHAPE: Parallelogram = Parallelogram {
    origin: [12.0, 4.0],
    x: [44.0, 10.0],
    y: [-8.0, 48.0],
};

/// 65 540 vertices, the first 65 536 never drawn: every triangle names indices past
/// `u16::MAX`. The mesh samples the image at its texture coordinates (`None` quality reads
/// the nearest texel) and multiplies it by the vertex colour, so each pixel is the texel
/// the inverse map names times that colour.
///
/// Red-check: truncate the indices to `u16` in `expand_triangle_list`, or bind
/// `vs_mesh` for a textured mesh in `ShaderGeometryKind::entry_point`, and the pixels
/// miss.
#[test]
fn textured_vertex_mesh_above_65536_vertices_samples_image() {
    let (image, texel) = quadrants();
    let unused = 1_usize << 16;
    let centre = Point::new(30.0, 30.0);
    let mut vertices = vec![centre; unused];
    vertices.extend(SHAPE.corners());
    let mut tex_coords = vec![Point::new(0.0, 0.0); unused];
    tex_coords.extend([
        Point::new(0.0, 0.0),
        Point::new(4.0, 0.0),
        Point::new(4.0, 4.0),
        Point::new(0.0, 4.0),
    ]);
    let vertex_colour = Color::rgba(255, 128, 255, 255);
    let first = u32::try_from(unused).expect("fits");
    let mesh = VertexMesh::new(
        VertexMode::Triangles,
        vertices,
        Some(vec![vertex_colour; unused + 4]),
        Some(tex_coords),
        vec![first, first + 1, first + 2, first, first + 2, first + 3],
    );
    let pixels = render(&mut painter(), |canvas| {
        canvas.draw_vertices(
            mesh,
            VertexBlendMode::Modulate,
            &image_paint(image, FilterQuality::None),
        );
    });
    let mut compared = 0;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (s, t) = SHAPE.unit(f64::from(x) + 0.5, f64::from(y) + 0.5);
            let (u, v) = (s * 4.0, t * 4.0);
            // Inside, and clear of a texel edge, where the nearest texel is unambiguous.
            if !(0.05..3.95).contains(&u)
                || !(0.05..3.95).contains(&v)
                || (u - u.round()).abs() < 0.05
                || (v - v.round()).abs() < 0.05
            {
                continue;
            }
            let sampled = texel(u as u32, v as u32);
            let expected = [
                sampled[0],
                ((u16::from(sampled[1]) * 128 + 127) / 255) as u8,
                sampled[2],
                255,
            ];
            let got = pixel_at(&pixels, SIZE, x, y);
            assert!(
                got.iter().zip(expected).all(|(g, e)| g.abs_diff(e) <= 1),
                "pixel ({x}, {y}) at texel ({u:.2}, {v:.2}): {got:?}, expected {expected:?}"
            );
            compared += 1;
        }
    }
    assert!(compared > 600, "the mesh covers the target: {compared}");
}

/// A strip and a fan over the same points draw what the triangle list they expand to
/// draws, a strip's reversed triangles included.
///
/// Red-check: skip the odd triangles of a strip in `expand_triangle_list` and the strip
/// misses pixels the list draws.
#[test]
fn vertex_modes_draw_as_their_triangle_lists() {
    let points = vec![
        Point::new(4.0, 8.0),
        Point::new(14.0, 56.0),
        Point::new(24.0, 6.0),
        Point::new(36.0, 58.0),
        Point::new(46.0, 10.0),
        Point::new(60.0, 50.0),
    ];
    let colours = vec![
        Color::RED,
        Color::GREEN,
        Color::BLUE,
        Color::rgba(255, 255, 0, 255),
        Color::rgba(0, 255, 255, 255),
        Color::rgba(255, 0, 255, 255),
    ];
    let draw = |mode: VertexMode, indices: Vec<u32>| {
        let mesh = VertexMesh::new(mode, points.clone(), Some(colours.clone()), None, indices);
        render(&mut painter(), |canvas| {
            canvas.draw_vertices(
                mesh,
                VertexBlendMode::Modulate,
                &Paint::fill(Color::WHITE).with_anti_alias(false),
            );
        })
    };
    let strip = draw(VertexMode::TriangleStrip, vec![0, 1, 2, 3, 4, 5]);
    let strip_list = draw(
        VertexMode::Triangles,
        vec![0, 1, 2, 2, 1, 3, 2, 3, 4, 4, 3, 5],
    );
    assert_eq!(strip, strip_list, "a strip draws its triangle list");
    let covered = strip.as_chunks::<4>().0.iter().filter(|p| p[3] > 0).count();
    assert!(covered > 1500, "the strip covers the target: {covered}");

    let fan = draw(VertexMode::TriangleFan, vec![0, 1, 3, 5, 4, 2]);
    let fan_list = draw(
        VertexMode::Triangles,
        vec![0, 1, 3, 0, 3, 5, 0, 5, 4, 0, 4, 2],
    );
    assert_eq!(fan, fan_list, "a fan draws its triangle list");
    assert!(fan.as_chunks::<4>().0.iter().filter(|p| p[3] > 0).count() > 1000);
}

/// The sample is the source and the vertex colour the destination, both premultiplied:
/// a translucent blue image under translucent green vertices reads back as each mode's
/// formula. `VertexBlendMode` has no advanced mode, so none can be asked for.
///
/// Red-check: swap `source` and `in.vertex_color` in `shadeFragment`'s vertex-colour
/// branch, or drop `FLAG_VERTEX_COLORS` from the flags `replay_shader_fill` writes, and the
/// pixels miss.
#[test]
fn vertex_blend_mode_combines_colours_with_the_shader() {
    let image = Image::from_rgba8(2, 2, [0, 0, 255, 128].repeat(4));
    let vertex = Color::rgba(0, 255, 0, 191);
    let s = [0.0, 0.0, 128.0 / 255.0, 128.0 / 255.0];
    let da = 191.0 / 255.0;
    let d = [0.0, da, 0.0, da];
    let cases: [(VertexBlendMode, [f64; 4]); 4] = [
        (VertexBlendMode::Modulate, [0, 1, 2, 3].map(|c| s[c] * d[c])),
        (VertexBlendMode::Src, s),
        (VertexBlendMode::Dst, d),
        (
            VertexBlendMode::SrcOver,
            [0, 1, 2, 3].map(|c| s[c] + d[c] * (1.0 - s[3])),
        ),
    ];
    let corners = SHAPE.corners().to_vec();
    for (mode, expected) in cases {
        let mesh = textured_shape(vertex);
        let pixels = render(&mut painter(), |canvas| {
            canvas.draw_vertices(mesh, mode, &image_paint(image.clone(), FilterQuality::None));
        });
        expect_inside(&pixels, &format!("{mode:?}"), expected);
    }

    // The paint's blend mode then lays the combined colour on the canvas: `Src`
    // vertices give the sample, which `Multiply` lays over opaque grey.
    let grey = 128.0 / 255.0;
    let multiplied = [
        s[0] * grey + grey * (1.0 - s[3]),
        s[1] * grey + grey * (1.0 - s[3]),
        s[2] * grey + grey * (1.0 - s[3]),
        1.0,
    ];
    let pixels = render(&mut painter(), |canvas| {
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, f64::from(SIZE), f64::from(SIZE)),
            &Paint::fill(Color::rgba(128, 128, 128, 255)),
        );
        canvas.draw_vertices(
            textured_shape(vertex),
            VertexBlendMode::Src,
            &image_paint(image.clone(), FilterQuality::None)
                .with_blend_mode(flui_painting::paint::BlendMode::Multiply),
        );
    });
    expect_inside(&pixels, "Src under a Multiply paint", multiplied);

    // Without colours and without a shader the paint's colour is drawn.
    let pixels = render(&mut painter(), |canvas| {
        canvas.draw_vertices(
            VertexMesh::new(
                VertexMode::TriangleFan,
                corners.clone(),
                None,
                None,
                vec![0, 1, 2, 3],
            ),
            VertexBlendMode::Dst,
            &Paint::fill(Color::rgba(255, 0, 0, 255)),
        );
    });
    expect_inside(&pixels, "no colours, no shader", [1.0, 0.0, 0.0, 1.0]);
}

/// The shape with every vertex coloured `vertex` and texture coordinates over a 2x2 image.
fn textured_shape(vertex: Color) -> VertexMesh {
    VertexMesh::new(
        VertexMode::TriangleFan,
        SHAPE.corners().to_vec(),
        Some(vec![vertex; 4]),
        Some(vec![
            Point::new(0.0, 0.0),
            Point::new(2.0, 0.0),
            Point::new(2.0, 2.0),
            Point::new(0.0, 2.0),
        ]),
        vec![0, 1, 2, 3],
    )
}

/// Three pixels well inside the shape read `expected` (premultiplied) within two codes.
fn expect_inside(pixels: &[u8], case: &str, expected: [f64; 4]) {
    let expected = expected.map(|c| (c * 255.0).round() as u8);
    for (x, y) in [(28, 30), (34, 20), (22, 40)] {
        let got = pixel_at(pixels, SIZE, x, y);
        assert!(
            got.iter().zip(expected).all(|(g, e)| g.abs_diff(e) <= 2),
            "{case} at ({x}, {y}): {got:?}, expected {expected:?}"
        );
    }
}

/// A textured mesh of an image past the texture side, which only an image draw tiles, is
/// refused with an event at each draw, not dropped without a word.
///
/// Red-check: return `Ok(())` without the `tracing::error!` in `replay_shader_fill`'s load
/// and the count stays `0`.
#[test]
fn textured_mesh_of_an_oversized_image_is_reported_not_dropped_silently() {
    let image = Image::from_rgba8(40, 40, [255, 0, 0, 255].repeat(40 * 40));
    let count = Arc::new(AtomicUsize::new(0));
    let subscriber = crate::tests::support::EventCounter::new(
        "image_shader_image_not_loaded",
        Arc::clone(&count),
    );
    let mut painter = painter();
    painter.texture_cache_mut().set_max_side(32);
    let pixels = tracing::subscriber::with_default(subscriber, || {
        render(&mut painter, |canvas| {
            canvas.draw_vertices(
                VertexMesh::new(
                    VertexMode::Triangles,
                    SHAPE.corners()[..3].to_vec(),
                    None,
                    Some(SHAPE.corners()[..3].to_vec()),
                    vec![0, 1, 2],
                ),
                VertexBlendMode::Modulate,
                &image_paint(image.clone(), FilterQuality::Low),
            );
        })
    });
    assert_eq!(
        count.load(Ordering::Relaxed),
        1,
        "one refused draw, one event"
    );
    assert!(
        pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 0),
        "the refused mesh draws nothing"
    );
}
