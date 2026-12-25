//! A layer blur that carries the edge of its content on (`TileMode::Clamp`) wherever the content
//! lies (ADR-0447).

use super::textured_vertices::{SIZE, painter, render_with};
use super::{READBACK_FORMAT, pixel_at};
use crate::record::command_ir::ImageFilterSpec;
use flui_foundation::geometry::Rect;
use flui_painting::{
    paint::{Paint, TileMode},
    styling::Color,
};

/// A box four viewports wide whose half towards the viewport is of two colours, blurred, with
/// `offset` between it and the viewport along each axis.
fn blurred(sigma: f32, [x, y]: [f64; 2]) -> Vec<u8> {
    let side = f64::from(SIZE);
    render_with(&mut painter(), |painter| {
        painter.save_layer_with_image_filter(ImageFilterSpec::Blur {
            sigma_x: sigma,
            sigma_y: sigma,
            tile_mode: TileMode::Clamp,
        });
        // The viewport's middle is where the two colours meet along an axis the box is not moved on.
        let content = Rect::from_xywh(x - 1.5 * side, y - 1.5 * side, 4.0 * side, 4.0 * side);
        let middle = [content.left() + 2.0 * side, content.top() + 2.0 * side];
        painter.draw_rect(content, &Paint::fill(Color::BLUE));
        for (rect, color) in [
            (
                Rect::from_ltrb(content.left(), content.top(), middle[0], middle[1]),
                Color::RED,
            ),
            (
                Rect::from_ltrb(middle[0], middle[1], content.right(), content.bottom()),
                Color::GREEN,
            ),
        ] {
            painter.draw_rect(rect, &Paint::fill(color));
        }
        painter.restore_layer();
    })
}

/// Past the kernel's reach from its content the blur shows the edge of it, and shows the same
/// however far the content goes on: beside the viewport, above it and past its corner.
///
/// Red-check: leave out the frame of its own `queue_image_filter` gives the input of a clamped
/// blur, and the layer is dropped once its content is a viewport away.
#[test]
fn a_clamped_blur_fills_the_viewport_however_far_its_content_is() {
    const { assert!(matches!(READBACK_FORMAT, wgpu::TextureFormat::Rgba8Unorm)) };
    for sigma in [2.0, 9.0] {
        for (axis, towards) in [
            ("beside", [-1.0, 0.0]),
            ("on the other side", [1.0, 0.0]),
            ("above", [0.0, -1.0]),
            ("below", [0.0, 1.0]),
            ("past a corner", [-1.0, 1.0]),
        ] {
            // The far edge of the box is 2.5 viewports from the origin and the near one 1.5, and
            // whole steps of 64 keep the texels of a halved level where they are.
            let at = |viewports: f64| {
                let apart = f64::from(SIZE) * (viewports + 2.5);
                blurred(sigma, towards.map(|sign| sign * apart))
            };
            let near = at(1.0);
            assert!(
                near.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255),
                "{axis}, sigma {sigma}: the viewport is filled"
            );
            if towards.contains(&0.0) {
                let [first, last] = [pixel_at(&near, SIZE, 0, 0), pixel_at(&near, SIZE, 63, 63)];
                assert_ne!(first, last, "{axis}: the edge has two colours");
            }
            for viewports in [2.0, 5.0, 1000.0] {
                assert!(
                    at(viewports) == near,
                    "{axis}, sigma {sigma}: another picture {viewports} viewports away"
                );
            }
        }
    }
}
