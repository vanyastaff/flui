//! Which route a stroke of a rounded rectangle takes off the device grid.

use flui_foundation::geometry::{Offset, RRect, Rect};
use flui_painting::{paint::Paint, styling::Color};

use super::FramePainter;
use crate::record::command_ir::DrawItem;

/// The band widths of the instances a stroke of `rrect`, turned by 17
/// degrees, records into the rectangle batch.
fn recorded_bands(rrect: RRect, width: f64) -> Vec<f32> {
    let (device, queue) = crate::tests::support::noop_device_and_queue();
    let mut painter =
        FramePainter::with_shared_device(device, queue, wgpu::TextureFormat::Rgba8Unorm, (64, 64));
    painter.begin_frame().expect("begin_frame");
    painter.translate(Offset::new(32.0, 32.0));
    painter.rotate(17.0_f32.to_radians());
    painter.draw_rrect(rrect, &Paint::stroke(Color::BLACK, width));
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

/// The band shader grows a band thinner than a pixel about its centre line,
/// which holds only while the box around it spans a pixel: a stroke of a box
/// under a pixel across keeps the tessellated route, and one of a box a pixel
/// across or more is one band instance.
#[test]
fn a_band_is_an_instance_only_around_a_box_a_pixel_across() {
    let thin = RRect::from_rect_circular(Rect::from_ltrb(-0.3, -10.0, 0.3, 10.0), 0.2);
    assert_eq!(recorded_bands(thin, 0.1), Vec::<f32>::new());

    let wide = RRect::from_rect_circular(Rect::from_ltrb(-1.5, -10.0, 1.5, 10.0), 0.2);
    assert_eq!(recorded_bands(wide, 0.1), vec![0.1_f32]);
}
