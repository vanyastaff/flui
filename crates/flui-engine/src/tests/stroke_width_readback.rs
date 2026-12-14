//! A border, a divider's band and a line of one logical pixel are whole device pixels wide at
//! fractional ratios, and every side of a border is the same device width (ADR-0425 §5).
//!
//! Painting resolves each width to whole device pixels at the ratio (`Border::resolve`,
//! `resolve_stroke_width`) and the engine fits both edges of each band, so a scan across a
//! band reads a run of that many pixels in the band's colour and no pixel between colours.

use flui_foundation::geometry::{DevicePixelRatio, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::Paint,
    styling::{
        Border, BorderRadius, BorderRadiusExt, BorderSide, BorderStyle, BoxDecoration, Color,
        DecorationPaintOptions, TableBorder,
    },
};

use crate::headless::HeadlessRenderer;

/// The surface every case draws on, in device pixels.
const SIZE: (u32, u32) = (64, 64);

/// The ratios of the table, and the device pixels a width of one logical pixel resolves to.
const RATIOS: [(f64, u32); 4] = [(1.25, 1), (1.5, 1), (1.75, 1), (2.0, 2)];

/// Device origins of the drawing: whole, a third, a half and three quarters of a pixel.
const ORIGINS: [f64; 4] = [0.0, 0.3, 0.5, 0.75];

/// The box every border case decorates, in logical pixels: fractional on each side.
const BOX: Rect<f64> = Rect::from_ltrb(4.1, 4.3, 20.7, 16.9);

const BLACK: [u8; 4] = [0, 0, 0, 255];

fn ratio(value: f64) -> DevicePixelRatio {
    DevicePixelRatio::try_new(value).expect("a ratio in range")
}

fn rgba(color: Color) -> [u8; 4] {
    color.to_rgba8()
}

/// Renders `paint` over black under the ratio `scale` at the device `origin` on both axes.
fn render(
    renderer: &HeadlessRenderer,
    scale: f64,
    origin: f64,
    paint: impl FnOnce(&mut Canvas),
) -> Vec<u8> {
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, f64::from(SIZE.0), f64::from(SIZE.1)),
        &Paint::fill(Color::BLACK),
    );
    canvas.scale(scale, scale);
    canvas.translate(origin / scale, origin / scale);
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

fn close(a: [u8; 4], b: [u8; 4]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 2)
}

/// The runs of pixels that are not black along a scan, each as its colour and length.
/// Panics on a pixel that is neither black nor one of `colors`: a band blended at a
/// fractional edge.
fn runs(
    case: &str,
    bytes: &[u8],
    scan: impl Iterator<Item = (u32, u32)>,
    colors: &[[u8; 4]],
) -> Vec<([u8; 4], u32)> {
    let mut runs = Vec::<([u8; 4], u32)>::new();
    let mut previous = BLACK;
    for (x, y) in scan {
        let read = pixel(bytes, x, y);
        if close(read, BLACK) {
            previous = BLACK;
            continue;
        }
        let color = colors
            .iter()
            .copied()
            .find(|color| close(read, *color))
            .unwrap_or_else(|| panic!("{case}: pixel ({x}, {y}) reads {read:?}, a blended edge"));
        match runs.last_mut() {
            Some((last, length)) if *last == color && previous == color => *length += 1,
            _ => runs.push((color, 1)),
        }
        previous = color;
    }
    runs
}

/// The device row and column through the middle of `rect` under `scale` at `origin`.
fn middle(rect: Rect<f64>, scale: f64, origin: f64) -> (u32, u32) {
    let device = |logical: f64| (logical * scale + origin) as u32;
    (
        device(rect.left().midpoint(rect.right())),
        device(rect.top().midpoint(rect.bottom())),
    )
}

fn row(y: u32) -> impl Iterator<Item = (u32, u32)> {
    (0..SIZE.0).map(move |x| (x, y))
}

fn column(x: u32) -> impl Iterator<Item = (u32, u32)> {
    (0..SIZE.1).map(move |y| (x, y))
}

fn side(color: Color) -> BorderSide {
    BorderSide::new(color, 1.0, BorderStyle::Solid)
}

