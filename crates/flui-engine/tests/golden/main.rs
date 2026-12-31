//! The engine's goldens: one frame of each render domain held against its
//! reference on the canonical adapter (ADR-0400 §6). Each test draws one
//! scene and holds one image, so a test that fails before its frame is held
//! blesses nothing.
//!
//! A paint claim is an assertion over the draw list or a readback oracle
//! first; a golden is the net under them, a change of any pixel these scenes
//! touch beyond the record's tolerance. The scenes are small and use only
//! the public API: `Canvas`, `SceneBuilder` and `HeadlessRenderer`.

use std::{collections::BTreeSet, sync::Arc};

use flui_foundation::{
    RenderId, SurfaceGeneration, TextDirection,
    geometry::{Matrix4, Offset, Point, RRect, RSuperellipse, Radius, Rect, Size},
};
use flui_layer::{
    AnnotatedRegionLayer, BackdropFilterLayer, BoundaryContent, Chunk, FollowerLayer, Layer,
    LayerLink, LeaderLayer, Placement, Scene, SceneBuilder, SceneOp, SceneOwner, ShaderMaskLayer,
    SurfaceKey, TransformLayer,
};
use flui_painting::{
    BlurSigma, BoxShadowSide, Canvas, DrawOp, FontCollection, TextContext, TextPainter,
    paint::{
        BlendMode, BlurStyle, Clip, ColorFilter, ColorMatrix, FilterLength, Image, ImageFilter,
        ImageRepeat, MaskFilter, Paint, Path, PointMode, Shader, StrokeCap, StrokeJoin, TileMode,
    },
    scene3d::{
        AlphaMode, Camera3d, DirectionalLight3d, EnvironmentLight3d, Mesh3d, MeshInstance3d,
        PbrMaterial, Scene3d,
    },
    styling::{Color, ColorRamp, GradientAlpha, GradientColorSpace, Shadow},
    testing::{EVERY_BLEND_MODE, colrv1_gradient_font},
    typography::{TextSpan, TextStyle},
};

mod breaks;
mod holder;
mod matrix;

use holder::{hold, hold_rgba, renderer_or_skip};

/// `ramp` blended in the encoded sRGB channels with straight alpha.
fn encoded(ramp: impl Into<ColorRamp>) -> ColorRamp {
    ramp.into()
        .in_color_space(GradientColorSpace::Srgb)
        .in_alpha(GradientAlpha::Straight)
}

fn scene_of(picture: flui_painting::DisplayList) -> Scene {
    let mut builder = SceneBuilder::new();
    builder.add_picture(picture);
    builder.build()
}

fn sdf_cards_scene() -> Scene {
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

    scene_of(canvas.finish())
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
    hold(&renderer, "sdf_cards", (192, 128), &sdf_cards_scene());
}

fn blend_modes_scene() -> (Scene, (u32, u32)) {
    const CELL: f64 = 32.0;
    const COLUMNS: usize = 6;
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
                encoded([Color::rgba(0, 150, 136, 230), Color::rgba(255, 152, 0, 170)]),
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
                    encoded([Color::rgba(233, 30, 99, 200), Color::rgba(63, 81, 181, 140)]),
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
    (scene_of(canvas.finish()), pixels)
}

/// Every blend mode in one grid, each cell its own layer: a translucent
/// horizontal gradient as the destination and a translucent disc of another
/// gradient as the source, over a checkerboard that shows the alpha the
/// mode leaves.
#[test]
fn blend_modes() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let (scene, pixels) = blend_modes_scene();
    hold(&renderer, "blend_modes", pixels, &scene);
}

fn backdrop_blur_scene() -> Scene {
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
        ImageFilter::blur(FilterLength::new(13.0)),
        BlendMode::SrcOver,
        panel,
    ));
    builder.add_picture(glass.finish());
    builder.pop();
    builder.pop();
    builder.build()
}

/// A frosted panel: a backdrop blur that halves its input twice (sigma 13),
/// clipped to a rounded rect, over diagonal bars, with a translucent white
/// fill drawn over the blur.
#[test]
fn backdrop_blur() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    hold(
        &renderer,
        "backdrop_blur",
        (128, 128),
        &backdrop_blur_scene(),
    );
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

fn text_msdf_scene() -> Scene {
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
    scene_of(canvas.finish())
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
    hold(&renderer, "text_msdf", (256, 128), &text_msdf_scene());
}

fn text_colrv1_scene() -> Scene {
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
    scene_of(canvas.finish())
}

/// A `COLRv1` glyph whose paint is a linear gradient, from the generated
/// font of `flui_painting::testing`, at two sizes.
#[test]
fn text_colrv1() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    hold(&renderer, "text_colrv1", (160, 96), &text_colrv1_scene());
}

fn scene3d_pbr_wboit_scene() -> Scene {
    let mut glass =
        PbrMaterial::from_color(Color::rgb(40, 110, 255), 0.3).alpha_mode(AlphaMode::Blend);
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
    scene_of(canvas.finish())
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
    hold(
        &renderer,
        "scene3d_pbr_wboit",
        (160, 120),
        &scene3d_pbr_wboit_scene(),
    );
}

/// Deterministic square RGBA8 sprite of `SIDE` pixels with a colored border and four quadrants.
fn test_sprite_image<const SIDE: usize>() -> Image {
    let mut data = vec![0_u8; SIDE * SIDE * 4];
    let (inside, middle) = (3..SIDE - 3, SIDE / 2);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let idx = (y * SIDE + x) * 4;
            let border = !inside.contains(&x) || !inside.contains(&y);
            let rgba = if border {
                [46, 52, 64, 255]
            } else if x < middle && y < middle {
                [235, 92, 92, 255]
            } else if x >= middle && y < middle {
                [106, 196, 120, 255]
            } else if x < middle {
                [94, 152, 232, 255]
            } else {
                [242, 201, 76, 255]
            };
            data[idx..idx + 4].copy_from_slice(&rgba);
        }
    }
    let side = SIDE as u32;
    Image::from_rgba8(side, side, data)
}

