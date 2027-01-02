//! The pipelines a context builds ahead of its frames, and the count of the
//! ones a frame builds or waits for itself (ADR-0513).
//!
//! Each test draws offscreen slots of one context and reads
//! `RasterCounters::pipeline_builds` from the frame's report. An offscreen
//! slot orders the registered programs and what draws its debug overlays, so
//! a test that wants what a window orders asks for it with `Order::Frames`.

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Matrix4, Offset, Point, RRect, Rect};
use flui_layer::{
    DamageRegion, ExternalSurface, FullReason, Scene, SceneBuilder, ShaderMaskLayer, SurfaceAccess,
    SurfaceFormat, SurfaceMemory, TextureUpdates, YuvColor, YuvMatrix, YuvRange,
};
use flui_painting::{
    BlurSigma, BoxShadowSide, Canvas, FontCollection, TextContext, TextPainter, VertexMesh,
    paint::{
        BlendMode, Clip, ClipOp, ColorFilter, ColorLut, ColorMatrix, FilterAmount, FilterLength,
        FilterQuality, FragmentProgram, Image, ImageFilter, ImageRange, ImageSampling, ImageShader,
        ImageTransform, Paint, Path, Shader, TextureId, TileMode, VertexBlendMode, VertexMode,
    },
    scene3d::{
        AlphaMode, Camera3d, Card3d, CardScene3d, Mesh3d, MeshInstance3d, PbrMaterial, Scene3d,
    },
    styling::{Color, ColorRamp, LinearGradient},
    typography::{TextSpan, TextStyle},
};

use super::GpuContext;
use super::tests::{context_or_skip, drawn_frame};
use crate::ProgramDraws;
use crate::executor::{RasterBackend, SlotId, SlotMint};
use crate::gpu_context::pipeline_warmup::{Order, WarmUpExtent};
use crate::shaders::keys::{BlendSources, COEFFICIENT_MODES, PipelineKey};
use crate::tests::support::half_float_image;

pub(super) const SIDE: u32 = 96;
pub(super) const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

fn full() -> DamageRegion {
    DamageRegion::Full(FullReason::FirstFrame)
}

/// A program an application compiles ahead of the frame that draws it.
pub(super) fn program() -> FragmentProgram {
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

/// A square under two anti-aliased rounded clips, which no slot holds
/// together: the clip mask's pipeline.
fn clipped_scene() -> Scene {
    picture(|canvas| {
        canvas.save();
        for (offset, side) in [(4.0, 40.0), (20.0, 40.0)] {
            canvas.clip_rrect_with(
                RRect::from_rect_circular(Rect::from_xywh(offset, offset, side, side), 12.0),
                ClipOp::Intersect,
                Clip::AntiAlias,
            );
        }
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            &Paint::fill(Color::RED),
        );
        canvas.restore();
    })
}

/// Two intersecting cards: the 3D pipelines.
pub(super) fn card_scene() -> Scene {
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

/// Surfaces of a 3D scene that are there where their alpha reaches a cutoff: the pipelines of
/// cut-outs, which the cards of [`card_scene`] ask for none of, and those of the levels of an image
/// of each format.
fn cutout_scene() -> Scene {
    let images = [
        Image::from_rgba8(4, 4, [255, 0, 0, 128].repeat(16)),
        half_float_image(4, 4, &[255, 0, 0, 128].repeat(16)),
    ];
    let scene = images
        .into_iter()
        .fold(Scene3d::new(Camera3d::default()), |scene, image| {
            let material = PbrMaterial::from_color(Color::WHITE, 1.0)
                .base_color_image(image)
                .alpha_mode(AlphaMode::Cutout { cutoff: 0.5 });
            let leaf = MeshInstance3d::new(Mesh3d::quad(2.0, 2.0), material, Matrix4::IDENTITY);
            scene.with_instance(leaf)
        });
    picture(|canvas| {
        canvas.draw_scene3d(Rect::from_xywh(0.0, 0.0, 48.0, 48.0), scene.clone());
    })
}

fn gradients() -> [Shader; 3] {
    let ramp = ColorRamp::from([Color::RED, Color::BLUE]);
    [
        Shader::LinearGradient {
            from: Offset::new(0.0, 0.0),
            to: Offset::new(16.0, 0.0),
            ramp: ramp.clone(),
            tile_mode: TileMode::Clamp,
        },
        Shader::RadialGradient {
            center: Offset::new(8.0, 8.0),
            radius: 16.0,
            ramp: ramp.clone(),
            tile_mode: TileMode::Clamp,
            focal: None,
            focal_radius: None,
        },
        Shader::SweepGradient {
            center: Offset::new(8.0, 8.0),
            ramp,
            tile_mode: TileMode::Clamp,
            start_angle: 0.0,
            end_angle: f64::from(std::f32::consts::TAU),
        },
    ]
}

/// A turned word that a rounded clip cuts, a turned one and one in a gradient, a box over each that
/// keeps their runs apart.
fn draw_placed_texts(canvas: &mut Canvas) {
    let style = TextStyle::new().with_font_size(14.0);
    let word = |canvas: &mut Canvas, style: TextStyle| {
        let mut painter = TextPainter::new()
            .with_text(TextSpan::styled("fill", style))
            .with_text_direction(TextDirection::Ltr);
        painter
            .layout(&mut TextContext::new(&FontCollection::new()), 0.0, 100.0)
            .expect("the fixture's text lays out");
        painter.paint(canvas, Offset::new(8.0, 40.0));
    };
    let clip = RRect::from_rect_circular(Rect::from_xywh(4.0, 36.0, 24.0, 20.0), 10.0);
    for is_clipped in [true, false] {
        canvas.save();
        if is_clipped {
            canvas.clip_rrect_with(clip, ClipOp::Intersect, Clip::AntiAlias);
        }
        canvas.rotate(0.1);
        word(canvas, style.clone());
        canvas.restore();
        canvas.draw_rect(
            Rect::from_xywh(0.0, 30.0, 60.0, 40.0),
            &Paint::fill(Color::WHITE),
        );
    }
    let gradient = LinearGradient::horizontal([Color::RED, Color::BLUE]);
    word(canvas, style.with_gradient(gradient));
}

/// A mesh of an application, which is drawn from triangles whatever its paint.
fn draw_triangle(canvas: &mut Canvas, paint: &Paint) {
    canvas.draw_vertices(
        VertexMesh::new(
            VertexMode::Triangles,
            vec![
                Point::new(2.0, 2.0),
                Point::new(14.0, 2.0),
                Point::new(8.0, 14.0),
            ],
            None,
            None,
            vec![0, 1, 2],
        ),
        VertexBlendMode::Modulate,
        paint,
    );
}

/// Ends the pass the draws before it are in: a layer under a mode that reads what is under it, wide
/// enough to lie on all of them, mixes with a copy taken after them. What follows opens a pass of
/// the samples and the depth it asks for.
fn end_the_pass(canvas: &mut Canvas) {
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 96.0, 96.0),
        &Paint::fill(Color::rgba(0, 128, 255, 200)).with_blend_mode(BlendMode::Overlay),
    );
}

