//! The Gaussian kernel radius of one blur pass, as the pass driver and its
//! CPU oracle count it.

use flui_painting::paint::{ImageFilter, MAX_BLUR_RADIUS};

/// The texels a Gaussian pass of `sigma` (in its texels) reads on each side
/// of a pixel along its axis: three of
/// [`ImageFilter::blur_kernel_sigma`] rounded up
/// ([`ImageFilter::blur_kernel_radius`]), cut at [`MAX_BLUR_RADIUS`]. The
/// pass scans `[-r..=r]`, `2r + 1` taps; a blur whose kernel is wider halves
/// its input first, so the pass it runs takes a smaller sigma.
///
/// `0` for a sigma that is not positive.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the radius lies in 0..=MAX_BLUR_RADIUS"
)]
#[must_use]
pub(crate) fn kernel_radius(sigma: f32) -> u32 {
    ImageFilter::blur_kernel_radius(f64::from(sigma)).min(f64::from(MAX_BLUR_RADIUS)) as u32
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::{Matrix4, Rect};
    use flui_layer::{BackdropFilterLayer, Closure, ImageFilterLayer, Layer, read_closure};
    use flui_painting::paint::{BlendMode, ImageFilter, TileMode};

    use super::kernel_radius;

    /// The full-resolution Gaussian taps, the halved Gaussian's and the Dual
    /// Kawase pyramid's reach (the blurs `ImageFilter::desired_kawase_levels`
    /// sends to the pyramid: near-isotropic past 12 with `Decal` or `Clamp`
    /// edges, at the shallowest depth from 3 to 5 that draws the sigma) stay
    /// inside what `read_closure` declares for a backdrop in every tile mode,
    /// which addresses its edge at the read; a layer's blur whose tile mode is
    /// not `Decal` fills its whole demand and is `Closure::Unbounded`.
    #[test]
    fn the_renderer_kernel_stays_inside_read_closure() {
        let bounds = Rect::from_xywh(100.0, 100.0, 50.0, 50.0);
        for tile_mode in [
            TileMode::Decal,
            TileMode::Clamp,
            TileMode::Repeat,
            TileMode::Mirror,
        ] {
            for sigma in [0.5_f32, 1.0, 2.0, 3.3, 8.0, 13.0, 25.0, 100.0] {
                for scale in [0.25, 0.5, 1.0, 2.0, 3.0] {
                    let layer = Layer::from(BackdropFilterLayer::new(
                        ImageFilter::blur_with_tile_mode(
                            f64::from(sigma),
                            f64::from(sigma),
                            tile_mode,
                        ),
                        BlendMode::SrcOver,
                        bounds,
                    ));
                    let ctm = Matrix4::scaling(scale, scale, 1.0);
                    let Closure::Bounded { reads, writes } = read_closure(&layer, &ctm, Rect::ZERO)
                    else {
                        panic!("a {tile_mode:?} backdrop blur under a scale has a bounded closure");
                    };
                    let device_sigma = f64::from(sigma) * scale;
                    let (rx, ry) =
                        ImageFilter::blur_renderer_reach(device_sigma, device_sigma, tile_mode);
                    #[expect(
                        clippy::cast_possible_truncation,
                        reason = "the test's device sigmas are at most 300"
                    )]
                    let taps = rx
                        .max(ry)
                        .max(f64::from(kernel_radius(device_sigma as f32)));
                    assert!(
                        reads.left() <= writes.left() - taps
                            && reads.top() <= writes.top() - taps
                            && reads.right() >= writes.right() + taps
                            && reads.bottom() >= writes.bottom() + taps,
                        "{tile_mode:?} sigma {sigma}, scale {scale}: reads {reads:?} miss {taps} reach around {writes:?}"
                    );
                }
            }
        }

        for tile_mode in [TileMode::Clamp, TileMode::Repeat, TileMode::Mirror] {
            let layer = Layer::from(ImageFilterLayer::new(ImageFilter::blur_with_tile_mode(
                6.0, 6.0, tile_mode,
            )));
            assert_eq!(
                read_closure(&layer, &Matrix4::IDENTITY, bounds),
                Closure::Unbounded,
                "a layer's {tile_mode:?} blur fills outside its content and is Unbounded"
            );
        }
    }
}