fn images_and_filters_scene() -> Scene {
    let img = test_sprite_image::<16>();
    let mut base = Canvas::new();
    base.draw_rect(
        Rect::from_xywh(0.0, 0.0, 256.0, 160.0),
        &Paint::fill(Color::rgb(240, 242, 246)),
    );

    // Row 1: draw_image, draw_image_region (clipped by ClipRect), draw_image_repeat,
    // draw_image_nine_slice, draw_image_filtered (clipped by ClipRRect), draw_atlas.
    base.draw_image(img.clone(), Rect::from_xywh(8.0, 8.0, 32.0, 32.0), None);

    base.save();
    base.clip_rect(Rect::from_xywh(48.0, 8.0, 32.0, 32.0));
    base.draw_image_region(
        img.clone(),
        Rect::from_xywh(2.0, 2.0, 12.0, 12.0),
        Rect::from_xywh(48.0, 8.0, 32.0, 32.0),
        None,
    );
    base.restore();

    base.draw_image_repeat(
        img.clone(),
        Rect::from_xywh(88.0, 8.0, 48.0, 32.0),
        ImageRepeat::Repeat,
        None,
    );

    base.draw_image_nine_slice(
        img.clone(),
        Rect::from_xywh(3.0, 3.0, 10.0, 10.0),
        Rect::from_xywh(144.0, 8.0, 48.0, 32.0),
        None,
    );

    base.save();
    base.clip_rrect(RRect::from_rect_circular(
        Rect::from_xywh(200.0, 8.0, 48.0, 32.0),
        8.0,
    ));
    base.draw_image_filtered(
        img.clone(),
        Rect::from_xywh(200.0, 8.0, 48.0, 32.0),
        ColorFilter::sepia(),
        None,
    );
    base.restore();

    // Sprite atlas with two rotated/tinted sprites.
    base.draw_atlas(
        img,
        vec![
            Rect::from_xywh(0.0, 0.0, 8.0, 8.0),
            Rect::from_xywh(8.0, 8.0, 8.0, 8.0),
        ],
        vec![
            Matrix4::translation(12.0, 52.0, 0.0) * Matrix4::scaling(3.0, 3.0, 1.0),
            Matrix4::translation(46.0, 52.0, 0.0) * Matrix4::scaling(3.0, 3.0, 1.0),
        ],
        Some(vec![Color::rgb(255, 220, 220), Color::rgb(200, 240, 255)]),
        BlendMode::Modulate,
        None,
    );

    // Row 2: ImageFilterLayer variants (dilate, erode, matrix, compose).
    let cross_picture = |x: f64, y: f64, color: Color| {
        let mut c = Canvas::new();
        c.draw_rect(
            Rect::from_xywh(x + 12.0, y + 4.0, 8.0, 32.0),
            &Paint::fill(color),
        );
        c.draw_rect(
            Rect::from_xywh(x + 4.0, y + 12.0, 24.0, 8.0),
            &Paint::fill(color),
        );
        c.finish()
    };

    let mut builder = SceneBuilder::new();
    builder.add_picture(base.finish());

    builder.push_clip_rect(Rect::from_xywh(8.0, 96.0, 240.0, 56.0), Clip::HardEdge);

    builder.push_image_filter(ImageFilter::dilate(FilterLength::new(2.0)));
    builder.add_picture(cross_picture(16.0, 104.0, Color::rgb(220, 60, 60)));
    builder.pop();

    builder.push_image_filter(ImageFilter::erode(FilterLength::new(1.5)));
    builder.add_picture(cross_picture(72.0, 104.0, Color::rgb(40, 140, 220)));
    builder.pop();

    builder.push_image_filter(ImageFilter::matrix(ColorMatrix::sepia()));
    builder.add_picture(cross_picture(128.0, 104.0, Color::rgb(60, 180, 90)));
    builder.pop();

    builder.push_image_filter(ImageFilter::Compose(vec![
        ImageFilter::blur(FilterLength::new(2.0)),
        ImageFilter::matrix(ColorMatrix::invert()),
    ]));
    builder.add_picture(cross_picture(184.0, 104.0, Color::rgb(230, 140, 30)));
    builder.pop();

    builder.pop();
    builder.build()
}

/// Image draw commands (`Image`, `ImageRegion`, `ImageRepeat`, `ImageNineSlice`,
/// `ImageFiltered`, `Atlas`) and non-blur `ImageFilterLayer` variants
/// (`Dilate`, `Erode`, `Matrix`, `Compose`).
#[test]
fn images_and_filters() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    hold(
        &renderer,
        "images_and_filters",
        (256, 160),
        &images_and_filters_scene(),
    );
}