/// A scene that draws through every cache a pipeline set fills on first
/// use: under each fixed-function blend mode a mesh, an anti-aliased path,
/// the three gradients, an image of each route plain and through a colour filter,
/// and an image shader over a quad, over a path's tiles and over a mesh; the three kinds of clip
/// mask; the two-plane surface [`lend_nv12_stream`] lends the slot; a text in a gradient at
/// each sample count and beside a stroke with depth; and `program`.
pub(super) fn every_cache_scene(program: &FragmentProgram) -> Scene {
    let image = Image::from_rgba8(4, 4, vec![255; 4 * 4 * 4]);
    // The sampler reads the texels of the first and the shader walks the second's straight ones
    // (ADR-0501 §1).
    let images = [
        image.clone(),
        half_float_image(4, 4, &[255, 0, 0, 128].repeat(16)),
    ];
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
    // The Y'CbCr texture alone in its pass draws at one sample; the path
    // shadow's item closes the segment after it.
    canvas.draw_texture(
        NV12_STREAM,
        Rect::from_xywh(80.0, 64.0, 8.0, 8.0),
        None,
        FilterQuality::Low,
        1.0,
    );
    draw_placed_texts(&mut canvas);
    let shaded = Paint::fill(Color::WHITE).with_shader(gradients()[0].clone());
    canvas.draw_path(&path, &shaded);
    draw_triangle(&mut canvas, &shaded);
    // A path no analytic shadow fits takes the path shadow's mask and blur.
    canvas.draw_shadow(&path, Color::BLACK, 2.0);
    for mode in COEFFICIENT_MODES {
        let fill = Paint::fill(Color::rgba(255, 0, 0, 128)).with_blend_mode(mode);
        draw_triangle(&mut canvas, &fill);
        canvas.draw_path(&path, &fill);
        end_the_pass(&mut canvas);
        canvas.draw_rect(Rect::from_xywh(0.25, 0.25, 12.5, 12.5), &fill);
        for gradient in gradients() {
            canvas.draw_rect(
                Rect::from_xywh(0.25, 0.25, 12.5, 12.5),
                &fill.clone().with_shader(gradient),
            );
        }
        for image in &images {
            canvas.draw_image(
                image.clone(),
                Rect::from_xywh(0.25, 0.25, 12.5, 12.5),
                Some(&fill),
            );
            draw_filtered(
                &mut canvas,
                image,
                Rect::from_xywh(0.25, 0.25, 12.5, 12.5),
                &fill,
            );
        }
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
        // The box lies on whole pixels and its corners do not, so a mode that keeps coverage
        // apart draws the two in different ways.
        canvas.draw_rrect(
            RRect::from_rect_circular(Rect::from_xywh(0.0, 0.0, 12.0, 12.0), 3.0),
            &fill.clone().with_shader(shader()),
        );
        // The tiles of the path, then its triangles.
        let shaded = fill.clone().with_shader(shader());
        canvas.draw_path(&path, &shaded);
        canvas.draw_path(&path, &shaded.with_shared_edges(true));
        canvas.draw_vertices(
            VertexMesh::new(
                VertexMode::Triangles,
                triangle(),
                Some(vec![Color::WHITE; 3]),
                Some(triangle()),
                vec![0, 1, 2],
            ),
            VertexBlendMode::Modulate,
            &fill.clone().with_shader(shader()),
        );
        end_the_pass(&mut canvas);
    }
    let clips: [fn(&mut Canvas); 3] = [
        |canvas| {
            // Thinner than a device pixel, the clip keeps its analytic edge (ADR-0425 §4).
            canvas.clip_rect_with(
                Rect::from_xywh(8.25, 8.5, 0.5, 40.0),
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
    // Under an anti-aliased clip a mode that cannot fold partial coverage
    // into the source alpha draws isolated: a shape, an image and a filtered
    // image.
    let additive = Paint::fill(Color::rgba(255, 0, 0, 128)).with_blend_mode(BlendMode::Plus);
    canvas.save();
    clips[1](&mut canvas);
    canvas.draw_path(&path, &additive);
    for image in &images {
        canvas.draw_image(
            image.clone(),
            Rect::from_xywh(0.25, 0.25, 12.5, 12.5),
            Some(&additive),
        );
        draw_filtered(
            &mut canvas,
            image,
            Rect::from_xywh(0.25, 0.25, 12.5, 12.5),
            &additive,
        );
    }
    canvas.restore();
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
    end_the_pass(&mut canvas);
    // Each kind again beside a stroke, so its pass draws at four samples
    // (ADR-0454 §1): the four-sample twins of every mode's shape, composite
    // and gradients, and of the Y'CbCr texture.
    let edge = Paint::stroke(Color::BLUE, 4.0).with_shared_edges(true);
    for mode in COEFFICIENT_MODES {
        let fill = Paint::fill(Color::rgba(255, 0, 0, 128)).with_blend_mode(mode);
        let at = Rect::from_xywh(0.25, 0.25, 12.5, 12.5);
        canvas.draw_path(&path, &edge);
        for gradient in gradients() {
            canvas.draw_rect(at, &fill.clone().with_shader(gradient));
        }
        for image in &images {
            canvas.draw_image(image.clone(), at, Some(&fill));
            draw_filtered(&mut canvas, image, at, &fill);
        }
        canvas.draw_rect(at, &fill);
    }
    canvas.draw_path(&path, &edge);
    canvas.draw_texture(
        NV12_STREAM,
        Rect::from_xywh(80.0, 64.0, 8.0, 8.0),
        None,
        FilterQuality::Low,
        1.0,
    );
    draw_placed_texts(&mut canvas);
    canvas.draw_path(&path, &shaded);
    end_the_pass(&mut canvas);
    // Each kind again inside a four-sample `DepthUse::Strokes` pass
    // (ADR-0481 §4), plus stroked ImageShader, FragmentProgram and isolated
    // stroke routes.
    let translucent_stroke =
        Paint::stroke(Color::rgba(255, 0, 0, 128), 4.0).with_shared_edges(true);
    // Opaque stroke under an anti-aliased clip hits `Shape(Opaque, Four, SingleCoverage)`,
    // `Plus` hits `ShapeIsolation(Present)`, and `Dst` solid + gradients hit their
    // four-sample `SingleCoverage` pipelines on a one-source device (ADR-0481 §1 & §4).
    canvas.save();
    clips[1](&mut canvas);
    canvas.draw_path(
        &path,
        &Paint::stroke(Color::RED, 4.0).with_shared_edges(true),
    );
    canvas.draw_path(
        &path,
        &Paint::stroke(Color::rgba(255, 0, 0, 128), 4.0)
            .with_shared_edges(true)
            .with_blend_mode(BlendMode::Plus),
    );
    // `Plus` is isolated on every device: a shape on pixels at one sample, a filled path in a
    // gradient at four.
    let plus = Paint::fill(Color::rgba(255, 0, 0, 128)).with_blend_mode(BlendMode::Plus);
    canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 64.0, 64.0), &plus);
    for gradient in gradients() {
        canvas.draw_path(&path, &plus.clone().with_shader(gradient));
    }
    let dst_stroke = Paint::stroke(Color::RED, 4.0)
        .with_shared_edges(true)
        .with_blend_mode(BlendMode::Dst);
    canvas.draw_path(&path, &dst_stroke);
    for gradient in gradients() {
        canvas.draw_path(&path, &dst_stroke.clone().with_shader(gradient));
    }
    canvas.restore();
    for mode in COEFFICIENT_MODES {
        let fill = Paint::fill(Color::rgba(255, 0, 0, 128)).with_blend_mode(mode);
        let stroke = Paint::stroke(Color::rgba(255, 0, 0, 128), 4.0)
            .with_shared_edges(true)
            .with_blend_mode(mode);
        let at = Rect::from_xywh(0.25, 0.25, 12.5, 12.5);
        // `translucent_stroke` opens a `DepthUse::Strokes` pass; `edge` hits
        // `Shape(Opaque, Four, Passthrough)`.
        canvas.draw_path(&path, &translucent_stroke);
        canvas.draw_path(&path, &edge);
        canvas.draw_path(&path, &fill);
        // A fill that shares its edges draws from triangles under every mode (ADR-0512 §5).
        canvas.draw_path(&path, &translucent_stroke);
        canvas.draw_path(&path, &fill.clone().with_shared_edges(true));
        canvas.draw_path(&path, &stroke);
        for gradient in gradients() {
            canvas.draw_path(&path, &translucent_stroke);
            canvas.draw_rect(at, &fill.clone().with_shader(gradient.clone()));
            canvas.draw_path(&path, &stroke.clone().with_shader(gradient));
        }
        canvas.draw_path(&path, &translucent_stroke);
        for image in &images {
            canvas.draw_image(image.clone(), at, Some(&fill));
            draw_filtered(&mut canvas, image, at, &fill);
        }
        let img_shader = Shader::image(ImageShader::from_image(
            image.clone(),
            TileMode::Repeat,
            TileMode::Repeat,
        ));
        canvas.draw_path(&path, &stroke.clone().with_shader(img_shader));
    }
    let programmed =
        Paint::stroke(Color::WHITE, 4.0).with_shader(Shader::fragment(program.shader()));
    canvas.draw_path(&path, &programmed);
    canvas.draw_path(&path, &programmed.with_shared_edges(true));
    canvas.draw_path(&path, &translucent_stroke);
    canvas.draw_texture(
        NV12_STREAM,
        Rect::from_xywh(80.0, 64.0, 8.0, 8.0),
        None,
        FilterQuality::Low,
        1.0,
    );
    draw_placed_texts(&mut canvas);
    canvas.draw_path(&path, &shaded);
    builder.add_picture(canvas.finish());
    builder.build()
}

fn draw_text(canvas: &mut Canvas, at: Offset<f64>) {
    let mut painter = TextPainter::new()
        .with_text(TextSpan::styled(
            "text",
            TextStyle::new().with_font_size(14.0),
        ))
        .with_text_direction(TextDirection::Ltr);
    painter
        .layout(&mut TextContext::new(&FontCollection::new()), 0.0, 100.0)
        .expect("the fixture's text lays out");
    painter.paint(canvas, at);
}

/// The kinds an interface is made of, each open and under a rounded clip its slot holds:
/// rectangles, text, circles, a shadow, a linear gradient, and what an early-Z pass has no compact
/// instance for where `ordered` is set.
fn draw_everyday_kinds(canvas: &mut Canvas, ordered: bool) {
    let glass = Paint::fill(Color::rgba(255, 0, 0, 128));
    let at = Rect::from_xywh(0.25, 0.25, 40.5, 40.5);
    let [linear, radial, sweep] = gradients();
    for clips in [false, true] {
        canvas.save();
        if clips {
            canvas.clip_rrect_with(
                RRect::from_rect_circular(Rect::from_xywh(8.0, 8.0, 48.0, 48.0), 12.0),
                ClipOp::Intersect,
                Clip::AntiAlias,
            );
        }
        for side in [48.0, 40.0, 32.0, 24.0] {
            canvas.draw_rect(
                Rect::from_xywh(0.0, 0.0, side, side),
                &Paint::fill(Color::BLUE),
            );
        }
        canvas.draw_rrect(RRect::from_rect_circular(at, 6.0), &glass);
        draw_text(canvas, Offset::new(8.0, 8.0));
        if !clips || ordered {
            canvas.draw_circle(Point::new(20.0, 20.0), 9.0, &glass);
            canvas.draw_box_shadow(
                RRect::from_rect_circular(at, 6.0),
                BoxShadowSide::Outer,
                Offset::ZERO,
                BlurSigma::try_new(3.0).expect("a finite sigma"),
                Color::BLACK,
            );
            canvas.draw_rect(at, &glass.clone().with_shader(linear.clone()));
        }
        if ordered {
            canvas.draw_rrect(RRect::from_rect_elliptical(at, 12.0, 5.0), &glass);
            canvas.draw_arc(at, 0.0, 2.0, true, &glass);
            for shader in [&radial, &sweep] {
                canvas.draw_rect(at, &glass.clone().with_shader(shader.clone()));
            }
        }
        canvas.restore();
    }
}

/// `path` filled under each mode it draws as tiles under (ADR-0512 §4), each after what `before`
/// draws. The modes that do so on every device open no pass of four samples and share theirs;
/// the ones that take a second blend source have the next pass, which a device without one
/// draws from triangles.
fn draw_tiled_fills(canvas: &mut Canvas, path: &Path, before: impl Fn(&mut Canvas)) {
    let tiles = |mode, sources| PipelineKey::for_tiles(mode, sources).is_some();
    for on_every_device in [true, false] {
        for mode in COEFFICIENT_MODES {
            if tiles(mode, BlendSources::One) == on_every_device && tiles(mode, BlendSources::Two) {
                before(canvas);
                let fill = Paint::fill(Color::rgba(255, 0, 0, 128)).with_blend_mode(mode);
                canvas.draw_path(path, &fill);
            }
        }
        end_the_pass(canvas);
    }
}

/// [`draw_everyday_kinds`] in each pass a frame opens: the early-Z one, and one of one sample
/// and of four, without the depth of a translucent stroke and with it.
pub(super) fn everyday_scenes() -> [Scene; 4] {
    let mut path = Path::new();
    path.move_to(Point::new(2.0, 2.0));
    path.line_to(Point::new(14.0, 3.0));
    path.line_to(Point::new(7.0, 14.0));
    path.close();
    let edge = Paint::stroke(Color::BLUE, 4.0).with_shared_edges(true);
    let stroke = Paint::stroke(Color::rgba(255, 0, 0, 128), 4.0).with_shared_edges(true);
    [
        picture(|canvas| draw_everyday_kinds(canvas, false)),
        picture(|canvas| {
            draw_tiled_fills(canvas, &path, |_| ());
            draw_everyday_kinds(canvas, true);
        }),
        picture(|canvas| {
            let beside = |canvas: &mut Canvas| canvas.draw_path(&path, &edge);
            draw_tiled_fills(canvas, &path, beside);
            beside(canvas);
            draw_everyday_kinds(canvas, true);
        }),
        picture(|canvas| {
            canvas.draw_path(&path, &stroke);
            draw_everyday_kinds(canvas, true);
        }),
    ]
}

/// A page and its cover, which hides enough for a pass with occluders.
fn draw_covered_page(canvas: &mut Canvas) {
    for color in [Color::WHITE, Color::RED] {
        let whole = f64::from(SIDE);
        canvas.draw_rect(Rect::from_xywh(0.0, 0.0, whole, whole), &Paint::fill(color));
    }
}

/// `image` through a filter that no colour of a draw stands for (`ImageColoring`).
fn draw_filtered(canvas: &mut Canvas, image: &Image, at: Rect<f64>, paint: &Paint) {
    let filter = ColorFilter::Matrix(ColorMatrix::saturation(FilterAmount::new(0.5)));
    canvas.draw_image_filtered(image.clone(), at, filter, Some(paint));
}

/// On a covered page the images, the gradients and the path tiles of each mode, a scene for each
/// kind: a kind whose coverage a mode keeps apart takes its page out of the pass with occluders.
fn covered_scenes_under_modes() -> Vec<Scene> {
    let mut path = Path::new();
    path.move_to(Point::new(2.0, 2.0));
    path.line_to(Point::new(14.0, 3.0));
    path.line_to(Point::new(7.0, 14.0));
    path.close();
    let images = [
        Image::from_rgba8(4, 4, vec![255; 64]),
        half_float_image(4, 4, &[255, 0, 0, 128].repeat(16)),
    ];
    // On whole pixels, where an image has no edge to cover in part.
    let at = Rect::from_xywh(0.0, 0.0, 12.0, 12.0);
    let modes = COEFFICIENT_MODES.into_iter().flat_map(|mode| {
        let fill = Paint::fill(Color::rgba(255, 0, 0, 128)).with_blend_mode(mode);
        [
            picture(|canvas| {
                draw_covered_page(canvas);
                for image in &images {
                    canvas.draw_image(image.clone(), at, Some(&fill));
                    draw_filtered(canvas, image, at, &fill);
                }
            }),
            picture(|canvas| {
                draw_covered_page(canvas);
                for gradient in gradients() {
                    canvas.draw_rect(at, &fill.clone().with_shader(gradient));
                }
            }),
            picture(|canvas| {
                draw_covered_page(canvas);
                canvas.draw_path(&path, &fill);
            }),
        ]
    });
    modes.collect()
}

/// On a covered page a turned box alone, and each kind of draw that has a twin for a pass with
/// occluders, turned boxes that a rounded clip cuts among them.
fn covered_scenes() -> [Scene; 2] {
    let mut path = Path::new();
    path.move_to(Point::new(2.0, 2.0));
    path.line_to(Point::new(14.0, 3.0));
    path.line_to(Point::new(7.0, 14.0));
    path.close();
    let glass = Paint::fill(Color::rgba(255, 0, 0, 128));
    let at = Rect::from_xywh(0.25, 0.25, 12.5, 12.5);
    let turned = |canvas: &mut Canvas| {
        canvas.save();
        canvas.rotate(0.1);
        canvas.draw_rect(at, &glass);
        canvas.restore();
    };
    let alone = picture(|canvas| {
        draw_covered_page(canvas);
        turned(canvas);
    });
    let every = picture(|canvas| {
        draw_covered_page(canvas);
        draw_placed_texts(canvas);
        draw_everyday_kinds(canvas, true);
        canvas.draw_path(&path, &glass);
        canvas.draw_path(&path, &glass.clone().with_shader(gradients()[0].clone()));
        // A run of linear gradients is compact there, one under two modes is not.
        let linear = glass.clone().with_shader(gradients()[0].clone());
        canvas.draw_rect(at, &linear);
        canvas.draw_rect(at, &linear.with_blend_mode(BlendMode::Screen));
        canvas.draw_image(Image::from_rgba8(4, 4, vec![255; 64]), at, Some(&glass));
        let walked = half_float_image(4, 4, &[255, 0, 0, 128].repeat(16));
        canvas.draw_image(walked, at, Some(&glass));
        canvas.draw_texture(NV12_STREAM, at, None, FilterQuality::Low, 1.0);
        // Letters a mask cuts, and a turned box a rounded clip cuts.
        canvas.save();
        canvas.clip_rrect_with(
            RRect::from_rect_circular(Rect::from_xywh(1.0, 1.0, 10.0, 10.0), 4.0),
            ClipOp::Intersect,
            Clip::AntiAlias,
        );
        turned(canvas);
        canvas.restore();
        canvas.save();
        canvas.clip_path(&path);
        draw_text(canvas, Offset::new(2.0, 2.0));
        canvas.restore();
    });
    [alone, every]
}

/// A layer of two colour filters in each pass a frame opens, under a rounded clip where `is_clipped`.
fn chained_scenes(is_clipped: bool) -> [Scene; 4] {
    let mut path = Path::new();
    path.move_to(Point::new(2.0, 2.0));
    path.line_to(Point::new(14.0, 3.0));
    path.line_to(Point::new(7.0, 14.0));
    path.close();
    let edge = Paint::stroke(Color::BLUE, 4.0).with_shared_edges(true);
    let stroke = Paint::stroke(Color::rgba(255, 0, 0, 128), 4.0).with_shared_edges(true);
    let at = Rect::from_xywh(16.0, 16.0, 32.0, 32.0);
    let chained = |before: &dyn Fn(&mut Canvas)| {
        let drawn = |draw: &dyn Fn(&mut Canvas)| {
            let mut canvas = Canvas::new();
            draw(&mut canvas);
            canvas.finish()
        };
        let mut builder = SceneBuilder::new();
        builder.add_picture(drawn(before));
        if is_clipped {
            builder.push_clip_rrect(RRect::from_rect_circular(at, 6.0), Clip::AntiAlias);
        }
        builder.push_color_filter(ColorFilter::LinearToSrgbGamma);
        builder.push_color_filter(ColorFilter::Matrix(ColorMatrix::grayscale()));
        builder.add_picture(drawn(&|canvas| {
            canvas.draw_rect(at, &Paint::fill(Color::RED));
        }));
        for _ in 0..2 + usize::from(is_clipped) {
            builder.pop();
        }
        builder.build()
    };
    [
        chained(&|_| ()),
        chained(&|canvas| canvas.draw_path(&path, &edge)),
        chained(&|canvas| canvas.draw_path(&path, &stroke)),
        chained(&draw_covered_page),
    ]
}

/// The images and the gradients a rounded clip cuts, in each pass a frame opens: what nothing but
/// its scissor cuts draws by other pipelines (`BlendKey::UnclippedOver`).
fn clipped_fill_scenes() -> [Scene; 4] {
    let mut path = Path::new();
    path.move_to(Point::new(2.0, 2.0));
    path.line_to(Point::new(14.0, 3.0));
    path.line_to(Point::new(7.0, 14.0));
    path.close();
    let edge = Paint::stroke(Color::BLUE, 4.0).with_shared_edges(true);
    let stroke = Paint::stroke(Color::rgba(255, 0, 0, 128), 4.0).with_shared_edges(true);
    let images = [
        Image::from_rgba8(4, 4, vec![255; 64]),
        half_float_image(4, 4, &[255, 0, 0, 128].repeat(16)),
    ];
    let glass = Paint::fill(Color::rgba(255, 0, 0, 128));
    let shaded = Paint::fill(Color::WHITE).with_shader(gradients()[0].clone());
    let fills = |canvas: &mut Canvas, strokes: bool, before: &dyn Fn(&mut Canvas)| {
        let at = Rect::from_xywh(0.0, 0.0, 16.0, 16.0);
        before(canvas);
        canvas.save();
        canvas.clip_rrect_with(
            RRect::from_rect_circular(Rect::from_xywh(1.0, 1.0, 14.0, 14.0), 4.0),
            ClipOp::Intersect,
            Clip::AntiAlias,
        );
        for image in &images {
            canvas.draw_image(image.clone(), at, Some(&glass));
            draw_filtered(canvas, image, at, &glass);
        }
        for gradient in gradients() {
            canvas.draw_rect(at, &glass.clone().with_shader(gradient));
        }
        if strokes {
            draw_triangle(canvas, &shaded);
            canvas.draw_path(&path, &shaded);
            for gradient in gradients() {
                canvas.draw_path(&path, &stroke.clone().with_shader(gradient));
            }
        }
        canvas.restore();
    };
    [
        picture(|canvas| {
            fills(canvas, false, &|_| ());
            end_the_pass(canvas);
            canvas.save();
            canvas.clip_rrect(RRect::from_rect_circular(
                Rect::from_xywh(1.0, 1.0, 14.0, 14.0),
                4.0,
            ));
            let shader =
                ImageShader::from_image(images[0].clone(), TileMode::Repeat, TileMode::Repeat);
            canvas.draw_rect(
                Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
                &glass.clone().with_shader(Shader::image(shader)),
            );
            canvas.restore();
        }),
        picture(|canvas| fills(canvas, false, &|canvas| canvas.draw_path(&path, &edge))),
        picture(|canvas| fills(canvas, true, &|canvas| canvas.draw_path(&path, &stroke))),
        picture(|canvas| fills(canvas, false, &draw_covered_page)),
    ]
}

/// A square under a layer of each filter: one colour filter of each kind and three in a row, a matrix
/// of colours before a dilation,
/// a look-up table of one dimension and of three, a blur of each width of its kernel, a
/// dilation and a scaling.
pub(super) fn filtered_scene() -> Scene {
    let matrix = || ColorFilter::Matrix(ColorMatrix::saturation(FilterAmount::new(0.5)));
    let mode = ColorFilter::Mode {
        color: Color::BLUE,
        blend_mode: BlendMode::Modulate,
    };
    let chains = [
        vec![matrix()],
        vec![mode],
        vec![ColorFilter::LinearToSrgbGamma],
        vec![matrix(), ColorFilter::SrgbToLinearGamma, matrix()],
    ];
    let line = ColorLut::try_from_1d_rgba8([128; 1024]).expect("a table of 256 texels");
    let cube = ColorLut::try_from_3d_rgba8(2, vec![128; 32]).expect("a cube of two texels a side");
    let filters = [
        ImageFilter::color_lut(line),
        ImageFilter::color_lut(cube),
        ImageFilter::blur(FilterLength::new(1.0)),
        ImageFilter::blur(FilterLength::new(24.0)),
        ImageFilter::Compose(vec![
            ImageFilter::Matrix(ColorMatrix::saturation(FilterAmount::new(0.5))),
            ImageFilter::dilate(FilterLength::new(1.0)),
        ]),
        ImageFilter::dilate(FilterLength::new(1.0)),
        ImageFilter::Transform {
            transform: ImageTransform::try_scale_about(Point::ORIGIN, 1.5, 1.5)
                .expect("a finite scale"),
            sampling: ImageSampling::MITCHELL,
        },
    ];
    let square = || {
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(16.0, 16.0, 32.0, 32.0),
            &Paint::fill(Color::RED),
        );
        canvas.finish()
    };
    let mut builder = SceneBuilder::new();
    for chain in chains {
        let layers = chain.len();
        for filter in chain {
            builder.push_color_filter(filter);
        }
        builder.add_picture(square());
        for _ in 0..layers {
            builder.pop();
        }
    }
    for filter in filters {
        builder.push_image_filter(filter);
        builder.add_picture(square());
        builder.pop();
    }
    builder.build()
}

