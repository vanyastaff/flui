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

pub(super) const SIZE: u32 = 64;

pub(super) fn render(painter: &mut FramePainter, draw: impl FnOnce(&mut Canvas)) -> Vec<u8> {
    render_with(painter, |painter| {
        let mut canvas = Canvas::new();
        draw(&mut canvas);
        let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(painter);
        crate::layers::routing::dispatch_commands(&canvas.finish(), &mut dispatcher);
    })
}

/// The frame `record` records into `painter`.
pub(super) fn render_with(
    painter: &mut FramePainter,
    record: impl FnOnce(&mut FramePainter),
) -> Vec<u8> {
    let (device, queue) = test_device_and_queue();
    let (target, _view) = crate::tests::support::create_target(
        &device,
        "textured vertices",
        SIZE,
        SIZE,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    painter.begin_frame().expect("mesh frame begins");
    record(painter);
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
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

pub(super) fn painter() -> FramePainter {
    let (device, queue) = test_device_and_queue();
    FramePainter::with_shared_device(device, queue, READBACK_FORMAT, (SIZE, SIZE))
}

/// A 4x4 image, every texel a distinct opaque colour.
fn quadrants() -> (Image, impl Fn(u32, u32) -> [u8; 4]) {
    let texel = |x: u32, y: u32| [(x * 80) as u8, (y * 80) as u8, 200, 255];
    let bytes = (0..4)
        .flat_map(|y| (0..4).map(move |x| texel(x, y)))
        .flatten()
        .collect::<Vec<u8>>();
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
/// `vs_mesh` for a textured mesh, and the pixels miss.
/// ```diff
/// src/record/batches/vertices.rs
/// -list.extend_from_slice(&indices[..indices.len() - indices.len() % 3]);
/// +list.extend(indices[..indices.len() - indices.len() % 3].iter().map(|&at| u32::from(at as u16)));
/// ```
/// ```diff
/// src/pipelines/fragment_program.rs
/// -ShaderGeometryKind::TexturedMesh => "vs_textured_mesh",
/// +ShaderGeometryKind::TexturedMesh => "vs_mesh",
/// ```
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
    let compared = compare_nearest(
        &pixels,
        |x, y| on_shape(x, y, 0.0125),
        |u, v| {
            let sampled = texel(u, v);
            [
                sampled[0],
                ((u16::from(sampled[1]) * 128 + 127) / 255) as u8,
                sampled[2],
                255,
            ]
        },
    );
    assert!(compared > 600, "the mesh covers the target: {compared}");
}

/// Compares each pixel whose centre `to_texels` maps into the 4x4 image's texels (`None`
/// outside the mesh), clear of a texel edge, where the nearest texel is unambiguous, with
/// `expected` of that texel, the texel's coordinates tiled into the image. Answers how
/// many pixels it compared.
fn compare_nearest(
    pixels: &[u8],
    to_texels: impl Fn(f64, f64) -> Option<(f64, f64)>,
    expected: impl Fn(u32, u32) -> [u8; 4],
) -> usize {
    let mut compared = 0;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let Some((u, v)) = to_texels(f64::from(x) + 0.5, f64::from(y) + 0.5) else {
                continue;
            };
            let clear = |c: f64| (c - c.round()).abs() >= 0.05;
            if !(clear(u) && clear(v)) {
                continue;
            }
            let texel = |c: f64| c.floor().rem_euclid(4.0) as u32;
            let want = expected(texel(u), texel(v));
            let got = pixel_at(pixels, SIZE, x, y);
            assert!(
                got.iter().zip(want).all(|(g, e)| g.abs_diff(e) <= 1),
                "pixel ({x}, {y}) at texel ({u:.2}, {v:.2}): {got:?}, expected {want:?}"
            );
            compared += 1;
        }
    }
    compared
}

/// The share of `SHAPE` left out along each edge, where the mesh's coverage is antialiased:
/// more than a pixel of its 45-pixel sides at the scales the tests draw it.
const EDGE: f64 = 0.04;

/// The texel coordinates of target point `(x, y)` on the textured `SHAPE`, its corners at
/// texels `(0, 0)` to `(4, 4)`; `None` off the shape or within `inset` of its edge.
fn on_shape(x: f64, y: f64, inset: f64) -> Option<(f64, f64)> {
    let (s, t) = SHAPE.unit(x, y);
    let inside = inset..1.0 - inset;
    (inside.contains(&s) && inside.contains(&t)).then_some((s * 4.0, t * 4.0))
}