fn color_filters_and_shader_masks_scene() -> Scene {
    let mut bg = Canvas::new();
    bg.draw_rect(
        Rect::from_xywh(0.0, 0.0, 256.0, 128.0),
        &Paint::fill(Color::rgb(245, 245, 248)),
    );

    let swatch = |x: f64, y: f64| {
        let mut c = Canvas::new();
        c.draw_rect(
            Rect::from_xywh(x, y, 48.0, 40.0),
            &Paint::fill(Color::rgb(230, 70, 70)),
        );
        c.draw_circle(
            Point::new(x + 32.0, y + 24.0),
            14.0,
            &Paint::fill(Color::rgb(60, 140, 235)),
        );
        c.finish()
    };

    let link = LayerLink::new();
    let mut builder = SceneBuilder::new();
    builder.add_picture(bg.finish());

    // AnnotatedRegion + Offset + ColorFilterLayer (sepia, invert).
    builder.push(AnnotatedRegionLayer::new(
        Rect::from_xywh(0.0, 0.0, 256.0, 128.0),
        Arc::new("golden-region"),
    ));

    builder.push_offset(Offset::new(8.0, 12.0));
    builder.push_color_filter(ColorFilter::sepia());
    builder.add_picture(swatch(0.0, 0.0));
    builder.pop();
    builder.pop();

    builder.push_offset(Offset::new(68.0, 12.0));
    builder.push_color_filter(ColorFilter::invert());
    builder.add_picture(swatch(0.0, 0.0));
    builder.pop();
    builder.pop();

    // ShaderMaskLayer fading a colorful strip from opaque to transparent.
    let mask_rect = Rect::from_xywh(128.0, 12.0, 116.0, 40.0);
    builder.push(ShaderMaskLayer::new(
        Shader::linear_gradient(
            Offset::new(128.0, 12.0),
            Offset::new(244.0, 12.0),
            encoded([Color::WHITE, Color::TRANSPARENT]),
            TileMode::Clamp,
        ),
        BlendMode::DstIn,
        mask_rect,
    ));
    let mut masked = Canvas::new();
    masked.draw_rect(
        mask_rect,
        &Paint::default().with_shader(Shader::linear_gradient(
            Offset::new(128.0, 12.0),
            Offset::new(244.0, 52.0),
            encoded([Color::rgb(255, 80, 120), Color::rgb(60, 180, 255)]),
            TileMode::Clamp,
        )),
    );
    builder.add_picture(masked.finish());
    builder.pop();

    // TransformLayer + OpacityLayer.
    builder.push_transform(TransformLayer::at_rest(
        Matrix4::translation(28.0, 74.0, 0.0) * Matrix4::rotation_z(0.15),
    ));
    builder.push_opacity(0.65);
    builder.add_picture(swatch(0.0, 0.0));
    builder.pop();
    builder.pop();

    // LeaderLayer + FollowerLayer positioning a badge relative to the leader.
    builder.push(LeaderLayer::with_offset(
        link,
        Size::new(64.0, 32.0),
        Offset::new(112.0, 76.0),
    ));
    let mut leader_pic = Canvas::new();
    leader_pic.draw_rrect(
        RRect::from_rect_circular(Rect::from_xywh(0.0, 0.0, 64.0, 32.0), 6.0),
        &Paint::fill(Color::rgb(45, 55, 72)),
    );
    builder.add_picture(leader_pic.finish());
    builder.pop();

    builder.push(FollowerLayer::new(link).with_target_offset(Offset::new(56.0, -6.0)));
    let mut badge = Canvas::new();
    badge.draw_circle(
        Point::new(8.0, 8.0),
        8.0,
        &Paint::fill(Color::rgb(235, 64, 52)),
    );
    builder.add_picture(badge.finish());
    builder.pop();

    builder.pop();
    builder.build()
}

/// Color filters (`ColorFilterLayer`), shader masks (`ShaderMaskLayer`),
/// `OffsetLayer`, `TransformLayer`, `OpacityLayer`, `LeaderLayer`/`FollowerLayer`,
/// and `AnnotatedRegionLayer`.
#[test]
fn color_filters_and_shader_masks() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    hold(
        &renderer,
        "color_filters_and_shader_masks",
        (256, 128),
        &color_filters_and_shader_masks_scene(),
    );
}

fn paths_strokes_and_dashes_scene() -> Scene {
    let fonts = FontCollection::new();
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 256.0, 160.0),
        &Paint::fill(Color::rgb(248, 249, 252)),
    );

    // Sharp zigzag path stroked with miter limit vs bevel, plus dashed stroke.
    let mut zig = Path::new();
    zig.move_to(Point::new(10.0, 44.0));
    zig.line_to(Point::new(26.0, 12.0));
    zig.line_to(Point::new(42.0, 44.0));
    zig.line_to(Point::new(58.0, 12.0));
    canvas.draw_path(
        &zig,
        &Paint::stroke(Color::rgb(35, 85, 190), 4.0)
            .with_stroke_cap(StrokeCap::Square)
            .with_stroke_join(StrokeJoin::Miter)
            .with_stroke_miter_limit(10.0),
    );

    let mut dash_path = Path::new();
    dash_path.move_to(Point::new(72.0, 16.0));
    dash_path.cubic_to(
        Point::new(98.0, 4.0),
        Point::new(112.0, 52.0),
        Point::new(140.0, 28.0),
    );
    canvas.draw_path(
        &dash_path,
        &Paint::stroke(Color::rgb(190, 50, 90), 3.0)
            .with_stroke_cap(StrokeCap::Round)
            .with_dash(vec![8.0, 5.0], 0.0),
    );

    // Line, Oval, Arc, DRRect, RSuperellipse, BoxShadow, Points.
    canvas.draw_line(
        Point::new(152.0, 12.0),
        Point::new(192.0, 42.0),
        &Paint::stroke(Color::rgb(40, 130, 80), 3.0),
    );
    canvas.draw_oval(
        Rect::from_xywh(200.0, 10.0, 46.0, 30.0),
        &Paint::fill(Color::rgb(240, 175, 50)),
    );
    canvas.draw_arc(
        Rect::from_xywh(10.0, 54.0, 40.0, 40.0),
        0.3,
        4.2,
        true,
        &Paint::fill(Color::rgb(120, 80, 210)),
    );
    let outer = RRect::from_rect_circular(Rect::from_xywh(58.0, 56.0, 44.0, 36.0), 10.0);
    canvas.draw_drrect(
        outer,
        outer.inflate(-6.0),
        &Paint::fill(Color::rgb(50, 160, 170)),
    );
    let squircle =
        RSuperellipse::from_rect_circular(Rect::from_xywh(110.0, 56.0, 44.0, 36.0), 12.0);
    canvas.draw_rsuperellipse(squircle, &Paint::fill(Color::rgb(235, 110, 60)));

    let inset_box = RRect::from_rect_circular(Rect::from_xywh(162.0, 56.0, 44.0, 36.0), 8.0);
    canvas.draw_rrect(inset_box, &Paint::fill(Color::WHITE));
    canvas.draw_box_shadow(
        inset_box,
        BoxShadowSide::inset(0.0),
        Offset::new(2.0, 2.0),
        BlurSigma::try_new(3.0).expect("finite positive sigma"),
        Color::rgba(0, 0, 0, 120),
    );

    // Filled square points (`PointMode::Points` with `PaintStyle::Fill`).
    canvas.draw_points_with_mode(
        PointMode::Points,
        vec![
            Point::new(220.0, 64.0),
            Point::new(234.0, 74.0),
            Point::new(244.0, 84.0),
        ],
        &Paint::fill(Color::rgb(30, 30, 40)).with_stroke_width(6.0),
    );

    // Four MaskFilter::blur styles (Normal, Solid, Outer, Inner) along bottom row.
    for (idx, style) in [
        BlurStyle::Normal,
        BlurStyle::Solid,
        BlurStyle::Outer,
        BlurStyle::Inner,
    ]
    .into_iter()
    .enumerate()
    {
        let x = 14.0 + (idx as f64) * 44.0;
        let rrect = RRect::from_rect_circular(Rect::from_xywh(x, 108.0, 30.0, 30.0), 6.0);
        canvas.draw_rrect(
            rrect,
            &Paint::fill(Color::rgb(70, 110, 230))
                .with_mask_filter(MaskFilter::blur(style, 4.0).expect("finite positive sigma")),
        );
    }

    // Paragraph with drop shadow (`ParagraphShadow`), clipped by canvas ClipPath & ClipRSuperellipse.
    canvas.save();
    let mut clip_tri = Path::new();
    clip_tri.move_to(Point::new(192.0, 102.0));
    clip_tri.line_to(Point::new(252.0, 102.0));
    clip_tri.line_to(Point::new(252.0, 152.0));
    clip_tri.line_to(Point::new(192.0, 152.0));
    clip_tri.close();
    canvas.clip_path(&clip_tri);
    canvas.clip_rsuperellipse(RSuperellipse::from_rect_circular(
        Rect::from_xywh(194.0, 104.0, 56.0, 44.0),
        8.0,
    ));
    let shadow_style = TextStyle::new()
        .with_font_size(18.0)
        .with_color(Color::rgb(25, 25, 35))
        .with_shadow(Shadow::new(
            Color::rgba(0, 0, 0, 140),
            Offset::new(2.0, 2.0),
            2.0,
        ));
    laid_out(&fonts, "Hi", shadow_style).paint(&mut canvas, Offset::new(204.0, 114.0));
    canvas.restore();

    // Wrap inside ClipPathLayer and ClipSuperellipseLayer to cover both layer variants.
    let mut outer_clip = Path::new();
    outer_clip.add_rect(Rect::from_xywh(2.0, 2.0, 252.0, 156.0));
    let mut builder = SceneBuilder::new();
    builder.push_clip_path(outer_clip, Clip::AntiAlias);
    builder.push_clip_superellipse(
        RSuperellipse::from_rect_circular(Rect::from_xywh(4.0, 4.0, 248.0, 152.0), 10.0),
        Clip::AntiAlias,
    );
    builder.add_picture(canvas.finish());
    builder.pop();
    builder.pop();
    builder.build()
}