/// Draws through every cache of a pipeline set: [`every_cache_scene`], the everyday kinds, a
/// layer of each filter, a scene of 3D cards and images with mip levels. Answers how many
/// pipelines the frames had to wait for.
fn builds_of_every_scene(context: &mut GpuContext, slot: SlotId, program: &FragmentProgram) -> u32 {
    let mut scenes = vec![
        every_cache_scene(program),
        card_scene(),
        cutout_scene(),
        filtered_scene(),
        wide_mipmap_scene(),
        mesh_gradient_scene(),
        masked_scene(program),
        line_mesh_scene(),
    ];
    scenes.extend(everyday_scenes());
    scenes.extend(covered_scenes());
    scenes.extend(covered_scenes_under_modes());
    scenes.extend(clipped_fill_scenes());
    scenes.extend([false, true].into_iter().flat_map(chained_scenes));
    scenes.extend(glass_scenes());
    scenes.extend(reading_scenes());
    scenes
        .iter()
        .map(|scene| builds_of(context, slot, scene))
        .sum()
}

/// The texture [`every_cache_scene`] draws, which [`lend_nv12_stream`] fills.
const NV12_STREAM: TextureId = TextureId::new(1);

/// Lends `slot` a two-plane Y'CbCr surface as [`NV12_STREAM`], imported as
/// blank planes: the device of a test shares no memory with a producer.
fn lend_nv12_stream(context: &mut GpuContext, slot: SlotId) {
    context.import_surfaces_through(
        slot,
        crate::resources::external_textures::import::blank_planes,
    );
    let mut updates = TextureUpdates::default();
    updates.surfaces.push((
        NV12_STREAM,
        SurfaceAccess::begin(ExternalSurface::new(
            (4, 4),
            SurfaceFormat::Nv12(YuvColor::new(YuvMatrix::Bt709, YuvRange::Limited)),
            SurfaceMemory::Unbacked,
        )),
    ));
    context
        .apply_slot_textures(slot, updates)
        .expect("the surface is within the device's limits");
}

/// A context on wgpu's no-op backend whose device blends from two sources.
///
/// Its tests count the pipelines a context builds and read no pixel, so they need no GPU: a
/// software rasterizer takes minutes to compile what they count. That a driver takes every
/// pipeline is held by `the_adapter_draws_through_every_cache_with_what_the_threads_built`.
fn two_source_context() -> GpuContext {
    let (mut context, _factory) =
        super::tests::noop_context_with(wgpu::Features::DUAL_SOURCE_BLENDING);
    // The no-op adapter reports no format's capabilities; a real one renders and filters
    // `Rgba16Float`, whose downsampler these tests count.
    context.can_mipmap_wide = true;
    context
}

/// [`two_source_context`] with a slot as [`with_slot`] gives it.
fn context_and_slot() -> (GpuContext, SlotId, SlotMint) {
    with_slot(two_source_context())
}

/// `context` with one offscreen slot of [`FORMAT`] that holds
/// [`NV12_STREAM`].
pub(super) fn with_slot(mut context: GpuContext) -> (GpuContext, SlotId, SlotMint) {
    let mut mint = SlotMint::default();
    let slot = mint.mint().expect("a slot id");
    context
        .attach_offscreen(slot, (SIDE, SIDE), FORMAT)
        .expect("the slot attaches");
    lend_nv12_stream(&mut context, slot);
    (context, slot, mint)
}

pub(super) fn builds_of(context: &mut GpuContext, slot: SlotId, scene: &Scene) -> u32 {
    context
        .render(
            slot,
            drawn_frame(),
            scene,
            full(),
            flui_layer::TrackTime::REST,
        )
        .expect("the slot draws");
    context.slot_counters(slot).pipeline_builds
}

/// The program alone, over a rectangle under `SrcOver`: the draw a default
/// [`ProgramDraws`] builds for.
fn program_scene(program: &FragmentProgram) -> Scene {
    picture(|canvas| {
        canvas.draw_rect(
            Rect::from_xywh(8.0, 8.0, 16.0, 16.0),
            &Paint::fill(Color::WHITE).with_shader(Shader::fragment(program.shader())),
        );
    })
}

fn wide_mipmap_scene() -> Scene {
    use flui_painting::paint::ImagePixels;

    // Opaque black, so that the image draws with a likely pipeline.
    let texels = [0, 0, 0, 0, 0, 0, 0x00, 0x3C].repeat(8 * 8);
    let wide = Image::try_from_pixels(8, 8, texels, ImagePixels::Rgba16Float)
        .expect("8x8 Rgba16Float image");
    let paint = Paint::fill(Color::WHITE).with_filter_quality(FilterQuality::High);
    picture(|canvas| {
        canvas.draw_image(wide, Rect::from_xywh(4.0, 4.0, 2.0, 2.0), Some(&paint));
    })
}

