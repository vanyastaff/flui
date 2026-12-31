//! A draw beside a fitted rectangle fill leaves no seam and no overlap at a fractional device
//! position (ADR-0425 §4): gradient and image fills, image regions, repeated images,
//! nine-slices, rings, strokes of a rectangle, hairlines and backdrops each fit their edges
//! where the fill beside them fits its own.

use flui_foundation::geometry::{Matrix4, Offset, Point, RRect, Rect};
use flui_layer::{BackdropFilterLayer, SceneBuilder, TransformLayer};
use flui_painting::{
    Canvas,
    paint::{BlendMode, ColorMatrix, Image, ImageFilter, ImageRepeat, Paint, Shader, TileMode},
    styling::Color,
};

use crate::headless::HeadlessRenderer;

/// One case of a table: what it draws beside the fitted fill.
type Draw = Box<dyn Fn(&mut Canvas)>;

/// The surface every case draws on, in device pixels.
const SIZE: (u32, u32) = (16, 8);

const GREEN: [u8; 4] = [0, 255, 0, 255];
const RED: [u8; 4] = [255, 0, 0, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];
/// Half-opaque green over black.
const HALF_GREEN: [u8; 4] = [0, 128, 0, 255];

fn render(renderer: &HeadlessRenderer, paint: impl FnOnce(&mut Canvas)) -> Vec<u8> {
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, f64::from(SIZE.0), f64::from(SIZE.1)),
        &Paint::fill(Color::BLACK),
    );
    paint(&mut canvas);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    renderer
        .render_scene(&builder.build(), SIZE)
        .expect("the scene renders")
}

fn pixel(bytes: &[u8], x: u32, y: u32) -> [u8; 4] {
    let index = ((y * SIZE.0 + x) * 4) as usize;
    [
        bytes[index],
        bytes[index + 1],
        bytes[index + 2],
        bytes[index + 3],
    ]
}

/// Asserts that the pixels along `line` read `expected` within 2 per channel, in order.
fn assert_line(
    case: &str,
    bytes: &[u8],
    line: impl Iterator<Item = (u32, u32)>,
    expected: &[[u8; 4]],
) {
    let actual: Vec<[u8; 4]> = line.map(|(x, y)| pixel(bytes, x, y)).collect();
    let matches = actual.len() == expected.len()
        && actual
            .iter()
            .zip(expected)
            .all(|(a, e)| a.iter().zip(e).all(|(a, e)| a.abs_diff(*e) <= 2));
    assert!(
        matches,
        "{case}: a seam or an overlap\n  read   {actual:?}\n  wanted {expected:?}"
    );
}

/// The columns of row 4, from 0 to `count - 1`.
fn row(count: u32) -> impl Iterator<Item = (u32, u32)> {
    (0..count).map(|x| (x, 4))
}

fn solid_green_image(side: u32) -> Image {
    Image::from_rgba8(side, side, GREEN.repeat((side * side) as usize))
}

/// At a scale of 1.25 a fill that ends at the logical 1.5 ends at the device 1.875, inside
/// column 1; the red fill beside it fits that edge to 2 and its right edge, the device 7.5, to
/// 8. A gradient over a rectangle or a rounded rectangle fits its right edge to 2 too, so
/// columns 0 and 1 are green and 2 to 7 red, and the gradient's stops stay where they were
/// recorded. Drawn at its fractional edge, column 1 is green at seven eighths coverage.
#[test]
fn a_gradient_fill_meets_a_fitted_fill() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let green = || {
        Paint::fill(Color::WHITE).with_shader(Shader::linear_gradient(
            Offset::new(0.0, 0.0),
            Offset::new(1.5, 0.0),
            [Color::GREEN, Color::GREEN],
            TileMode::Clamp,
        ))
    };
    let gradient = Rect::from_ltrb(0.0, 0.0, 1.5, 6.4);
    let cases: [(&str, Draw); 2] = [
        (
            "rectangle",
            Box::new(move |canvas: &mut Canvas| canvas.draw_rect(gradient, &green())),
        ),
        (
            "rounded rectangle",
            Box::new(move |canvas: &mut Canvas| {
                canvas.draw_rrect(RRect::from_rect_circular(gradient, 0.4), &green());
            }),
        ),
    ];
    for (case, draw) in cases {
        let bytes = render(&renderer, |canvas| {
            canvas.scale(1.25, 1.25);
            draw(canvas);
            canvas.draw_rect(
                Rect::from_ltrb(1.5, 0.0, 6.0, 6.4),
                &Paint::fill(Color::RED),
            );
        });
        assert_line(
            case,
            &bytes,
            row(9),
            &[GREEN, GREEN, RED, RED, RED, RED, RED, RED, BLACK],
        );
    }
}

