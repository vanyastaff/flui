//! The engine's goldens: one frame of each render domain held against its
//! reference on the canonical adapter (ADR-0400 §6). Each test draws one
//! scene and holds one image, so a test that fails before its frame is held
//! blesses nothing.
//!
//! A paint claim is an assertion over the draw list or a readback oracle
//! first; a golden is the net under them, a change of any pixel these scenes
//! touch beyond the record's tolerance. The scenes are small and use only
//! the public API: `Canvas`, `SceneBuilder` and `HeadlessRenderer`.

use flui_foundation::{
    TextDirection,
    geometry::{Matrix4, Offset, Point, RRect, Radius, Rect},
};
use flui_layer::{BackdropFilterLayer, SceneBuilder};
use flui_painting::{
    Canvas, FontCollection, TextContext, TextPainter,
    paint::{BlendMode, Clip, ImageFilter, Paint, Path, Shader, TileMode},
    scene3d::{
        Camera3d, DirectionalLight3d, EnvironmentLight3d, Mesh3d, MeshInstance3d, PbrMaterial,
        Scene3d,
    },
    styling::Color,
    testing::{EVERY_BLEND_MODE, colrv1_gradient_font},
    typography::{TextSpan, TextStyle},
};

mod holder;

use holder::{hold, renderer_or_skip};

fn scene_of(picture: flui_painting::DisplayList) -> flui_layer::Scene {
    let mut builder = SceneBuilder::new();
    builder.add_picture(picture);
    builder.build()
}

/// Rounded cards drawn by the SDF shape path: a shadowed card with one
/// radius, a bordered card with four independent elliptical corners (one of
/// them square), and a card under a rotation with non-uniform scale, its
/// border and shadow transformed with it.
#[test]
fn sdf_cards() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 192.0, 128.0),
        &Paint::fill(Color::rgb(236, 239, 244)),
    );

    let shadowed = RRect::from_rect_circular(Rect::from_xywh(10.0, 14.0, 52.0, 72.0), 12.0);
    canvas.draw_shadow(&Path::from_rrect(shadowed), Color::BLACK, 6.0);
    canvas.draw_rrect(shadowed, &Paint::fill(Color::WHITE));

    let corners = RRect::from_rect_and_corners(
        Rect::from_xywh(72.0, 14.0, 52.0, 72.0),
        Radius::elliptical(20.0, 8.0),
        Radius::circular(0.0),
        Radius::elliptical(6.0, 24.0),
        Radius::circular(14.0),
    );
    canvas.draw_rrect(corners, &Paint::fill(Color::rgb(255, 214, 102)));
    canvas.draw_rrect(corners, &Paint::stroke(Color::rgb(176, 58, 46), 3.0));

    canvas.save();
    canvas.translate(160.0, 64.0);
    canvas.rotate(0.3);
    canvas.scale(1.0, 0.7);
    let turned = RRect::from_rect_circular(Rect::from_xywh(-22.0, -40.0, 44.0, 80.0), 10.0);
    canvas.draw_shadow(&Path::from_rrect(turned), Color::rgb(20, 40, 120), 4.0);
    canvas.draw_rrect(turned, &Paint::fill(Color::rgb(77, 171, 247)));
    canvas.draw_rrect(turned, &Paint::stroke(Color::rgb(24, 50, 130), 2.0));
    canvas.restore();

    hold(
        &renderer,
        "sdf_cards",
        (192, 128),
        &scene_of(canvas.finish()),
    );
}