fn line_mesh_scene() -> Scene {
    use flui_painting::{AreaMesh, LineMesh, LinePattern, LineWidth};

    let mut lines = LineMesh::builder();
    lines.line([[4.0, 4.0], [28.0, 20.0]]);
    let mesh = lines.finish().expect("a line within reach");
    let mut areas = AreaMesh::builder();
    (areas.area(&[[[4.0, 4.0], [28.0, 8.0], [10.0, 28.0]]])).expect("an area within reach");
    let areas = areas.finish();
    let dashes = LinePattern::dashes(2.0, 1.0).expect("two lengths");
    picture(|canvas| {
        canvas.draw_line_mesh(&mesh, LineWidth::Physical(3.0), Color::RED);
        canvas.draw_line_mesh(
            &mesh,
            LineWidth::Physical(3.0).patterned(dashes),
            Color::RED,
        );
        canvas.draw_area_mesh(&areas, Color::RED);
        canvas.clip_rrect(RRect::from_rect_circular(
            Rect::from_xywh(4.0, 4.0, 24.0, 24.0),
            6.0,
        ));
        canvas.draw_line_mesh(&mesh, LineWidth::Physical(3.0), Color::RED);
        canvas.draw_line_mesh(
            &mesh,
            LineWidth::Physical(3.0).patterned(dashes),
            Color::RED,
        );
        canvas.draw_area_mesh(&areas, Color::RED);
    })
}

fn mesh_gradient_scene() -> Scene {
    use flui_painting::styling::MeshGradient;

    let corners = vec![Color::RED, Color::GREEN, Color::BLUE, Color::WHITE];
    let mesh = MeshGradient::try_even(2, corners).expect("two rows of two colours");
    picture(|canvas| {
        for clips in [false, true] {
            if clips {
                canvas.clip_rrect(RRect::from_rect_circular(
                    Rect::from_xywh(4.0, 4.0, 24.0, 24.0),
                    6.0,
                ));
            }
            canvas.draw_mesh_gradient(
                &mesh,
                Rect::from_xywh(4.0, 4.0, 24.0, 24.0),
                &Paint::default(),
            );
        }
    })
}

/// A pane of glass that bends a square, beneath what opens each pass a frame has.
fn glass_scenes() -> [Scene; 4] {
    use flui_layer::BackdropFilterLayer;
    use flui_painting::paint::GlassLens;

    let at = Rect::from_xywh(4.0, 4.0, 24.0, 24.0);
    let mut path = Path::new();
    path.move_to(Point::new(2.0, 2.0));
    path.line_to(Point::new(14.0, 3.0));
    path.line_to(Point::new(7.0, 14.0));
    path.close();
    let stroke = |color| Paint::stroke(color, 4.0).with_shared_edges(true);
    let above: [&dyn Fn(&mut Canvas); 4] = [
        &|canvas| canvas.draw_rect(at, &Paint::fill(Color::rgba(0, 0, 255, 128))),
        &|canvas| canvas.draw_path(&path, &stroke(Color::BLUE)),
        &|canvas| canvas.draw_path(&path, &stroke(Color::rgba(255, 0, 0, 128))),
        &draw_covered_page,
    ];
    above.map(|above| {
        let mut beneath = Canvas::new();
        beneath.draw_rect(at, &Paint::fill(Color::RED));
        let mut on_it = Canvas::new();
        above(&mut on_it);
        let blur = ImageFilter::blur(FilterLength::new(1.0));
        let glass = BackdropFilterLayer::new(blur, BlendMode::SrcOver, at);
        let mut builder = SceneBuilder::new();
        builder.add_picture(beneath.finish());
        builder.push(glass.with_lens(Some(GlassLens::new(4.0))));
        builder.add_picture(on_it.finish());
        builder.pop();
        builder.build()
    })
}

/// Pictures a program masks: under `SrcOver`, and under a mode that reads what is under it.
fn masked_scene(program: &FragmentProgram) -> Scene {
    let at = Rect::from_xywh(4.0, 4.0, 24.0, 24.0);
    let mut builder = SceneBuilder::new();
    for mode in [BlendMode::SrcOver, BlendMode::Overlay] {
        let mut canvas = Canvas::new();
        canvas.draw_rect(at, &Paint::fill(Color::RED));
        builder.push(ShaderMaskLayer::new(
            Shader::fragment(program.shader()),
            mode,
            at,
        ));
        builder.add_picture(canvas.finish());
        builder.pop();
    }
    builder.build()
}

/// A layer that is mixed with a copy of what is under it, first in each pass a frame has.
fn reading_scenes() -> [Scene; 3] {
    let at = Rect::from_xywh(4.0, 4.0, 24.0, 24.0);
    let mut path = Path::new();
    path.move_to(Point::new(2.0, 2.0));
    path.line_to(Point::new(14.0, 3.0));
    path.line_to(Point::new(7.0, 14.0));
    path.close();
    let stroke = |color| Paint::stroke(color, 4.0).with_shared_edges(true);
    let above: [&dyn Fn(&mut Canvas); 3] = [
        &|canvas| canvas.draw_rect(at, &Paint::fill(Color::rgba(0, 0, 255, 128))),
        &|canvas| canvas.draw_path(&path, &stroke(Color::BLUE)),
        &|canvas| canvas.draw_path(&path, &stroke(Color::rgba(255, 0, 0, 128))),
    ];
    above.map(|above| {
        picture(|canvas| {
            canvas.save_layer_blend(Some(at), BlendMode::Overlay);
            canvas.draw_rect(at, &Paint::fill(Color::RED));
            canvas.draw_rect(at.inflate(-4.0, -4.0), &Paint::fill(Color::GREEN));
            canvas.restore();
            above(canvas);
        })
    })
}

const SECOND: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;

/// What `warmed` built ahead of its frames and the frames of `cold` did not ask for, by label.
fn undrawn(warmed: &GpuContext, cold: &GpuContext) -> Vec<(String, usize)> {
    let begun = |context: &GpuContext| context.domain.pipeline_table().watch.begun();
    let mut left = std::collections::BTreeMap::<String, usize>::new();
    for label in begun(warmed) {
        *left.entry(label).or_default() += 1;
    }
    for label in begun(cold) {
        let queued = left
            .get_mut(&label)
            .filter(|left| **left > 0)
            .unwrap_or_else(|| panic!("a frame asked for a {label} the queue does not hold"));
        *queued -= 1;
    }
    left.into_iter().filter(|(_, left)| *left > 0).collect()
}

/// Draws through every cache in a context that warmed a format's whole key space and in one
/// that did not: the frames of the first build nothing, and what those of the second build is
/// the queue but for `expected`.
fn check_the_key_space(context: impl Fn() -> GpuContext, expected: &[(&str, usize)]) {
    let program = program();
    let (mut warmed, slot, _mint) = with_slot(context());
    warmed
        .register_fragment_program(
            ProgramDraws::new(program.clone())
                .stroked_mesh(true)
                .mask(true),
        )
        .expect("the program compiles");
    warmed.warm_every_key(FORMAT);
    assert_eq!(
        builds_of_every_scene(&mut warmed, slot, &program),
        0,
        "every pipeline the frames drew with was built ahead of them"
    );

    let (mut cold, slot, _mint) = with_slot(context());
    assert!(builds_of_every_scene(&mut cold, slot, &program) > 0);
    let left = undrawn(&warmed, &cold);
    let left: Vec<(&str, usize)> = left.iter().map(|(label, n)| (label.as_str(), *n)).collect();
    assert_eq!(left, expected);
}

/// What the queue holds and the scenes of [`builds_of_every_scene`] do not reach: the clear of
/// the part a partial frame draws, the levels of an image with straight alpha, an opaque and a translucent
/// `baked` shape in a pass of one sample, where they are drawn only if the device holds no
/// four-sample target of the frame's size, and `resident` ones, whose mesh of 256 vertices or
/// more is drawn on two frames in a row, or in a gradient in a frame that draws its paths from
/// triangles (ADR-0515).
fn undrawn_but_for_shapes(resident: usize) -> [(&'static str, usize); 5] {
    [
        ("Background Clear Pipeline", 1),
        ("FLUI Mipmap Downsample Pipeline", 1),
        ("Instanced Gradient Shape Pipeline", 3),
        ("Instanced Resident Shape Pipeline", resident),
        ("Specialized Shape Pipeline", 2),
    ]
}

/// Once a format's whole key space is warmed, the first frame that draws
/// through every cache of the set builds no pipeline: clips, gradients,
/// filtered images, every blend mode, 3D and a registered program are all
/// ahead of it. The frames of a context that warmed nothing ask for every
/// pipeline of the queue but those `undrawn_but_for_shapes` lists, each with
/// the frame that would draw it.
///
/// Red-check: drop an entry from `DeferredPipeline::unlikely` and the warmed
/// frame builds that one; add an entry no draw reaches and it is among the
/// undrawn.
/// ```diff
/// src/replay/pipeline_deferred.rs
/// -        list.extend([Self::BackgroundClear, Self::ClipMasks]);
/// +        list.extend([Self::BackgroundClear]);
/// ```
/// ```diff
/// src/replay/pipeline_deferred.rs
///          list.push(Self::PathShadow);
/// +        list.extend(Self::stripes(device));
/// ```
#[test]
fn a_warmed_formats_first_frame_through_every_cache_builds_no_pipeline() {
    check_the_key_space(two_source_context, &undrawn_but_for_shapes(34));
}

/// On a device that blends from one source the queue holds a pipeline for
/// each mode the other device folds into one, and none of those that device
/// alone draws with.
///
/// Red-check: list `DeferredPipeline::GradientIsolation` in
/// `DeferredPipeline::unlikely` only for a device that blends from two
/// sources and the warmed frame builds the pipelines this device isolates its
/// gradients with.
/// ```diff
/// src/replay/pipeline_deferred.rs
/// -                    GradientKind::ALL.map(|kind| Self::GradientIsolation(kind, samples, depth_use)),
/// +                    GradientKind::ALL
/// +                        .into_iter()
/// +                        .filter(|_| sources == BlendSources::Two)
/// +                        .map(|kind| Self::GradientIsolation(kind, samples, depth_use)),
/// ```
#[test]
fn a_one_source_devices_key_space_is_every_pipeline_its_frames_ask_for() {
    let context = || {
        let (mut context, _factory) = super::tests::noop_context();
        context.can_mipmap_wide = true;
        assert!(
            !context
                .domain
                .device()
                .features()
                .contains(wgpu::Features::DUAL_SOURCE_BLENDING)
        );
        context
    };
    check_the_key_space(context, &undrawn_but_for_shapes(64));
}

/// The key space of a device with two blend sources, on the driver of the adapter the tests run
/// on: the warm-up's threads build it beside the thread that draws, the driver refuses no
/// pipeline of it, and the frames that reach every cache build nothing. A refusal on a warm-up's
/// thread fails no frame, so the test reads the device's error log, which also covers the
/// pipelines no scene here draws with.
///
/// The tests around it that only count builds run on wgpu's no-op backend, which compiles
/// nothing. The two that save the driver's pipeline cache run on the adapter as well.
///
/// Red-check: create a pipeline of the key space with three samples and the log names it.
/// ```diff
/// src/replay/background_clear.rs
/// -                    count: Samples::One.count(),
/// +                    count: Samples::One.count() + 2,
/// ```
#[test]
fn the_adapter_draws_through_every_cache_with_what_the_threads_built() {
    let Some(context) = context_or_skip() else {
        return;
    };
    let (mut context, slot, _mint) = with_slot(context);
    let program = program();
    context
        .register_fragment_program(ProgramDraws::new(program.clone()).stroked_mesh(true))
        .expect("the program compiles");
    context.warm_every_key(FORMAT);
    assert_eq!(
        builds_of(&mut context, slot, &every_cache_scene(&program)),
        0
    );
    assert_eq!(builds_of(&mut context, slot, &card_scene()), 0);
    assert_eq!(
        context.domain.frame_errors().take_log(),
        Vec::<String>::new(),
        "the driver took every pipeline"
    );
}

/// On an adapter that is the processor a window's warm-up builds what a plain first frame draws
/// with and no more, on the device that replaces a lost one too. On another adapter it goes on
/// to the rest of the key space.
///
/// Red-check: leave `rest` as it is in `PipelineWarmup::enqueue`, and the software rasterizer
/// compiles some four hundred pipelines more.
/// ```diff
/// src/gpu_context/pipeline_warmup.rs
/// -            rest.clear();
/// ```
#[test]
fn a_processors_warm_up_builds_the_likely_pipelines_alone() {
    let mut reference = two_source_context();
    reference.warm_up_extent = WarmUpExtent::Likely;
    reference.order([Order::Frames(FORMAT)]);
    reference.finish_warmup();
    let likely = reference.builds().pipelines;
    assert!((20..40).contains(&likely), "{likely}");

    let Some(mut context) = context_or_skip() else {
        return;
    };
    let is_processor = context.adapter.get_info().device_type == wgpu::DeviceType::Cpu;
    for device in ["the first device", "the one after it"] {
        let before = context.builds().pipelines;
        context.order([Order::Frames(FORMAT)]);
        context.finish_warmup();
        let built = context.builds().pipelines - before;
        assert_eq!(built == likely, is_processor, "{device} built {built}");

        let adapter = context.adapter.clone();
        let (gpu, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: context.domain.device().features(),
            ..Default::default()
        }))
        .expect("the adapter gives another device");
        // What the replacement takes from the adapter is read anew.
        context.warm_up_extent = WarmUpExtent::KeySpace;
        assert!(context.install(adapter, gpu, queue).is_empty());
    }
}

