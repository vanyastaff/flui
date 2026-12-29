//! GPU readback tests for `CardScene3d` (`Depth32Float` intersecting cards,
//! `WBOIT` order-independent translucency, custom `FragmentProgram` card shading,
//! and analytical 3D raycasting).

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Offset, Point, Rect};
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
        assert_eq!(pixel, [255, 0, 0, 255], "({x}, {y}): {pixel:?}");
    }
}

/// The side of a cell of [`cells`], in the card's logical units.
const CELL: f64 = 20.0;

/// The colour of the cell a point of the card lies in: no two neighbours of a
/// row, a column or a diagonal alike, and no symmetry about either axis.
fn cell_color(x: f64, y: f64) -> [u8; 4] {
    const COLORS: [[u8; 4]; 5] = [
        [255, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [255, 255, 0, 255],
        [0, 255, 255, 255],
    ];
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a cell's number on a small card"
    )]
    let index = (x / CELL).floor() as usize + 2 * (y / CELL).floor() as usize;
    COLORS[index % COLORS.len()]
}

/// A picture of coloured cells over `width` × `height` logical units.
fn cells(width: f64, height: f64) -> Arc<flui_painting::DisplayList> {
    let mut canvas = Canvas::new();
    let mut y = 0.0;
    while y < height {
        let mut x = 0.0;
        while x < width {
            let [red, green, blue, _] = cell_color(x + 1.0, y + 1.0);
            canvas.draw_rect(
                Rect::from_xywh(x, y, CELL, CELL),
                &Paint::fill(Color::rgb(red, green, blue)),
            );
            x += CELL;
        }
        y += CELL;
    }
    Arc::new(canvas.finish())
}

/// The logical size of the box the tests below draw their cards in.
const BOX: (u32, u32) = (160, 120);

/// `cards` drawn in [`BOX`] under a device scale of 2, over black.
fn boxed(renderer: &crate::headless::HeadlessRenderer, cards: &CardScene3d) -> Vec<u8> {
    let whole = Rect::from_xywh(0.0, 0.0, f64::from(BOX.0), f64::from(BOX.1));
    let mut canvas = Canvas::new();
    canvas.draw_rect(whole, &Paint::fill(Color::BLACK));
    canvas.draw_card_scene3d(whole, cards.clone());
    let mut builder = SceneBuilder::new();
    builder.push_transform(TransformLayer::at_rest(Matrix4::scaling(2.0, 2.0, 1.0)));
    builder.add_picture(canvas.finish());
    builder.pop();
    renderer
        .render_scene(&builder.build(), (2 * BOX.0, 2 * BOX.1))
        .expect("the cards render")
}

/// Calls `check` with every third pixel of a [`boxed`] frame that shows a card,
/// the card it shows and the point of it there, as the ray of a hit test finds
/// them.
fn each_hit(
    cards: &CardScene3d,
    pixels: &[u8],
    mut check: impl FnMut(usize, Point<f64>, [u8; 4], (u32, u32)),
) {
    let whole = Rect::from_xywh(0.0, 0.0, f64::from(BOX.0), f64::from(BOX.1));
    let mut hits = 0;
    for y in (1..2 * BOX.1).step_by(3) {
        for x in (1..2 * BOX.0).step_by(3) {
            let at = Point::new(f64::from(2 * x + 1) / 4.0, f64::from(2 * y + 1) / 4.0);
            if let Some(hit) = cards.raycast(at, whole) {
                hits += 1;
                let shown = pixel_at(pixels, 2 * BOX.0, x, y);
                check(hit.card_index, hit.local_point, shown, (x, y));
            }
        }
    }
    assert!(hits > 500, "the cards cover {hits} pixels");
}

/// Whether `point` is far enough from a cell's edge for a pixel there to show
/// one cell alone.
fn inside_a_cell(point: Point<f64>, margin: f64) -> bool {
    [point.x, point.y]
        .into_iter()
        .all(|at| (margin..CELL - margin).contains(&at.rem_euclid(CELL)))
}