/// Stroked paths (miter limit, caps, joins, dashes), `MaskFilter::blur` in all
/// four styles, `Line`, `Oval`, `Arc`, `DRRect`, `RSuperellipse`, `BoxShadow`,
/// `Points`, `ParagraphShadow`, and path/superellipse clips.
#[test]
fn paths_strokes_and_dashes() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    hold(
        &renderer,
        "paths_strokes_and_dashes",
        (256, 160),
        &paths_strokes_and_dashes_scene(),
    );
}

fn oklab_gradients_scene() -> Scene {
    let mut canvas = Canvas::new();
    canvas.draw_color(Color::rgb(24, 26, 34), BlendMode::SrcOver);

    // Top-left: sRGB vs Oklab linear gradient (blue -> yellow).
    let srgb_linear = Shader::linear_gradient(
        Offset::new(8.0, 8.0),
        Offset::new(168.0, 8.0),
        encoded([Color::rgb(30, 80, 255), Color::rgb(255, 225, 30)]),
        TileMode::Clamp,
    );
    let oklab_linear = Shader::linear_gradient(
        Offset::new(8.0, 8.0),
        Offset::new(168.0, 8.0),
        [Color::rgb(30, 80, 255), Color::rgb(255, 225, 30)],
        TileMode::Clamp,
    );
    canvas.draw_rect(
        Rect::from_xywh(8.0, 8.0, 160.0, 24.0),
        &Paint::default().with_shader(srgb_linear),
    );
    canvas.save();
    canvas.clip_rect(Rect::from_xywh(8.0, 38.0, 160.0, 24.0));
    canvas.draw_paint(&Paint::default().with_shader(oklab_linear));
    canvas.restore();

    // Bottom-left: Oklab radial & sweep gradients.
    let oklab_radial = Shader::radial_gradient(
        Offset::new(48.0, 96.0),
        34.0,
        [Color::rgb(255, 60, 120), Color::rgb(40, 220, 230)],
        TileMode::Clamp,
        None,
        None,
    );
    canvas.draw_circle(
        Point::new(48.0, 96.0),
        28.0,
        &Paint::default().with_shader(oklab_radial),
    );

    let oklab_sweep = Shader::sweep_gradient(
        Offset::new(124.0, 96.0),
        [
            Color::rgb(255, 70, 70),
            Color::rgb(70, 220, 90),
            Color::rgb(70, 110, 255),
            Color::rgb(255, 70, 70),
        ],
        TileMode::Clamp,
        0.0,
        std::f64::consts::TAU,
    );
    canvas.draw_circle(
        Point::new(124.0, 96.0),
        28.0,
        &Paint::default().with_shader(oklab_sweep),
    );

    // Right: colored vertex mesh (`DrawOp::Vertices`).
    canvas.draw_vertices(
        flui_painting::VertexMesh::new(
            flui_painting::paint::VertexMode::Triangles,
            vec![
                Point::new(212.0, 18.0),
                Point::new(178.0, 112.0),
                Point::new(246.0, 112.0),
            ],
            Some(vec![
                Color::rgb(255, 60, 80),
                Color::rgb(60, 220, 120),
                Color::rgb(60, 130, 255),
            ]),
            None,
            vec![0, 1, 2],
        ),
        flui_painting::paint::VertexBlendMode::Modulate,
        &Paint::fill(Color::WHITE),
    );

    scene_of(canvas.finish())
}

