//! What a filter's closure declares it reads and writes: a backdrop blur
//! reads its kernel's reach whatever its tile mode, a layer's tiled blur
//! fills its whole demand, and a morphology reads at most
//! `MAX_MORPHOLOGY_RADIUS`.

use flui_foundation::geometry::{Matrix4, Rect};
use flui_layer::{BackdropFilterLayer, Closure, ImageFilterLayer, Layer, read_closure};
use flui_painting::paint::{
    BlendMode, BlurAxis, BlurKernel, FilterLength, ImageFilter, ImageSampling, ImageTransform,
    MAX_MORPHOLOGY_RADIUS, TileMode,
};

const BOUNDS: Rect<f64> = Rect::from_ltrb(100.0, 100.0, 150.0, 150.0);

fn closure_of(layer: Layer) -> Closure {
    read_closure(&layer, &Matrix4::IDENTITY, BOUNDS)
}

/// A backdrop blur reads the backdrop its kernel's reach around its bounds
/// and addresses its tile mode at the edge of that read, so every tile mode
/// reads what a `Decal` blur reads: `BlurAxis::reach` and the pixel its
/// output edge rounds into.
#[test]
fn a_backdrop_blur_reads_its_kernels_reach_in_every_tile_mode() {
    for mode in [
        TileMode::Decal,
        TileMode::Clamp,
        TileMode::Repeat,
        TileMode::Mirror,
    ] {
        let closure = closure_of(Layer::from(BackdropFilterLayer::new(
            ImageFilter::blur_with_tile_mode(FilterLength::new(4.0), FilterLength::new(4.0), mode),
            BlendMode::SrcOver,
            BOUNDS,
        )));
        assert_eq!(
            closure,
            Closure::Bounded {
                reads: BOUNDS.expand(BlurAxis::of(4.0).reach() + 1.0),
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
                ImageFilter::blur_with_tile_mode(
                    FilterLength::new(4.0),
                    FilterLength::new(4.0),
                    mode
                )
            ))),
            Closure::Unbounded,
            "{mode:?}"
        );
    }
    let Closure::Bounded { writes, .. } = closure_of(Layer::from(ImageFilterLayer::new(
        ImageFilter::blur_with_tile_mode(
            FilterLength::new(4.0),
            FilterLength::new(4.0),
            TileMode::Decal,
        ),
    ))) else {
        panic!("a Decal blur's closure is bounded");
    };
    assert!(
        writes.contains_rect(&BOUNDS.expand(BlurAxis::of(4.0).reach())),
        "{writes:?}"
    );
}

/// A dilate or erode past `MAX_MORPHOLOGY_RADIUS` reads and writes that
/// radius and no more, as the renderer cuts it, on a layer and on a
/// backdrop.
#[test]
fn a_morphology_past_its_limit_reaches_the_limit() {
    let limit = MAX_MORPHOLOGY_RADIUS;
    for filter in [
        ImageFilter::dilate(FilterLength::new(600.0)),
        ImageFilter::erode(FilterLength::new(600.0)),
    ] {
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

/// A morphology turned off the device axes is drawn by the box around it
/// (ADR-0447 §5), so its closure reaches that box and, within the
/// pixel an edge rounds into, no farther: a square of half side 10 magnified
/// three times and turned by an eighth reaches 30·√2, on a backdrop under that
/// map and on a layer after a transform step that does the same. A streak
/// reaches as `BlurKernel::reach` says, the same along both axes here.
#[test]
fn a_turned_kernel_reaches_the_box_around_it() {
    let scale = 3.0;
    let map =
        Matrix4::rotation_z(std::f64::consts::FRAC_PI_4) * Matrix4::scaling(scale, scale, 1.0);
    let half = scale * std::f64::consts::FRAC_1_SQRT_2;
    let step = ImageFilter::Transform {
        transform: ImageTransform::try_new(half, half, -half, half, 0.0, 0.0)
            .expect("a turn has an inverse"),
        sampling: ImageSampling::Linear,
    };
    let morphology = (20.0 * half).ceil();
    let sigma = 8.0_f64.hypot(2.0) * half;
    let [blurred, _] = BlurKernel::of_sigma([sigma; 2], 60.0 / 68.0).reach();
    for (filter, reach) in [
        (ImageFilter::dilate(FilterLength::new(10.0)), morphology),
        (ImageFilter::erode(FilterLength::new(10.0)), morphology),
        (
            ImageFilter::blur_directional(FilterLength::new(8.0), FilterLength::new(2.0)),
            blurred,
        ),
    ] {
        let backdrop = Layer::from(BackdropFilterLayer::new(
            filter.clone(),
            BlendMode::SrcOver,
            BOUNDS,
        ));
        let Closure::Bounded { reads, writes } = read_closure(&backdrop, &map, BOUNDS) else {
            panic!("{filter:?} on a turned backdrop is bounded");
        };

        let stepped = |then: Vec<ImageFilter>| {
            let steps = std::iter::once(step.clone()).chain(then).collect();
            closure_of(Layer::from(ImageFilterLayer::new(ImageFilter::Compose(
                steps,
            ))))
        };
        let (Closure::Bounded { writes: moved, .. }, Closure::Bounded { writes: spread, .. }) =
            (stepped(Vec::new()), stepped(vec![filter.clone()]))
        else {
            panic!("{filter:?} after a turning step is bounded");
        };

        for (at, inner, outer) in [
            ("on a turned backdrop", writes, reads),
            ("after a turning step", moved, spread),
        ] {
            assert!(
                outer.contains_rect(&inner.expand(reach))
                    && inner.expand(reach + 1.5).contains_rect(&outer),
                "{filter:?} {at} reaches {outer:?} around {inner:?}, not {reach}"
            );
        }
    }
}
