//! Rows of the filters over a subtree (ADR-0447): `RenderColorFiltered` and `RenderImageFiltered`
//! put one layer around what their child paints, and another filter replaces that layer alone.

use flui_foundation::geometry::{EdgeInsets, Point, Size};
use flui_foundation::testing::heap::HeapCounts;
use flui_layer::Layer;
use flui_objects::{
    RenderColorFiltered, RenderColoredBox, RenderFlex, RenderImageFiltered, RenderPadding,
    RenderRepaintBoundary,
};
use flui_painting::Alignment;
use flui_painting::paint::{
    BlendMode, ColorFilter, ColorMatrix, FilterLength, ImageFilter, NonFiniteParameter,
};
use flui_painting::styling::Color;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::{Mounted, Render, Through};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::testing::{
    FrameRun, Probe, RenderReads, RenderTester, TreeNode, box_node, update_render_object,
};
use flui_rendering::traits::RenderObject;

/// What a frame that patches a layer paints: no node.
const PATCHED: u64 = 0;

fn blur(sigma: f64) -> ImageFilter {
    ImageFilter::blur(FilterLength::new(sigma))
}

fn magnifier(scale: f64) -> ImageFilter {
    ImageFilter::try_magnify(Point::ZERO, scale).expect("a valid scale")
}

/// `node`, labelled `filtered`, over a box of 40 by 30, inside a boundary under a row.
fn mounted(node: TreeNode) -> FrameRun {
    let filtered = node
        .label("filtered")
        .child(box_node(RenderColoredBox::red(40.0, 30.0)).label("child"));
    RenderTester::mount(
        box_node(Mounted::new(RenderFlex::row()))
            .child(box_node(Mounted::new(RenderRepaintBoundary)).child(filtered)),
    )
    .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
    .run_frame()
}

/// The filter layers of the last frame, in paint order.
fn layers(run: &FrameRun) -> Vec<Layer> {
    let tree = run.layer_tree().expect("a painted frame");
    tree.iter()
        .map(|(_, node)| node.layer())
        .filter(|layer| matches!(layer, Layer::ColorFilter(_) | Layer::ImageFilter(_)))
        .cloned()
        .collect()
}

fn image_filters(run: &FrameRun) -> Vec<ImageFilter> {
    let image = |layer: Layer| match layer {
        Layer::ImageFilter(layer) => layer.filter().clone(),
        other => panic!("not the layer of an image filter: {other:?}"),
    };
    layers(run).into_iter().map(image).collect()
}

/// Updates the filtered node to `next` as a rebuild of its widget does, runs a frame, and answers
/// what the update asked for and how many nodes the frame painted.
fn updated<T: Render>(run: &mut FrameRun, mut next: T) -> (RenderUpdateImpact, u64) {
    let id = run.id("filtered");
    let mut asked = RenderUpdateImpact::NONE;
    update_render_object::<Mounted<T>>(run.owner_mut(), id, |node| {
        asked = node.update(&mut next);
        asked
    });
    let before = run.owner().counters().nodes_painted;
    run.pump();
    (asked, run.owner().counters().nodes_painted - before)
}

/// Another colour filter is another layer around the same pictures.
pub(super) fn harness_color_filtered_changes_its_filter_without_a_paint_of_the_child() {
    let (gray, tint) = (
        ColorFilter::grayscale(),
        ColorFilter::mode(Color::BLUE, BlendMode::SrcIn),
    );
    let mut run = mounted(box_node(Mounted::new(RenderColorFiltered::new(gray))));
    let stated = |run: &FrameRun| {
        layers(run)
            .into_iter()
            .map(|layer| match layer {
                Layer::ColorFilter(layer) => layer.color_filter(),
                other => panic!("not the layer of a colour filter: {other:?}"),
            })
            .collect::<Vec<ColorFilter>>()
    };
    assert_eq!(stated(&run), [gray]);

    let changed = updated(&mut run, RenderColorFiltered::new(tint));
    assert_eq!(
        changed,
        (RenderUpdateImpact::COMPOSITED_LAYER_UPDATE, PATCHED)
    );
    assert_eq!(stated(&run), [tint]);

    let same = updated(&mut run, RenderColorFiltered::new(tint));
    assert_eq!(same, (RenderUpdateImpact::NONE, 0));
}

