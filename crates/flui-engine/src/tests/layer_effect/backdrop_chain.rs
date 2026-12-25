//! A backdrop filter runs an image filter chain over one copy of its
//! backdrop, with its lengths in its layer's space (ADR-0468).
use super::*;
use flui_foundation::{LayerFault, geometry::Point};
use flui_layer::ImageFilterLayer;
use flui_painting::paint::{BlurAxis, ColorMatrix, ImageSampling, ImageTransform};

/// Opaque bands of unequal colours and widths, different along each axis.
fn bands() -> Layer {
    let mut canvas = Canvas::new();
    for (index, x) in (0..SIDE).step_by(6).enumerate() {
        let color = [Color::RED, Color::GREEN, Color::BLUE, Color::WHITE][index % 4];
        canvas.draw_rect(
            Rect::from_xywh(f64::from(x), 0.0, 6.0, f64::from(SIDE)),
            &Paint::fill(color).with_anti_alias(false),
        );
    }
    canvas.draw_rect(
        Rect::from_xywh(0.0, 20.0, f64::from(SIDE), 5.0),
        &Paint::fill(Color::BLACK).with_anti_alias(false),
    );
    Layer::from(PictureLayer::new(canvas.finish()))
}

/// The last capture left one list out, of `kind`: the refusal happened, and
/// it was the backdrop's, not the frame's.
fn expect_left_out_once(renderer: &HeadlessRenderer, kind: LayerFault, case: &str) {
    let counters = renderer.last_counters();
    assert_eq!(counters.chunks_left_out, 1, "{case}");
    assert_eq!(
        counters.first_left_out.map(|left| left.kind),
        Some(kind),
        "{case}"
    );
}

/// The bands under `filter` as a backdrop filter over the whole surface.
fn as_backdrop(filter: ImageFilter) -> LayerTree {
    let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
    tree.push_child(tree.root(), bands());
    tree.push_child(
        tree.root(),
        Layer::from(BackdropFilterLayer::new(
            filter,
            BlendMode::Src,
            Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
        )),
    );
    tree
}

/// The bands drawn through `filter` as a layer filter.
fn as_layer(filter: ImageFilter) -> LayerTree {
    let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
    let layer = tree.push_child(tree.root(), Layer::from(ImageFilterLayer::new(filter)));
    tree.push_child(layer, bands());
    tree
}

/// The largest channel difference of `a` and `b` over the pixels at least
/// `margin` from every edge, where both are opaque.
fn interior_difference(a: &[u8], b: &[u8], margin: u32) -> u8 {
    let mut worst = 0;
    for y in margin..SIDE - margin {
        for x in margin..SIDE - margin {
            let (a, b) = (pixel(a, x, y), pixel(b, x, y));
            for channel in 0..4 {
                worst = worst.max(a[channel].abs_diff(b[channel]));
            }
        }
    }
    worst
}

/// A backdrop's chain draws what the same chain as a layer filter draws over
/// the same content: a colour step then a blur of unequal axes.
pub(super) fn a_backdrop_chain_equals_the_layer_chain(renderer: &HeadlessRenderer) {
    let chain = ImageFilter::Compose(vec![
        ImageFilter::Matrix(ColorMatrix::new([
            0.2, 0.7, 0.1, 0.0, 0.0, //
            0.0, 0.3, 0.7, 0.0, 0.05, //
            0.9, 0.0, 0.1, 0.0, 0.0, //
            0.0, 0.0, 0.0, 1.0, 0.0,
        ])),
        ImageFilter::blur_directional(FilterLength::new(3.0), FilterLength::new(1.5)),
    ]);
    let backdrop = capture(renderer, &as_backdrop(chain.clone()));
    let layer = capture(renderer, &as_layer(chain));
    let plain = capture(
        renderer,
        &as_backdrop(ImageFilter::blur(FilterLength::new(0.0))),
    );
    dump_named("backdrop-chain-backdrop", &backdrop);
    dump_named("backdrop-chain-layer", &layer);
    // Past the blur's reach of an edge both are opaque, so the backdrop's
    // transparent halo and the layer's white below it do not differ.
    let margin = 12;
    assert!(
        interior_difference(&backdrop, &layer, margin) <= 2,
        "the backdrop chain differs from the layer chain"
    );
    assert!(
        interior_difference(&backdrop, &plain, margin) > 40,
        "the chain changes the backdrop"
    );
}

