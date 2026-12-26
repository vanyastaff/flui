//! GPU readback tests for `CardScene3d` (`Depth32Float` intersecting cards,
//! `WBOIT` order-independent translucency, custom `FragmentProgram` card shading,
//! and analytical 3D raycasting).

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Point, Rect};
use flui_layer::{SceneBuilder, TransformLayer};
use flui_painting::{
    Canvas,
    paint::{FragmentProgram, Image, Paint},
    scene3d::{Card3d, CardScene3d},
    styling::Color,
};

use flui_painting::pixels::compare_rgba8;

fn pixel_at(bytes: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * width + x) * 4) as usize;
    [bytes[idx], bytes[idx + 1], bytes[idx + 2], bytes[idx + 3]]
}

#[test]
fn card_scene3d_depth_intersection_wboit_fragment_shader_and_raycast() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    let make_solid_card_dl = |color: Color| -> Arc<flui_painting::DisplayList> {
        let mut c = Canvas::new();
        c.draw_rect(Rect::from_xywh(0.0, 0.0, 72.0, 56.0), &Paint::fill(color));
        Arc::new(c.finish())
    };

    let red_card = Card3d::try_from_picture(
        make_solid_card_dl(Color::rgb(255, 20, 20)),
        72.0,
        56.0,
        Matrix4::rotation_y(38.0_f64.to_radians()),
    )
    .expect("valid card");
    let blue_card = Card3d::try_from_picture(
        make_solid_card_dl(Color::rgb(20, 60, 255)),
        72.0,
        56.0,
        Matrix4::rotation_y((-38.0_f64).to_radians()),
    )
    .expect("valid card");

    let viewport = Rect::from_xywh(0.0, 0.0, 96.0, 96.0);
    let card_scene = CardScene3d::new()
        .with_perspective_distance(220.0)
        .with_card(red_card)
        .with_card(blue_card);

    let hit_left = card_scene
        .raycast(Point::new(34.0, 48.0), viewport)
        .expect("left side hits intersecting cards");
    let hit_right = card_scene
        .raycast(Point::new(62.0, 48.0), viewport)
        .expect("right side hits intersecting cards");
    assert_eq!(hit_left.card_index, 0);
    assert_eq!(hit_right.card_index, 1);
    assert!(hit_left.local_point.x < 36.0 && hit_right.local_point.x > 36.0);

    let mut builder = SceneBuilder::new();
    let mut canvas = Canvas::new();
    canvas.draw_rect(viewport, &Paint::fill(Color::BLACK));
    canvas.draw_card_scene3d(viewport, card_scene);
    builder.add_picture(canvas.finish());

    let bytes = renderer
        .render_scene(&builder.build(), (96, 96))
        .expect("render intersecting CardScene3d");
    let left_px = pixel_at(&bytes, 96, 34, 48);
    let right_px = pixel_at(&bytes, 96, 62, 48);
    assert!(left_px[0] > 220 && left_px[2] < 40, "left={left_px:?}");
    assert!(right_px[2] > 220 && right_px[0] < 40, "right={right_px:?}");

    // Weighted Blended OIT (`WBOIT`): order-independent translucent card blending.
    let trans_red = Card3d::try_from_picture(
        make_solid_card_dl(Color::rgb(255, 0, 0)),
        64.0,
        64.0,
        Matrix4::translation(0.0, 0.0, 12.0),
    )
    .expect("valid card")
    .opacity(0.5);
    let trans_green = Card3d::try_from_picture(
        make_solid_card_dl(Color::rgb(0, 255, 0)),
        64.0,
        64.0,
        Matrix4::translation(0.0, 0.0, -12.0),
    )
    .expect("valid card")
    .opacity(0.5);

    let render_order = |first: Card3d, second: Card3d| -> Vec<u8> {
        let group = CardScene3d::new()
            .with_perspective_distance(240.0)
            .with_wboit(true)
            .with_card(first)
            .with_card(second);
        let mut sb = SceneBuilder::new();
        let mut cv = Canvas::new();
        cv.draw_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            &Paint::fill(Color::BLACK),
        );
        cv.draw_card_scene3d(Rect::from_xywh(0.0, 0.0, 64.0, 64.0), group);
        sb.add_picture(cv.finish());
        renderer
            .render_scene(&sb.build(), (64, 64))
            .expect("render WBOIT cards")
    };

    let order_ab = render_order(trans_red.clone(), trans_green.clone());
    let order_ba = render_order(trans_green, trans_red);
    let diff = compare_rgba8(&order_ab, &order_ba, 64, 64, 2);
    assert!(
        diff.is_within(0),
        "WBOIT must be submission-order independent (max_diff={}, ratio={}, diff_len={})",
        diff.max_channel_diff(),
        diff.mismatch_ratio(),
        diff.diff_rgba8().len()
    );
    let center_wboit = pixel_at(&order_ab, 64, 32, 32);
    assert!(
        center_wboit[0] > center_wboit[1] && center_wboit[1] > 40,
        "WBOIT depth-weights closer Red card above farther Green card: {center_wboit:?}"
    );

    // Custom `FragmentProgram` shading a 3D-tilted 2D card.
    let holo_prog = FragmentProgram::try_new(
        "card_holo",
        "fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            let c = flui_uniform(0u);
            return vec4<f32>(uv.x * c.r, (1.0 - uv.y) * c.g, c.b, 1.0);
        }",
        16,
    )
    .expect("valid card fragment program");
    renderer
        .register_fragment_program(crate::ProgramDraws::new(holo_prog.clone()))
        .expect("precompile card shader");

    let shader = holo_prog
        .shader()
        .try_vec4(0, [1.0, 1.0, 0.8, 1.0])
        .expect("finite vec4 at index 0");
    let turned = Matrix4::rotation_x(20.0_f64.to_radians());
    let picture = Card3d::try_from_picture(Arc::new(Canvas::new().finish()), 56.0, 56.0, turned)
        .expect("valid card");
    let image = Image::from_rgba8(1, 1, vec![255; 4]);
    let image = Card3d::from_image(image, 56.0, 56.0, turned);

    for (content, card) in [("a picture", picture), ("an image", image)] {
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            &Paint::fill(Color::BLACK),
        );
        canvas.draw_card_scene3d(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            CardScene3d::new().with_card(card.custom_shader(shader.clone())),
        );
        let mut scene = SceneBuilder::new();
        scene.add_picture(canvas.finish());
        let pixels = renderer
            .render_scene(&scene.build(), (64, 64))
            .expect("render custom-shaded 3D card");
        // Half of the red and of the green, and four fifths of the blue: no card without
        // its program is that.
        let [red, green, blue, _] = pixel_at(&pixels, 64, 32, 32);
        assert!(
            blue > 170 && (81..blue - 20).contains(&red) && (81..blue - 20).contains(&green),
            "the program shades the card of {content}: {:?}",
            [red, green, blue]
        );
    }
}