/// Every pixel of a card shows the point of its picture a hit test finds there,
/// whatever part of the card the view shows: near and off centre, turned about
/// each axis and both, and two cards that share one picture and show different
/// parts of it.
#[test]
fn a_card_shows_its_picture_where_a_hit_finds_it() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let picture = cells(600.0, 400.0);
    let turned =
        |x: f64, y: f64| Matrix4::rotation_x(x.to_radians()) * Matrix4::rotation_y(y.to_radians());
    let near = Matrix4::translation(130.0, -90.0, 420.0);
    let poses = [
        ("whole", vec![Matrix4::scaling(0.25, 0.25, 1.0)]),
        (
            "two in one window",
            vec![
                Matrix4::translation(-18.0, 19.0, 0.0) * Matrix4::scaling(0.2, 0.2, 1.0),
                Matrix4::translation(18.0, -19.0, 1.0) * Matrix4::scaling(0.2, 0.2, 1.0),
            ],
        ),
        ("near", vec![near]),
        ("about y", vec![near * turned(0.0, -50.0)]),
        ("about x", vec![near * turned(-50.0, 0.0)]),
        ("about both", vec![near * turned(25.0, -35.0)]),
        (
            "two of one picture",
            vec![
                Matrix4::translation(-330.0, 100.0, 60.0),
                Matrix4::translation(310.0, -160.0, 60.0) * turned(0.0, -20.0),
            ],
        ),
    ];
    for (name, transforms) in poses {
        let cards = transforms.into_iter().fold(
            CardScene3d::new().with_perspective_distance(600.0),
            |cards, transform| {
                cards.with_card(
                    Card3d::try_from_picture(Arc::clone(&picture), 600.0, 400.0, transform)
                        .expect("a shallow picture"),
                )
            },
        );
        let pixels = boxed(&renderer, &cards);
        each_hit(&cards, &pixels, |_, point, shown, at| {
            if inside_a_cell(point, 4.5) {
                assert_eq!(
                    shown,
                    cell_color(point.x, point.y),
                    "{name}: the pixel {at:?} shows {point:?}"
                );
            }
        });
    }
}

/// A fragment program of a card that holds an image is drawn over the image.
#[test]
fn a_cards_program_lies_over_its_image() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let program = FragmentProgram::try_new(
        "card_half",
        "fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(0.0, 0.0, 1.0, 1.0) * step(0.5, uv.x);
        }",
        0,
    )
    .expect("a valid program");
    renderer
        .register_fragment_program(crate::ProgramDraws::new(program.clone()))
        .expect("the program compiles");
    let image = flui_painting::paint::Image::from_rgba8(4, 4, [255, 0, 0, 255].repeat(16));
    let card =
        Card3d::from_image(image, 100.0, 80.0, Matrix4::IDENTITY).custom_shader(program.shader());
    let pixels = boxed(&renderer, &CardScene3d::new().with_card(card));
    // The card lies over 60 to 260 by 40 to 200.
    assert_eq!(pixel_at(&pixels, 2 * BOX.0, 80, 100), [255, 0, 0, 255]);
    assert_eq!(pixel_at(&pixels, 2 * BOX.0, 240, 100), [0, 0, 255, 255]);
}

/// The background of a card's picture lies under what the picture draws, over
/// the whole card.
#[test]
fn a_cards_background_lies_under_its_picture() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 170.0, 400.0),
        &Paint::fill(Color::RED),
    );
    let transform = Matrix4::translation(130.0, -90.0, 420.0);
    let card = Card3d::try_from_picture(Arc::new(canvas.finish()), 600.0, 400.0, transform)
        .expect("a shallow picture")
        .background(Color::BLUE);
    let cards = CardScene3d::new().with_card(card);
    let pixels = boxed(&renderer, &cards);
    let mut halves = [0, 0];
    each_hit(&cards, &pixels, |_, point, shown, at| {
        if (point.x - 170.0).abs() > 2.0 {
            let drawn = point.x < 170.0;
            let expected = if drawn {
                [255, 0, 0, 255]
            } else {
                [0, 0, 255, 255]
            };
            assert_eq!(shown, expected, "the pixel {at:?} shows {point:?}");
            halves[usize::from(drawn)] += 1;
        }
    });
    assert!(halves.iter().all(|&count| count > 100), "{halves:?}");
}

/// A card's fragment program is told the place on the whole card, also where
/// the view shows a part of it.
#[test]
fn a_cards_program_runs_over_the_whole_card() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let program = FragmentProgram::try_new(
        "card_place",
        "fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(uv, 0.0, 1.0);
        }",
        0,
    )
    .expect("a valid program");
    renderer
        .register_fragment_program(crate::ProgramDraws::new(program.clone()))
        .expect("the program compiles");
    let transform = Matrix4::translation(130.0, -90.0, 420.0);
    let card = Card3d::try_from_picture(cells(600.0, 400.0), 600.0, 400.0, transform)
        .expect("a shallow picture")
        .custom_shader(program.shader());
    let cards = CardScene3d::new().with_card(card);
    let pixels = boxed(&renderer, &cards);
    each_hit(&cards, &pixels, |_, point, shown, at| {
        let place = [point.x / 600.0, point.y / 400.0];
        for (channel, place) in shown.into_iter().zip(place) {
            assert!(
                (f64::from(channel) / 255.0 - place).abs() < 0.01,
                "the pixel {at:?} shows {shown:?} at {point:?}"
            );
        }
    });
}