/// A blur that stays on one step of its reach is another layer around the same pictures, and one that
/// leaves the step is a paint of its boundary.
pub(super) fn harness_image_filtered_changes_its_filter_without_a_paint_of_the_child() {
    let mut run = mounted(box_node(Mounted::new(RenderImageFiltered::new(blur(4.0)))));
    assert_eq!(image_filters(&run), [blur(4.0)]);

    let changed = updated(&mut run, RenderImageFiltered::new(blur(6.0)));
    assert_eq!(
        changed,
        (RenderUpdateImpact::COMPOSITED_LAYER_UPDATE, PATCHED)
    );
    assert_eq!(image_filters(&run), [blur(6.0)]);

    let (asked, painted) = updated(&mut run, RenderImageFiltered::new(blur(20.0)));
    assert_eq!(asked, RenderUpdateImpact::COMPOSITED_LAYER_UPDATE);
    assert!(
        painted > PATCHED,
        "a blur that reaches a step farther paints its boundary: {painted} nodes"
    );
    assert_eq!(image_filters(&run), [blur(20.0)]);
}

/// A filter that is off is no layer, and its value changes nothing until it is on again.
pub(super) fn harness_image_filtered_pushes_no_layer_while_disabled() {
    let mut run = mounted(box_node(Mounted::new(
        RenderImageFiltered::new(blur(4.0)).with_enabled(false),
    )));
    assert!(layers(&run).is_empty());
    assert!(run.painted(), "the child is painted as it is");

    let turned = |enabled| {
        RenderImageFiltered::new(blur(8.0))
            .with_alignment(Alignment::CENTER)
            .with_enabled(enabled)
    };
    let hidden = updated(&mut run, turned(false));
    assert_eq!(hidden, (RenderUpdateImpact::NONE, 0));

    let (asked, _) = updated(&mut run, turned(true));
    assert_eq!(asked, RenderUpdateImpact::PAINT);
    assert_eq!(image_filters(&run), [blur(8.0)]);

    let (asked, _) = updated(&mut run, turned(false));
    assert!(asked.needs_paint());
    assert!(layers(&run).is_empty());
}

/// With no child there is nothing to filter: a filter that colours transparent pixels would fill
/// the window. Another filter changes nothing of that.
pub(super) fn harness_a_filter_with_no_child_pushes_no_layer() {
    fn unfiltered<T: Render<Children = Through>>(shown: T, next: T) {
        let node = box_node(Mounted::new(shown)).label("filtered");
        let mut run =
            RenderTester::mount(box_node(Mounted::new(RenderRepaintBoundary)).child(node))
                .with_size(Size::new(200.0, 200.0))
                .run_frame();
        let filters = |run: &FrameRun| {
            run.layer_tree().map_or(0, |tree| {
                tree.iter()
                    .filter(|(_, node)| {
                        matches!(node.layer(), Layer::ColorFilter(_) | Layer::ImageFilter(_))
                    })
                    .count()
            })
        };
        assert_eq!(filters(&run), 0);
        let (asked, _) = updated(&mut run, next);
        assert_eq!(asked, RenderUpdateImpact::COMPOSITED_LAYER_UPDATE);
        assert_eq!(filters(&run), 0);
    }
    let tint = |color| RenderColorFiltered::new(ColorFilter::mode(color, BlendMode::SrcOver));
    unfiltered(tint(Color::BLUE), tint(Color::RED));
    let blurred = |sigma| RenderImageFiltered::new(blur(sigma));
    unfiltered(blurred(4.0), blurred(6.0));
}

/// A filter moves pixels and nothing else: the child is hit where it was laid out.
pub(super) fn harness_a_filtered_subtree_is_hit_where_it_is_laid_out() {
    let filtered = |node: TreeNode| {
        RenderTester::mount(
            box_node(Mounted::new(RenderPadding::new(EdgeInsets::new(
                10.0, 0.0, 0.0, 20.0,
            ))))
            .child(node.child(box_node(RenderColoredBox::red(40.0, 30.0)).label("child"))),
        )
        .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
        .run_frame()
    };
    for (what, node) in [
        (
            "a colour filter",
            box_node(Mounted::new(
                RenderColorFiltered::new(ColorFilter::invert()),
            )),
        ),
        (
            "a blur",
            box_node(Mounted::new(RenderImageFiltered::new(blur(8.0)))),
        ),
        (
            "a magnifier",
            box_node(Mounted::new(RenderImageFiltered::new(magnifier(3.0)))),
        ),
    ] {
        let run = filtered(node);
        let child = run.id("child");
        for ((x, y), hit) in [
            ((21.0, 11.0), true),
            ((59.0, 39.0), true),
            ((19.0, 11.0), false),
            ((61.0, 39.0), false),
            ((59.0, 41.0), false),
        ] {
            assert_eq!(run.hit(x, y).contains(&child), hit, "{what} at {x}, {y}");
        }
    }
}