/// The shape with texture coordinates over the 4x4 image and no colours.
fn uncoloured_shape() -> VertexMesh {
    VertexMesh::new(
        VertexMode::TriangleFan,
        SHAPE.corners().to_vec(),
        None,
        Some(vec![
            Point::new(0.0, 0.0),
            Point::new(4.0, 0.0),
            Point::new(4.0, 4.0),
            Point::new(0.0, 4.0),
        ]),
        vec![0, 1, 2, 3],
    )
}

/// A mesh without colours draws the sample alone whatever its blend mode: `Dst`, which
/// would give a vertex colour, gives the image.
///
/// Red-check: set the mesh's blend to `Some(blend_mode)` in `draw_shaded_vertices`
/// whatever its colours, and `Dst` draws white.
/// ```diff
/// src/record/batches/vertices.rs
/// -blend: colors.map(|_| blend_mode),
/// +blend: Some(blend_mode),
/// ```
#[test]
fn a_mesh_without_colours_draws_the_sample() {
    let (image, texel) = quadrants();
    for mode in [
        VertexBlendMode::Dst,
        VertexBlendMode::Modulate,
        VertexBlendMode::Clear,
    ] {
        let pixels = render(&mut painter(), |canvas| {
            canvas.draw_vertices(
                uncoloured_shape(),
                mode,
                &image_paint(image.clone(), FilterQuality::None),
            );
        });
        let compared = compare_nearest(&pixels, |x, y| on_shape(x, y, EDGE), &texel);
        assert!(
            compared > 600,
            "{mode:?}: the mesh covers the target: {compared}"
        );
    }
}

/// A mesh's triangles are its coverage: a pixel whose centre they hold is whole, though the
/// bounds of the mesh end a quarter of a pixel from it, and the box of a rectangle would cut it.
///
/// Red-check: give a mesh of vertices or of a path `cut_by_box` in
/// `image_fill_constants`, and its first pixels lose a part of their alpha.
/// ```diff
/// src/pipelines/fragment_program.rs
/// -ShaderGeometryKind::TexturedMesh => &[("cut_by_box", 0.0), ("may_have_vertex_colors", 1.0)],
/// +ShaderGeometryKind::TexturedMesh => &[("cut_by_box", 1.0), ("may_have_vertex_colors", 1.0)],
/// ```
/// ```diff
/// src/pipelines/fragment_program.rs
/// -ShaderGeometryKind::Mesh => &[("cut_by_box", 0.0), ("may_have_vertex_colors", 0.0)],
/// +ShaderGeometryKind::Mesh => &[("cut_by_box", 1.0), ("may_have_vertex_colors", 0.0)],
/// ```
#[test]
fn an_image_over_a_mesh_is_not_cut_by_the_box_of_its_bounds() {
    use flui_painting::paint::Path;

    let (from, to) = (10.25, 40.25);
    let corners = [(from, from), (to, from), (to, to), (from, to)];
    let mesh = VertexMesh::new(
        VertexMode::TriangleFan,
        corners.map(Point::from).to_vec(),
        None,
        None,
        vec![0, 1, 2, 3],
    );
    let (image, _) = quadrants();
    let paint = image_paint(image, FilterQuality::None);
    let vertices = render(&mut painter(), |canvas| {
        canvas.draw_vertices(mesh, VertexBlendMode::Modulate, &paint);
    });
    let alpha = |pixels: &[u8], x: u32, y: u32| pixels[((y * SIZE + x) * 4 + 3) as usize];
    let ends = [9, 10, 39, 40].map(|x| alpha(&vertices, x, 25));
    assert_eq!(ends, [0, 255, 255, 0], "a vertex mesh");

    // Not a rectangle, which draws as a box.
    let mut path = Path::new();
    path.move_to(Point::new(from, from));
    for corner in [(to, from), (to, to), (from, to), (18.0, 14.0)] {
        path.line_to(Point::from(corner));
    }
    path.close();
    // It leans past what tiles are cut for (ADR-0512 §2), its top still level.
    let mut leaning = flui_foundation::geometry::Matrix4::IDENTITY;
    leaning.m[4] = -0.8;
    leaning.m[12] = 0.8 * 25.0;
    let aliased = paint.with_anti_alias(false);
    let filled = render(&mut painter(), |canvas| {
        canvas.transform(leaning);
        canvas.draw_path(&path, &aliased);
    });
    let ends = [9, 10].map(|y| alpha(&filled, 30, y));
    assert_eq!(ends, [0, 255], "a path in triangles");
}

