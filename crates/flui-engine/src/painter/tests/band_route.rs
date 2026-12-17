//! Which route a band thinner than a pixel takes off the device grid.

use flui_foundation::geometry::{Matrix4, Offset, RRect, Rect};
use flui_painting::{paint::Paint, styling::Color};

use super::FramePainter;
use crate::record::command_ir::DrawItem;

/// How a row places its band about the target's centre.
#[derive(Clone, Copy, Debug)]
enum Placement {
    /// Turned by 17 degrees.
    Turned,
    /// Scaled by `(sx, sy)`, then turned by 17 degrees.
    TurnedAndScaled(f32, f32),
    /// Skewed so that device `x` moves by three times local `y`: the box's
    /// edges `x = ±a` lie `2a / √10` device pixels apart.
    Skewed,
}

/// How a row draws its band.
#[derive(Clone, Copy, Debug)]
enum Band {
    /// A stroke of `width` around the rounded rectangle `rect`.
    Stroke(Rect<f64>, f64),
    /// A `draw_drrect` ring whose outer box is `rect`, `width` thick.
    Ring(Rect<f64>, f64),
}

/// The band widths of the instances the row's draw records into the
/// rectangle batch.
fn recorded_bands(placement: Placement, band: Band) -> Vec<f32> {
    let (device, queue) = crate::tests::support::noop_device_and_queue();
    let mut painter =
        FramePainter::with_shared_device(device, queue, wgpu::TextureFormat::Rgba8Unorm, (64, 64));
    painter.begin_frame().expect("begin_frame");
    painter.translate(Offset::new(32.0, 32.0));
    match placement {
        Placement::Turned => painter.rotate(17.0_f32.to_radians()),
        Placement::TurnedAndScaled(sx, sy) => {
            painter.rotate(17.0_f32.to_radians());
            painter.scale(sx, sy);
        }
        Placement::Skewed => painter.transform(&Matrix4::new(
            1.0, 0.0, 0.0, 0.0, 3.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        )),
    }
    match band {
        Band::Stroke(rect, width) => painter.draw_rrect(
            RRect::from_rect_circular(rect, 0.2),
            &Paint::stroke(Color::BLACK, width),
        ),
        Band::Ring(rect, width) => {
            let outer = RRect::from_rect_circular(rect, 0.2);
            painter.draw_drrect(outer, outer.inflate(-width), &Paint::fill(Color::BLACK));
        }
    }
    painter
        .draw_order
        .iter()
        .filter_map(|item| match item {
            DrawItem::Segment(segment) => Some(&**segment),
            _ => None,
        })
        .chain(std::iter::once(&*painter.current_segment))
        .flat_map(|segment| segment.rect_batch.instances.iter())
        .map(|instance| instance.stroke_width)
        .filter(|&width| width > 0.0)
        .collect()
}

/// The band shader draws each side of a band thinner than a pixel one pixel
/// wide about its centre line, reaching a pixel either side of it, so a band
/// is one instance only where its box keeps opposite centre lines two device
/// pixels apart on both axes, measured across the edges under any rotation,
/// scale or skew. Elsewhere it keeps the tessellated route.
#[test]
fn a_thin_band_is_an_instance_only_where_its_sides_stay_two_pixels_apart() {
    let box_across = |across: f64, along: f64| {
        Rect::from_ltrb(-across / 2.0, -along / 2.0, across / 2.0, along / 2.0)
    };
    let tall = |across: f64| box_across(across, 20.0);
    let wide = |across: f64| {
        let rect = box_across(across, 20.0);
        Rect::from_ltrb(rect.top(), rect.left(), rect.bottom(), rect.right())
    };
    let rows = [
        // Each label is how far apart the centre lines of opposite sides lie,
        // in device pixels. A stroke's outer box is its rectangle grown by
        // half the width, so the lines lie the rectangle's size apart; a
        // ring's lie its outer box less its width apart.
        (
            "sides 0.6 apart",
            Placement::Turned,
            Band::Stroke(tall(0.6), 0.1),
            false,
        ),
        (
            "sides 1.6 apart",
            Placement::Turned,
            Band::Stroke(tall(1.6), 0.1),
            false,
        ),
        (
            "sides 2.2 apart",
            Placement::Turned,
            Band::Stroke(tall(2.2), 0.1),
            true,
        ),
        (
            "sides 0.6 apart on y",
            Placement::Turned,
            Band::Stroke(wide(0.6), 0.1),
            false,
        ),
        (
            "sides 2.2 apart on y",
            Placement::Turned,
            Band::Stroke(wide(2.2), 0.1),
            true,
        ),
        (
            "sides 6 apart under a scale",
            Placement::TurnedAndScaled(10.0, 1.0),
            Band::Stroke(tall(0.6), 0.05),
            true,
        ),
        (
            "sides 1.5 apart under a scale",
            Placement::TurnedAndScaled(2.5, 1.0),
            Band::Stroke(tall(0.6), 0.05),
            false,
        ),
        (
            "sides 6 apart on y under a scale",
            Placement::TurnedAndScaled(1.0, 10.0),
            Band::Stroke(wide(0.6), 0.05),
            true,
        ),
        // The skew divides the distance across `x` by √10.
        (
            "sides 0.76 apart under a skew",
            Placement::Skewed,
            Band::Stroke(tall(2.4), 0.1),
            false,
        ),
        (
            "sides 2.53 apart under a skew",
            Placement::Skewed,
            Band::Stroke(tall(8.0), 0.1),
            true,
        ),
        (
            "ring sides 0.5 apart",
            Placement::Turned,
            Band::Ring(tall(0.6), 0.1),
            false,
        ),
        (
            "ring sides 1.6 apart",
            Placement::Turned,
            Band::Ring(tall(1.7), 0.1),
            false,
        ),
        (
            "ring sides 2.2 apart",
            Placement::Turned,
            Band::Ring(tall(2.3), 0.1),
            true,
        ),
    ];
    for (row, placement, band, instance) in rows {
        let width = match band {
            Band::Stroke(_, width) | Band::Ring(_, width) => width as f32,
        };
        let expected = if instance { vec![width] } else { Vec::new() };
        assert_eq!(recorded_bands(placement, band), expected, "{row}");
    }
}