/// At a scale of 1.5 an image that ends at the logical 3 ends at the device 4.5, a tie, and
/// the red fill that starts there fits it to 5. Each image pipeline fits its right edge to 5
/// too, so columns 0 to 4 are green and 5 to 8 red. Drawn at its fractional edge, the image's
/// quad leaves column 4, whose centre lies on its right edge, uncovered.
#[test]
fn an_image_meets_a_fitted_fill() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let dst = Rect::from_ltrb(0.0, 0.0, 3.0, 5.0);
    let cases: [(&str, Draw); 4] = [
        (
            "image",
            Box::new(move |canvas: &mut Canvas| canvas.draw_image(solid_green_image(4), dst, None)),
        ),
        (
            "image region",
            Box::new(move |canvas: &mut Canvas| {
                canvas.draw_image_region(
                    solid_green_image(4),
                    Rect::from_ltrb(1.0, 1.0, 3.0, 3.0),
                    dst,
                    None,
                );
            }),
        ),
        (
            "repeated image",
            Box::new(move |canvas: &mut Canvas| {
                canvas.draw_image_repeat(solid_green_image(2), dst, ImageRepeat::Repeat, None);
            }),
        ),
        (
            "nine-slice",
            Box::new(move |canvas: &mut Canvas| {
                canvas.draw_image_nine_slice(
                    solid_green_image(4),
                    Rect::from_ltrb(1.0, 1.0, 3.0, 3.0),
                    dst,
                    None,
                );
            }),
        ),
    ];
    for (case, draw) in cases {
        let bytes = render(&renderer, |canvas| {
            canvas.scale(1.5, 1.5);
            draw(canvas);
            canvas.draw_rect(
                Rect::from_ltrb(3.0, 0.0, 6.0, 5.0),
                &Paint::fill(Color::RED),
            );
        });
        assert_line(
            case,
            &bytes,
            row(10),
            &[GREEN, GREEN, GREEN, GREEN, GREEN, RED, RED, RED, RED, BLACK],
        );
    }
}

/// At a scale of 1.5 a ring of width 1 around the box from the logical 1 to 7 has its inner
/// edges at the device 1.5 and 10.5, ties, where the red box fits to 2 and 11. The ring, drawn
/// half opaque after the box, fits its inner edges there too: column 0 and 1 are the ring, 2
/// to 10 the box, 11 the ring. Drawn at its fractional edges, the ring leaves column 1 black
/// and covers column 10 over the box. A stroke of the same ink is drawn as the same ring.
#[test]
fn a_ring_and_a_stroke_meet_the_box_inset_by_their_width() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let ring = Color::rgba(0, 255, 0, 128);
    let cases: [(&str, Draw); 2] = [
        (
            "ring",
            Box::new(move |canvas: &mut Canvas| {
                canvas.draw_drrect(
                    RRect::from_rect(Rect::from_ltrb(0.0, 0.0, 8.0, 5.0)),
                    RRect::from_rect(Rect::from_ltrb(1.0, 1.0, 7.0, 4.0)),
                    &Paint::fill(ring),
                );
            }),
        ),
        (
            "stroke of a rectangle",
            Box::new(move |canvas: &mut Canvas| {
                canvas.draw_rect(
                    Rect::from_ltrb(0.5, 0.5, 7.5, 4.5),
                    &Paint::stroke(ring, 1.0),
                );
            }),
        ),
    ];
    for (case, draw) in cases {
        let bytes = render(&renderer, |canvas| {
            canvas.scale(1.5, 1.5);
            canvas.draw_rect(
                Rect::from_ltrb(1.0, 1.0, 7.0, 4.0),
                &Paint::fill(Color::RED),
            );
            draw(canvas);
        });
        let mut wanted = vec![HALF_GREEN, HALF_GREEN];
        wanted.extend([RED; 9]);
        wanted.extend([HALF_GREEN, BLACK]);
        assert_line(case, &bytes, row(13), &wanted);
    }
}