/// Linear, radial and sweep gradients in `GradientColorSpace::Oklab` beside
/// sRGB, `draw_color`, `draw_paint`, and a vertex-colored mesh (`Vertices`).
#[test]
fn oklab_gradients() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    hold(
        &renderer,
        "oklab_gradients",
        (256, 128),
        &oklab_gradients_scene(),
    );
}

fn damaged_partial_repaint_frames() -> (Scene, Scene) {
    const SIDE: u32 = 128;
    let mut owner = SceneOwner::new();
    let surface = SurfaceKey::new((SIDE, SIDE), SurfaceGeneration::ZERO);

    let make_chunk = |owner_id: usize, writer: &mut flui_layer::SceneWriter<'_>, color: Color| {
        let mut c = Canvas::new();
        c.draw_rrect(
            RRect::from_rect_circular(Rect::from_xywh(0.0, 0.0, 48.0, 48.0), 8.0),
            &Paint::fill(color),
        );
        Arc::new(Chunk::new(
            RenderId::new(owner_id),
            0,
            writer.next_content_version().expect("a content version"),
            c.finish(),
        ))
    };

    let (root, tiles) = {
        let mut writer = owner.writer();
        let root = writer.current().root();
        let tiles: [_; 4] = std::array::from_fn(|_| writer.mint_node());
        let specs = [
            (Offset::new(8.0, 8.0), Color::rgb(230, 80, 80)),
            (Offset::new(72.0, 8.0), Color::rgb(80, 180, 100)),
            (Offset::new(8.0, 72.0), Color::rgb(80, 130, 230)),
            (Offset::new(72.0, 72.0), Color::rgb(235, 190, 60)),
        ];
        let mut root_content = BoundaryContent::builder();
        for (i, (&node, (pos, color))) in tiles.iter().zip(specs).enumerate() {
            let mut tile = BoundaryContent::builder();
            tile.chunk(make_chunk(10 + i, &mut writer, color));
            writer.push(SceneOp::Publish {
                node,
                content: Arc::new(tile.finish()),
            });
            writer.push(SceneOp::Place {
                node,
                placement: Placement::try_new(pos).expect("finite tile offset"),
            });
            root_content.slot(node);
        }
        writer.push(SceneOp::Publish {
            node: root,
            content: Arc::new(root_content.finish()),
        });
        (root, tiles)
    };
    let _ = root;
    owner.apply(surface).expect("frame 1 applies");
    let frame1 = Scene::from_version(owner.current().clone());

    // Patch only tile 1 (top-right): recolor it and add a white inner dot.
    {
        let mut writer = owner.writer();
        let mut c = Canvas::new();
        c.draw_rrect(
            RRect::from_rect_circular(Rect::from_xywh(0.0, 0.0, 48.0, 48.0), 8.0),
            &Paint::fill(Color::rgb(155, 85, 225)),
        );
        c.draw_circle(Point::new(24.0, 24.0), 10.0, &Paint::fill(Color::WHITE));
        let mut tile = BoundaryContent::builder();
        tile.chunk(Arc::new(Chunk::new(
            RenderId::new(11),
            0,
            writer.next_content_version().expect("a content version"),
            c.finish(),
        )));
        writer.push(SceneOp::Publish {
            node: tiles[1],
            content: Arc::new(tile.finish()),
        });
    }
    owner.apply(surface).expect("frame 2 patch applies");
    let frame2 = Scene::from_version(owner.current().clone());
    (frame1, frame2)
}

/// A two-frame retained scene where the second frame patches one boundary and
/// repaints only its damaged footprint.
#[test]
fn damaged_partial_repaint() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let (frame1, frame2) = damaged_partial_repaint_frames();
    renderer
        .render_scene(&frame1, (128, 128))
        .expect("initial retained frame renders");
    hold(&renderer, "damaged_partial_repaint", (128, 128), &frame2);
}

fn pixel_at(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * width + x) * 4) as usize;
    [rgba[idx], rgba[idx + 1], rgba[idx + 2], rgba[idx + 3]]
}

fn damage_overlay_frames() -> (Scene, Scene, flui_layer::DamageRegion) {
    const SIDE: u32 = 64;
    let mut owner = SceneOwner::new();
    let surface = SurfaceKey::new((SIDE, SIDE), SurfaceGeneration::ZERO);

    let make_rect_chunk = |owner_id: usize,
                           writer: &mut flui_layer::SceneWriter<'_>,
                           rect: Rect<f64>,
                           color: Color| {
        let mut c = Canvas::new();
        c.draw_rect(rect, &Paint::fill(color));
        Arc::new(Chunk::new(
            RenderId::new(owner_id),
            0,
            writer.next_content_version().expect("a content version"),
            c.finish(),
        ))
    };

    let tiles = {
        let mut writer = owner.writer();
        let root = writer.current().root();
        let tiles: [_; 4] = std::array::from_fn(|_| writer.mint_node());
        let specs = [
            (Offset::new(8.0, 8.0), Color::rgb(225, 78, 78)),
            (Offset::new(36.0, 8.0), Color::rgb(78, 180, 99)),
            (Offset::new(8.0, 36.0), Color::rgb(78, 129, 225)),
            (Offset::new(36.0, 36.0), Color::rgb(234, 189, 60)),
        ];
        let mut root_content = BoundaryContent::builder();
        root_content.chunk(make_rect_chunk(
            1,
            &mut writer,
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            Color::rgb(24, 30, 36),
        ));
        for (i, (&node, (pos, color))) in tiles.iter().zip(specs).enumerate() {
            let mut tile = BoundaryContent::builder();
            tile.chunk(make_rect_chunk(
                10 + i,
                &mut writer,
                Rect::from_xywh(0.0, 0.0, 20.0, 20.0),
                color,
            ));
            writer.push(SceneOp::Publish {
                node,
                content: Arc::new(tile.finish()),
            });
            writer.push(SceneOp::Place {
                node,
                placement: Placement::try_new(pos).expect("finite tile offset"),
            });
            root_content.slot(node);
        }
        writer.push(SceneOp::Publish {
            node: root,
            content: Arc::new(root_content.finish()),
        });
        tiles
    };
    owner.apply(surface).expect("frame 1 applies");
    let _ = owner.completed(Some(owner.current().id()));
    let frame1 = Scene::from_version(owner.current().clone());

    {
        let mut writer = owner.writer();
        let mut c = Canvas::new();
        c.draw_rect(
            Rect::from_xywh(0.0, 0.0, 20.0, 20.0),
            &Paint::fill(Color::rgb(150, 84, 225)),
        );
        c.draw_rect(
            Rect::from_xywh(6.0, 6.0, 8.0, 8.0),
            &Paint::fill(Color::WHITE),
        );
        let mut tile = BoundaryContent::builder();
        tile.chunk(Arc::new(Chunk::new(
            RenderId::new(11),
            0,
            writer.next_content_version().expect("a content version"),
            c.finish(),
        )));
        writer.push(SceneOp::Publish {
            node: tiles[1],
            content: Arc::new(tile.finish()),
        });
    }
    owner.apply(surface).expect("frame 2 patch applies");
    let publication = owner.publication();
    let damage = publication.damage;
    let frame2 = Scene::from_version(publication.scene);
    (frame1, frame2, damage)
}