/// A border of one logical pixel on a box at fractional edges: at ratios 1.25, 1.5 and 1.75
/// each side covers one device row or column, at 2.0 two, at four device origins, with no
/// pixel blended at an edge. A uniform border (one ring), a rounded one (a ring under a
/// radius), one whose sides differ in colour (four rectangles) and a border of a table's outer
/// edge alike: every side has the same device width. Drawn from the authored width, at 1.5 a
/// side covers one and a half pixels and its edges blend or round to one pixel on one side
/// and two on the other.
#[test]
fn a_one_logical_pixel_border_is_one_device_pixel() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let red = rgba(Color::RED);
    let sides = [Color::RED, Color::GREEN, Color::BLUE, Color::YELLOW];
    let (top, right, bottom, left) = (
        rgba(sides[0]),
        rgba(sides[1]),
        rgba(sides[2]),
        rgba(sides[3]),
    );
    for (scale, width) in RATIOS {
        let at = ratio(scale);
        for origin in ORIGINS {
            let (x, y) = middle(BOX, scale, origin);

            // A uniform border, square and rounded: one ring.
            for radius in [0.0, 3.0] {
                let case = format!("uniform, radius {radius}, ratio {scale}, origin {origin}");
                let decoration = BoxDecoration::new()
                    .set_border(Some(Border::all(side(Color::RED))))
                    .set_border_radius((radius > 0.0).then(|| BorderRadius::circular(radius)));
                let bytes = render(&renderer, scale, origin, |canvas| {
                    decoration.paint(canvas, BOX, at, DecorationPaintOptions::default());
                });
                let across = runs(&case, &bytes, row(y), &[red]);
                let down = runs(&case, &bytes, column(x), &[red]);
                assert_eq!(
                    (across, down),
                    (vec![(red, width); 2], vec![(red, width); 2]),
                    "{case}: each side is {width} device pixels"
                );
            }

            // A border whose sides differ in colour: four rectangles.
            let case = format!("four colours, ratio {scale}, origin {origin}");
            let decoration = BoxDecoration::new().set_border(Some(Border::new(
                Some(side(sides[0])),
                Some(side(sides[1])),
                Some(side(sides[2])),
                Some(side(sides[3])),
            )));
            let bytes = render(&renderer, scale, origin, |canvas| {
                decoration.paint(canvas, BOX, at, DecorationPaintOptions::default());
            });
            let colors = [top, right, bottom, left];
            assert_eq!(
                runs(&case, &bytes, row(y), &colors),
                vec![(left, width), (right, width)],
                "{case}: left and right"
            );
            assert_eq!(
                runs(&case, &bytes, column(x), &colors),
                vec![(top, width), (bottom, width)],
                "{case}: top and bottom"
            );

            // A table's outer edge goes through the same painter.
            let case = format!("table edge, ratio {scale}, origin {origin}");
            let bytes = render(&renderer, scale, origin, |canvas| {
                TableBorder::symmetric(BorderSide::NONE, side(Color::RED)).paint(
                    canvas,
                    BOX,
                    &[],
                    &[],
                    at,
                );
            });
            assert_eq!(
                (
                    runs(&case, &bytes, row(y), &[red]),
                    runs(&case, &bytes, column(x), &[red])
                ),
                (vec![(red, width); 2], vec![(red, width); 2]),
                "{case}: each side is {width} device pixels"
            );
        }
    }
}

/// A divider's band and a table's interior lines of one logical pixel: the band is the bottom
/// side of a border on a box one logical pixel high, as `Divider` paints it, and an interior
/// line is a line parallel to an axis with butt caps. Each covers one device row or column at
/// 1.25, 1.5 and 1.75 and two at 2.0, at four device origins and at fractional positions,
/// with no pixel blended at an edge. A fill one logical pixel high covers two device rows at
/// some of these positions, and a line of the authored width blends its edges.
#[test]
fn a_divider_and_a_line_of_one_logical_pixel_are_whole_device_pixels() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let red = rgba(Color::RED);
    for (scale, width) in RATIOS {
        let at = ratio(scale);
        for origin in ORIGINS {
            // The divider: a box one logical pixel high at three fractional tops.
            for top in [7.0, 7.3, 7.5, 7.75] {
                let case = format!("divider at {top}, ratio {scale}, origin {origin}");
                let line = Rect::from_ltrb(2.0, top, 30.0, top + 1.0);
                let decoration = BoxDecoration::new().set_border(Some(Border::new(
                    None,
                    None,
                    Some(side(Color::RED)),
                    None,
                )));
                let bytes = render(&renderer, scale, origin, |canvas| {
                    decoration.paint(canvas, line, at, DecorationPaintOptions::default());
                });
                let (x, _) = middle(line, scale, origin);
                assert_eq!(
                    runs(&case, &bytes, column(x), &[red]),
                    vec![(red, width)],
                    "{case}: the band is {width} device pixels"
                );
            }

            // A table's interior lines, one each way, at fractional positions.
            let case = format!("interior lines, ratio {scale}, origin {origin}");
            let grid = TableBorder::symmetric(side(Color::RED), BorderSide::NONE);
            let bytes = render(&renderer, scale, origin, |canvas| {
                grid.paint(canvas, BOX, &[5.35], &[7.6], at);
            });
            let device = |logical: f64| (logical * scale + origin) as u32;
            assert_eq!(
                runs(&case, &bytes, row(device(BOX.top() + 2.0)), &[red]),
                vec![(red, width)],
                "{case}: the vertical line is {width} device pixels"
            );
            assert_eq!(
                runs(&case, &bytes, column(device(BOX.left() + 2.0)), &[red]),
                vec![(red, width)],
                "{case}: the horizontal line is {width} device pixels"
            );
        }
    }
}