/// At a scale of 1.25 the red fill ending at the logical 2 fits its bottom edge from the device
/// 2.5 to 3. A hairline whose centre line lies at the logical 2.4, the device 3.0, is row 3
/// alone: row 2 stays red and row 4 black. Drawn as a quad a device pixel wide about its
/// centre, it covers half of row 2 over the fill and half of row 3.
#[test]
fn a_hairline_is_the_row_that_holds_its_centre_line() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let bytes = render(&renderer, |canvas| {
        canvas.scale(1.25, 1.25);
        canvas.draw_rect(
            Rect::from_ltrb(0.0, 0.0, 8.0, 2.0),
            &Paint::fill(Color::RED),
        );
        canvas.draw_line(
            Point::new(0.8, 2.4),
            Point::new(8.0, 2.4),
            &Paint::stroke(Color::GREEN, 0.0),
        );
    });
    assert_line(
        "hairline",
        &bytes,
        (1..6).map(|y| (4, y)),
        &[RED, RED, GREEN, BLACK, BLACK],
    );
}

/// At a scale of 1.5 a red fill that ends at the logical 3 fits the device 4.5 to 5, and a
/// backdrop that starts there and turns what it covers green starts at 5 with it: columns 0
/// to 4 are red and 5 to 8 green. A hard clip of the box as it stands keeps column 4, whose
/// centre lies on its left edge, so a frosted panel would end a pixel off its own tint.
#[test]
fn a_backdrop_starts_where_a_fitted_fill_ends() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, f64::from(SIZE.0), f64::from(SIZE.1)),
        &Paint::fill(Color::BLACK),
    );
    canvas.draw_rect(
        Rect::from_ltrb(0.0, 0.0, 3.0, 5.0),
        &Paint::fill(Color::RED),
    );
    let mut builder = SceneBuilder::new();
    builder.push_transform(TransformLayer::at_rest(Matrix4::scaling(1.5, 1.5, 1.0)));
    builder.add_picture(canvas.finish());
    builder.add(BackdropFilterLayer::new(
        ImageFilter::Matrix(ColorMatrix::new([
            0.0, 0.0, 0.0, 0.0, 0.0, // red
            0.0, 0.0, 0.0, 0.0, 1.0, // green
            0.0, 0.0, 0.0, 0.0, 0.0, // blue
            0.0, 0.0, 0.0, 1.0, 0.0, // alpha
        ])),
        BlendMode::SrcOver,
        Rect::from_ltrb(3.0, 0.0, 6.0, 5.0),
    ));
    builder.pop();
    let bytes = renderer
        .render_scene(&builder.build(), SIZE)
        .expect("the scene renders");
    assert_line(
        "backdrop",
        &bytes,
        row(10),
        &[RED, RED, RED, RED, RED, GREEN, GREEN, GREEN, GREEN, BLACK],
    );
}

/// The device picture of `draw` moved down by `by` pixels, over black.
fn moved(renderer: &HeadlessRenderer, draw: &dyn Fn(&mut Canvas), by: f64) -> Vec<u8> {
    const LARGE: (u32, u32) = (40, 40);
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, f64::from(LARGE.0), f64::from(LARGE.1)),
        &Paint::fill(Color::BLACK),
    );
    canvas.translate(0.0, by);
    draw(&mut canvas);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    renderer
        .render_scene(&builder.build(), LARGE)
        .expect("the scene renders")
}

