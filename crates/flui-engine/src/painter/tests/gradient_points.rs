//! Which gradients take points through the painter (ADR-0525 §3): those that cover the pixels to
//! pay for them, whatever they fill and however they are turned.

use super::clip_frames::Stage;
use crate::{
    painter::FramePainter, record::effects::gradient_header::GradientHeader,
    tests::support::shaped_paragraph,
};
use flui_foundation::geometry::{Offset, Point, Rect};
use flui_painting::{
    FontCollection, GlyphFill,
    paint::{Paint, Path, Shader},
    styling::{Color, ColorRamp, LinearGradient},
    typography::{TextSpan, TextStyle},
};

/// The points of black to white, 65, stand where so many stops would, and take 32 pixels each step.
const POINTS: usize = 33;
const PIXELS_OF_POINTS: f64 = 64.0 * 32.0;

/// Red-check: count the pixels of the box around a turned shape in `dispatch_shader`, or leave
/// the text route's pixels per unit out of `ParagraphGradients::run_fill`.
///
/// ```diff
/// src/record/batches/gradients/dispatch.rs
/// -pixels: bounds.width() * bounds.height() * across.cross(down).z.abs(),
/// +pixels: device_bounds.width() * device_bounds.height(),
/// ```
///
/// ```diff
/// src/record/batches/text/fill.rs
/// -let pixels = bounds.width() * bounds.height() * route.pixels_in_a_unit();
/// +let pixels = bounds.width() * bounds.height();
/// ```
#[test]
fn a_gradient_takes_points_for_the_pixels_it_covers() {
    let ramp = ColorRamp::from([Color::BLACK, Color::WHITE]);
    let shader = Shader::simple_linear(Offset::ZERO, Offset::new(512.0, 0.0), ramp.clone());
    let paint = Paint::fill(Color::WHITE).with_shader(shader);
    let bar = Rect::from_xywh(0.0, 0.0, 512.0, 2.0);
    let wedge = Path::polygon(&[
        Point::new(0.0, 0.0),
        Point::new(512.0, 1.0),
        Point::new(0.0, 2.0),
    ]);
    let style = TextStyle::new()
        .with_font_size(14.0)
        .with_gradient(LinearGradient::horizontal(ramp));
    // The first letter is in the text's own colour, so the gradient is a run's.
    let label = TextSpan::styled(".", TextStyle::new().with_font_size(14.0))
        .with_child(TextSpan::styled("label", style));
    let text = shaped_paragraph(&FontCollection::new(), label);
    let filled = text.runs().find_map(|run| match run.fill() {
        Some(GlyphFill::Gradient(gradient)) => Some(gradient.bounds()),
        _ => None,
    });
    let filled = filled.expect("the text has a gradient");
    let area = |bounds: Rect<f64>| bounds.width() * bounds.height();
    // A path's gradient lies over the half pixel around it too.
    type Draw<'a> = &'a dyn Fn(&mut FramePainter);
    let fills: [(&str, f64, usize, Draw<'_>); 3] = [
        ("bar", area(bar), 0, &|painter| {
            painter.draw_rect(bar, &paint);
        }),
        ("wedge", 513.0 * 3.0, GradientHeader::STOPS, &|painter| {
            painter.draw_path(&wedge, &paint);
        }),
        ("text", area(filled), GradientHeader::STOPS, &|painter| {
            painter.draw_paragraph(&text, Point::new(0.0, 0.0), Color::WHITE);
        }),
    ];
    let mut stage = Stage::new((64, 64));
    for (fill, area, header, draw) in fills {
        for (covered, taken) in [(0.7, 2), (1.6, POINTS)] {
            let scale = (covered * PIXELS_OF_POINTS / area).sqrt() as f32;
            for turn in [0.0, 0.8] {
                let mut stops = 0;
                let frame = stage.next_frame(|painter| {
                    painter.rotate(turn);
                    painter.scale(scale, scale);
                    draw(painter);
                    stops = painter.current_segment.current_gradient_stops.len();
                });
                frame.expect("the frame draws");
                assert_eq!(
                    stops,
                    taken + header,
                    "{fill} on {covered} of the pixels, turned by {turn}"
                );
            }
        }
    }
}
