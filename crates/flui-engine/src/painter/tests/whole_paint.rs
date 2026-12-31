//! An arc, a ring and a disc draw by the whole of their paint: its style, its mask filter, its
//! shader and its anti-aliasing.

use super::*;
use flui_foundation::geometry::{Offset, Point, RRect};
use flui_painting::{
    paint::{
        BlurStyle, MaskFilter, Paint, Path, PathCommand, PathFillType, PathOp, Shader, TileMode,
    },
    styling::Color,
};

const SIZE: u32 = 96;
/// The box of each shape, off the pixel grid on every side.
const BOX: Rect<f64> = Rect::from_ltrb(20.3, 22.6, 76.4, 70.2);
const START: f32 = 0.4;
const SWEEP: f32 = 4.1;
/// A blurred coverage is rounded to eight bits before its colour is.
const LEVELS: u8 = 2;

type Draw = Box<dyn Fn(&mut FramePainter, &Paint)>;

fn outer() -> RRect {
    RRect::from_rect_circular(BOX, 14.0)
}

fn inner() -> RRect {
    RRect::from_rect_circular(Rect::from_ltrb(34.0, 32.0, 60.0, 62.0), 5.0)
}

/// A hole that stands past the box on its right.
fn crossing() -> RRect {
    RRect::from_rect_circular(Rect::from_ltrb(50.0, 32.0, 88.0, 62.0), 5.0)
}

/// The contours of `first`, then those of `second`.
fn both(first: &Path, second: &Path) -> Path {
    let mut path = Path::new();
    for command in first.commands().chain(second.commands()) {
        match command {
            PathCommand::MoveTo(to) => path.move_to(to),
            PathCommand::LineTo(to) => path.line_to(to),
            PathCommand::QuadraticTo(control, to) => path.quadratic_bezier_to(control, to),
            PathCommand::CubicTo(first, second, to) => path.cubic_to(first, second, to),
            PathCommand::Close => path.close(),
        }
    }
    path
}

fn sector() -> Path {
    let mut path = Path::new();
    path.move_to(BOX.center());
    path.add_arc(BOX, f64::from(START), f64::from(SWEEP));
    path.close();
    path
}

fn blurred(paint: Paint, style: BlurStyle) -> Paint {
    paint.with_mask_filter(MaskFilter::blur(style, 3.0).expect("a positive sigma"))
}

fn ramp() -> Shader {
    Shader::linear_gradient(
        Offset::new(BOX.left(), 0.0),
        Offset::new(BOX.right(), 0.0),
        [Color::RED, Color::BLUE],
        TileMode::Clamp,
    )
}