/// A mesh without texture coordinates samples the image at each vertex's position: under
/// a repeating shader with the identity transform, the pixel at `(x, y)` reads texel
/// `(x mod 4, y mod 4)`.
///
/// Red-check: pass an empty slice in place of `tex_coords.unwrap_or(vertices)` in
/// `draw_vertices`, and the mesh draws nothing.
/// ```diff
/// src/record/batches/vertices.rs
/// -shader_points: tex_coords.unwrap_or(vertices),
/// +shader_points: tex_coords.unwrap_or_default(),
/// ```
#[test]
fn a_mesh_without_texture_coordinates_samples_at_its_positions() {
    let (image, texel) = quadrants();
    let paint = Paint::fill(Color::WHITE).with_shader(Shader::image(
        ImageShader::from_image(image, TileMode::Repeat, TileMode::Repeat)
            .with_filter_quality(FilterQuality::None),
    ));
    let pixels = render(&mut painter(), |canvas| {
        canvas.draw_vertices(
            VertexMesh::new(
                VertexMode::TriangleFan,
                SHAPE.corners().to_vec(),
                None,
                None,
                vec![0, 1, 2, 3],
            ),
            VertexBlendMode::Modulate,
            &paint,
        );
    });
    let compared = compare_nearest(&pixels, |x, y| on_shape(x, y, EDGE).map(|_| (x, y)), &texel);
    assert!(compared > 1000, "the mesh covers the target: {compared}");
}

/// Under a transform the texture coordinates move with the positions: each pixel reads the
/// texel its untransformed point names, so the sample point is transformed once.
///
/// Red-check: apply the current transform to the sample points in
/// `draw_shaded_vertices` as well, and the pixels miss.
/// ```diff
/// src/record/batches/vertices.rs
/// -shader_point: shader_point(point),
/// +shader_point: {
/// +let m = state.current_transform_matrix().m;
/// +let [x, y] = shader_point(point);
/// +[x * m[0] as f32 + m[12] as f32, y * m[5] as f32 + m[13] as f32]
/// +},
/// ```
#[test]
fn a_textured_mesh_under_a_transform_samples_its_own_coordinates() {
    use flui_foundation::geometry::Matrix4;

    let (image, texel) = quadrants();
    let pixels = render(&mut painter(), |canvas| {
        canvas.save();
        canvas.transform(Matrix4::translation(4.0, 2.0, 0.0) * Matrix4::scaling(0.8, 0.9, 1.0));
        canvas.draw_vertices(
            uncoloured_shape(),
            VertexBlendMode::Modulate,
            &image_paint(image, FilterQuality::None),
        );
        canvas.restore();
    });
    let compared = compare_nearest(
        &pixels,
        |x, y| on_shape((x - 4.0) / 0.8, (y - 2.0) / 0.9, EDGE),
        &texel,
    );
    assert!(compared > 400, "the mesh covers the target: {compared}");
}

/// A texture coordinate finite in `f64` but past `f32::MAX` from the mesh's origin drops
/// the mesh, as a non-finite one does, and the frame draws on: the triangle that does not
/// name it draws nothing either, and a rectangle after it is drawn.
///
/// Red-check: drop the `is_finite` check in `draw_shaded_vertices` and the first triangle
/// draws its vertex colour.
/// ```diff
/// src/record/batches/vertices.rs
/// -if !(shader_points.iter()).all(|point| shader_point(point).into_iter().all(f32::is_finite))
/// +if false && !(shader_points.iter()).all(|point| shader_point(point).into_iter().all(f32::is_finite))
/// ```
#[test]
fn a_texture_coordinate_past_f32_drops_the_mesh() {
    let (image, _) = quadrants();
    let mut tex_coords = vec![
        Point::new(0.0, 0.0),
        Point::new(4.0, 0.0),
        Point::new(4.0, 4.0),
    ];
    tex_coords.push(Point::new(1.0e39, 0.0));
    let mut corners = SHAPE.corners().to_vec();
    corners.truncate(3);
    corners.push(Point::new(60.0, 60.0));
    let pixels = render(&mut painter(), |canvas| {
        canvas.draw_vertices(
            VertexMesh::new(
                VertexMode::Triangles,
                corners,
                Some(vec![Color::RED; 4]),
                Some(tex_coords),
                vec![0, 1, 2, 1, 2, 3],
            ),
            VertexBlendMode::Dst,
            &image_paint(image, FilterQuality::None),
        );
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 4.0, 4.0),
            &Paint::fill(Color::rgba(0, 255, 0, 255)),
        );
    });
    assert_eq!(
        pixel_at(&pixels, SIZE, 1, 1),
        [0, 255, 0, 255],
        "the frame draws on"
    );
    let (s, t) = (0.6, 0.2);
    let inside = [
        SHAPE.origin[0] + s * SHAPE.x[0] + t * SHAPE.y[0],
        SHAPE.origin[1] + s * SHAPE.x[1] + t * SHAPE.y[1],
    ];
    assert_eq!(
        pixel_at(&pixels, SIZE, inside[0] as u32, inside[1] as u32),
        [0, 0, 0, 0],
        "the mesh is dropped"
    );
}