/// Every blend mode in one grid, each cell its own layer: a translucent
/// horizontal gradient as the destination and a translucent disc of another
/// gradient as the source, over a checkerboard that shows the alpha the
/// mode leaves.
#[test]
fn blend_modes() {
    const CELL: f64 = 32.0;
    const COLUMNS: usize = 6;
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let rows = EVERY_BLEND_MODE.len().div_ceil(COLUMNS);
    #[expect(
        clippy::cast_precision_loss,
        reason = "a grid of at most a few dozen cells"
    )]
    let size = ((COLUMNS as f64) * CELL, (rows as f64) * CELL);
    let mut canvas = Canvas::new();
    let checker = [Color::rgb(250, 250, 250), Color::rgb(200, 200, 200)];
    for y in 0..rows * 4 {
        for x in 0..COLUMNS * 4 {
            #[expect(
                clippy::cast_precision_loss,
                reason = "checker squares number in the hundreds"
            )]
            let square = Rect::from_xywh(x as f64 * 8.0, y as f64 * 8.0, 8.0, 8.0);
            canvas.draw_rect(square, &Paint::fill(checker[(x + y) % 2]));
        }
    }
    for (index, &mode) in EVERY_BLEND_MODE.iter().enumerate() {
        #[expect(
            clippy::cast_precision_loss,
            reason = "a grid of at most a few dozen cells"
        )]
        let (left, top) = (
            (index % COLUMNS) as f64 * CELL,
            (index / COLUMNS) as f64 * CELL,
        );
        let cell = Rect::from_xywh(left, top, CELL, CELL);
        canvas.save_layer(Some(cell), &Paint::default());
        canvas.draw_rect(
            Rect::from_xywh(left + 2.0, top + 2.0, 20.0, 28.0),
            &Paint::default().with_shader(Shader::linear_gradient(
                Offset::new(left + 2.0, top),
                Offset::new(left + 22.0, top),
                vec![Color::rgba(0, 150, 136, 230), Color::rgba(255, 152, 0, 170)],
                None,
                TileMode::Clamp,
            )),
        );
        canvas.draw_circle(
            Point::new(left + 20.0, top + 18.0),
            11.0,
            &Paint::default()
                .with_shader(Shader::linear_gradient(
                    Offset::new(left, top + 8.0),
                    Offset::new(left, top + 30.0),
                    vec![Color::rgba(233, 30, 99, 200), Color::rgba(63, 81, 181, 140)],
                    None,
                    TileMode::Clamp,
                ))
                .with_blend_mode(mode),
        );
        canvas.restore();
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the grid's sides are whole pixels below 256"
    )]
    let pixels = (size.0 as u32, size.1 as u32);
    hold(&renderer, "blend_modes", pixels, &scene_of(canvas.finish()));
}

/// A frosted panel: a backdrop filter whose blur is wide enough for the
/// Dual Kawase pyramid (sigma 13, three levels), clipped to a rounded rect,
/// over diagonal bars, with a translucent white fill drawn over the blur.
#[test]
fn backdrop_blur() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let mut background = Canvas::new();
    background.draw_rect(
        Rect::from_xywh(0.0, 0.0, 128.0, 128.0),
        &Paint::fill(Color::rgb(30, 30, 46)),
    );
    let bars = [
        Color::rgb(243, 139, 168),
        Color::rgb(166, 227, 161),
        Color::rgb(137, 180, 250),
        Color::rgb(249, 226, 175),
    ];
    background.save();
    background.rotate(-0.5);
    for (index, color) in (0..10).zip(bars.iter().cycle()) {
        let x = f64::from(index) * 44.0 - 120.0;
        background.draw_rect(Rect::from_xywh(x, -60.0, 22.0, 300.0), &Paint::fill(*color));
    }
    background.restore();

    let panel = Rect::from_xywh(24.0, 32.0, 80.0, 64.0);
    let mut glass = Canvas::new();
    glass.draw_rect(panel, &Paint::fill(Color::rgba(255, 255, 255, 56)));

    let mut builder = SceneBuilder::new();
    builder.add_picture(background.finish());
    builder.push_clip_rrect(RRect::from_rect_circular(panel, 14.0), Clip::AntiAlias);
    builder.push(BackdropFilterLayer::new(
        ImageFilter::blur(13.0),
        BlendMode::SrcOver,
        panel,
    ));
    builder.add_picture(glass.finish());
    builder.pop();
    builder.pop();
    hold(&renderer, "backdrop_blur", (128, 128), &builder.build());
}

fn laid_out(fonts: &FontCollection, text: &str, style: TextStyle) -> TextPainter {
    let mut painter = TextPainter::new()
        .with_text(TextSpan::new(text).with_style(style))
        .with_text_direction(TextDirection::Ltr);
    painter
        .layout(&mut TextContext::new(fonts), 0.0, f64::INFINITY)
        .expect("the fixture's layout inputs are valid");
    painter
}