/// A blur after a transform step blurs by the lengths that step maps it to,
/// on both paths: blurring by 4 after a 2x magnifier is 8 device pixels, as
/// blurring by 4 before it is, where a sigma the magnifier left alone would
/// be blurring by 2 before it.
pub(super) fn a_blur_after_a_magnifier_blurs_by_the_magnified_sigma(renderer: &HeadlessRenderer) {
    let magnify =
        || ImageFilter::try_magnify(Point::new(32.0, 32.0), 2.0).expect("a valid magnifier scale");
    let after = ImageFilter::Compose(vec![magnify(), ImageFilter::blur(FilterLength::new(4.0))]);
    let scaled = ImageFilter::Compose(vec![ImageFilter::blur(FilterLength::new(4.0)), magnify()]);
    let unscaled = ImageFilter::Compose(vec![ImageFilter::blur(FilterLength::new(2.0)), magnify()]);
    for (path, scene) in [
        ("backdrop", as_backdrop as fn(ImageFilter) -> LayerTree),
        ("layer", as_layer),
    ] {
        let after = capture(renderer, &scene(after.clone()));
        let scaled = capture(renderer, &scene(scaled.clone()));
        let unscaled = capture(renderer, &scene(unscaled.clone()));
        dump_named(&format!("backdrop-chain-magnified-{path}"), &after);
        let near = interior_difference(&after, &scaled, 16);
        let far = interior_difference(&after, &unscaled, 16);
        assert!(
            near <= 6 && far > 3 * near.max(4),
            "{path}: a blur of 4 after a 2x magnifier is {near} from a blur of 4 before it and {far} from a blur of 2"
        );
    }
}