/// The first frame of a list with round pictures builds nothing for them once the likely pipelines are
/// there: its boxes hide much of it, so it opens a pass with occluders and draws the rings there.
///
/// Red-check: list the elliptical rectangle of a plain pass twice in place of it in
/// `DeferredPipeline::LIKELY`, and the frame builds it.
/// ```diff
/// src/replay/pipeline_deferred.rs
/// -            Self::Run(R::EllipticalRect, OCCLUDED.0, OCCLUDED.1),
/// +            run(R::EllipticalRect),
/// ```
#[test]
fn a_ring_on_a_covered_page_is_drawn_by_a_likely_pipeline() {
    let mut context = two_source_context();
    context.warm_up_extent = WarmUpExtent::Likely;
    let (mut context, slot, _mint) = with_slot(context);
    context.order([Order::Frames(FORMAT)]);
    context.finish_warmup();
    let list = picture(|canvas| {
        draw_covered_page(canvas);
        canvas.draw_oval(
            Rect::from_xywh(0.25, 0.25, 12.5, 8.5),
            &Paint::fill(Color::rgba(255, 0, 0, 128)),
        );
    });
    let table = context.domain.pipeline_table().clone();
    let likely = table.watch.begun().len();
    let _ = builds_of(&mut context, slot, &list);
    let by_the_frame = table.watch.begun().split_off(likely);
    let ring = "Instanced Elliptical Rect Pipeline";
    assert!(!by_the_frame.iter().any(|label| label == ring));
}

/// Builds every pipeline there is for a window of one format: those its frames draw with, those
/// that put a finished frame on a surface and draw the overlays on it, and those of an
/// application's program in each use and geometry.
pub(super) fn warm_every_pipeline(context: &mut GpuContext) {
    context.warm_the_whole_key_space();
    let draws = ProgramDraws::new(program())
        .mesh(true)
        .stroked_mesh(true)
        .vertex_mesh(true)
        .filter(true)
        .mask(true);
    context
        .register_fragment_program(draws)
        .expect("the program compiles");
    context.order([
        Order::Programs(FORMAT, context.programs.version()),
        Order::Frames(FORMAT),
        Order::Presentation(FORMAT),
        Order::Overlays(FORMAT),
    ]);
    context.finish_warmup();
}

/// A context that keeps its bytecode, on a device that takes none.
pub(super) fn context_keeping_bytecode() -> GpuContext {
    use crate::pipelines::store::PipelineStore;

    let (mut context, _factory) = super::tests::noop_context_with(
        wgpu::Features::PASSTHROUGH_SHADERS | wgpu::Features::DUAL_SOURCE_BLENDING,
    );
    context.pipeline_store = PipelineStore::cold(
        context.domain.device(),
        &wgpu::AdapterInfo {
            backend: wgpu::Backend::Dx12,
            ..context.adapter.get_info()
        },
        std::sync::Arc::new(flui_platform::testing::MemoryStorage::new()),
    );
    context
}

/// Where the engine keeps bytecode, both stages of every pipeline of a window, an application's
/// program included, are written as HLSL for the registers of the pipeline's layout. The device
/// here takes no bytecode, and each pipeline is then created from the shader's text: none is
/// refused.
///
/// Red-check: leave the buffers of a dynamic offset out in `hlsl::options`, and naga finds no
/// register for a binding; answer the refused pipeline in `PipelineDevice::create_from_bytecode`
/// and wgpu never has the texts.
/// ```diff
/// src/device/bytecode/hlsl.rs
/// -        for binding in of(Register::RootConstantBuffer) {
/// +        for binding in of(Register::RootConstantBuffer).take(0) {
/// ```
/// ```diff
/// src/device/pipeline_device.rs
/// -            .map_or(Ok(pipeline), Err)
/// +            .map_or(Ok(pipeline.clone()), |_| Ok(pipeline))
/// ```
#[test]
fn every_stage_is_written_as_hlsl_and_refused_bytecode_is_left_to_wgpu() {
    let mut context = context_keeping_bytecode();
    warm_every_pipeline(&mut context);
    assert_eq!(
        context.programs.built(FORMAT).len(),
        9,
        "a use or a geometry each, and the rectangle and the mask with no clip"
    );

    let table = context.domain.pipeline_table();
    assert_eq!(table.watch.without_hlsl(), Vec::<String>::new());
    assert_ne!(table.watch.begun(), Vec::<String>::new());
    assert_ne!(table.watch.take_compiled().len(), 0, "wgpu had the texts");
    assert_eq!(table.pipelines(), table.watch.begun().len());
}

/// A context's first frame creates the pipelines it draws with and no other, and its report
/// counts each: none is created where the count does not see it.
///
/// Red-check: find a pipeline in `PipelineSet::new` and the first frame builds two; hand
/// `ClipMaskPipeline` or `Scene3dPipelines::try_new` a `PipelineSource::ahead` device and the
/// frame builds more than it reports.
/// ```diff
/// src/replay/pipeline_set.rs
/// -            background_clear: OnceCell::new(),
/// +            background_clear: OnceCell::from(BackgroundClearPipeline::new(gpu, surface_format)),
/// ```
/// ```diff
/// src/replay/clip_mask.rs
/// -        let pipeline = self.find(gpu);
/// +        let pipeline = self.find(gpu.owned_source().ahead(gpu.device()));
/// ```
/// ```diff
/// src/replay/pipeline_set.rs
/// -                self.source.on_frame(device, &self.demanded),
/// +                self.source.ahead(device),
/// ```
#[test]
fn a_first_frame_builds_only_what_it_draws_with() {
    let (mut context, slot, _mint) = context_and_slot();
    assert_eq!(context.builds().pipelines, 0, "an attach builds nothing");
    assert_eq!(builds_of(&mut context, slot, &plain_scene()), 1);
    assert_eq!(
        context.domain.pipeline_table().watch.begun(),
        ["Instanced Rect Unclipped Pipeline"]
    );
    for scene in [clipped_scene(), card_scene()] {
        let before = context.builds().pipelines;
        let reported = builds_of(&mut context, slot, &scene);
        assert!(reported > 0);
        assert_eq!(context.builds().pipelines, before + reported as usize);
        assert_eq!(builds_of(&mut context, slot, &scene), 0, "drawn again");
    }
}

/// A pipeline's layout is made with the first pipeline over it, by the thread that builds that
/// one: a context, a painter and the sets of the warm-up's threads name ten each and make none. A
/// driver may take a fifth of a second for one it has never seen.
///
/// Red-check: call `PipelineTable::made` in `PipelineDevice::pipeline_layout`, and the layouts a
/// frame only names are made.
/// ```diff
/// src/device/pipeline_device.rs
/// -        self.source.table.pipeline_layout(label, groups)
/// +        let layout = self.source.table.pipeline_layout(label, groups);
/// +        let _ = self.source.table.made(&layout, self.device);
/// +        layout
/// ```
#[test]
fn a_layout_is_made_with_the_first_pipeline_over_it() {
    let (mut context, slot, _mint) = context_and_slot();
    let table = context.domain.pipeline_table().clone();
    assert_eq!(table.layouts_made(), 0, "an attach makes none");
    assert_eq!(builds_of(&mut context, slot, &plain_scene()), 1);
    assert_eq!(table.layouts_made(), 1);
}

/// What naga read of the shaders goes once the warm-up has built every order: a window's are
/// some 20 MiB, and only the build of another pipeline asks for them.
///
/// Red-check: leave `forget_parsed` out of `Shared::work`, or the programs out of
/// `Shared::forget_parsed`, and they stay.
/// ```diff
/// src/gpu_context/pipeline_warmup.rs
/// -                        self.forget_parsed();
/// ```
/// ```diff
/// src/gpu_context/pipeline_warmup.rs
/// -        self.programs.forget_parsed();
/// ```
#[test]
fn a_warm_up_that_built_every_order_leaves_no_parsed_shader() {
    let mut context = context_keeping_bytecode();
    warm_every_pipeline(&mut context);
    let shaders: Vec<_> = context
        .domain
        .pipeline_table()
        .shaders()
        .asked_for()
        .collect();
    assert!(shaders.len() > 50, "a window's shaders were asked for");
    let programs = context.programs.shaders();
    assert_eq!(
        programs.len(),
        3,
        "a program over a shape, over tiles and over a vertex mesh"
    );
    let parsed = shaders.iter().chain(&programs);
    assert_eq!(parsed.filter(|shader| shader.is_parsed()).count(), 0);
}

/// Without a thread, the last step lets go of what was read, whatever it was read for: a
/// presentation's pipeline is of no set.
///
/// Red-check: have `PipelineWarmup::step` ask whether a set is there, and they stay.
/// ```diff
/// src/gpu_context/pipeline_warmup.rs
/// -        if self.stepping.asked {
/// +        if !self.stepping.sets.is_empty() {
/// ```
#[test]
fn a_warm_up_in_steps_leaves_no_parsed_shader() {
    let mut context = context_keeping_bytecode();
    context.refuse_warmup_threads();
    context.order([Order::Presentation(FORMAT)]);
    let shaders = context.domain.pipeline_table().clone();
    while context.step_warmup(std::time::Duration::ZERO) {}
    let mut shaders = shaders.shaders().asked_for().peekable();
    assert!(shaders.peek().is_some(), "the presentation's shaders");
    assert!(shaders.all(|shader| !shader.is_parsed()));
}

/// A frame waits for no build but of what it draws with: it draws while a thread of the warm-up
/// stands in the build of another pipeline.
///
/// A frame that waited for the warm-up, or for a lock of the table held while a pipeline is
/// built, would never end.
#[test]
fn a_frame_waits_for_no_pipeline_it_does_not_draw_with() {
    let (mut context, slot, _mint) = context_and_slot();
    let table = context.domain.pipeline_table().clone();
    let held = table.watch.hold("Shadow Pipeline");
    context.order([Order::Frames(FORMAT)]);
    held.reached();
    let _ = builds_of(&mut context, slot, &plain_scene());
    let _ = builds_of(&mut context, slot, &card_scene());
    held.release();
    context.finish_warmup();
}