/// Large text under a rotation and a non-uniform scale, which the engine
/// draws from multi-channel distance fields, beside the same font at a small
/// size drawn from its coverage atlas. The face is the bundled Roboto, so no
/// host font reaches the frame.
#[test]
fn text_msdf() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let fonts = FontCollection::new();
    let style = |size| {
        TextStyle::new()
            .with_font_size(size)
            .with_color(Color::rgb(20, 20, 30))
    };
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 256.0, 128.0),
        &Paint::fill(Color::WHITE),
    );
    laid_out(&fonts, "Golden 0123", style(14.0)).paint(&mut canvas, Offset::new(8.0, 6.0));
    canvas.save();
    canvas.translate(20.0, 34.0);
    canvas.rotate(0.2);
    canvas.scale(2.2, 1.8);
    laid_out(&fonts, "AVW", style(28.0)).paint(&mut canvas, Offset::ZERO);
    canvas.restore();
    hold(
        &renderer,
        "text_msdf",
        (256, 128),
        &scene_of(canvas.finish()),
    );
}

/// A `COLRv1` glyph whose paint is a linear gradient, from the generated
/// font of `flui_painting::testing`, at two sizes.
#[test]
fn text_colrv1() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let fonts = FontCollection::new();
    fonts
        .register_font(colrv1_gradient_font())
        .expect("the generated COLRv1 font registers");
    let style = |size| {
        TextStyle::new()
            .with_font_size(size)
            .with_color(Color::BLACK)
            .with_font_family("ColrTest")
    };
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 160.0, 96.0),
        &Paint::fill(Color::rgb(245, 245, 245)),
    );
    laid_out(&fonts, "A", style(72.0)).paint(&mut canvas, Offset::new(8.0, 4.0));
    laid_out(&fonts, "A A", style(28.0)).paint(&mut canvas, Offset::new(92.0, 40.0));
    hold(
        &renderer,
        "text_colrv1",
        (160, 96),
        &scene_of(canvas.finish()),
    );
}

/// A lit PBR scene: a metallic sphere and a rough ground under a sun that
/// casts shadows and a hemisphere light, with a translucent blue cube in
/// front that composites through weighted blended order-independent
/// transparency, at 4x MSAA.
#[test]
fn scene3d_pbr_wboit() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let mut glass = PbrMaterial::from_color(Color::rgb(40, 110, 255), 0.3).alpha_blend(true);
    glass.base_color[3] = 0.45;
    let scene = Scene3d::new(Camera3d::perspective(
        [0.0, 1.3, 3.4],
        [0.0, 0.1, 0.0],
        45.0_f64.to_radians(),
    ))
    .with_lights(vec![
        DirectionalLight3d::new([-0.35, -0.85, -0.4], [1.0, 0.98, 0.94], 3.5).shadows(true),
    ])
    .with_environment(EnvironmentLight3d::new(
        [0.55, 0.65, 0.85],
        [0.25, 0.2, 0.15],
        0.6,
    ))
    .with_msaa_samples(4)
    .with_clear_color(Color::rgb(18, 22, 30))
    .with_instance(MeshInstance3d::new(
        Mesh3d::quad(4.0, 4.0),
        PbrMaterial::from_color(Color::rgb(210, 210, 215), 0.9),
        Matrix4::translation(0.0, -0.75, 0.0) * Matrix4::rotation_x((-90.0_f64).to_radians()),
    ))
    .with_instance(MeshInstance3d::new(
        Mesh3d::uv_sphere(0.75, 32, 24),
        PbrMaterial::from_color(Color::rgb(245, 195, 70), 0.3).metallic(0.85),
        Matrix4::translation(-0.3, 0.0, -0.2),
    ))
    .with_instance(MeshInstance3d::new(
        Mesh3d::cube(0.7),
        glass,
        Matrix4::translation(0.45, -0.3, 0.6) * Matrix4::rotation_y(0.5),
    ));
    let mut canvas = Canvas::new();
    canvas.draw_scene3d(Rect::from_xywh(0.0, 0.0, 160.0, 120.0), scene);
    hold(
        &renderer,
        "scene3d_pbr_wboit",
        (160, 120),
        &scene_of(canvas.finish()),
    );
}