/// A kernel is drawn by the lengths the map above its filter takes to the
/// device (ADR-0447 §5), in a subtree's filter as in a backdrop's: each scales
/// with the content under a pixel ratio, along its own axis under an uneven
/// scale, swapped by a quarter turn, kept by any turn where the blur is even,
/// and where a turn or a shear moves it off the device axes, the one on them
/// whose box bounds it. Each filter draws what one under no map draws over the
/// same pixels by the lengths worked out here by hand.
pub(super) fn a_kernel_is_drawn_by_its_lengths_under_the_map_above_it(renderer: &HeadlessRenderer) {
    let about_the_middle = |map: Matrix4| {
        Matrix4::translation(32.0, 32.0, 0.0) * map * Matrix4::translation(-32.0, -32.0, 0.0)
    };
    let under = |tree: &mut LayerTree, map: Matrix4, layer: Layer| {
        let mapped = tree.push_child(tree.root(), Layer::from(TransformLayer::at_rest(map)));
        tree.push_child(mapped, layer)
    };
    // The bands under `map`, and over them a backdrop filter that `above`
    // places: the same map, or none.
    let as_backdrop = |map: Matrix4, above: Matrix4, filter: Option<ImageFilter>| {
        let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
        under(&mut tree, map, bands());
        if let Some(filter) = filter {
            let filter = BackdropFilterLayer::new(
                filter,
                BlendMode::Src,
                Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
            );
            under(&mut tree, above, Layer::from(filter));
        }
        tree
    };
    // The bands under `map` in a subtree's filter, inside the map or over it.
    let as_subtree = |map: Matrix4, above: Matrix4, filter: Option<ImageFilter>| {
        let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
        let Some(filter) = filter else {
            under(&mut tree, map, bands());
            return tree;
        };
        let filter = under(&mut tree, above, Layer::from(ImageFilterLayer::new(filter)));
        let inside = if above == map { Matrix4::IDENTITY } else { map };
        let inside = tree.push_child(filter, Layer::from(TransformLayer::at_rest(inside)));
        tree.push_child(inside, bands());
        tree
    };
    let length = FilterLength::new;
    let (sin, cos) = 0.3_f64.sin_cos();
    let turn = about_the_middle(Matrix4::rotation_z(0.3));
    let quarter = about_the_middle(Matrix4::rotation_z(std::f64::consts::FRAC_PI_2));
    let scaled = |x, y| about_the_middle(Matrix4::scaling(x, y, 1.0));
    // A step down is half a step across too.
    let shear = about_the_middle(Matrix4::skew_2d(0.5_f64.atan(), 0.0));
    let blur = |x: f64, y: f64| ImageFilter::blur_directional(length(x), length(y));
    for (case, map, stated, on_the_axes) in [
        (
            "a blur at a pixel ratio of 2",
            scaled(2.0, 2.0),
            blur(2.0, 2.0),
            blur(4.0, 4.0),
        ),
        (
            "an erosion at a pixel ratio of 2",
            scaled(2.0, 2.0),
            ImageFilter::erode(length(2.0)),
            ImageFilter::erode(length(4.0)),
        ),
        (
            "a blur under an uneven scale",
            scaled(1.0, 3.0),
            blur(2.0, 2.0),
            blur(2.0, 6.0),
        ),
        (
            "an even blur under a turn",
            turn,
            blur(3.0, 3.0),
            blur(3.0, 3.0),
        ),
        (
            "a dilation under a turn",
            turn,
            ImageFilter::dilate(length(2.0)),
            ImageFilter::dilate(length(2.0 * (cos + sin))),
        ),
        (
            "an erosion under a turn",
            turn,
            ImageFilter::erode(length(2.0)),
            ImageFilter::erode(length(2.0 * (cos + sin))),
        ),
        (
            "a blur of two sigmas under a turn",
            turn,
            blur(4.0, 1.0),
            blur((4.0 * cos).hypot(sin), (4.0 * sin).hypot(cos)),
        ),
        (
            "a blur under a shear",
            shear,
            blur(2.0, 2.0),
            blur(2.0_f64.hypot(1.0), 2.0),
        ),
        (
            "a blur of two sigmas under a quarter turn",
            quarter,
            blur(4.0, 1.0),
            blur(1.0, 4.0),
        ),
        (
            "a dilation under a quarter turn",
            quarter,
            ImageFilter::dilate(length(2.0)),
            ImageFilter::dilate(length(2.0)),
        ),
    ] {
        type Scene<'a> = &'a dyn Fn(Matrix4, Matrix4, Option<ImageFilter>) -> LayerTree;
        for (path, scene) in [
            ("backdrop", &as_backdrop as Scene<'_>),
            ("subtree", &as_subtree),
        ] {
            let drawn = capture(renderer, &scene(map, map, Some(stated.clone())));
            let expected = capture(
                renderer,
                &scene(map, Matrix4::IDENTITY, Some(on_the_axes.clone())),
            );
            let unfiltered = capture(renderer, &scene(map, map, None));
            dump_named(&format!("off-axis-{path}-{case}"), &drawn);
            dump_named(&format!("off-axis-{path}-{case}-expected"), &expected);
            // Inside the middle 24 pixels each picture covers the frame, and a kernel
            // reads the bands alone.
            let miss = interior_difference(&drawn, &expected, 20);
            let effect = interior_difference(&drawn, &unfiltered, 20);
            assert!(
                miss <= 1 && effect > 40,
                "{path}, {case}: {miss} from the kernel worked out, {effect} from no filter"
            );
        }
    }
}

/// A zoom carries a subtree's kernels past what any texture holds of their input: under a scale of 40,
/// eight blurs reach past the device's greatest texture together. They are drawn from the window of
/// their input that a texture holds around the frame, by the composite, by a transform step that halves
/// it and through another filter inside them, over a band that runs through the frame. A frame that
/// asked for all of the input would be refused for its texture's size.
pub(super) fn a_subtrees_blur_past_what_a_texture_holds_is_drawn(renderer: &HeadlessRenderer) {
    const ZOOM: f64 = 40.0;
    const COUNT: usize = 8;
    let limit = f64::from(renderer.max_texture_dimension());
    // Together a sigma of a seventh of the window's half, so that what it leaves out is not seen.
    let sigma = (limit / 40.0).min(BlurAxis::MAX_SIGMA);
    assert!(2.0 * BlurAxis::of(sigma).reach() * COUNT as f64 > limit);
    let blurs =
        vec![
            ImageFilter::blur_directional(FilterLength::new(sigma / ZOOM), FilterLength::ZERO);
            COUNT
        ];
    let halved = ImageFilter::Transform {
        transform: ImageTransform::try_new(0.5, 0.0, 0.0, 0.5, 0.0, 0.0)
            .expect("an invertible shrink"),
        sampling: ImageSampling::Linear,
    };
    let before_a_shrink = [blurs.clone(), vec![halved.clone()]].concat();
    let after_a_shrink = [vec![halved], blurs.clone()].concat();
    let small = || ImageFilter::blur_directional(FilterLength::new(0.05), FilterLength::ZERO);
    for (case, chain, inner, inside, outside) in [
        ("under the composite", blurs.clone(), None, 30, 10),
        ("before a shrink", before_a_shrink, None, 15, 5),
        ("after a shrink", after_a_shrink, None, 15, 5),
        ("around a filter", blurs, Some(small()), 30, 10),
    ] {
        let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(Matrix4::scaling(
            ZOOM, ZOOM, 1.0,
        ))));
        let mut parent = tree.push_child(
            tree.root(),
            Layer::from(ImageFilterLayer::new(ImageFilter::Compose(chain))),
        );
        if let Some(inner) = inner {
            parent = tree.push_child(parent, Layer::from(ImageFilterLayer::new(inner)));
        }
        tree.push_child(
            parent,
            picture(Rect::from_ltrb(-1000.0, 0.5, 1000.0, 1.0), Color::RED),
        );
        let drawn = capture(renderer, &tree);
        for x in [0, 32, 63] {
            let [_, band, ..] = pixel(&drawn, x, inside);
            assert!(band < 8, "{case}: the band covers the page at {x}: {band}");
            let [_, page, ..] = pixel(&drawn, x, outside);
            assert_eq!(page, 255, "{case}: nothing blurs across the band at {x}");
        }
    }
}