/// `DebugOverlays::DAMAGE` golden on a scripted window slot (ADR-0459 §4):
/// outlines only the second frame's partial damage rect `(36, 8, 20, 20)` on
/// the presented swapchain texture while `RetainedTarget` stays clean.
#[test]
fn damage_overlay_golden_runs_on_a_scripted_window_slot() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let (frame1, frame2, damage2) = damage_overlay_frames();
    let mut slot = flui_engine::testing::ScriptedWindowSlot::srgb8(&renderer, (64, 64))
        .expect("scripted window slot attaches");
    assert_eq!(
        slot.render(
            &frame1,
            flui_layer::DamageRegion::Full(flui_layer::FullReason::FirstFrame),
        )
        .expect("frame 1 presents"),
        flui_engine::executor::PresentOutcome::Presented
    );
    let _ = slot.take_presented_damage();

    slot.set_debug_overlays(flui_engine::DebugOverlays::DAMAGE)
        .expect("enable DAMAGE overlay");
    assert_eq!(
        slot.render(&frame2, damage2).expect("frame 2 presents"),
        flui_engine::executor::PresentOutcome::Presented
    );
    assert_eq!(
        slot.take_presented_damage(),
        vec![vec![flui_engine::wgpu::Rect {
            x: 35,
            y: 7,
            w: 22,
            h: 22,
        }]],
        "partial damage rect reported to present_with_damage"
    );

    let presented = slot.read_presented_bytes().expect("presented readback");
    let retained = slot
        .read_retained_rgba()
        .expect("retained readback")
        .expect("retained target exists");

    // 2px red outline on the damaged boundary's 1px-padded footprint
    // (35, 7, 22, 22), absent in RetainedTarget.
    assert_eq!(pixel_at(&presented, 64, 35, 7), [255, 56, 56, 255]);
    assert_eq!(pixel_at(&presented, 64, 36, 8), [255, 56, 56, 255]);
    assert_eq!(pixel_at(&presented, 64, 56, 28), [255, 56, 56, 255]);
    assert_eq!(pixel_at(&presented, 64, 37, 9), [150, 84, 225, 255]);
    assert_eq!(pixel_at(&presented, 64, 46, 18), [255, 255, 255, 255]);
    assert_eq!(pixel_at(&presented, 64, 12, 12), [225, 78, 78, 255]);
    assert_eq!(pixel_at(&retained, 64, 36, 8), [150, 84, 225, 255]);

    hold_rgba(&renderer, "damage_overlay", (64, 64), &presented);
}