/// The warm-up's threads and the frames that draw beside them create each
/// pipeline of a device once, whoever comes first, in two formats at a time,
/// and compile each shader once for both.
///
/// Red-check: give the warm-up a table of its own in `GpuContext::new_warmup` and the
/// context's table misses what the threads built; let a thread build in
/// `BuiltOnce::get_or_build` while another does and some are begun twice.
/// ```diff
/// src/gpu_context/warmup.rs
/// -            self.pipeline_source(),
/// +            PipelineSource::new(None, &Default::default()),
///              self.programs.clone(),
///              #[cfg(not(target_arch = "wasm32"))]
/// ```
/// ```diff
/// src/device/built_once.rs
/// -                    Place::Building => {
/// -                        found = ObjectOrigin::Awaited;
/// -                        self.ended.wait(&mut place);
/// -                        // Whoever waits for this thread sees the other get on.
/// -                        crate::pulse::beat();
/// -                    }
/// -                    Place::Empty => break,
/// +                    Place::Building | Place::Empty => break,
/// ```
#[test]
fn a_warm_up_and_its_frames_build_each_pipeline_once() {
    let (mut context, rgba, mut mint) = context_and_slot();
    let bgra = mint.mint().expect("a slot id");
    context
        .attach_offscreen(bgra, (SIDE, SIDE), SECOND)
        .expect("the second slot attaches");
    lend_nv12_stream(&mut context, bgra);
    let scenes = [plain_scene(), every_cache_scene(&program()), card_scene()];
    for (slot, format) in [(rgba, FORMAT), (bgra, SECOND)] {
        context.order([Order::Frames(format)]);
        for scene in &scenes {
            let _ = builds_of(&mut context, slot, scene);
        }
    }
    context.finish_warmup();
    let table = context.domain.pipeline_table().clone();
    assert_eq!(context.builds().pipelines, table.pipelines());
    let mut compiled = table.watch.take_compiled();
    // A program nobody registered is compiled by each set that draws it, once a module.
    let modules = [
        crate::shaders::FRAGMENT_PROGRAM_PREFIX,
        crate::shaders::FRAGMENT_PROGRAM_TILES_PREFIX,
    ]
    .map(crate::shaders::ShaderText::wgsl);
    compiled.retain(|text| !modules.iter().any(|module| text.starts_with(&**module)));
    let texts: rustc_hash::FxHashSet<_> = compiled.iter().collect();
    assert_eq!(compiled.len(), texts.len(), "a shader compiled twice");

    // No frame draws in this format, so only the threads build for it.
    let drawn = table.pipelines();
    context.order([Order::Frames(wgpu::TextureFormat::Rgba16Float)]);
    context.finish_warmup();
    assert!(
        table.pipelines() > drawn,
        "the threads build into the context's table"
    );
}

/// One pipeline draws an image of bytes at every quality, since the sampler reads it
/// premultiplied, with a range or without. Its mip chain takes a second where it has a
/// texture of its own, as one with a range does; the CPU averages the levels of one on
/// an atlas page. One of straight half floats takes the pipeline that walks its texels
/// and the one that halves them.
///
/// Red-check: answer `TexelRoute::Walked` for premultiplied texels in
/// `CachedTexture::route` and the third image builds one pipeline fewer;
/// answer `Sampled` for straight ones and it builds none at `Low`.
/// ```diff
/// src/resources/texture_cache.rs
/// -            TexelAlpha::Opaque | TexelAlpha::Premultiplied => TexelRoute::Sampled,
/// -            TexelAlpha::Straight => TexelRoute::Walked,
/// +            TexelAlpha::Opaque => TexelRoute::Sampled,
/// +            TexelAlpha::Premultiplied | TexelAlpha::Straight => TexelRoute::Walked,
/// ```
/// ```diff
/// src/resources/texture_cache.rs
/// -            TexelAlpha::Straight => TexelRoute::Walked,
/// +            TexelAlpha::Straight => TexelRoute::Sampled,
/// ```
#[test]
fn an_image_of_bytes_draws_with_one_pipeline_at_every_quality() {
    let (mut context, slot, _mint) = context_and_slot();
    let bytes = [255, 0, 0, 128].repeat(16);
    let glass = Image::from_rgba8(4, 4, bytes.clone());
    let ranged = glass
        .clone()
        .try_with_range(ImageRange::Hdr)
        .expect("decoded pixels take a range");
    let straight = half_float_image(4, 4, &bytes);
    for (image, expected) in [
        (glass, [1, 0, 0]),
        (ranged, [0, 1, 0]),
        (straight, [1, 1, 0]),
    ] {
        let qualities = [
            FilterQuality::Low,
            FilterQuality::Medium,
            FilterQuality::High,
        ];
        let builds = qualities.map(|quality| {
            let scene = picture(|canvas| {
                canvas.draw_image(
                    image.clone(),
                    Rect::from_xywh(4.0, 4.0, 24.0, 24.0),
                    Some(&Paint::fill(Color::WHITE).with_filter_quality(quality)),
                );
            });
            builds_of(&mut context, slot, &scene)
        });
        assert_eq!(builds, expected);
    }
}

/// A build that panics on a thread of the warm-up costs its one pipeline: the threads build the
/// rest, and the frame that needs the missing one builds it.
///
/// Red-check: let the panic out of `Shared::build` and the thread ends with it: `settle`
/// resumes it.
/// ```diff
/// src/gpu_context/pipeline_warmup.rs
///          let panics = std::mem::take(&mut self.queue.lock().panics);
/// +        #[cfg(test)]
/// +        assert!(!panics, "injected panic in a pipeline warm-up");
/// ```
#[test]
fn a_panic_in_a_build_costs_that_entry_alone() {
    let (mut whole, _slot, _mint) = context_and_slot();
    whole.warm_every_key(FORMAT);
    let (mut context, slot, _mint) = context_and_slot();
    context.panic_in_next_warmup();
    context.warm_every_key(FORMAT);
    assert_eq!(context.builds().pipelines, whole.builds().pipelines - 1);
    assert!(!context.is_warming_up());
    let missing = builds_of(&mut context, slot, &every_cache_scene(&program()))
        + builds_of(&mut context, slot, &plain_scene());
    assert!(missing <= 1 + PROGRAM_PIPELINES, "{missing}");
}

/// A lost device is ordered no pipelines: it refuses every create, and the
/// device that replaces it orders its own when the context is rebuilt. Nor
/// is a device still being installed.
///
/// Red-check: drop the `is_lost` test from `GpuContext::order` and a warm-up
/// starts on the lost device; drop the `rebuilding` test and one starts on
/// the device under installation.
/// ```diff
/// src/gpu_context/warmup.rs
///              || self.rebuilding
/// -            || self.domain.is_lost()
/// ```
/// ```diff
/// src/gpu_context/warmup.rs
/// -            || self.rebuilding
/// ```
#[test]
fn a_lost_device_is_ordered_no_pipelines() {
    let (mut context, slot, _mint) = context_and_slot();
    context.warmup = None;
    context.rebuilding = true;
    context.order([Order::Frames(SECOND)]);
    context.warm_slot(slot);
    assert!(
        context.warmup.is_none(),
        "no warm-up starts while a device is being installed"
    );
    context.rebuilding = false;
    context.domain.mark_lost();
    context.order([Order::Frames(SECOND)]);
    context.warm_slot(slot);
    assert!(
        context.warmup.is_none(),
        "no warm-up starts on a device that creates nothing"
    );
}

/// What was ordered for a format goes with the last slot that draws in it: its pipelines would
/// be built for nobody. A slot that comes back orders them anew.
///
/// Red-check: leave out `forget_undrawn_formats` in `GpuContext::detach` and the queue is built
/// for the slot that has gone.
/// ```diff
/// src/gpu_context.rs
/// -        first.contain(|| self.forget_undrawn_formats());
/// ```
#[test]
fn a_format_no_slot_draws_leaves_the_queue() {
    let (mut context, _rgba, mut mint) = context_and_slot();
    context.refuse_warmup_threads();
    context.warmup = None;
    let bgra = mint.mint().expect("a slot id");
    context
        .attach_offscreen(bgra, (SIDE, SIDE), SECOND)
        .expect("the second slot attaches");
    context.order([Order::Frames(SECOND)]);
    assert!(context.is_warming_up());
    assert!(context.detach(bgra));
    while context.step_warmup(web_time::Duration::ZERO) {}
    assert_eq!(
        context.builds().pipelines,
        5,
        "the downsamplers, which are of no slot's format"
    );
    assert!(
        !context
            .warmup
            .as_ref()
            .is_some_and(|warmup| warmup.has_ordered(Order::Frames(SECOND)))
    );
}

/// The driver's pipeline cache is saved when the pipelines of a first frame are built, and once
/// more when the key space is.
///
/// Red-check: save only every `SAVE_EVERY` pipelines in `Queue::next` and nothing is stored once
/// the presentation's pipelines are built.
/// ```diff
/// src/gpu_context/pipeline_warmup.rs
/// -            && (self.save_now || self.unsaved >= SAVE_EVERY || (done && self.owes_a_save))
/// +            && self.unsaved >= SAVE_EVERY
/// ```
#[test]
fn the_warm_up_saves_the_pipeline_cache_again_once_the_key_space_is_built() {
    use crate::pipelines::store::{PIPELINE_CACHE, decode};

    const OVERWRITTEN: &[u8] = b"written over the first save";
    let storage = flui_platform::testing::MemoryStorage::new();
    let Some((mut context, key)) = super::tests::cached_context_or_skip(&storage) else {
        return;
    };
    context.order([Order::Presentation(FORMAT)]);
    context.finish_warmup();
    assert!(
        storage.contents(&PIPELINE_CACHE).is_some(),
        "the first save"
    );
    storage.put(&PIPELINE_CACHE, OVERWRITTEN);

    context.warm_every_key(FORMAT);
    let stored = storage
        .contents(&PIPELINE_CACHE)
        .expect("the storage keeps a value");
    assert_ne!(stored, OVERWRITTEN, "the warm-up saved again");
    decode(&key, &stored)
        .expect("the stored value is an envelope for this adapter")
        .expect("the envelope holds the cache's data");
}

/// The driver's cache may be loaded after a program is registered, as long as no slot is
/// attached: the warm-up builds into it and saves it.
///
/// Red-check: make the warm-up in `GpuContext::order` with nothing to order, and it keeps the
/// context without a cache it was made from: nothing is stored.
/// ```diff
/// src/gpu_context/warmup.rs
/// -        if orders.peek().is_none()
/// -            || !self.warms_pipelines
/// +        if !self.warms_pipelines
/// ```
#[test]
fn a_cache_loaded_after_a_registration_is_the_warm_ups() {
    use crate::pipelines::store::PIPELINE_CACHE;

    let storage = flui_platform::testing::MemoryStorage::new();
    let Some((mut context, _key)) = super::tests::cached_context_or_skip(&storage) else {
        return;
    };
    context.pipeline_store = None;
    context
        .register_fragment_program(ProgramDraws::new(program()))
        .expect("the program compiles");
    context.start_pipeline_cache_cold(std::sync::Arc::new(storage.clone()));
    let (mut context, _slot, _mint) = with_slot(context);
    context.finish_warmup();
    assert_eq!(context.programs.built(FORMAT).len(), RECTANGLE_PIPELINES);
    assert!(storage.contents(&PIPELINE_CACHE).is_some());
}

/// The pipeline that draws the debug overlays is ordered as a slot turns them on, an offscreen
/// one too.
///
/// Red-check: leave the overlays out of what `GpuContext::order_formats` orders.
/// ```diff
/// src/gpu_context/warmup.rs
/// -                .chain(has_overlays.then_some(overlays)),
/// +                .chain(has_overlays.then_some(overlays).filter(|_| false)),
/// ```
#[test]
fn a_slot_that_turns_its_overlays_on_is_ordered_their_pipeline() {
    use flui_foundation::DebugOverlays;

    use crate::executor::RasterBackend;

    let (mut context, slot, _mint) = context_and_slot();
    let has_ordered = |context: &GpuContext| {
        let warmup = context.warmup.as_ref();
        warmup.is_some_and(|warmup| warmup.has_ordered(Order::Overlays(FORMAT)))
    };
    assert!(!has_ordered(&context));
    RasterBackend::set_debug_overlays(&mut context, slot, DebugOverlays::ALL)
        .expect("the slot is attached");
    assert!(has_ordered(&context));
}

/// The pipelines [`every_cache_scene`]'s program is drawn with: a rectangle and a stroke.
const PROGRAM_PIPELINES: u32 = 2;

/// The pipelines of a program registered for a rectangle: under a clip and under none.
const RECTANGLE_PIPELINES: usize = 2;

/// A registration builds nothing itself: its pipelines head the warm-up's queue, and where no
/// thread takes it, the context builds them in its next slice.
///
/// Red-check: build the program in `GpuContext::register_fragment_program` and it is there
/// before the step; queue it after the likely entries and the first step builds another.
/// ```diff
/// src/gpu_context/warmup.rs
///          self.order_programs();
/// +        let _ = self.step_warmup(web_time::Duration::ZERO);
///          Ok(())
/// ```
/// ```diff
/// src/gpu_context/pipeline_warmup.rs
/// -            (&mut self.programs, true),
///              (&mut self.likely, true),
/// +            (&mut self.programs, true),
/// ```
#[test]
fn a_registration_builds_nothing_itself() {
    let (mut context, slot, _mint) = context_and_slot();
    context.refuse_warmup_threads();
    context.warmup = None;
    context.order([Order::Frames(FORMAT)]);
    let program = program();
    context
        .register_fragment_program(ProgramDraws::new(program.clone()))
        .expect("the program compiles");
    assert!(context.programs.built(FORMAT).is_empty());
    assert!(context.step_warmup(web_time::Duration::ZERO));
    assert_eq!(context.programs.built(FORMAT).len(), 1);
    assert_eq!(context.builds().pipelines, 0, "the program went first");
    assert!(context.step_warmup(web_time::Duration::ZERO));
    assert_eq!(context.programs.built(FORMAT).len(), RECTANGLE_PIPELINES);
    assert_eq!(builds_of(&mut context, slot, &program_scene(&program)), 0);
}