/// What a shrink reads of a subtree is no kernel's reach: one that needs more of it than any texture
/// holds is refused, where a cut would end the subtree inside the frame.
pub(super) fn a_shrink_of_more_than_a_texture_is_refused(renderer: &HeadlessRenderer) {
    let limit = f64::from(renderer.max_texture_dimension());
    let read = |side: f64| {
        let scale = f64::from(SIDE) / side;
        let shrink = ImageFilter::Transform {
            transform: ImageTransform::try_new(scale, 0.0, 0.0, 1.0, 0.0, 0.0)
                .expect("an invertible shrink"),
            sampling: ImageSampling::Linear,
        };
        let mut tree = LayerTree::new(Layer::from(ImageFilterLayer::new(shrink)));
        tree.push_child(
            tree.root(),
            picture(Rect::from_ltrb(0.0, 0.0, 2.0 * limit, 8.0), Color::RED),
        );
        renderer.render_layer_tree(&tree, (SIDE, SIDE))
    };
    let refused = read(1.5 * limit).expect_err("half of the frame's input has no texture");
    assert!(
        refused.to_string().contains("filter texture dimension"),
        "{refused}"
    );
    let drawn = read(0.75 * limit).expect("the input fits");
    for x in [0, 32, 63] {
        expect_pixel(&drawn, (x, 4), [255, 0, 0, 255]);
    }
}

/// A chain past its step or nesting limit, and one whose transform steps take
/// its lengths past the finite range, are refused as they lower, before any rect is
/// planned, which leaves the backdrop out of a frame that otherwise draws
/// (ADR-0463 §2), pixel for pixel the frame without it. The planner's own
/// bound, which fails the frame, is
/// `a_backdrop_chain_whose_reads_sum_past_the_frame_range_is_refused`.
pub(super) fn a_backdrop_compose_past_the_step_limit_is_refused_before_planning(
    renderer: &HeadlessRenderer,
) {
    let identity = || ImageFilter::Matrix(ColorMatrix::identity());
    let long = ImageFilter::Compose(vec![identity(); 17]);
    let mut deep = identity();
    for _ in 0..9 {
        deep = ImageFilter::Compose(vec![deep]);
    }
    let growing = ImageFilter::Compose(vec![
        ImageFilter::Transform {
            transform: ImageTransform::try_new(1e150, 0.0, 0.0, 1e150, 0.0, 0.0)
                .expect("a finite transform"),
            sampling: ImageSampling::Linear,
        };
        3
    ]);
    let mut without = LayerTree::new(Layer::from(OffsetLayer::zero()));
    without.push_child(without.root(), bands());
    let without = capture(renderer, &without);
    // A bound the chain passes is the backdrop's own refusal; lengths the
    // magnifiers carry past the finite range are a geometry fault of it.
    for (case, filter, kind) in [
        ("long", long, LayerFault::Backdrop),
        ("deep", deep, LayerFault::Backdrop),
        ("growing", growing, LayerFault::Geometry),
    ] {
        let left_out = renderer
            .render_layer_tree(&as_backdrop(filter), (SIDE, SIDE))
            .unwrap_or_else(|error| panic!("{case} chain: the frame draws: {error}"));
        assert!(left_out == without, "{case} chain is left out");
        expect_left_out_once(renderer, kind, case);
    }
    // Sixteen steps in eight nested compositions are within both limits.
    let mut nested = ImageFilter::Compose(vec![identity(); 15]);
    for _ in 0..6 {
        nested = ImageFilter::Compose(vec![nested]);
    }
    let within = ImageFilter::Compose(vec![nested, ImageFilter::blur(FilterLength::new(1.0))]);
    renderer
        .render_layer_tree(&as_backdrop(within), (SIDE, SIDE))
        .expect("a chain within its limits runs");
}

/// A sigma past the greatest a blur draws is drawn as that one, on a backdrop
/// as on a layer.
pub(super) fn a_backdrop_blur_past_the_greatest_sigma_is_drawn_at_it(renderer: &HeadlessRenderer) {
    let blurred = |sigma| {
        capture(
            renderer,
            &as_backdrop(ImageFilter::blur(FilterLength::new(sigma))),
        )
    };
    let plain = blurred(0.0);
    let greatest = blurred(BlurAxis::MAX_SIGMA);
    for sigma in [BlurAxis::MAX_SIGMA * 2.0, 1e10, f64::MAX] {
        assert!(
            blurred(sigma) == greatest,
            "a sigma of {sigma} draws as the greatest"
        );
    }
    assert!(
        interior_difference(&greatest, &plain, 16) > 40,
        "the greatest sigma blurs the bands"
    );
}