/// Text on a card near the camera and turned from it is as sharp as its
/// projection: the share of its pixels between ink and paper is that of the
/// same text drawn flat at the size it is shown at, where a picture of the
/// scene's own scale is magnified and nearly every pixel of a stem is between.
#[test]
fn text_on_a_near_tilted_card_is_as_sharp_as_flat_text() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let paragraph = super::text_zoom_readback::paragraph();
    let text = |scale: f64| {
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 160.0, 120.0),
            &Paint::fill(Color::WHITE),
        );
        canvas.scale(scale, scale);
        canvas.draw_paragraph(&paragraph, Offset::new(4.0, 2.0), Color::BLACK);
        Arc::new(canvas.finish())
    };
    // The pixels between ink and paper for each pixel of ink.
    let between = |list: Arc<flui_painting::DisplayList>, transform: Matrix4| {
        let card =
            Card3d::try_from_picture(list, 160.0, 120.0, transform).expect("a shallow picture");
        let pixels = boxed(&renderer, &CardScene3d::new().with_card(card));
        let (mut ink, mut grey) = (0.0, 0.0);
        for pixel in pixels.as_chunks::<4>().0 {
            match pixel[0] {
                0..=40 if pixel[3] == 255 => ink += 1.0,
                41..=214 => grey += 1.0,
                _ => {}
            }
        }
        assert!(ink > 300.0, "the text shows: {ink}");
        grey / ink
    };
    // The text's corner in the middle, four times nearer.
    let near = Matrix4::translation(50.0, -45.0, 450.0);
    let flat = between(text(4.0), Matrix4::IDENTITY);
    for (name, transform) in [("near", near), ("tilted", near * Matrix4::rotation_x(-0.6))] {
        let card = between(text(1.0), transform);
        assert!(
            card < flat * 1.6,
            "{name}: {card} of the ink against {flat} drawn flat"
        );
    }
}

/// Cards that draw in one call each keep their place, their opacity, the part of the picture they
/// show and their sides: the frame is the one their copies of the picture draw one by one.
///
/// Red-check: start every run at the first card of its pass, or join cards of one side to those of
/// two.
/// ```diff
/// src/replay/scene3d/card_batches.rs
/// -                .map(|at| region.offset + u64::from(at) * CARD_INSTANCE_SIZE);
/// +                .map(|at| region.offset + u64::from(at - run.instances.start) * CARD_INSTANCE_SIZE);
/// ```
/// ```diff
/// src/replay/scene3d/card_batches.rs
/// -            Some(run) if run.group == group && run.double_sided == double_sided => {
/// +            Some(run) if run.group == group => {
/// ```
#[test]
fn cards_of_one_picture_draw_what_cards_of_its_copies_draw() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let picture = || {
        let texels = [
            [255, 0, 0, 255],
            [0, 255, 0, 255],
            [0, 0, 255, 255],
            [255; 4],
        ];
        Image::from_rgba8(2, 2, texels.concat())
    };
    let cards = |shared: Option<&Image>| {
        let place = |x, turn| Matrix4::translation(x, 0.0, 0.0) * Matrix4::rotation_y(turn);
        let rows = [
            (place(-60.0, 0.3), 1.0, false),
            (place(-30.0, -0.4), 0.5, false),
            // Turned away: the first shows nothing, the second its back.
            (place(0.0, 2.8), 1.0, false),
            (place(30.0, 2.8), 1.0, true),
            (place(60.0, 0.0), 0.4, false),
        ];
        rows.into_iter()
            .fold(CardScene3d::new(), |scene, (at, opacity, double_sided)| {
                let picture = shared.cloned().unwrap_or_else(picture);
                let mut card = Card3d::from_image(picture, 26.0, 40.0, at);
                card.opacity = opacity;
                card.double_sided = double_sided;
                scene.with_card(card)
            })
    };
    let together = boxed(&renderer, &cards(Some(&picture())));
    let apart = boxed(&renderer, &cards(None));
    assert!(together == apart, "the two frames differ");
    // The middle of each card, at two pixels a unit, 80 units to the middle of the box.
    let shows = [40, 100, 160, 220, 280].map(|x| pixel_at(&together, 2 * BOX.0, x, 110));
    let lit =
        shows.map(|[red, green, blue, _]| u32::from(red) + u32::from(green) + u32::from(blue) > 0);
    assert_eq!(lit, [true, true, false, true, true], "{shows:?}");
}
