//! What a filter's closure declares it reads and writes: a backdrop blur
//! reads its kernel's reach whatever its tile mode, a layer's tiled blur
//! fills its whole demand, and a morphology reads at most
//! `MAX_MORPHOLOGY_RADIUS`.

use flui_foundation::geometry::{Matrix4, Rect};
use flui_layer::{BackdropFilterLayer, Closure, ImageFilterLayer, Layer, read_closure};
use flui_painting::paint::{
    BlendMode, BlurAxis, BlurKernel, ColorAdjustment, FilterLength, ImageFilter, ImageSampling,
    ImageTransform, MAX_MORPHOLOGY_RADIUS, TileMode, UnitAmount,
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

/// The box over `points` as `map` takes them.
fn box_of(map: &Matrix4, points: impl IntoIterator<Item = (f64, f64)>) -> Rect<f64> {
    let mut points = points.into_iter().map(|(x, y)| map.transform_point(x, y));
    let (x, y) = points.next().expect("a point");
    points.fold(Rect::from_ltrb(x, y, x, y), |held, (x, y)| {
        held.union(&Rect::from_ltrb(x, y, x, y))
    })
}

fn corners(rect: Rect<f64>) -> [(f64, f64); 4] {
    [
        (rect.left(), rect.top()),
        (rect.right(), rect.top()),
        (rect.left(), rect.bottom()),
        (rect.right(), rect.bottom()),
    ]
}

/// A backdrop that moves what it reads takes every point the move takes a corner of its bounds
/// to, and no farther than the side that moved most. A kernel after the move spreads by the
/// moved lengths, and what it spreads is carried back through the move.
#[test]
fn a_moving_backdrop_reads_where_its_map_takes_its_bounds() {
    let turned = Matrix4::translation(7.0, -3.0, 0.0)
        * Matrix4::rotation_z(0.5)
        * Matrix4::scaling(3.0, 0.5, 1.0);
    let sheared = Matrix4::skew_2d(0.6, 0.2);
    // Leans far enough that a surface axis is led by the other local one.
    let steep = |x, y| Matrix4::rotation_z(1.2) * Matrix4::scaling(x, y, 1.0);
    let radius = FilterLength::new(5.0);
    // The map's first four numbers lean it to one axis or to the other.
    let (wide, tall) = ([1.6, 0.5, -0.3, 0.7], [0.7, -0.3, 0.5, 1.6]);
    for (ctm, sampling, [a, b, c, d], shift) in [
        (
            Matrix4::IDENTITY,
            ImageSampling::MITCHELL,
            wide,
            (90.0, 0.0),
        ),
        (Matrix4::IDENTITY, ImageSampling::Linear, tall, (0.0, 90.0)),
        (turned, ImageSampling::Linear, wide, (-90.0, 0.0)),
        (turned, ImageSampling::Nearest, tall, (0.0, 90.0)),
        (sheared, ImageSampling::MITCHELL, wide, (0.0, -90.0)),
        (steep(0.5, 3.0), ImageSampling::Linear, wide, (0.0, 90.0)),
        (steep(3.0, 0.5), ImageSampling::Linear, wide, (90.0, 0.0)),
    ] {
        let map =
            ImageTransform::try_new(a, b, c, d, shift.0, shift.1).expect("a map with an inverse");
        let [xx, yx, xy, yy, x0, y0] = map.inverse_coefficients();
        let mut back = Matrix4::IDENTITY;
        (back.m[0], back.m[1], back.m[4], back.m[5]) = (xx, yx, xy, yy);
        (back.m[12], back.m[13]) = (x0, y0);
        let step = ImageFilter::Transform {
            transform: map,
            sampling,
        };

        let writes = box_of(&ctm, corners(BOUNDS));
        let source = box_of(&(ctm * back), corners(BOUNDS));
        let moved = (writes.left() - source.left())
            .max(writes.top() - source.top())
            .max(source.right() - writes.right())
            .max(source.bottom() - writes.bottom())
            .max(0.0);

        let forward = back.try_inverse().expect("a map with an inverse");
        let [across, down] = ImageFilter::device_radius(radius, &(ctm * forward)).lengths();
        let kernel = across.ceil().max(down.ceil());
        let mut around = ctm * back * ctm.try_inverse().expect("a map with an inverse");
        (around.m[12], around.m[13]) = (0.0, 0.0);
        let square = Rect::from_ltrb(-kernel, -kernel, kernel, kernel);
        let spread = box_of(&around, corners(square));
        let carried = spread.right().max(spread.bottom());

        for (filter, reach) in [
            (step.clone(), moved),
            (
                ImageFilter::Compose(vec![step, ImageFilter::dilate(radius)]),
                moved + carried,
            ),
        ] {
            let layer = Layer::from(BackdropFilterLayer::new(
                filter.clone(),
                BlendMode::SrcOver,
                BOUNDS,
            ));
            let Closure::Bounded { reads, .. } = read_closure(&layer, &ctm, BOUNDS) else {
                panic!("{filter:?} under {ctm:?} is bounded");
            };
            let expected = writes.expand(reach + sampling.reach().max(1.0) + 1.0);
            assert!(
                reads.expand(1e-6).contains_rect(&expected)
                    && expected.expand(1e-6).contains_rect(&reads),
                "{filter:?} under {ctm:?}: {reads:?}, not {expected:?}"
            );
        }
    }
}

/// A morphology under an uneven scale reads the farther of its two device radii, and a colour
/// stage before it takes nothing from what it reads or writes.
#[test]
fn a_kernel_reads_its_farther_axis_and_a_colour_stage_adds_nothing() {
    let ctm = Matrix4::scaling(3.0, 0.5, 1.0);
    let grey = ImageFilter::color_adjust(ColorAdjustment::Grayscale(UnitAmount::ONE));
    let dilate = ImageFilter::dilate(FilterLength::new(4.0));
    let writes = box_of(&ctm, corners(BOUNDS));
    for filter in [dilate.clone(), ImageFilter::Compose(vec![grey, dilate])] {
        let backdrop = Layer::from(BackdropFilterLayer::new(
            filter.clone(),
            BlendMode::SrcOver,
            BOUNDS,
        ));
        assert_eq!(
            read_closure(&backdrop, &ctm, BOUNDS),
            Closure::Bounded {
                reads: writes.expand(12.0 + 1.0),
                writes,
            },
            "{filter:?} on a backdrop"
        );
        let spread = BOUNDS.inflate(12.0, 2.0);
        assert_eq!(
            read_closure(
                &Layer::from(ImageFilterLayer::new(filter.clone())),
                &ctm,
                BOUNDS
            ),
            Closure::Bounded {
                reads: spread,
                writes: spread,
            },
            "{filter:?} on a layer"
        );
    }
}

/// Under a map with a perspective no kernel has a bound, whichever cell of the last row makes it
/// one.
#[test]
fn a_kernel_under_a_perspective_has_no_bound() {
    for (cell, value) in [(3, 0.001), (7, 0.001), (15, 2.0)] {
        let mut ctm = Matrix4::IDENTITY;
        ctm.m[cell] = value;
        let dilate = ImageFilter::dilate(FilterLength::new(4.0));
        for layer in [
            Layer::from(BackdropFilterLayer::new(
                dilate.clone(),
                BlendMode::SrcOver,
                BOUNDS,
            )),
            Layer::from(ImageFilterLayer::new(dilate)),
        ] {
            assert_eq!(
                read_closure(&layer, &ctm, BOUNDS),
                Closure::Unbounded,
                "cell {cell}: {layer:?}"
            );
        }
    }
}