/// A chain of in-range steps whose composed reads leave the frame range is
/// refused by the planner with a typed error, where each step alone plans:
/// a shrink by 1000 reads 64 000 pixels for 64, and two of them 64 000 000,
/// past the 2^24 a frame's edge may take. The renderer draws the next frame.
pub(super) fn a_backdrop_chain_whose_reads_sum_past_the_frame_range_is_refused(
    renderer: &HeadlessRenderer,
) {
    let shrink = || ImageFilter::Transform {
        transform: ImageTransform::try_new(1e-3, 0.0, 0.0, 1e-3, 0.0, 0.0)
            .expect("an invertible shrink"),
        sampling: ImageSampling::Linear,
    };
    renderer
        .render_layer_tree(&as_backdrop(shrink()), (SIDE, SIDE))
        .expect("one shrink by 1000 plans");
    let composed = ImageFilter::Compose(vec![shrink(), shrink()]);
    let refused = renderer.render_layer_tree(&as_backdrop(composed), (SIDE, SIDE));
    assert!(
        matches!(
            refused,
            Err(crate::Error::InvalidGeometry(
                crate::error::GeometryError::Unrepresentable {
                    context: "backdrop filter read"
                }
            ))
        ),
        "two shrinks by 1000 read past the frame range: {:?}",
        refused.map(|bytes| bytes.len())
    );
    expect_pixel(
        &capture(
            renderer,
            &LayerTree::new(picture(Rect::from_xywh(0.0, 0.0, 64.0, 64.0), Color::GREEN)),
        ),
        (16, 16),
        [0, 255, 0, 255],
    );
}

/// Swapping red and blue commutes with a blur, so a large blur before the
/// swap draws what it draws after it. The blur is large enough to end at
/// reduced resolution when it is last; before the swap it must end at full
/// resolution, since the swap reads its frame texel for texel.
pub(super) fn a_backdrop_chain_reduces_only_its_last_blur(renderer: &HeadlessRenderer) {
    let swap = || {
        ImageFilter::Matrix(ColorMatrix::new([
            0.0, 0.0, 1.0, 0.0, 0.0, //
            0.0, 1.0, 0.0, 0.0, 0.0, //
            1.0, 0.0, 0.0, 0.0, 0.0, //
            0.0, 0.0, 0.0, 1.0, 0.0,
        ]))
    };
    let sigma = 30.0;
    let last = capture(
        renderer,
        &as_backdrop(ImageFilter::Compose(vec![
            swap(),
            ImageFilter::blur(FilterLength::new(sigma)),
        ])),
    );
    let first = capture(
        renderer,
        &as_backdrop(ImageFilter::Compose(vec![
            ImageFilter::blur(FilterLength::new(sigma)),
            swap(),
        ])),
    );
    let plain = capture(
        renderer,
        &as_backdrop(ImageFilter::blur(FilterLength::new(0.0))),
    );
    dump_named("backdrop-chain-reduced-last", &last);
    dump_named("backdrop-chain-reduced-first", &first);
    // The last blur ends reduced and the composite samples it bilinearly,
    // the first ends at full resolution: the two differ by a few levels.
    assert!(
        interior_difference(&first, &last, 0) <= 12,
        "a large blur before a swap differs from it after: {}",
        interior_difference(&first, &last, 0)
    );
    assert!(
        interior_difference(&first, &plain, 0) > 40,
        "the blur changes the backdrop"
    );
}

/// Chains with two moving steps, a moving step on each side of a kernel, and
/// a moving step before a kernel of unequal axes draw on the backdrop what
/// they draw as a layer filter over the same content.
pub(super) fn moving_steps_draw_on_the_backdrop_as_on_the_layer(renderer: &HeadlessRenderer) {
    let magnify = |scale| {
        ImageFilter::try_magnify(Point::new(32.0, 32.0), scale).expect("a valid magnifier scale")
    };
    let cases = [
        (
            "two magnifiers",
            ImageFilter::Compose(vec![
                magnify(2.0),
                magnify(1.5),
                ImageFilter::blur(FilterLength::new(2.0)),
            ]),
        ),
        (
            "a blur between magnifiers",
            ImageFilter::Compose(vec![
                magnify(2.0),
                ImageFilter::blur(FilterLength::new(2.0)),
                magnify(1.25),
            ]),
        ),
        (
            "an unequal kernel after a magnifier",
            ImageFilter::Compose(vec![
                magnify(2.0),
                ImageFilter::blur_directional(FilterLength::new(3.0), FilterLength::new(0.5)),
            ]),
        ),
        (
            "an unequal dilation after a magnifier",
            ImageFilter::Compose(vec![
                magnify(1.5),
                ImageFilter::dilate(FilterLength::new(2.0)),
            ]),
        ),
    ];
    let plain = capture(
        renderer,
        &as_backdrop(ImageFilter::blur(FilterLength::new(0.0))),
    );
    for (case, chain) in cases {
        let backdrop = capture(renderer, &as_backdrop(chain.clone()));
        let layer = capture(renderer, &as_layer(chain));
        let difference = interior_difference(&backdrop, &layer, 12);
        assert!(
            difference <= 3,
            "{case}: the backdrop chain is {difference} from the layer chain"
        );
        assert!(
            interior_difference(&backdrop, &plain, 12) > 40,
            "{case}: the chain changes the backdrop"
        );
    }
}