/// A white box moved down by a fraction of a pixel with what stands on it: a label, an inset
/// shadow with a blur and one without, a dashed and a bevelled frame, a layer cut to its bounds.
/// All of it lands on the rows
/// the box lands on, so the picture is the one at the whole pixel the box's edges fit to.
///
/// Red-check: of the engine's text route, leave the scaled position in
/// `DeviceGrid::offset`, and from a half up the label stays a row above its
/// place.
/// ```diff
/// src/record/batches/text/route.rs
/// -                    whole: (whole_x, origin.y),
/// -                    offset: (sx * position.x + fraction_x, 0.0),
/// +                    whole: (whole_x, frame.whole()[1]),
/// +                    offset: (sx * position.x + fraction_x, sy * position.y + frame.fraction()[1]),
/// ```
///
/// Red-check: hand `draw_box_shadow` the silhouette as recorded, and the
/// shadow leaves a row of the box in part.
/// ```diff
/// src/record/batches/shadows.rs
/// -                EdgePlacement::DeviceGrid => state.fit_rrect_bounds(silhouette),
/// +                EdgePlacement::DeviceGrid => silhouette,
/// ```
///
/// Red-check: drop `fitted_stroke`, and a frame's sides are drawn between
/// rows.
/// ```diff
/// src/record/batches/shapes.rs
/// -            if let Some((centre, width)) = fitted_stroke(state, rect, paint.stroke_width) {
/// +            if let Some((centre, width)) =
/// +                fitted_stroke(state, rect, paint.stroke_width).filter(|_| false)
/// +            {
/// ```
///
/// Red-check: clip a layer to its bounds as recorded, and at a half it keeps
/// the row whose centre lies on their edge.
/// ```diff
/// src/painter/layer.rs
///      pub(crate) fn save_group(&mut self, bounds: Option<Rect<f64>>, composite: GroupComposite) {
/// -        let region = self.composite_region(self.fitted(bounds));
/// +        let region = self.composite_region(bounds);
/// @@
/// -            let result = ValidatedClip::rect(self.state.fit_rect_bounds(bounds))
/// +            let result = ValidatedClip::rect(bounds)
/// ```
#[test]
fn a_box_and_what_stands_on_it_move_by_whole_rows_together() {
    use flui_painting::paint::StrokeJoin;
    use flui_painting::typography::{TextSpan, TextStyle};
    use flui_painting::{BlurSigma, BoxShadowSide, FontCollection, TextContext, TextPainter};

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    const BOX: Rect<f64> = Rect::from_ltrb(4.0, 4.0, 34.0, 32.0);
    let label = |canvas: &mut Canvas| {
        let style = TextStyle::new()
            .with_font_size(16.0)
            .with_color(Color::BLACK);
        let mut label = TextPainter::new()
            .with_text(TextSpan::styled("Eg", style))
            .with_text_direction(flui_foundation::TextDirection::Ltr);
        label
            .layout(
                &mut TextContext::new(&FontCollection::new()),
                0.0,
                f64::INFINITY,
            )
            .expect("the label lays out");
        label.paint(canvas, Offset::new(7.0, 9.0));
    };
    let inset = |canvas: &mut Canvas, sigma: BlurSigma| {
        canvas.draw_box_shadow(
            RRect::from_rect_circular(BOX, 6.0),
            BoxShadowSide::inset(2.0),
            Offset::new(1.0, 2.0),
            sigma,
            Color::RED,
        );
    };
    let frame = |canvas: &mut Canvas, paint: Paint| {
        canvas.draw_rect(Rect::from_ltrb(8.0, 8.0, 30.0, 28.0), &paint);
    };
    let blur = BlurSigma::try_new(2.0).expect("a finite sigma");
    let cases: [(&str, Draw); 6] = [
        (
            "bounded layer",
            Box::new(|c| {
                c.save_layer(
                    Some(Rect::from_ltrb(8.0, 8.0, 30.0, 28.0)),
                    &Paint::fill(Color::rgba(0, 0, 0, 128)),
                );
                c.draw_rect(
                    Rect::from_ltrb(0.0, 0.0, 40.0, 40.0),
                    &Paint::fill(Color::RED),
                );
                c.restore();
            }),
        ),
        ("label", Box::new(label)),
        ("inset shadow", Box::new(move |c| inset(c, blur))),
        (
            "sharp inset shadow",
            Box::new(move |c| inset(c, BlurSigma::ZERO)),
        ),
        (
            "dashed frame",
            Box::new(move |c| {
                frame(
                    c,
                    Paint::stroke(Color::RED, 2.0).with_dash(vec![5.0, 3.0], 0.0),
                );
            }),
        ),
        (
            "bevelled frame",
            Box::new(move |c| {
                frame(
                    c,
                    Paint::stroke(Color::RED, 2.0).with_stroke_join(StrokeJoin::Bevel),
                );
            }),
        ),
    ];
    for (case, on_it) in &cases {
        let draw = |canvas: &mut Canvas| {
            canvas.draw_rrect(
                RRect::from_rect_circular(BOX, 6.0),
                &Paint::fill(Color::WHITE),
            );
            on_it(canvas);
        };
        let whole = [0.0, 1.0].map(|by| moved(&renderer, &draw, by));
        assert_ne!(whole[0], whole[1], "{case}, precondition: a row down shows");
        for (by, rows) in [(0.25, 0), (0.49, 0), (0.5, 1), (0.6, 1), (0.75, 1)] {
            let picture = moved(&renderer, &draw, by);
            let off = picture.iter().zip(&whole[rows]);
            let worst = off.map(|(a, b)| a.abs_diff(*b)).max();
            assert!(
                worst <= Some(1),
                "{case}, {by} down: a channel is {worst:?} from the picture {rows} down"
            );
        }
    }
}