/// Under a device scale of 2 a card shows its whole picture, not the quarter
/// of it an unscaled recording covers.
#[test]
fn a_card_shows_its_whole_picture_under_a_device_scale() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut picture = Canvas::new();
    picture.draw_rect(
        Rect::from_xywh(0.0, 0.0, 40.0, 40.0),
        &Paint::fill(Color::rgb(255, 0, 0)),
    );
    let card = Card3d::try_from_picture(Arc::new(picture.finish()), 40.0, 40.0, Matrix4::IDENTITY)
        .expect("valid card");
    let mut canvas = Canvas::new();
    canvas.draw_card_scene3d(
        Rect::from_xywh(0.0, 0.0, 48.0, 48.0),
        CardScene3d::new().with_card(card),
    );
    let mut builder = SceneBuilder::new();
    builder.push_transform(TransformLayer::at_rest(Matrix4::scaling(2.0, 2.0, 1.0)));
    builder.add_picture(canvas.finish());
    builder.pop();
    let pixels = renderer
        .render_scene(&builder.build(), (96, 96))
        .expect("the frame renders");
    for (x, y) in [(20, 20), (80, 20), (20, 80), (80, 80)] {
        let pixel = pixel_at(&pixels, 96, x, y);
        assert!(pixel[0] > 250 && pixel[3] > 250, "({x}, {y}): {pixel:?}");
    }
}