/// A colour step that colours transparency draws over all that is asked of
/// it, on the backdrop as on the layer: after transforms whose source lies
/// wholly past the attachment, which carry nothing, after a blur, and before
/// a step that reads past the output.
pub(super) fn a_flooding_step_draws_all_that_is_asked_of_it(renderer: &HeadlessRenderer) {
    let away = || ImageFilter::Transform {
        transform: ImageTransform::try_new(1.0, 0.0, 0.0, 1.0, 1000.0, 1000.0)
            .expect("an invertible translation"),
        sampling: ImageSampling::Linear,
    };
    // Opaque red over transparency, whatever the input.
    let flood = ColorMatrix::new([
        0.0, 0.0, 0.0, 0.0, 1.0, //
        0.0, 0.0, 0.0, 0.0, 0.0, //
        0.0, 0.0, 0.0, 0.0, 0.0, //
        0.0, 0.0, 0.0, 0.0, 1.0,
    ]);
    // Every channel value maps to opaque red, transparent black included.
    let red_lut = {
        let table: [u8; 1024] = std::array::from_fn(|at| [255, 0, 0, 255][at % 4]);
        flui_painting::paint::ColorLut::try_from_1d_rgba8(table).expect("a 256-entry table")
    };
    let shift = || ImageFilter::Transform {
        transform: ImageTransform::try_new(1.0, 0.0, 0.0, 1.0, 9.0, 0.0)
            .expect("an invertible translation"),
        sampling: ImageSampling::Linear,
    };
    for (case, step) in [
        ("matrix", ImageFilter::Matrix(flood)),
        ("lut", ImageFilter::ColorLut(red_lut)),
    ] {
        for (path, scene) in [
            ("backdrop", as_backdrop as fn(ImageFilter) -> LayerTree),
            ("layer", as_layer),
        ] {
            for before in [
                vec![],
                vec![away()],
                vec![away(), away()],
                vec![ImageFilter::blur(FilterLength::new(1.0))],
            ] {
                for after in [
                    vec![],
                    vec![ImageFilter::blur(FilterLength::new(6.0))],
                    vec![shift()],
                ] {
                    let chain = [before.clone(), vec![step.clone()], after].concat();
                    let name = format!("{chain:?}");
                    let drawn = capture(renderer, &scene(ImageFilter::Compose(chain)));
                    for (x, y) in [(0, 0), (2, 2), (32, 32), (61, 40), (SIDE - 1, SIDE - 1)] {
                        assert_eq!(
                            pixel(&drawn, x, y),
                            [255, 0, 0, 255],
                            "{case} on the {path} at ({x}, {y}): {name}"
                        );
                    }
                }
            }
        }
    }
}

/// The f64 oracle of a backdrop chain over an attachment seeded with
/// asymmetric premultiplied RGBA: a colour matrix whose lobes the shader
/// clamps to 0..=1, then a blur, under transforms that scale the axes
/// unequally and that turn them.
#[cfg(feature = "testing")]
pub(super) mod oracle {
    use std::sync::Arc;

    use flui_foundation::geometry::{Matrix4, Rect};
    use flui_painting::paint::{BlendMode, ColorMatrix, FilterLength, ImageFilter, TileMode};

    use crate::tests::gaussian;

    const EXTENT: u32 = 48;

    /// A colour matrix that mixes the channels unevenly and pushes some of
    /// them, alpha included, below 0 and above 1, so the shader's clamp
    /// decides them.
    fn negative_lobes() -> ColorMatrix {
        ColorMatrix::new([
            1.5, -0.8, 0.0, 0.0, 0.1, //
            -0.5, 1.2, 0.3, 0.0, 0.0, //
            0.2, 0.2, 0.9, 0.0, -0.2, //
            0.0, 0.0, 0.0, 1.6, -0.3,
        ])
    }

    /// Straight colour and alpha that vary at different rates along x and y,
    /// stored premultiplied as the attachment holds them.
    fn seed() -> Vec<[u8; 4]> {
        let mut texels = Vec::new();
        for y in 0..EXTENT {
            for x in 0..EXTENT {
                let alpha = (x * 5 + y * 2) % 256;
                let straight = [(x * 11) % 256, (y * 13) % 256, ((x + 3 * y) * 7) % 256];
                let premultiply = |channel: u32| ((channel * alpha + 127) / 255) as u8;
                texels.push([
                    premultiply(straight[0]),
                    premultiply(straight[1]),
                    premultiply(straight[2]),
                    alpha as u8,
                ]);
            }
        }
        texels
    }

