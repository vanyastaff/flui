//! Shapes thinner than a pixel in a painter's-order early-Z segment: the
//! circle `thin_shape_coverage` reads back beside three squares takes
//! `rect_rounded_z.wgsl`, which draws a thin box as
//! `rect_instanced.wgsl` does.

use super::*;
use flui_foundation::geometry::{Offset, Point, RRect, Radius};
use flui_painting::{paint::Paint, styling::Color};

/// The frame `draw` records, read back, and whether an early-Z pass drew a box or a circle
/// of it through the compact rounded shader.
fn render(draw: impl FnOnce(&mut FramePainter)) -> (Vec<u8>, bool) {
    let (device, queue) = test_device_and_queue();
    let (target, _view) = crate::tests::support::create_target(
        &device,
        "Thin early-Z route",
        64,
        64,
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        wgpu::TextureFormat::Rgba8Unorm,
        (64, 64),
    );
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    painter.begin_frame().expect("frame begins");
    draw(&mut painter);
    painter
        .render_to_texture(&target, &mut encoder)
        .expect("frame renders");
    painter.submit_encoder(encoder).expect("frame submits");
    painter.finish_frame();
    let pixels = crate::tests::support::readback_bytes(&device, &queue, &target, 64, 64);
    (pixels, painter.replay.compact_box_drawn())
}

/// An opaque square on whole device pixels at `(left, 2)`, four pixels a side.
fn square(painter: &mut FramePainter, left: f64) {
    painter.draw_rect(
        Rect::from_ltrb(left, 2.0, left + 4.0, 6.0),
        &Paint::fill(Color::BLACK),
    );
}

#[test]
fn a_thin_circle_beside_squares_takes_the_compact_rounded_shader() {
    let (_, compact) = render(|painter| {
        painter.save();
        painter.translate(Offset::new(32.5, 32.5));
        painter.draw_circle(Point::new(0.0, 0.0), 0.25, &Paint::fill(Color::BLACK));
        painter.restore();
        for left in [2.0, 8.0, 14.0] {
            square(painter, left);
        }
    });
    assert!(compact, "the circle is drawn by the compact rounded shader");
}

/// A box off the grid is an instance whose translate is its device origin,
/// and the compact rounded shader takes only an instance with none, so a thin
/// box reaches it only with its top left corner on the target's: there its
/// grown fringe falls outside the target, and no area oracle holds its sum.
/// The compact shader draws it as `rect_instanced.wgsl` does instead, which
/// `thin_shape_coverage` holds against the area.
#[test]
fn a_thin_rounded_box_at_the_origin_draws_alike_in_the_compact_rounded_shader() {
    let thin_box = |painter: &mut FramePainter| {
        painter.draw_rrect(
            RRect::new(
                Rect::from_ltrb(0.0, 0.0, 0.7, 24.0),
                Radius::circular(0.35),
                Radius::circular(0.2),
                Radius::circular(0.1),
                Radius::circular(0.3),
            ),
            &Paint::fill(Color::BLACK),
        );
    };
    let (compact, rounded) = render(|painter| {
        thin_box(painter);
        for left in [40.0, 46.0, 52.0] {
            square(painter, left);
        }
    });
    assert!(
        rounded,
        "the box beside three squares is drawn by the compact rounded shader"
    );
    let (alone, rounded) = render(thin_box);
    assert!(
        !rounded,
        "the box alone is drawn by the rect instance shader"
    );
    for y in 0..26 {
        for x in 0..2 {
            let at = (y * 64 + x) * 4;
            assert!(
                compact[at + 3].abs_diff(alone[at + 3]) <= 1,
                "pixel ({x}, {y}): compact {:?}, alone {:?}",
                &compact[at..at + 4],
                &alone[at..at + 4],
            );
        }
    }
}