/// A program registered with a renderer that has captured nothing yet is
/// built for the format it will capture in.
///
/// Red-check: leave out `expect_captures` in `HeadlessRenderer::over`.
/// ```diff
/// src/headless.rs
/// -        context.expect_captures(CAPTURE_FORMAT);
/// ```
#[test]
fn a_program_registered_before_the_first_capture_is_built_for_it() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    renderer
        .register_fragment_program(ProgramDraws::new(program()))
        .expect("the program compiles");
    let mut context = renderer.context();
    context.finish_warmup();
    assert_eq!(context.programs.built(FORMAT).len(), RECTANGLE_PIPELINES);
}

/// A registered program has a pipeline in every format a slot draws in,
/// those of a slot attached after it included, and keeps them through a
/// critical memory trim, which lets the pipelines of unregistered programs
/// go.
///
/// Red-check: order the programs for the format of the last slot alone in
/// `GpuContext::order_programs`; clear the registered pipelines in
/// `FragmentProgramPipelines::reclaim`, or none at all.
/// ```diff
/// src/gpu_context/warmup.rs
///              .map(|formats| formats.working)
/// +            .last()
/// +            .into_iter()
///              .chain(self.capture_format)
/// ```
/// ```diff
/// src/pipelines/fragment_program.rs
///          self.fragment_pipelines.clear();
/// +        self.registered.clear();
/// +        self.programs.forget_built();
/// ```
/// ```diff
/// src/pipelines/fragment_program.rs
/// -        self.fragment_pipelines.clear();
/// ```
#[test]
fn a_registered_program_has_a_pipeline_a_format() {
    let (mut context, rgba, mut mint) = context_and_slot();
    let (registered, other) = (program(), program());
    context
        .register_fragment_program(ProgramDraws::new(registered.clone()))
        .expect("the program compiles");
    let bgra = mint.mint().expect("a slot id");
    context
        .attach_offscreen(bgra, (SIDE, SIDE), SECOND)
        .expect("the second slot attaches");
    context
        .register_fragment_program(ProgramDraws::new(registered.clone()).mesh(true))
        .expect("the program compiles");
    context.finish_warmup();
    for (slot, format) in [(rgba, FORMAT), (bgra, SECOND)] {
        assert_eq!(
            context.programs.built(format).len(),
            RECTANGLE_PIPELINES + 2,
            "{format:?}"
        );
        let builds =
            |context: &mut GpuContext, program| builds_of(context, slot, &program_scene(program));
        assert_eq!(builds(&mut context, &registered), 0);
        assert_eq!(builds(&mut context, &other), 1);
        assert_eq!(builds(&mut context, &other), 0);
        context.reclaim(flui_foundation::memory::MemoryPressureLevel::Critical);
        assert_eq!(builds(&mut context, &registered), 0, "the trim kept it");
        assert_eq!(builds(&mut context, &other), 1, "and not the other");
    }
}

/// A program registered for a vertex mesh is drawn over one by the pipeline the warm-up built,
/// from a module of its own beside the rectangle's.
///
/// Red-check: leave `ProgramGeometry::VertexMesh` out of `ProgramDraws::pipelines`, or key the
/// shaders of `ProgramTable` by the program alone. Keep every module of a listed program in
/// `ProgramTable::replace` and two are left once no mesh is drawn.
/// ```diff
/// src/pipelines/registered.rs
/// -            (self.vertex_mesh, ProgramGeometry::VertexMesh),
/// ```
/// ```diff
/// src/pipelines/registered.rs
/// -            .entry((key.0, key.2.module()))
/// +            .entry((key.0, ProgramModule::Shape))
/// ```
/// ```diff
/// src/pipelines/registered.rs
/// -                .extract_if(|shader, _| !drawn.contains(shader))
/// +                .extract_if(|shader, _| !drawn.iter().any(|(id, _)| *id == shader.0))
/// ```
#[test]
fn a_program_registered_for_a_vertex_mesh_builds_nothing_in_its_frame() {
    let (mut context, slot, _mint) = context_and_slot();
    let program = program();
    context
        .register_fragment_program(ProgramDraws::new(program.clone()).vertex_mesh(true))
        .expect("the program compiles");
    context.finish_warmup();
    assert_eq!(
        context.programs.built(FORMAT).len(),
        RECTANGLE_PIPELINES + 1
    );
    let paint = Paint::fill(Color::WHITE).with_shader(Shader::fragment(program.shader()));
    let meshed = picture(|canvas| draw_triangle(canvas, &paint));
    assert_eq!(builds_of(&mut context, slot, &meshed), 0);
    assert_eq!(builds_of(&mut context, slot, &program_scene(&program)), 0);

    context
        .register_fragment_program(ProgramDraws::new(program))
        .expect("the list holds the program");
    assert_eq!(
        context.programs.shaders().len(),
        1,
        "the mesh's module goes"
    );
}

/// A registered program keeps its registration through a device rebuild: the
/// rebuilt device's warm-up builds it. Once unregistered, its pipelines go,
/// from the painter that drew with them too, and it is the frame's to build
/// again.
///
/// Red-check: start the new device's `ProgramTable` empty in `GpuContext::install` and nothing
/// is built for it; keep an unregistered program's pipeline in a painter's set
/// (`FragmentProgramPipelines::follow_registrations`) and the frame after the unregistration
/// builds none.
/// ```diff
/// src/gpu_context/rebuild.rs
/// -        self.programs = self.programs.on_a_new_device();
/// +        self.programs = Default::default();
/// ```
/// ```diff
/// src/pipelines/fragment_program.rs
/// -        self.registered.retain(|key, _| wanted.contains(key));
/// ```
#[test]
fn an_unregistered_programs_pipeline_leaves_the_table() {
    let (mut context, slot, _mint) = context_and_slot();
    let program = program();
    let scene = program_scene(&program);
    context
        .register_fragment_program(ProgramDraws::new(program.clone()))
        .expect("the program compiles");
    let adapter = context.adapter.clone();
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: context.domain.device().features(),
        ..Default::default()
    }))
    .expect("the adapter gives a second device");
    let refused = context.install(adapter, device, queue);
    assert!(refused.is_empty(), "the slot moves to the new device");
    context.finish_warmup();
    assert_eq!(context.programs.built(FORMAT).len(), RECTANGLE_PIPELINES);
    assert_eq!(builds_of(&mut context, slot, &scene), 0);

    context.unregister_fragment_program(&program);
    assert!(context.programs.built(FORMAT).is_empty());
    assert_eq!(builds_of(&mut context, slot, &scene), 1);
}

/// A program a frame drew before it was registered keeps the pipeline that
/// frame built, and one registered again with fewer draws lets go at once of
/// the pipelines the new draws do not ask for (ADR-0513 §5).
///
/// Red-check: leave out `ProgramTable::offer` in
/// `FragmentProgramPipelines::follow_registrations` and nothing is there
/// before the queue is served; keep the earlier keys in
/// `ProgramTable::replace` and seven are left.
/// ```diff
/// src/pipelines/fragment_program.rs
/// -            self.programs
/// -                .offer(self.surface_format, key, cached.pipeline);
/// ```
/// ```diff
/// src/pipelines/registered.rs
/// -                .extract_if(|(_, key), _| !wanted.contains(key))
/// +                .extract_if(|_, _| false)
/// ```
#[test]
fn a_registration_takes_over_what_was_built_and_lets_go_of_what_it_no_longer_draws() {
    let (mut context, slot, _mint) = context_and_slot();
    context.refuse_warmup_threads();
    context.warmup = None;
    let program = program();
    assert_eq!(builds_of(&mut context, slot, &program_scene(&program)), 1);
    context
        .register_fragment_program(
            ProgramDraws::new(program.clone())
                .blend_modes([BlendMode::SrcOver, BlendMode::Xor])
                .mesh(true),
        )
        .expect("the program compiles");
    assert_eq!(context.programs.built(FORMAT).len(), 1, "the frame's own");
    while context.step_warmup(web_time::Duration::ZERO) {}
    assert_eq!(
        context.programs.built(FORMAT).len(),
        7,
        "two modes under three geometries, and SrcOver with no clip over a rectangle"
    );
    context
        .register_fragment_program(ProgramDraws::new(program.clone()))
        .expect("the program compiles");
    assert_eq!(
        context.programs.built(FORMAT).len(),
        RECTANGLE_PIPELINES,
        "the rectangle under SrcOver"
    );
    assert_eq!(builds_of(&mut context, slot, &program_scene(&program)), 0);
}

/// A context keeps at most `MAX_REGISTERED_PROGRAMS` programs registered:
/// the one past the bound is refused with a typed error and registers
/// nothing, and an unregistration then lets a program in again.
///
/// Red-check: drop the bound in `registered::Programs::with`.
/// ```diff
/// src/pipelines/registered.rs
/// -        if others.clone().count() >= MAX_REGISTERED_PROGRAMS {
/// +        if others.clone().count() >= usize::MAX {
/// ```
#[test]
fn a_registration_past_the_bound_is_refused_until_another_is_unregistered() {
    let (mut context, _slot, _mint) = context_and_slot();
    let programs: Vec<FragmentProgram> = (0..crate::MAX_REGISTERED_PROGRAMS)
        .map(|_| program())
        .collect();
    for program in &programs {
        context
            .register_fragment_program(ProgramDraws::new(program.clone()))
            .expect("the list takes programs up to its bound");
    }
    let error = context
        .register_fragment_program(ProgramDraws::new(program()))
        .expect_err("the program past the bound is refused");
    assert!(
        matches!(
            error,
            crate::Error::RegisteredProgramLimit { limit }
                if limit == crate::MAX_REGISTERED_PROGRAMS
        ),
        "{error:?}"
    );
    assert_eq!(
        context.programs.pipeline_keys().len(),
        crate::MAX_REGISTERED_PROGRAMS * RECTANGLE_PIPELINES
    );
    context.unregister_fragment_program(&programs[0]);
    context
        .register_fragment_program(ProgramDraws::new(program()))
        .expect("an unregistration makes room");
}

/// Where no thread serves the queue, `GpuContext::step_warmup` builds it in
/// slices: a call with no time to spare builds one entry that was not ready,
/// the calls end with the queue, and a frame through every cache then builds
/// nothing, in each format that was ordered (ADR-0513 §6).
///
/// Red-check: look at the budget before anything is built in
/// `PipelineWarmup::step` and the first call answers `true` for ever; leave it
/// out and the first call builds the whole queue.
/// ```diff
/// src/gpu_context/pipeline_warmup.rs
/// -                if built && !queue.is_empty() && started.elapsed() >= budget {
/// +                if !queue.is_empty() && started.elapsed() >= budget {
/// ```
/// ```diff
/// src/gpu_context/pipeline_warmup.rs
/// -                if built && !queue.is_empty() && started.elapsed() >= budget {
/// -                    return true;
/// -                }
/// ```
#[test]
fn step_warmup_builds_the_queue_in_bounded_slices() {
    let (mut context, rgba, mut mint) = context_and_slot();
    context.refuse_warmup_threads();
    context.warmup = None;
    let program = program();
    context
        .register_fragment_program(ProgramDraws::new(program.clone()).stroked_mesh(true))
        .expect("the program compiles");
    let bgra = mint.mint().expect("a slot id");
    context
        .attach_offscreen(bgra, (SIDE, SIDE), SECOND)
        .expect("the second slot attaches");
    lend_nv12_stream(&mut context, bgra);
    for format in [FORMAT, SECOND] {
        context.order([Order::Frames(format)]);
    }
    assert_eq!(builds_of(&mut context, rgba, &plain_scene()), 1);

    let mut slices = 0_u32;
    while context.step_warmup(web_time::Duration::ZERO) {
        slices += 1;
        assert!(slices < 1_000, "the queue is bounded");
    }
    assert!(slices > 100, "a slice builds a pipeline or a few: {slices}");
    assert!(
        !context.step_warmup(web_time::Duration::from_secs(60)),
        "nothing is left to build"
    );
    for slot in [rgba, bgra] {
        assert_eq!(
            builds_of(&mut context, slot, &every_cache_scene(&program)),
            0
        );
        assert_eq!(builds_of(&mut context, slot, &card_scene()), 0);
    }
}