/// A transform stage about the centre of the box holds that point still, wherever the box is
/// painted and whatever its size becomes.
pub(super) fn harness_image_filtered_keeps_its_pivot_in_the_box() {
    let node = || {
        box_node(Mounted::new(
            RenderImageFiltered::new(magnifier(2.0)).with_alignment(Alignment::CENTER),
        ))
        .child(box_node(RenderColoredBox::red(40.0, 30.0)).label("child"))
    };
    let still = |run: &FrameRun, (x, y): (f64, f64)| {
        let filters = image_filters(run);
        let [ImageFilter::Transform { transform, .. }] = &*filters else {
            panic!("one transform filter: {filters:?}");
        };
        let [xx, yx, xy, yy, x0, y0] = transform.inverse_coefficients();
        assert_eq!(
            (xx * x + xy * y + x0, yx * x + yy * y + y0),
            (x, y),
            "the filter moves the centre of its box"
        );
    };
    for (left, top) in [(0.0, 0.0), (20.0, 10.0)] {
        let padding = EdgeInsets::new(top, 0.0, 0.0, left);
        let mut run =
            RenderTester::mount(box_node(Mounted::new(RenderPadding::new(padding))).child(node()))
                .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
                .run_frame();
        still(&run, (left + 20.0, top + 15.0));

        let child = run.id("child");
        run.update::<RenderColoredBox>(child, |child| {
            *child = RenderColoredBox::red(80.0, 60.0);
        });
        run.pump();
        still(&run, (left + 40.0, top + 30.0));
    }
}

/// A producer builds each step of an animated filter through `try_new`: a step that is not finite
/// is an error it drops, so the frame changes nothing and the node keeps the filter of the step
/// before.
pub(super) fn harness_an_animated_filter_keeps_its_filter_at_a_step_that_is_not_finite() {
    let mut run = mounted(box_node(Mounted::new(RenderImageFiltered::new(blur(4.0)))));
    let mut kept = blur(4.0);
    let mut step = |run: &mut FrameRun, sample: f64| {
        kept = match FilterLength::try_new(sample) {
            Ok(sigma) => ImageFilter::blur(sigma),
            Err(NonFiniteParameter) => kept.clone(),
        };
        updated(run, RenderImageFiltered::new(kept.clone()))
    };
    let patched = (RenderUpdateImpact::COMPOSITED_LAYER_UPDATE, PATCHED);
    assert_eq!(step(&mut run, 5.0), patched);
    assert_eq!(image_filters(&run), [blur(5.0)]);
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(step(&mut run, bad), (RenderUpdateImpact::NONE, 0), "{bad}");
        assert!(
            run.layer_tree().is_none(),
            "a step of {bad} asks for no frame"
        );
    }
    let id = run.id("filtered");
    run.owner_mut().mark_needs_paint(id);
    run.pump();
    assert_eq!(image_filters(&run), [blur(5.0)]);
    assert_eq!(step(&mut run, 6.0), patched);
    assert_eq!(image_filters(&run), [blur(6.0)]);
}

/// The walk, a patch and every coordinate query read a node's effects: the read of a filter clones
/// a reference count and allocates nothing.
pub(super) fn harness_a_filtered_nodes_effects_read_allocates_nothing() {
    fn requests<R: RenderObject<BoxProtocol>>(node: &R) -> u64 {
        let before = HeapCounts::now();
        let effects =
            std::hint::black_box(RenderObject::paint_effects(node, Size::new(40.0, 30.0)));
        let asked = HeapCounts::now().since(before).allocations;
        assert!(
            effects.is_some_and(|effects| effects.filter.is_some()),
            "the read states the filter"
        );
        asked
    }
    let chain = ImageFilter::Compose(vec![blur(4.0), ImageFilter::matrix(ColorMatrix::sepia())]);
    let image = mounted(box_node(Mounted::new(RenderImageFiltered::new(chain))))
        .read_all::<Mounted<RenderImageFiltered>, u64>(requests);
    let color = mounted(box_node(Mounted::new(RenderColorFiltered::new(
        ColorFilter::sepia(),
    ))))
    .read_all::<Mounted<RenderColorFiltered>, u64>(requests);
    let asked = [image, color].map(|reads| {
        let counts = reads.into_iter().map(|(_, asked)| asked);
        counts.collect::<Vec<u64>>()
    });
    assert_eq!(asked, [[0], [0]]);
}