/// A subscriber that panics at the event of an image a mesh could not sample, which a
/// frame writes once it is finished, leaves the frame's work done: the mip chain the same
/// frame built for another image is read by the next frame, minified eightfold, as its
/// colour, and the next frame draws.
///
/// Red-check: write the `image_shader_image_not_loaded` event in `load_shader_image`
/// where the load fails, and the panic unwinds the half-recorded frame.
/// ```diff
/// src/replay/flush/shader_fills.rs
/// -tracing::warn!(?error, "image shader draw refused: image unavailable");
/// +tracing::warn!(event = "image_shader_image_not_loaded", ?error, "image shader draw refused");
/// ```
#[test]
fn a_panicking_subscriber_at_the_refusal_leaves_the_next_frame_working() {
    let oversized = super::oversized_levels::one_level_ktx2();
    let chained = Image::from_rgba8(32, 32, [0, 0, 255, 255].repeat(32 * 32));
    let medium = Paint::fill(Color::WHITE).with_filter_quality(FilterQuality::Medium);
    let count = Arc::new(AtomicUsize::new(0));
    let subscriber = crate::tests::support::EventCounter::new(
        "image_shader_image_not_loaded",
        Arc::clone(&count),
    )
    .then_panics();
    let mut painter = painter();
    painter.texture_cache_mut().set_max_side(36);
    let caught = tracing::subscriber::with_default(subscriber, || {
        flui_foundation::panic::catch(|| {
            render(&mut painter, |canvas| {
                canvas.draw_image(
                    chained.clone(),
                    Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
                    Some(&medium),
                );
                canvas.draw_vertices(
                    uncoloured_shape(),
                    VertexBlendMode::Modulate,
                    &image_paint(oversized, FilterQuality::Low),
                );
            })
        })
    });
    assert!(
        caught.is_err(),
        "the subscriber heard the refusal and panicked"
    );
    assert_eq!(count.load(Ordering::Relaxed), 1);

    let pixels = render(&mut painter, |canvas| {
        canvas.draw_image(chained, Rect::from_xywh(8.0, 8.0, 4.0, 4.0), Some(&medium));
    });
    assert_eq!(
        pixel_at(&pixels, SIZE, 9, 9),
        [0, 0, 255, 255],
        "the minified image reads the chain the panicking frame built"
    );
}

/// A 3D card whose `KTX2` image has no level that fits the texture side is
/// reported once the frame is finished, not dropped without a word.
///
/// Red-check: return `None` without `note_unsampled` in `load_whole` and the
/// count stays `0`.
/// ```diff
/// src/replay/scene3d.rs
/// -cache.note_unsampled(WholeImageReader::Material, error);
/// +let _ = error;
/// ```
#[test]
fn a_material_image_without_a_level_that_fits_is_reported() {
    use flui_painting::scene3d::{Card3d, CardScene3d};

    let image = super::oversized_levels::one_level_ktx2();
    let count = Arc::new(AtomicUsize::new(0));
    let subscriber =
        crate::tests::support::EventCounter::new("material_image_not_loaded", Arc::clone(&count));
    let mut painter = painter();
    painter.texture_cache_mut().set_max_side(32);
    tracing::subscriber::with_default(subscriber, || {
        render(&mut painter, |canvas| {
            canvas.draw_card_scene3d(
                Rect::from_xywh(0.0, 0.0, f64::from(SIZE), f64::from(SIZE)),
                CardScene3d::new().with_card(Card3d::from_image(
                    image,
                    40.0,
                    40.0,
                    flui_foundation::geometry::Matrix4::identity(),
                )),
            );
        });
    });
    assert_eq!(
        count.load(Ordering::Relaxed),
        1,
        "one refused card, one event"
    );
}