/// `DebugOverlays::RECORDED` golden on a scripted window slot (ADR-0459 §4):
/// tints only the chunk recorded this frame (with a colour that rotates on the
/// next recorded frame) and leaves the cached chunk untinted.
#[test]
fn recorded_overlay() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    const SIDE: u32 = 64;
    let mut owner = SceneOwner::new();
    let surface = SurfaceKey::new((SIDE, SIDE), SurfaceGeneration::ZERO);

    let (left_tile, right_tile) = {
        let mut writer = owner.writer();
        let root = writer.current().root();
        let left_tile = writer.mint_node();
        let right_tile = writer.mint_node();

        let mut bg = Canvas::new();
        bg.draw_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            &Paint::fill(Color::rgb(24, 30, 36)),
        );
        let mut root_content = BoundaryContent::builder();
        root_content.chunk(Arc::new(Chunk::new(
            RenderId::new(1),
            0,
            writer.next_content_version().expect("version"),
            bg.finish(),
        )));

        for (id, node, pos, color) in [
            (
                20,
                left_tile,
                Offset::new(8.0, 16.0),
                Color::rgb(60, 120, 210),
            ),
            (
                21,
                right_tile,
                Offset::new(36.0, 16.0),
                Color::rgb(90, 180, 90),
            ),
        ] {
            let mut c = Canvas::new();
            c.draw_rect(Rect::from_xywh(0.0, 0.0, 20.0, 32.0), &Paint::fill(color));
            let mut tile = BoundaryContent::builder();
            tile.chunk(Arc::new(Chunk::new(
                RenderId::new(id),
                0,
                writer.next_content_version().expect("version"),
                c.finish(),
            )));
            writer.push(SceneOp::Publish {
                node,
                content: Arc::new(tile.finish()),
            });
            writer.push(SceneOp::Place {
                node,
                placement: Placement::try_new(pos).expect("finite"),
            });
            root_content.slot(node);
        }
        writer.push(SceneOp::Publish {
            node: root,
            content: Arc::new(root_content.finish()),
        });
        (left_tile, right_tile)
    };
    let _ = left_tile;
    owner.apply(surface).expect("frame 1 applies");
    let _ = owner.completed(Some(owner.current().id()));
    let frame1 = Scene::from_version(owner.current().clone());

    let mut slot = flui_engine::testing::ScriptedWindowSlot::srgb8(&renderer, (64, 64))
        .expect("scripted window slot attaches");
    // Two draws admit the unchanged `bg` and `left_tile` chunks into
    // `RecordingCache` (`DRAWS_TO_ADMIT == 2`).
    for _ in 0..2 {
        slot.render(
            &frame1,
            flui_layer::DamageRegion::Full(flui_layer::FullReason::FirstFrame),
        )
        .expect("cache warm frame presents");
    }

    // Patch only right_tile to (210, 150, 60); bg replays from cache inside
    // the partial damage region and left_tile is culled.
    {
        let mut writer = owner.writer();
        let mut c = Canvas::new();
        c.draw_rect(
            Rect::from_xywh(0.0, 0.0, 20.0, 32.0),
            &Paint::fill(Color::rgb(210, 150, 60)),
        );
        let mut tile = BoundaryContent::builder();
        tile.chunk(Arc::new(Chunk::new(
            RenderId::new(21),
            0,
            writer.next_content_version().expect("version"),
            c.finish(),
        )));
        writer.push(SceneOp::Publish {
            node: right_tile,
            content: Arc::new(tile.finish()),
        });
    }
    owner.apply(surface).expect("frame 2 applies");
    let pub2 = owner.publication();
    let _ = owner.completed(Some(owner.current().id()));
    let frame2 = Scene::from_version(pub2.scene);

    slot.set_debug_overlays(flui_engine::DebugOverlays::RECORDED)
        .expect("enable RECORDED overlay");
    slot.render(&frame2, pub2.damage).expect("frame 2 presents");
    let counters2 = slot.take_last_counters().expect("frame 2 counters");
    assert_eq!(counters2.recording_cache_hits, 1);
    assert_eq!(counters2.chunks_recorded, 1);
    let presented2 = slot.read_presented_bytes().expect("frame 2 readback");
    let retained2 = slot
        .read_retained_rgba()
        .expect("retained readback")
        .expect("retained exists");

    // Replayed bg inside the 1px damage pad and cached left tile stay untinted;
    // re-recorded right tile gets palette[0]
    // (premul [0, 70, 63, 85] over [210, 150, 60] * 2/3 = [140, 170, 103]).
    assert_eq!(pixel_at(&presented2, 64, 35, 15), [24, 30, 36, 255]);
    assert_eq!(pixel_at(&presented2, 64, 16, 32), [60, 120, 210, 255]);
    assert_eq!(pixel_at(&presented2, 64, 44, 32), [140, 170, 103, 255]);
    assert_eq!(pixel_at(&retained2, 64, 44, 32), [210, 150, 60, 255]);

    hold_rgba(&renderer, "recorded_overlay", (64, 64), &presented2);

    // A full-walk frame after patching right_tile again replays both bg and
    // left_tile from cache (`recording_cache_hits == 2`) and rotates right_tile
    // to palette[1] (premul [85, 60, 0, 85] over [210, 150, 60] * 2/3 = [225, 160, 40]).
    {
        let mut writer = owner.writer();
        let mut c = Canvas::new();
        c.draw_rect(
            Rect::from_xywh(0.0, 0.0, 20.0, 32.0),
            &Paint::fill(Color::rgb(210, 150, 60)),
        );
        let mut tile = BoundaryContent::builder();
        tile.chunk(Arc::new(Chunk::new(
            RenderId::new(21),
            0,
            writer.next_content_version().expect("version"),
            c.finish(),
        )));
        writer.push(SceneOp::Publish {
            node: right_tile,
            content: Arc::new(tile.finish()),
        });
    }
    owner.apply(surface).expect("frame 3 applies");
    let pub3 = owner.publication();
    let frame3 = Scene::from_version(pub3.scene);
    slot.render(
        &frame3,
        flui_layer::DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    )
    .expect("frame 3 presents");
    let counters3 = slot.take_last_counters().expect("frame 3 counters");
    assert_eq!(counters3.recording_cache_hits, 2);
    assert_eq!(counters3.chunks_recorded, 1);
    let presented3 = slot.read_presented_bytes().expect("frame 3 readback");
    assert_eq!(pixel_at(&presented3, 64, 16, 32), [60, 120, 210, 255]);
    assert_eq!(pixel_at(&presented3, 64, 44, 32), [225, 160, 40, 255]);
}

/// `DebugOverlays::LAYER_BOUNDS` golden on a scripted window slot
/// (ADR-0459 §4): outlines the composited offscreen `Opacity(0.5)` layer and
/// omits elided identity layers.
#[test]
fn layer_bounds_overlay() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let mut bg = Canvas::new();
    bg.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::rgb(24, 32, 40)),
    );

    let mut elided = Canvas::new();
    elided.draw_rect(
        Rect::from_xywh(4.0, 4.0, 6.0, 6.0),
        &Paint::fill(Color::rgb(90, 180, 120)),
    );

    let layer_rect = Rect::from_xywh(16.0, 16.0, 32.0, 32.0);
    let mut offscreen = Canvas::new();
    offscreen.draw_rect(layer_rect, &Paint::fill(Color::rgb(212, 92, 124)));
    offscreen.draw_rect(layer_rect, &Paint::fill(Color::rgb(212, 92, 124)));

    let mut builder = SceneBuilder::new();
    builder.add_picture(bg.finish());
    builder.push_opacity(0.5);
    builder.add_picture(elided.finish());
    builder.pop();
    builder.push_clip_rect(layer_rect, Clip::HardEdge);
    builder.push_opacity(0.5);
    builder.add_picture(offscreen.finish());
    builder.pop();
    builder.pop();
    let scene = builder.build();

    let mut slot = flui_engine::testing::ScriptedWindowSlot::srgb8(&renderer, (64, 64))
        .expect("scripted window slot attaches");
    slot.set_debug_overlays(flui_engine::DebugOverlays::LAYER_BOUNDS)
        .expect("enable LAYER_BOUNDS overlay");
    slot.render(
        &scene,
        flui_layer::DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    )
    .expect("frame presents");

    let presented = slot.read_presented_bytes().expect("presented readback");
    // Sky-blue 2px outline on the composited offscreen layer (16, 16, 32, 32),
    // none on the elided disjoint-opacity layer (4, 4, 6, 6).
    assert_eq!(pixel_at(&presented, 64, 16, 16), [32, 200, 255, 255]);
    assert_eq!(pixel_at(&presented, 64, 17, 17), [32, 200, 255, 255]);
    assert_eq!(pixel_at(&presented, 64, 47, 47), [32, 200, 255, 255]);
    assert_eq!(pixel_at(&presented, 64, 24, 24), [118, 62, 82, 255]);
    assert_eq!(pixel_at(&presented, 64, 4, 4), [57, 106, 80, 255]);

    hold_rgba(&renderer, "layer_bounds_overlay", (64, 64), &presented);
}