/// A sector, an open arc and a ring draw as the paths of their outlines under a mask filter of
/// every style, filled and stroked, in a colour and through a gradient, and a ring strokes both
/// its contours without one. Each draw differs from the same shape's plain fill.
///
/// Red-check: drop the mask filter's branch from `FramePainter::draw_arc` and the arcs draw
/// sharp; drop the whole branch from `FramePainter::draw_drrect` and the ring draws its fill under
/// every paint; hand `PaintStyle::Fill` to `stroked_or_blurred_ring` there and the ring whose boxes
/// cross strokes the outline of what is left of it.
///
/// ```diff
/// src/painter/draw.rs
/// -        if paint.mask_filter.is_some() && is_finite && arc_draws(rect, sweep_angle) {
/// +        if false && paint.mask_filter.is_some() && is_finite && arc_draws(rect, sweep_angle) {
/// ```
///
/// ```diff
/// src/painter/draw.rs
/// -        if is_stroke(paint) || paint.mask_filter.is_some() {
/// +        if false && (is_stroke(paint) || paint.mask_filter.is_some()) {
/// ```
///
/// ```diff
/// src/painter/draw.rs
/// -            if let Some(ring) = stroked_or_blurred_ring(&outer, &inner, paint.style) {
/// +            let fill = flui_painting::paint::PaintStyle::Fill;
/// +            if let Some(ring) = stroked_or_blurred_ring(&outer, &inner, fill) {
/// ```
#[test]
fn an_arc_and_a_ring_draw_by_their_paint_as_their_paths_do() {
    let (device, queue) = test_device_and_queue();
    let render = |draw: &dyn Fn(&mut FramePainter)| {
        render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
            draw(painter);
        })
    };
    let contours = both(&Path::from_rrect(outer()), &Path::from_rrect(inner()));
    let mut ring = contours.clone();
    ring.set_fill_type(PathFillType::EvenOdd);
    let shapes: [(&str, Draw, Path, Path); 4] = [
        (
            "sector",
            Box::new(|painter, paint| painter.draw_arc(BOX, START, SWEEP, true, paint)),
            sector(),
            sector(),
        ),
        (
            "open arc",
            Box::new(|painter, paint| painter.draw_arc(BOX, START, SWEEP, false, paint)),
            Path::arc(BOX, f64::from(START), f64::from(SWEEP)),
            Path::arc(BOX, f64::from(START), f64::from(SWEEP)),
        ),
        (
            "ring",
            Box::new(|painter, paint| painter.draw_drrect(outer(), inner(), paint)),
            ring,
            contours,
        ),
        (
            "ring of two boxes that cross",
            Box::new(|painter, paint| painter.draw_drrect(outer(), crossing(), paint)),
            Path::from_rrect(outer())
                .op(&Path::from_rrect(crossing()), PathOp::Difference)
                .expect("a ring"),
            both(&Path::from_rrect(outer()), &Path::from_rrect(crossing())),
        ),
    ];
    let fill = || Paint::fill(Color::RED);
    let stroke = || Paint::stroke(Color::RED, 5.0);
    let mut paints = vec![
        ("a stroke".to_owned(), stroke()),
        (
            "a stroke through a gradient".to_owned(),
            stroke().with_shader(ramp()),
        ),
    ];
    for style in [
        BlurStyle::Normal,
        BlurStyle::Solid,
        BlurStyle::Outer,
        BlurStyle::Inner,
    ] {
        paints.push((format!("a fill, {style:?}"), blurred(fill(), style)));
        paints.push((format!("a stroke, {style:?}"), blurred(stroke(), style)));
    }
    paints.push((
        "a fill through a gradient, blurred".to_owned(),
        blurred(fill().with_shader(ramp()), BlurStyle::Normal),
    ));
    paints.push((
        "a stroke through a gradient, blurred".to_owned(),
        blurred(stroke().with_shader(ramp()), BlurStyle::Normal),
    ));

    for (shape, draw, area, outline) in &shapes {
        let plain = render(&|painter| draw(painter, &fill()));
        for (paint_name, paint) in &paints {
            let path = match paint.style {
                flui_painting::paint::PaintStyle::Stroke => outline,
                flui_painting::paint::PaintStyle::Fill => area,
            };
            let drawn = render(&|painter| draw(painter, paint));
            let expected = render(&|painter| painter.draw_path(path, paint));
            let apart = drawn
                .iter()
                .zip(&expected)
                .filter(|(drawn, expected)| drawn.abs_diff(**expected) > LEVELS)
                .count();
            assert_eq!(apart, 0, "{shape}, {paint_name}: channels off its path");
            let moved = drawn
                .iter()
                .zip(&plain)
                .filter(|(drawn, plain)| drawn.abs_diff(**plain) > 32)
                .count();
            assert!(
                moved > 100,
                "{shape}, {paint_name}: {moved} channels differ from the plain fill"
            );
        }
    }
}

/// A circle and an oval filled without anti-aliasing hold their colour or
/// nothing in every pixel, and with it some pixels on their edge hold a part.
///
/// Red-check: push the disc's instance as it is in `record_disc` whatever `anti_alias` says, and
/// both hold partial pixels.
///
/// ```diff
/// src/record/batches/shapes.rs
/// -            Some(instance) => Self::push_rect_instance(target, state, instance.aliased()),
/// +            Some(instance) => Self::push_rect_instance(target, state, instance),
/// ```
#[test]
fn a_disc_without_anti_aliasing_has_a_hard_edge() {
    let (device, queue) = test_device_and_queue();
    let shapes: [(&str, Draw); 2] = [
        (
            "circle",
            Box::new(|painter, paint| painter.draw_circle(Point::new(47.3, 46.8), 23.4, paint)),
        ),
        (
            "oval",
            Box::new(|painter, paint| painter.draw_oval(BOX, paint)),
        ),
    ];
    for (shape, draw) in &shapes {
        let [hard, soft] = [false, true].map(|anti_alias| {
            let paint = Paint::fill(Color::RED).with_anti_alias(anti_alias);
            let rgba = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
                draw(painter, &paint);
            });
            let count = |range: std::ops::RangeInclusive<u8>| {
                rgba.as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|pixel| range.contains(&pixel[0]))
                    .count()
            };
            (count(1..=254), count(255..=255))
        });
        assert_eq!(hard.0, 0, "{shape}: partial pixels without anti-aliasing");
        assert!(hard.1 > 1000, "{shape}: {} pixels filled", hard.1);
        assert!(soft.0 > 50, "{shape}: {} partial pixels with it", soft.0);
    }
}
