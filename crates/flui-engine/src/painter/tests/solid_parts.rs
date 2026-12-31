//! The solid part of an opaque rounded box hides what lies beneath it in a
//! painter's-order early-Z pass (ADR-0427 §3), and changes no pixel.

use super::*;
use flui_foundation::geometry::{Point, RRect};
use flui_painting::{paint::Paint, styling::Color};

const SIZE: u32 = 128;

/// The frame `draw` records, read back, and the depths of its boxes in an early-Z pass
/// (`EarlyZState::box_depths`).
fn render(
    in_order: bool,
    draw: impl FnOnce(&mut FramePainter),
) -> (Vec<u8>, Option<Vec<(f32, bool)>>) {
    let (device, queue) = test_device_and_queue();
    let (target, _view) = crate::tests::support::create_target(
        &device,
        "Solid parts",
        SIZE,
        SIZE,
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        wgpu::TextureFormat::Rgba8Unorm,
        (SIZE, SIZE),
    );
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    painter.replay.early_z.draws_in_order = in_order;
    painter.begin_frame().expect("frame begins");
    draw(&mut painter);
    painter
        .render_to_texture(&target, &mut encoder)
        .expect("frame renders");
    painter.submit_encoder(encoder).expect("frame submits");
    painter.finish_frame();
    let pixels = crate::tests::support::readback_bytes(&device, &queue, &target, SIZE, SIZE);
    (pixels, painter.replay.early_z_box_depths())
}

/// Boxes, circles and bands of every opacity that lie on each other, some cut by a rectangle.
fn stack(painter: &mut FramePainter) {
    let round = |left, top, right, bottom, radius| {
        RRect::from_rect_circular(Rect::from_ltrb(left, top, right, bottom), radius)
    };
    let fill = |red, green, blue| Paint::fill(Color::rgb(red, green, blue));
    painter.draw_rect(
        Rect::from_ltrb(0.0, 0.0, 128.0, 128.0),
        &fill(240, 240, 240),
    );
    painter.draw_rrect(round(8.0, 8.0, 120.0, 100.0, 24.0), &fill(200, 30, 30));
    painter.draw_circle(Point::new(40.0, 50.0), 28.0, &fill(30, 160, 60));
    painter.draw_rrect(
        round(20.0, 30.0, 110.0, 90.0, 9.0),
        &Paint::fill(Color::rgba(20, 20, 200, 120)),
    );
    painter.draw_rrect(round(50.0, 40.0, 116.0, 120.0, 16.0), &fill(250, 210, 40));
    painter.draw_rrect(
        round(54.0, 44.0, 112.0, 116.0, 12.0),
        &Paint::stroke(Color::BLACK, 3.0),
    );
    painter.save();
    painter.clip_rect(
        Rect::from_ltrb(60.0, 60.0, 100.0, 126.0),
        flui_painting::paint::Clip::HardEdge,
    );
    painter.draw_rrect(round(56.0, 70.0, 108.0, 124.0, 20.0), &fill(90, 90, 90));
    painter.restore();
}

/// The stack draws alike in the early-Z pass, where a box hides what is under its solid part, and
/// in the ordered one, where nothing is hidden.
///
/// Red-check: leave the corners out of `solid_part`, and the pixels past an arc take its colour;
/// give a part its box's own depth, and two stand at one.
///
/// ```diff
/// src/replay/flush/early_z.rs
/// -const CORNER: f32 = 1.0 - std::f32::consts::FRAC_1_SQRT_2;
/// +const CORNER: f32 = 0.0;
/// ```
///
/// ```diff
/// src/replay/flush/early_z/layout.rs
///  if let Some(bounds) = solid {
/// -let depth = self.depths.nearer();
/// -self.add_opaque(bounds, rect, depth);
/// +self.add_opaque(bounds, rect, depth_z);
/// ```
#[test]
fn a_solid_part_hides_what_is_under_it_and_changes_no_pixel() {
    let (hidden, depths) = render(false, stack);
    let (ordered, none) = render(true, stack);
    assert_eq!(none, None, "the ordered route has no depths");
    // The page; then each box, and right before it the solid part of an opaque one, in front of
    // the box and behind whatever is painted next.
    let depths = depths.expect("boxes alone take the early-Z route");
    let opaque: Vec<bool> = depths.iter().map(|&(_, is_opaque)| is_opaque).collect();
    let (part, whole) = (true, false);
    assert_eq!(
        opaque,
        [
            part, whole, part, whole, part, whole, whole, part, whole, whole, part
        ]
    );
    assert!(
        depths.iter().all(|&(depth, _)| depth > 0.0 && depth < 1.0)
            && depths.windows(2).all(|pair| pair[1].0 < pair[0].0),
        "each stands before the last and within the target: {depths:?}"
    );
    // The two routes cover an arc by shaders of their own, which a card may round a level apart.
    let differing: Vec<_> = std::iter::zip(hidden.as_chunks::<4>().0, ordered.as_chunks::<4>().0)
        .enumerate()
        .filter(|(_, (one, other))| std::iter::zip(*one, *other).any(|(a, b)| a.abs_diff(*b) > 1))
        .map(|(at, (one, other))| (at as u32 % SIZE, at as u32 / SIZE, *one, *other))
        .collect();
    assert!(
        differing.is_empty(),
        "{} pixels: {:?}",
        differing.len(),
        &differing[..8.min(differing.len())]
    );
}