/// Names every variant of an enum once: `$all` lists their names and `$tag`
/// names a value's variant. The match has no `_` arm, so a new variant is a
/// compile error until it is named here, and then the coverage test asks a
/// golden scene for it unless it is also named in the exclusions.
macro_rules! variant_names {
    ($ty:ident, $all:ident, $tag:ident: $($variant:ident),+ $(,)?) => {
        const $all: &[&str] = &[$(stringify!($variant)),+];

        fn $tag(value: &$ty) -> &'static str {
            match value {
                $($ty::$variant { .. } => stringify!($variant)),+
            }
        }
    };
}

variant_names!(DrawOp, DRAW_OPS, draw_op_tag:
    ClipRect, ClipRRect, ClipRSuperellipse, ClipPath, Line, Rect, RRect, RSuperellipse, Circle,
    Oval, Path, Paragraph, ParagraphShadow, Image, ImageRegion, ImageRepeat, ImageNineSlice,
    ImageFiltered, Texture, NativeView, Shadow, BoxShadow, Arc, DRRect, Border, Points, Vertices,
    MeshGradient, LineMesh, AreaMesh, Color, Paint,
    Atlas, Spatial, SaveLayer, RestoreLayer, Save, Restore,
);

variant_names!(Layer, LAYERS, layer_tag:
    Picture, ClipRect, ClipRRect, ClipPath, ClipSuperellipse, Offset, Transform, Opacity,
    ColorFilter, ImageFilter, ShaderMask, BackdropFilter, Leader, Follower, AnnotatedRegion,
    MeshSurface, Popup, OverPopups, MeshMotion, PictureMotion, Crossing,
);

/// The variants no golden scene draws: a `Texture` needs a window slot's
/// registered external texture, a `NativeView` is held against a picture in its place by flui-engine's
/// `a_view_shows_as_a_picture_would_wherever_it_stands`, a `Border` is held pixel by pixel to the definition of its band by
/// flui-engine's `each_side_of_a_border_is_drawn_in_its_colour`, a `MeshGradient` to a model of its patches
/// by `mesh_gradient_readback.rs`, a `LineMesh` to the distance of each pixel from its lines by
/// `line_mesh_readback.rs`, an `AreaMesh` to where each pixel lies by `area_mesh_readback.rs`, and a `MeshSurface` diverts its subtree into a 3D mesh material and a `Popup` its own onto another surface, over which an `OverPopups` draws
/// its own again. A `MeshMotion` and a `PictureMotion` are held tick by tick to a full frame by `track_damage_readback.rs`,
/// and a `Crossing` pixel by pixel to the poses of its planes by the root package's
/// `crossing_planes_readback.rs`.
const UNCOVERED_DRAW_OPS: &[&str] = &[
    "Texture",
    "NativeView",
    "Border",
    "MeshGradient",
    "LineMesh",
    "AreaMesh",
];
const UNCOVERED_LAYERS: &[&str] = &[
    "MeshSurface",
    "Popup",
    "OverPopups",
    "MeshMotion",
    "PictureMotion",
    "Crossing",
];

/// The golden scenes together draw every variant of `DrawOp` and `Layer`
/// that `variant_names!` lists, except the ones named as uncovered.
#[test]
fn every_draw_op_and_layer_kind_is_covered_by_goldens() {
    let (blend_scene, _) = blend_modes_scene();
    let (_, damaged_frame2) = damaged_partial_repaint_frames();
    let scenes = [
        sdf_cards_scene(),
        blend_scene,
        backdrop_blur_scene(),
        text_msdf_scene(),
        text_colrv1_scene(),
        scene3d_pbr_wboit_scene(),
        images_and_filters_scene(),
        color_filters_and_shader_masks_scene(),
        paths_strokes_and_dashes_scene(),
        oklab_gradients_scene(),
        damaged_frame2,
    ];

    let mut seen_ops = BTreeSet::new();
    let mut seen_layers = BTreeSet::new();
    for scene in &scenes {
        let tree = scene.version().flatten();
        for (_, node) in tree.iter() {
            let layer = node.layer();
            seen_layers.insert(layer_tag(layer));
            if let Layer::Picture(picture) = layer {
                for cmd in picture.picture() {
                    seen_ops.insert(draw_op_tag(cmd.op));
                }
            }
        }
    }

    assert_covered("DrawOp", DRAW_OPS, UNCOVERED_DRAW_OPS, &seen_ops);
    assert_covered("Layer", LAYERS, UNCOVERED_LAYERS, &seen_layers);
}

/// Every name of `all` is drawn by a scene (`seen`) unless `uncovered` names
/// it, and no name `uncovered` lists is drawn.
fn assert_covered(kind: &str, all: &[&str], uncovered: &[&str], seen: &BTreeSet<&str>) {
    let missing: Vec<&str> = all
        .iter()
        .copied()
        .filter(|name| !uncovered.contains(name) && !seen.contains(name))
        .collect();
    assert!(
        missing.is_empty(),
        "{kind} variants no golden scene draws: {missing:?}"
    );
    let drawn_but_excluded: Vec<&str> = uncovered
        .iter()
        .copied()
        .filter(|name| seen.contains(name))
        .collect();
    assert!(
        drawn_but_excluded.is_empty(),
        "{kind} variants named uncovered that a scene draws: {drawn_but_excluded:?}"
    );
}