    /// The matrix step: unpremultiply, the rows, clamp each channel to
    /// 0..=1, premultiply, stored as unorm8.
    fn matrix_step(texels: &[[u8; 4]], values: &[f32; 20]) -> Vec<[u8; 4]> {
        texels
            .iter()
            .map(|texel| {
                let alpha = f64::from(texel[3]) / 255.0;
                let straight: [f64; 4] = std::array::from_fn(|channel| {
                    if channel == 3 {
                        alpha
                    } else if alpha > 0.0 {
                        f64::from(texel[channel]) / 255.0 / alpha
                    } else {
                        0.0
                    }
                });
                let out: [f64; 4] = std::array::from_fn(|row| {
                    let weights = &values[row * 5..row * 5 + 5];
                    let sum = (0..4)
                        .map(|column| f64::from(weights[column]) * straight[column])
                        .sum::<f64>()
                        + f64::from(weights[4]);
                    sum.clamp(0.0, 1.0)
                });
                std::array::from_fn(|channel| {
                    let value = if channel == 3 {
                        out[3]
                    } else {
                        out[channel] * out[3]
                    };
                    (value * 255.0).round() as u8
                })
            })
            .collect()
    }

    /// One Gaussian pass of `sigma` device pixels along `axis` over the
    /// surface, transparent past its edges, stored as unorm8.
    fn blur_pass(texels: &[[u8; 4]], sigma: f64, axis: usize) -> Vec<[u8; 4]> {
        if sigma <= 0.0 {
            return texels.to_vec();
        }
        let extent = EXTENT as usize;
        let mut out = texels.to_vec();
        for across in 0..extent {
            let at = |along: usize| match axis {
                0 => across * extent + along,
                _ => along * extent + across,
            };
            for channel in 0..4 {
                let line: Vec<f64> = (0..extent)
                    .map(|along| f64::from(texels[at(along)][channel]))
                    .collect();
                for along in 0..extent {
                    out[at(along)][channel] =
                        gaussian::blurred(&line, TileMode::Decal, sigma, along as i64).round()
                            as u8;
                }
            }
        }
        out
    }

    /// One dilation pass of half side `radius` device pixels along `axis`:
    /// the per-channel maximum of the texels `ceil(radius)` either side, with
    /// transparency past the surface's edges.
    fn dilate_pass(texels: &[[u8; 4]], radius: f64, axis: usize) -> Vec<[u8; 4]> {
        let reach = radius.ceil() as i64;
        let extent = i64::from(EXTENT);
        let mut out = Vec::with_capacity(texels.len());
        for y in 0..extent {
            for x in 0..extent {
                let mut most = [0_u8; 4];
                for offset in -reach..=reach {
                    let (sx, sy) = if axis == 0 {
                        (x + offset, y)
                    } else {
                        (x, y + offset)
                    };
                    if (0..extent).contains(&sx) && (0..extent).contains(&sy) {
                        let texel = texels[(sy * extent + sx) as usize];
                        most = std::array::from_fn(|channel| most[channel].max(texel[channel]));
                    }
                }
                out.push(most);
            }
        }
        out
    }

    /// A device step of the oracle, with its lengths in device pixels.
    #[derive(Clone, Copy, Debug)]
    enum Device {
        Matrix,
        Blur(f64, f64),
        Dilate(f64, f64),
    }

    /// The seed under `steps`, the matrix step taking [`negative_lobes`].
    fn expected(steps: &[Device]) -> Vec<[u8; 4]> {
        let values = *negative_lobes().values();
        steps.iter().fold(seed(), |texels, step| match *step {
            Device::Matrix => matrix_step(&texels, &values),
            Device::Blur(x, y) => blur_pass(&blur_pass(&texels, x, 0), y, 1),
            Device::Dilate(x, y) => dilate_pass(&dilate_pass(&texels, x, 0), y, 1),
        })
    }