/// A strip and a fan over the same points draw what the triangle list they expand to
/// draws, a strip's reversed triangles included.
///
/// Red-check: skip the odd triangles of a strip in `expand_triangle_list` and the strip
/// misses pixels the list draws.
/// ```diff
/// src/record/batches/vertices.rs
/// -list.extend_from_slice(&[triangle[1], triangle[0], triangle[2]]);
/// ```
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
/// a quarter-opaque blue image under three-quarter-opaque green vertices reads back as each
/// mode's formula, every one of the fourteen, whose results differ pairwise by more than the
/// tolerance. `VertexBlendMode` has no advanced mode, so none can be asked for.
///
/// Red-check: swap `color` and `in.vertex_color` in `withVertexColor`, swap two arms of
/// `VertexBlendFactors::of`, or drop `FLAG_VERTEX_COLORS` from the flags
/// `prepare_image_fill` writes, and the pixels miss.
/// ```diff
/// src/shaders/image_shader_shape.wgsl
/// -return blendVertexColor(color, in.vertex_color, img_u.corner_radii, img_u.image_meta.w);
/// +return blendVertexColor(in.vertex_color, color, img_u.corner_radii, img_u.image_meta.w);
/// ```
/// ```diff
/// src/pipelines/fragment_program.rs
/// -Some(Mode::SrcIn) => [0.0, 1.0, 0.0, 0.0],
/// -Some(Mode::DstIn) => [0.0, 0.0, 0.0, 1.0],
/// +Some(Mode::SrcIn) => [0.0, 0.0, 0.0, 1.0],
/// +Some(Mode::DstIn) => [0.0, 1.0, 0.0, 0.0],
/// ```
/// ```diff
/// src/replay/flush/shader_fills.rs
/// -vertex_colors: fill.geometry.vertex_blend().is_some(),
/// +vertex_colors: false,
/// ```
#[test]
fn vertex_blend_mode_combines_colours_with_the_shader() {
    let image = Image::from_rgba8(2, 2, [0, 0, 255, 64].repeat(4));
    let vertex = Color::rgba(0, 255, 0, 191);
    let sa = 64.0 / 255.0;
    let s = [0.0, 0.0, sa, sa];
    let da = 191.0 / 255.0;
    let d = [0.0, da, 0.0, da];
    // `s * fs + d * fd`, the Porter-Duff factors written out per mode.
    let porter_duff = |fs: f64, fd: f64| [0, 1, 2, 3].map(|c| s[c] * fs + d[c] * fd);
    let cases: [(VertexBlendMode, [f64; 4]); 14] = [
        (VertexBlendMode::Clear, [0.0; 4]),
        (VertexBlendMode::Src, s),
        (VertexBlendMode::Dst, d),
        (VertexBlendMode::SrcOver, porter_duff(1.0, 1.0 - sa)),
        (VertexBlendMode::DstOver, porter_duff(1.0 - da, 1.0)),
        (VertexBlendMode::SrcIn, porter_duff(da, 0.0)),
        (VertexBlendMode::DstIn, porter_duff(0.0, sa)),
        (VertexBlendMode::SrcOut, porter_duff(1.0 - da, 0.0)),
        (VertexBlendMode::DstOut, porter_duff(0.0, 1.0 - sa)),
        (VertexBlendMode::SrcAtop, porter_duff(da, 1.0 - sa)),
        (VertexBlendMode::DstAtop, porter_duff(1.0 - da, sa)),
        (VertexBlendMode::Xor, porter_duff(1.0 - da, 1.0 - sa)),
        (
            VertexBlendMode::Plus,
            [0, 1, 2, 3].map(|c| (s[c] + d[c]).min(1.0)),
        ),
        (VertexBlendMode::Modulate, [0, 1, 2, 3].map(|c| s[c] * d[c])),
    ];
    for (i, (_, a)) in cases.iter().enumerate() {
        for (_, b) in &cases[i + 1..] {
            assert!(
                a.iter().zip(b).any(|(a, b)| (a - b).abs() * 255.0 > 4.0),
                "the oracle tells each pair of modes apart"
            );
        }
    }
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

/// A textured mesh of a `KTX2` image that has no level that fits the texture side is
/// refused with an event once the frame is finished, not dropped without a word.
///
/// Red-check: leave `note_unsampled` out of `load_shader_image` and the
/// count stays `0`.
/// ```diff
/// src/replay/flush/shader_fills.rs
/// -cache.note_unsampled(WholeImageReader::ImageShader, error);
/// +let _ = error;
/// ```
#[test]
fn a_mesh_of_an_image_without_a_level_that_fits_is_reported() {
    let image = super::oversized_levels::one_level_ktx2();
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
