//! What a filter's closure declares it reads and writes: a backdrop blur
//! reads its kernel's reach whatever its tile mode, a layer's tiled blur
//! fills its whole demand, and a morphology reads at most
//! `MAX_MORPHOLOGY_RADIUS`.

use flui_foundation::geometry::{Matrix4, Rect};
use flui_layer::{BackdropFilterLayer, Closure, ImageFilterLayer, Layer, read_closure};
use flui_painting::paint::{BlendMode, ImageFilter, MAX_MORPHOLOGY_RADIUS, TileMode};

const BOUNDS: Rect<f64> = Rect::from_ltrb(100.0, 100.0, 150.0, 150.0);

fn closure_of(layer: Layer) -> Closure {
    read_closure(&layer, &Matrix4::IDENTITY, BOUNDS)
}

/// A backdrop blur reads the backdrop its kernel's reach around its bounds
/// and addresses its tile mode at the edge of that read, so every tile mode
/// reads what a `Decal` blur reads: the 13-texel kernel of sigma 4 and the
/// pixel its taps round into.
#[test]
fn a_backdrop_blur_reads_its_kernels_reach_in_every_tile_mode() {
    for mode in [
        TileMode::Decal,
        TileMode::Clamp,
        TileMode::Repeat,
        TileMode::Mirror,
    ] {
        let closure = closure_of(Layer::from(BackdropFilterLayer::new(
            ImageFilter::blur_with_tile_mode(4.0, 4.0, mode),
            BlendMode::SrcOver,
            BOUNDS,
        )));
        assert_eq!(
            closure,
            Closure::Bounded {
                reads: BOUNDS.expand(ImageFilter::blur_kernel_radius(4.0) + 1.0),
                writes: BOUNDS,
            },
            "{mode:?}"
        );
    }
}

/// A layer's blur that tiles its content fills its whole demand past the
/// content, so damage that meets it takes everything; its `Decal` blur
/// writes its kernel's reach around the content.
#[test]
fn a_layers_tiled_blur_fills_its_demand() {
    for mode in [TileMode::Clamp, TileMode::Repeat, TileMode::Mirror] {
        assert_eq!(
            closure_of(Layer::from(ImageFilterLayer::new(
                ImageFilter::blur_with_tile_mode(4.0, 4.0, mode)
            ))),
            Closure::Unbounded,
            "{mode:?}"
        );
    }
    let Closure::Bounded { writes, .. } = closure_of(Layer::from(ImageFilterLayer::new(
        ImageFilter::blur_with_tile_mode(4.0, 4.0, TileMode::Decal),
    ))) else {
        panic!("a Decal blur's closure is bounded");
    };
    assert!(
        writes.contains_rect(&BOUNDS.expand(ImageFilter::blur_kernel_radius(4.0))),
        "{writes:?}"
    );
}

/// A dilate or erode past `MAX_MORPHOLOGY_RADIUS` reads and writes that
/// radius and no more, as the renderer cuts it, on a layer and on a
/// backdrop.
#[test]
fn a_morphology_past_its_limit_reaches_the_limit() {
    let limit = MAX_MORPHOLOGY_RADIUS;
    for filter in [ImageFilter::dilate(600.0), ImageFilter::erode(600.0)] {
        assert_eq!(
            closure_of(Layer::from(ImageFilterLayer::new(filter.clone()))),
            Closure::Bounded {
                reads: BOUNDS.expand(limit),
                writes: BOUNDS.expand(limit),
            },
            "{filter:?} on a layer"
        );
        assert_eq!(
            closure_of(Layer::from(BackdropFilterLayer::new(
                filter.clone(),
                BlendMode::SrcOver,
                BOUNDS,
            ))),
            Closure::Bounded {
                reads: BOUNDS.expand(limit + 1.0),
                writes: BOUNDS,
            },
            "{filter:?} on a backdrop"
        );
    }
}