    fn render(
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
        matrix: Matrix4,
        filter: &ImageFilter,
    ) -> Vec<[u8; 4]> {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("backdrop chain oracle target"),
            size: wgpu::Extent3d {
                width: EXTENT,
                height: EXTENT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let seed: Vec<u8> = seed().into_iter().flatten().collect();
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &seed,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(EXTENT * 4),
                rows_per_image: Some(EXTENT),
            },
            wgpu::Extent3d {
                width: EXTENT,
                height: EXTENT,
                depth_or_array_layers: 1,
            },
        );
        let mut painter = crate::painter::FramePainter::with_shared_device(
            Arc::clone(device),
            Arc::clone(queue),
            wgpu::TextureFormat::Rgba8Unorm,
            (EXTENT, EXTENT),
        );
        painter.begin_frame().expect("begin the oracle frame");
        painter.transform(&matrix);
        // A local rect whose image under every matrix here covers the
        // attachment, so the read and the clip are the whole attachment.
        painter
            .record_backdrop_filter(
                Rect::from_ltrb(-400.0, -400.0, 400.0, 400.0),
                filter,
                BlendMode::Src,
                None,
            )
            .expect("record the backdrop chain");
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = crate::device::encoder::FrameEncoder::new(device, None);
        painter
            .render(
                crate::device::RenderTarget::sampleable(&view, &texture),
                &mut encoder,
            )
            .expect("render the backdrop chain");
        painter
            .submit_encoder(encoder)
            .expect("submit the backdrop chain");
        painter.finish_frame();
        let bytes = crate::tests::support::readback_bytes(device, queue, &texture, EXTENT, EXTENT);
        bytes.as_chunks::<4>().0.to_vec()
    }

    #[test]
    fn a_backdrop_chain_matches_its_f64_oracle() {
        let values = *negative_lobes().values();
        let chain = |sigma_x, sigma_y| {
            ImageFilter::Compose(vec![
                ImageFilter::Matrix(negative_lobes()),
                ImageFilter::blur_directional(
                    FilterLength::new(sigma_x),
                    FilterLength::new(sigma_y),
                ),
            ])
        };
        let dilated = |radius| {
            ImageFilter::Compose(vec![
                ImageFilter::Matrix(negative_lobes()),
                ImageFilter::dilate(FilterLength::new(radius)),
            ])
        };
        let center = f64::from(EXTENT) / 2.0;
        let about_center = |linear: Matrix4| {
            Matrix4::translation(center, center, 0.0)
                * linear
                * Matrix4::translation(-center, -center, 0.0)
        };
        let cases = [
            (
                "identity",
                Matrix4::IDENTITY,
                chain(3.0, 1.5),
                [Device::Matrix, Device::Blur(3.0, 1.5)],
            ),
            // Lengths in the layer's space: 3 across a 2x axis is 6 device
            // pixels, 1.5 across a 0.5x axis is 0.75.
            (
                "unequal scale",
                about_center(Matrix4::scaling(2.0, 0.5, 1.0)),
                chain(3.0, 1.5),
                [Device::Matrix, Device::Blur(6.0, 0.75)],
            ),
            // An equal-axis blur under a turn and a 1.5x scale is a blur of
            // 3 device pixels on both axes.
            (
                "turned",
                about_center(Matrix4::rotation_z(0.5) * Matrix4::scaling(1.5, 1.5, 1.0)),
                chain(2.0, 2.0),
                [Device::Matrix, Device::Blur(3.0, 3.0)],
            ),
            // A box of half side 2 is 4 device pixels across a 2x axis and
            // 1 down a 0.5x one.
            (
                "unequal scale dilation",
                about_center(Matrix4::scaling(2.0, 0.5, 1.0)),
                dilated(2.0),
                [Device::Matrix, Device::Dilate(4.0, 1.0)],
            ),
            // A quarter turn of a (3, 1) scale sends the layer's x axis, 3x,
            // down the device and its y axis across: half sides 2 and 6.
            (
                "quarter-turned dilation",
                about_center(
                    Matrix4::rotation_z(std::f64::consts::FRAC_PI_2)
                        * Matrix4::scaling(3.0, 1.0, 1.0),
                ),
                dilated(2.0),
                [Device::Matrix, Device::Dilate(2.0, 6.0)],
            ),
        ];
        let seeded = matrix_step(&seed(), &values);
        assert!(
            seeded.iter().any(|texel| texel[3] == 0) && seeded.iter().any(|texel| texel[3] == 255),
            "the matrix's alpha lobe clamps at both ends"
        );
        // Without a device this skips as every readback does, and fails
        // under `FLUI_REQUIRE_GPU`; with one, every case runs.
        let Some((device, queue)) =
            crate::tests::support::try_test_device_and_queue("backdrop chain oracle")
        else {
            return;
        };
        for (case, matrix, filter, steps) in cases {
            let actual = render(&device, &queue, matrix, &filter);
            let expected = expected(&steps);
            let mismatch = actual
                .iter()
                .zip(&expected)
                .enumerate()
                .find(|(_, (a, b))| a.iter().zip(*b).any(|(&a, &b)| a.abs_diff(b) > 3));
            assert!(
                mismatch.is_none(),
                "{case}: the backdrop chain differs from its oracle at {mismatch:?}"
            );
            assert!(
                actual
                    .iter()
                    .all(|texel| texel[..3].iter().all(|&c| c <= texel[3])),
                "{case}: a channel exceeds its alpha"
            );
        }
    }
}