/// While a thread serves the queue, `GpuContext::step_warmup` builds nothing
/// and answers `false`, so the frames' thread does no work the thread will.
///
/// Red-check: answer `true` from `PipelineWarmup::step` while a thread takes the entries.
/// ```diff
/// src/gpu_context/pipeline_warmup.rs
///                  if queue.threads > 0 {
/// -                    return false;
/// +                    return true;
/// ```
#[test]
fn step_warmup_leaves_the_queue_to_the_threads() {
    let (mut context, _slot, _mint) = context_and_slot();
    let table = context.domain.pipeline_table().clone();
    let held = table.watch.hold("Instanced Rect Opaque Early-Z Pipeline");
    context.order([Order::Frames(FORMAT)]);
    held.reached();
    assert!(!context.step_warmup(web_time::Duration::from_secs(60)));
    assert!(context.is_warming_up(), "the queue is the threads'");
    held.release();
    context.finish_warmup();
}

/// A wide-gamut (`Rgba16Float`) image with generated mip levels draws with no
/// pipeline built in the frame once the warm-up has run, on its threads or in
/// `step_warmup`, and the frame counts the downsampler where it has not.
///
/// Red-check: find the pipeline in `GpuMipmapGenerator::encode` through
/// `PipelineSource::ahead` and the cold frame reports one; leave the later
/// downsamplers out of `PipelineWarmup::entries` and the others report one.
/// ```diff
/// src/resources/mipmap.rs
/// -            .get_or_init(|| kind.find(self.source.on_frame(device, &self.demanded)));
/// +            .get_or_init(|| kind.find(self.source.ahead(device)));
/// ```
/// ```diff
/// src/gpu_context/pipeline_warmup.rs
/// -                    rest.extend(MipmapPipeline::later(self.can_mipmap_wide).map(Entry::Mipmap));
/// ```
#[test]
fn a_wide_image_with_mipmaps_builds_no_pipeline_after_the_warm_up() {
    let scene = wide_mipmap_scene();
    let (mut warmed, slot, _mint) = context_and_slot();
    warmed.warm_every_key(FORMAT);
    assert_eq!(builds_of(&mut warmed, slot, &scene), 0);

    let (mut stepped, slot, _mint) = context_and_slot();
    stepped.refuse_warmup_threads();
    stepped.warmup = None;
    stepped.order([Order::Frames(FORMAT)]);
    while stepped.step_warmup(web_time::Duration::ZERO) {}
    assert_eq!(builds_of(&mut stepped, slot, &scene), 0);

    let (mut cold, slot, _mint) = context_and_slot();
    assert_eq!(
        builds_of(&mut cold, slot, &scene),
        2,
        "the image's pipeline and the downsampler"
    );
}

fn vulkan_cached_context(
    storage: &flui_platform::testing::MemoryStorage,
) -> Option<(GpuContext, String)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        apply_limit_buckets: false,
    }))
    .ok()?;
    let key = wgpu::util::pipeline_cache_key(&adapter.get_info())?;
    if !adapter.features().contains(wgpu::Features::PIPELINE_CACHE) {
        return None;
    }
    let mut context = pollster::block_on(GpuContext::on_adapter(
        instance,
        adapter,
        wgpu::Features::DUAL_SOURCE_BLENDING,
    ))
    .ok()?;
    #[expect(
        unsafe_code,
        reason = "the test writes only engine-produced envelopes or a single post-completion sentinel read without loading"
    )]
    // SAFETY: `storage` starts empty and is only passed to `load_pipeline_cache`
    // while empty or holding an engine-written envelope.
    pollster::block_on(unsafe {
        context.load_pipeline_cache(std::sync::Arc::new(storage.clone()))
    });
    Some((context, key))
}

/// Where no thread serves the queue, `step_warmup` saves the driver's cache
/// when the queue is built, and again only when something is ordered after
/// that: a new program, or one whose pipeline a frame has compiled into the
/// cache already. A device rebuild seeds the replacement device's cache from
/// the last save, so what that device saves loses nothing of it.
///
/// Red-check: save on every call of `PipelineWarmup::step` that finds nothing to build and an
/// idle call saves; start `PipelineStore::restart` cold and the rebuilt device's cache is not
/// seeded.
/// ```diff
/// src/gpu_context/pipeline_warmup.rs
/// -                Next::Wait | Next::End => break,
/// +                Next::Wait | Next::End => {
/// +                    shared.save();
/// +                    break;
/// +                }
/// ```
/// ```diff
/// src/pipelines/store.rs
///              kept_as,
/// -            retained,
/// +            None,
/// ```
#[test]
fn step_warmup_saves_the_pipeline_cache_once_an_order_and_a_rebuild_keeps_it() {
    use crate::pipelines::store::{PIPELINE_CACHE, decode};

    const SENTINEL: &[u8] = b"no save after this";
    let storage = flui_platform::testing::MemoryStorage::new();
    let Some((mut stepped, key)) = vulkan_cached_context(&storage) else {
        eprintln!("skipping: no Vulkan adapter with PIPELINE_CACHE");
        return;
    };
    let stored = |storage: &flui_platform::testing::MemoryStorage| {
        let envelope = storage
            .contents(&PIPELINE_CACHE)
            .expect("the warm-up saved the cache");
        decode(&key, &envelope)
            .expect("an envelope for this adapter")
            .expect("the cache's data")
            .len()
    };
    stepped.refuse_warmup_threads();
    let slot = SlotMint::default().mint().expect("a slot id");
    stepped
        .attach_offscreen(slot, (SIDE, SIDE), FORMAT)
        .expect("slot attaches");
    stepped.order([Order::Presentation(FORMAT)]);
    assert!(builds_of(&mut stepped, slot, &plain_scene()) > 0);
    assert!(stepped.step_warmup(web_time::Duration::ZERO));
    assert!(
        storage.contents(&PIPELINE_CACHE).is_none(),
        "neither a frame nor a slice before the end saves"
    );
    while stepped.step_warmup(web_time::Duration::ZERO) {}
    assert!(stored(&storage) > 0);

    storage.put(&PIPELINE_CACHE, SENTINEL);
    assert!(!stepped.step_warmup(web_time::Duration::from_secs(60)));
    assert_eq!(
        storage.contents(&PIPELINE_CACHE).as_deref(),
        Some(SENTINEL),
        "an idle call saves nothing"
    );

    let drawn = program();
    assert_eq!(builds_of(&mut stepped, slot, &program_scene(&drawn)), 1);
    for registered in [program(), drawn] {
        storage.put(&PIPELINE_CACHE, SENTINEL);
        stepped
            .register_fragment_program(ProgramDraws::new(registered))
            .expect("program compiles");
        assert!(!stepped.step_warmup(web_time::Duration::from_secs(60)));
        assert!(stored(&storage) > 0);
    }

    let storage = flui_platform::testing::MemoryStorage::new();
    let (mut context, _key) = vulkan_cached_context(&storage).expect("same Vulkan adapter");
    context.warm_every_key(FORMAT);
    let full = stored(&storage);
    let adapter = context.adapter.clone();
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: context.domain.device().features(),
        ..Default::default()
    }))
    .expect("rebuilt Vulkan device");
    assert!(context.install(adapter, device, queue).is_empty());
    assert_eq!(context.is_pipeline_cache_seeded(), Some(true));
    context.order([Order::Presentation(FORMAT)]);
    context.finish_warmup();
    let after = stored(&storage);
    assert!(after >= full, "{after} of {full} bytes");
}

/// A fragment program registered through `RasterSender::register_fragment_program`
/// ahead of a window slot's first frame is compiled off-frame and draws on
/// frame 1 of the window slot with `pipeline_builds == 0`.
///
/// Red-check: drop `Lifecycle::RegisterFragmentProgram` handling in
/// `RasterExecutor::step` and the window slot's first frame reports `1` build,
/// matching the unregistered control window below.
/// ```diff
/// src/executor.rs
/// -                        if let Err(error) = self.backend.register_fragment_program(draws) {
/// +                        if let Err(error) = Ok::<(), crate::error::Error>(()) {
/// ```
#[test]
fn window_slot_draws_executor_registered_fragment_program_on_first_frame_with_zero_builds() {
    use std::sync::Arc;

    use flui_foundation::{
        FrameEpoch, FrameStamp, PresentationAddress, PresentationId, UiRuntimeId,
        geometry::DeviceSize,
    };
    use flui_layer::SceneSnapshot;

    use crate::{
        executor::{
            FrameStatus, RasterCommand, RasterExecutor, SendOutcome, SlotChange, SlotConfig,
            SlotTarget,
        },
        surface::configuration::SurfaceOffer,
        testing::{FakeWindow, ScriptedAcquire, ScriptedConfigure},
    };

    let run_first_window_frame = |register_ahead: bool| -> u32 {
        let (mut context, factory) = super::tests::noop_context();
        context.faults.any_surface = true;
        let program = program();
        let scene = program_scene(&program);
        let (mut executor, sender) = RasterExecutor::new(
            context,
            std::rc::Rc::new(flui_foundation::SystemClock),
            || {},
            || {},
        );
        if register_ahead {
            assert_eq!(
                sender
                    .register_fragment_program(ProgramDraws::new(program))
                    .expect("registration accepted"),
                SendOutcome::Accepted
            );
        }
        let slot = sender.mint_slot().expect("slot id");
        let address = PresentationAddress {
            ui_runtime_id: UiRuntimeId::new(1),
            presentation_id: PresentationId::new(1),
        };
        let surface = factory
            .create(Arc::new(FakeWindow::new(1)))
            .expect("no-op surface");
        sender
            .send(RasterCommand::Attach {
                slot,
                address,
                target: SlotTarget::Window(surface),
                config: SlotConfig::new(),
            })
            .expect("window slot attach accepted");
        let _ = executor.step();

        {
            let (window, _) = executor
                .backend_mut()
                .window_slot(slot)
                .expect("attached window slot");
            let format = wgpu::TextureFormat::Bgra8Unorm;
            window.doubles.offered = Some(Arc::new(SurfaceOffer {
                capabilities: wgpu::SurfaceCapabilities {
                    formats: vec![format],
                    format_capabilities: vec![wgpu::SurfaceFormatCapabilities {
                        format,
                        color_spaces: wgpu::SurfaceColorSpaces::SRGB,
                    }],
                    present_modes: vec![wgpu::PresentMode::Fifo],
                    alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
                    usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
                },
                hdr: wgpu::DisplayHdrInfo::default(),
                working_renderable: true,
            }));
            window.doubles.configure_script = Some(ScriptedConfigure::refusing(&[]));
            window.doubles.acquire_answers = Some(ScriptedAcquire::Success.into());
        }
        executor.backend_mut().warm_slot(slot);
        executor.backend_mut().finish_warmup();

        let SendOutcome::Configured(generation) = sender
            .send(RasterCommand::Configure {
                slot,
                change: SlotChange::Size(DeviceSize::new(64, 64)),
            })
            .expect("window resize accepted")
        else {
            panic!("positive size configures the window slot");
        };
        sender
            .send(RasterCommand::Frame {
                slot,
                snapshot: SceneSnapshot::new(
                    FrameStamp::new(address, FrameEpoch::ZERO.next(), generation),
                    full(),
                    scene,
                ),
            })
            .expect("first window frame accepted");
        let _ = executor.step();

        let mut outcomes = Vec::new();
        assert_eq!(sender.drain_outcomes(slot, &mut outcomes), 1);
        assert_eq!(outcomes[0].status, FrameStatus::Presented);
        outcomes[0]
            .counters
            .expect("window frame reports raster counters")
            .pipeline_builds
    };

    assert_eq!(
        run_first_window_frame(true),
        0,
        "pre-registered fragment program draws on frame 1 of a window slot with 0 pipeline builds"
    );
    assert_eq!(
        run_first_window_frame(false),
        1,
        "unregistered control compiles the fragment program on frame 1"
    );
}