/// The inset shadow of a circle ends where its fill does: a disc of one colour keeps its centre
/// between pixels, with a border of uneven widths too, and a gradient's bounds are fitted. All of
/// it is red and the spread closes the hole, so the shadow shows only where it leaves the circle.
/// Coverage laid over the same coverage adds a quarter at most.
///
/// Red-check: record every silhouette with `EdgePlacement::DeviceGrid`, and
/// the shadow leaves the disc of one colour.
/// ```diff
/// /crates/flui-painting/src/styling/box_decoration_paint.rs
/// -            Silhouette::Circle(_) if decoration.gradient.is_none() => EdgePlacement::AsRecorded,
/// +            Silhouette::Circle(_) if decoration.gradient.is_none() => EdgePlacement::DeviceGrid,
/// ```
///
/// Red-check: record every silhouette with `EdgePlacement::AsRecorded`, and
/// the shadow leaves the gradient.
/// ```diff
/// /crates/flui-painting/src/styling/box_decoration_paint.rs
/// -            _ => EdgePlacement::DeviceGrid,
/// +            _ => EdgePlacement::AsRecorded,
/// ```
#[test]
fn an_inset_shadow_of_a_circle_ends_where_its_fill_does() {
    use flui_foundation::geometry::DevicePixelRatio;
    use flui_painting::styling::{
        Border, BorderSide, BorderStyle, BoxDecoration, BoxShadow, DecorationPaintOptions,
        Gradient, LinearGradient,
    };
    use flui_painting::{Alignment, BoxShape};

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let red = Gradient::from(LinearGradient::new(
        Alignment::TOP_LEFT,
        Alignment::BOTTOM_RIGHT,
        [(0.0, Color::RED), (1.0, Color::RED)],
    ));
    let foot = Border {
        bottom: Some(BorderSide::new(Color::RED, 4.0, BorderStyle::Solid)),
        top: None,
        right: None,
        left: None,
    };
    let cases = [
        ("one colour", BoxDecoration::with_color(Color::RED)),
        ("a gradient", BoxDecoration::with_gradient(red)),
        (
            "a border at the foot",
            BoxDecoration::with_color(Color::RED).set_border(Some(foot)),
        ),
    ];
    let shadow = BoxShadow::inner(Color::RED, Offset::new(0.0, 0.0), 0.0, 20.0);
    for (case, circle) in cases {
        let circle = circle.set_shape(BoxShape::Circle);
        let shaded = circle.clone().set_box_shadow(Some(vec![shadow]));
        let paint = |decoration: &BoxDecoration, by: f64| {
            let draw = |canvas: &mut Canvas| {
                decoration.paint(
                    canvas,
                    Rect::from_ltrb(8.0, 8.0, 32.0, 32.0),
                    DevicePixelRatio::ONE,
                    DecorationPaintOptions::default(),
                );
            };
            moved(&renderer, &draw, by)
        };
        for by in [0.0, 0.25, 0.5, 0.75] {
            let (plain, shaded) = (paint(&circle, by), paint(&shaded, by));
            let worst = plain.iter().zip(&shaded).map(|(a, b)| a.abs_diff(*b)).max();
            assert!(
                worst <= Some(70),
                "{case}, {by} down: the shadow adds {worst:?} to a channel"
            );
        }
    }
}
