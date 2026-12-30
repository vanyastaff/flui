//! Blurs whose kernel a map turns or shears off the device axes, against the
//! Gaussian they state (ADR-0447 §5).

use flui_foundation::geometry::{Matrix4, Offset, Rect};
use flui_layer::{BackdropFilterLayer, SceneBuilder, TransformLayer};
use flui_painting::{
    Canvas,
    paint::{BlendMode, FilterLength, ImageFilter, Paint, TileMode},
    styling::Color,
};

use super::gpu_tests::normal_cdf;

const SIDE: u32 = 160;
const BLOCK: Rect<f64> = Rect::from_ltrb(-36.0, -20.0, 36.0, 20.0);
/// Covers the frame under every map of the cases.
const EVERYWHERE: Rect<f64> = Rect::from_ltrb(-400.0, -400.0, 400.0, 400.0);

/// How much of a pixel at `at`, in the space of the blur, a blur of `sigma` leaves of [`BLOCK`].
fn stated(at: Offset<f64>, sigma: [f64; 2]) -> f64 {
    let along = |at: f64, start: f64, end: f64, sigma: f64| {
        normal_cdf((end - at) / sigma) - normal_cdf((start - at) / sigma)
    };
    along(at.dx, BLOCK.left(), BLOCK.right(), sigma[0])
        * along(at.dy, BLOCK.top(), BLOCK.bottom(), sigma[1])
}

/// A block drawn and blurred in a turned or sheared space has the levels of the stated Gaussian in
/// that space, for a streak and a wide blur alike: the edges the blur is wide across are as soft as
/// it says, and those it is narrow across as sharp, within three of 255 levels. A long thin streak is
/// softer across by what its halvings add.
///
/// Red-check: leave the correlation out of the lowered pass.
/// ```diff
/// src/record/filter_chain.rs
/// -                let correlation = kernel.correlation() as f32;
/// +                let correlation = 0.0_f32;
/// ```
#[test]
fn a_blur_off_the_device_axes_is_the_stated_gaussian() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let middle = Matrix4::translation(f64::from(SIDE) / 2.0, f64::from(SIDE) / 2.0, 0.0);
    let turned = |angle: f64| middle * Matrix4::rotation_z(angle);
    let eighth = std::f64::consts::FRAC_PI_4;
    let mut misses = Vec::new();
    // One halving along each axis adds a variance of a pixel and a half to a thin streak as long as this.
    let halved = 1.5_f64;
    for (case, map, sigma, softened) in [
        (
            "a streak turned by an eighth",
            turned(eighth),
            [12.0, 1.0],
            0.0,
        ),
        (
            "a streak turned the other way",
            turned(-eighth),
            [12.0, 1.0],
            0.0,
        ),
        ("a steep streak", turned(1.2), [12.0, 1.0], 0.0),
        ("a shallow streak", turned(0.1), [14.0, 1.0], 0.0),
        ("a short blur", turned(0.5), [3.0, 1.0], 0.0),
        ("a wide blur", turned(0.5), [16.0, 6.0], 0.0),
        ("a wide blur the other way", turned(-0.9), [16.0, 6.0], 0.0),
        ("a halved streak", turned(0.5), [60.0, 6.0], 0.0),
        (
            "a sheared blur",
            middle * Matrix4::skew_2d(0.6, 0.0),
            [6.0, 6.0],
            0.0,
        ),
        ("a halved thin streak", turned(eighth), [60.0, 1.0], halved),
    ] {
        for (path, is_backdrop) in [("a subtree's", false), ("a backdrop's", true)] {
            let filter = ImageFilter::Blur {
                sigma_x: FilterLength::new(sigma[0]),
                sigma_y: FilterLength::new(sigma[1]),
                // The page around the block goes on past the frame a backdrop reads.
                tile_mode: if is_backdrop {
                    TileMode::Clamp
                } else {
                    TileMode::Decal
                },
            };
            let mut canvas = Canvas::new();
            canvas.draw_rect(BLOCK, &Paint::fill(Color::BLACK));
            let mut builder = SceneBuilder::new();
            builder.push_transform(TransformLayer::at_rest(map));
            if is_backdrop {
                builder.add_picture(canvas.finish());
                builder.add(BackdropFilterLayer::new(filter, BlendMode::Src, EVERYWHERE));
            } else {
                builder.push_image_filter(filter);
                builder.add_picture(canvas.finish());
            }
            let pixels = renderer
                .render_scene(&builder.build(), (SIDE, SIDE))
                .expect("a turned blur is drawn");

            let back = map.try_inverse().expect("a turn or a shear has an inverse");
            let drawn = [sigma[0], (sigma[1] * sigma[1] + softened).sqrt()];
            let mut worst = (0.0, (0, 0));
            for (index, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
                let (x, y) = (index as u32 % SIDE, index as u32 / SIDE);
                let at = Offset::new(f64::from(x) + 0.5, f64::from(y) + 0.5);
                let (dx, dy) = back.transform_point(at.dx, at.dy);
                let expected = 255.0 * (1.0 - stated(Offset::new(dx, dy), drawn));
                let miss = (f64::from(pixel[0]) - expected).abs();
                if miss > worst.0 {
                    worst = (miss, (x, y));
                }
            }
            if worst.0 > 3.0 {
                misses.push((path, case, worst));
            }
        }
    }
    assert!(misses.is_empty(), "levels off, and where: {misses:?}");
}
