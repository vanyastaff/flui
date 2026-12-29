//! Rows of `RenderSliverWheel` and the arithmetic of `WheelGeometry` (ADR-0544 §2): the items stand
//! round a cylinder, and paint, a hit, the semantics node and the input region of each lie in one
//! place, the one its layout gave it.
//!
//! The viewport is 216 by 120 and an item 32 long, Flutter's picker values unless a row says
//! otherwise. The render tester services no child request, so a row seeds the children it reads.

use std::cell::Cell;
use std::num::NonZeroUsize;
use std::rc::Rc;

use flui_foundation::Variable;
use flui_foundation::geometry::{DevicePixelRatio, Matrix4, Point, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_objects::{
    RenderColoredBox, RenderSliverToBoxAdapter, RenderSliverWheel, RenderViewport, WheelConfig,
    WheelDiameterRatio, WheelGeometry, WheelItemExtent, WheelMagnification, WheelOffAxisFraction,
    WheelOpacity, WheelPerspective, WheelPose, WheelShape, WheelSqueeze,
};
use flui_painting::DrawOp;
use flui_painting::styling::Color;
use flui_rendering::constraints::{AxisDirection, BoxConstraints, SliverConstraints};
use flui_rendering::context::BoxLayoutContext;
use flui_rendering::input_regions::InputRegion;
use flui_rendering::parent_data::{BoxParentData, SliverMultiBoxAdaptorParentData};
use flui_rendering::testing::{
    FrameRun, ParentDataSeed, Probe, RenderTester, TreeNode, box_node, inspect, sliver, sliver_node,
};
use flui_rendering::traits::RenderBox;
use flui_rendering::view::{OffsetWriteCause, ScrollPosition};
use flui_rendering::{RenderResult, RenderUpdateImpact};

use super::lazy_demand::take_demand;
use super::shown::{published_as, seen_child, wheel_publishes};
use super::sliver_testing::{AXES, sized, viewport};

/// The viewport along the scroll axis and across it, and an item's extent.
const VIEW: f64 = 216.0;
const CROSS: f64 = 120.0;
const ITEM: f64 = 32.0;

const LABELS: [&str; 20] = [
    "item0", "item1", "item2", "item3", "item4", "item5", "item6", "item7", "item8", "item9",
    "item10", "item11", "item12", "item13", "item14", "item15", "item16", "item17", "item18",
    "item19",
];

fn extent(value: f64) -> WheelItemExtent {
    WheelItemExtent::try_new(value).expect("an extent in range")
}

/// Flutter's `CupertinoPicker`: a diameter of 1.07 viewports, a squeeze of 1.45, a perspective of
/// 0.003.
fn picker() -> WheelShape {
    let mut shape = WheelShape::default();
    shape.diameter_ratio = WheelDiameterRatio::try_new(1.07).expect("in range");
    shape.squeeze = WheelSqueeze::try_new(1.45).expect("in range");
    shape
}

fn magnified(by: f64) -> WheelShape {
    let mut shape = picker();
    shape.magnification = WheelMagnification::try_new(by).expect("in range");
    shape
}

fn config(shape: WheelShape) -> WheelConfig {
    let mut config = WheelConfig::new(extent(ITEM));
    config.shape = shape;
    config
}

fn geometry(config: &WheelConfig) -> WheelGeometry {
    WheelGeometry::try_new(&config.shape, config.item_extent, VIEW, CROSS)
        .expect("a finite viewport")
}

/// The colour item `index` is painted in.
fn colour(index: usize) -> Color {
    Color::rgb(200, u8::try_from(index).expect("a small index"), 0)
}

/// A wheel over the first `count` items, all resident, in a viewport along `axis` at `offset`.
fn wheel(axis: AxisDirection, config: WheelConfig, count: usize, offset: f64) -> TreeNode {
    let items = (0..count).map(|index| {
        let leaf = box_node(RenderColoredBox::new(
            [200.0 / 255.0, index as f32 / 255.0, 0.0, 1.0],
            Size::ZERO,
        ));
        seen_child(LABELS[index], leaf).with_parent_data_seed(
            ParentDataSeed::SliverMultiBoxAdaptor(SliverMultiBoxAdaptorParentData::new(index)),
        )
    });
    let sliver = sliver_node(RenderSliverWheel::new(config, count)).label("wheel");
    viewport(axis, offset, [sliver.children(items)])
}

fn tester(axis: AxisDirection, root: TreeNode) -> RenderTester {
    RenderTester::mount(root)
        .with_size(sized(axis, VIEW, CROSS))
        .with_semantics_enabled()
}

/// [`wheel`] along the vertical axis, after a frame.
fn shown(config: WheelConfig, count: usize, offset: f64) -> FrameRun {
    let axis = AxisDirection::TopToBottom;
    tester(axis, wheel(axis, config, count, offset)).run_frame()
}

fn close(a: Rect, b: Rect) -> bool {
    [
        a.left() - b.left(),
        a.top() - b.top(),
        a.right() - b.right(),
        a.bottom() - b.bottom(),
    ]
    .into_iter()
    .all(|gap| gap.abs() < 1e-6)
}

/// Where item `index` is painted, in the root's coordinates, once for each time.
fn painted(run: &FrameRun, index: usize) -> Vec<Rect> {
    run.draw_list()
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::Rect { rect, paint } if paint.color == colour(index) => {
                let (left, top) = command.transform.transform_point(rect.left(), rect.top());
                let (right, bottom) = command
                    .transform
                    .transform_point(rect.right(), rect.bottom());
                Some(Rect::from_ltrb(left, top, right, bottom))
            }
            _ => None,
        })
        .collect()
}

fn regions(run: &FrameRun) -> Vec<Rect> {
    run.owner()
        .input_regions()
        .iter()
        .map(InputRegion::rect)
        .collect()
}

fn hits(run: &FrameRun, index: usize, at: Point) -> bool {
    run.hit(at.x, at.y).contains(&run.id(LABELS[index]))
}

/// `rect` cut to the window, as the viewport's clip cuts what a reader is told.
fn in_window(axis: AxisDirection, rect: Rect) -> Rect {
    rect.intersect(&Rect::from_origin_size(
        Point::ZERO,
        sized(axis, VIEW, CROSS),
    ))
    .expect("some of the item lies in the window")
}

/// The rectangle of a pose along `axis`.
fn posed(axis: AxisDirection, pose: &WheelPose) -> Rect {
    let (near, far) = (pose.main, pose.main + pose.main_scale * ITEM);
    let (left, right) = (pose.cross, pose.cross + pose.cross_scale * CROSS);
    match axis {
        AxisDirection::TopToBottom => Rect::from_ltrb(left, near, right, far),
        AxisDirection::BottomToTop => Rect::from_ltrb(left, VIEW - far, right, VIEW - near),
        AxisDirection::LeftToRight => Rect::from_ltrb(near, left, far, right),
        AxisDirection::RightToLeft => Rect::from_ltrb(VIEW - far, left, VIEW - near, right),
    }
}

/// Paint, the semantics node, the input region and hits have item `index` at its pose and nowhere
/// else.
fn assert_stands(axis: AxisDirection, run: &FrameRun, index: usize, pose: &WheelPose, case: &str) {
    let expected = posed(axis, pose);
    let case = format!("{axis:?}, {case}, item {index}");
    let drawn = painted(run, index);
    assert_eq!(drawn.len(), 1, "{case}: painted once");
    assert!(
        close(drawn[0], expected),
        "{case}: painted at {drawn:?}, not {expected:?}"
    );
    let seen = in_window(axis, expected);
    let (published, hidden) = published_as(run, LABELS[index]).expect("the item is published");
    assert!(
        !hidden && close(published, seen),
        "{case}: published at {published:?}, not {seen:?}"
    );
    let reported = regions(run)
        .into_iter()
        .filter(|&rect| close(rect, seen))
        .count();
    assert_eq!(
        reported,
        1,
        "{case}: one region at {seen:?} of {:?}",
        regions(run)
    );
    let inside = seen.center();
    assert!(
        hits(run, index, inside),
        "{case}: hit at its middle, {inside:?}"
    );
}

/// An item off the centre is hit where the cylinder has it, by a layout alone: a press before the
/// first paint finds the place of the layout, which Flutter's wheel learns by painting (#126491).
pub(super) fn harness_wheel_hits_an_item_through_its_cylinder_transform_before_the_first_paint() {
    let axis = AxisDirection::TopToBottom;
    let config = config(picker());
    let run = tester(axis, wheel(axis, config, 20, 10.0 * ITEM)).run_layout();
    let hit = |index: usize, y: f64| {
        inspect::hit_path(run.owner(), CROSS / 2.0, y).contains(&run.id(LABELS[index]))
    };
    for index in 7..=13 {
        let pose = geometry(&config)
            .pose(index, 10.0 * ITEM)
            .expect("in sight");
        let end = pose.main + pose.main_scale * ITEM;
        assert!(
            (index > 10 || hit(index, pose.main + 0.5)) && (index < 10 || hit(index, end - 0.5)),
            "item {index}"
        );
        assert!(
            !hit(index, pose.main - 0.5) && !hit(index, end + 0.5),
            "item {index}"
        );
    }
    let flat = geometry(&config).flat(13, 10.0 * ITEM);
    let pose = geometry(&config).pose(13, 10.0 * ITEM).expect("in sight");
    assert!(
        flat > pose.main + pose.main_scale * ITEM,
        "precondition: the cylinder moved the item"
    );
}

/// The item under the magnifier is hit over its enlarged rectangle, past the extent it was laid out
/// at.
pub(super) fn harness_wheel_hits_the_magnified_item_through_the_magnifier_transform() {
    let run = shown(config(magnified(1.5)), 20, 10.0 * ITEM);
    let middle = VIEW / 2.0;
    for y in [middle - 23.5, middle, middle + 23.5] {
        assert!(hits(&run, 10, Point::new(CROSS / 2.0, y)), "at {y}");
    }
    for y in [middle - 24.5, middle + 24.5] {
        assert!(!hits(&run, 10, Point::new(CROSS / 2.0, y)), "at {y}");
    }
}

/// No item jumps as it crosses the edge of the magnified band (Flutter's #131544): over steps of a
/// hundredth of an item every edge moves by little more than the scroll does.
pub(super) fn harness_wheel_magnification_is_continuous_across_the_band_edge() {
    let geometry = geometry(&config(magnified(1.5)));
    let step = ITEM / 100.0;
    let edges = |offset: f64| {
        let pose = geometry.pose(10, offset).expect("in sight");
        [
            pose.main,
            pose.main + pose.main_scale * ITEM,
            pose.cross,
            pose.cross + pose.cross_scale * CROSS,
        ]
    };
    let mut offset = 8.5 * ITEM;
    while offset < 11.5 * ITEM {
        for (before, after) in edges(offset).into_iter().zip(edges(offset + step)) {
            assert!(
                (before - after).abs() < 2.0 * step,
                "an edge moves from {before} to {after} at {offset}"
            );
        }
        offset += step;
    }
}

/// An item turned past the edge of the cylinder is neither laid out, painted, hit nor published.
pub(super) fn harness_wheel_skips_items_beyond_a_quarter_turn() {
    let mut shape = WheelShape::default();
    shape.diameter_ratio = WheelDiameterRatio::try_new(0.5).expect("in range");
    shape.perspective = WheelPerspective::try_new(0.0).expect("in range");
    let config = config(shape);
    let run = shown(config, 20, 10.0 * ITEM);
    // A quarter turn is half of the viewport away here: 3.375 items.
    assert_eq!(geometry(&config).window(10.0 * ITEM, 20), 7..14);
    for (index, label) in LABELS.into_iter().enumerate() {
        let shown = (7..14).contains(&index);
        let pose = geometry(&config).pose(index, 10.0 * ITEM);
        assert_eq!(pose.is_some(), shown, "{label}");
        assert_eq!(
            painted(&run, index).len(),
            usize::from(shown),
            "{label} is painted"
        );
        assert_eq!(
            published_as(&run, label).is_some(),
            shown,
            "{label} is published"
        );
    }
    assert_eq!(regions(&run).len(), 7, "the others have a region each");
}

/// The window is the items in sight and no other, so none comes or goes inside the viewport. A tall
/// viewport under a perspective is one where the items past Flutter's window would still show.
pub(super) fn harness_wheel_window_is_every_item_in_sight() {
    let mut inward = magnified(0.5);
    inward.diameter_ratio = WheelDiameterRatio::try_new(2.0).expect("in range");
    let mut most = 0;
    let mut squeezed = Vec::new();
    for (ratio, squeeze, magnification) in [
        (2.0, 3.0, 1.0),
        (5.0, 1.45, 0.01),
        (100.0, 10.0, 1.0),
        (5.0, 4.0, 2.0),
    ] {
        let mut shape = magnified(magnification);
        shape.diameter_ratio = WheelDiameterRatio::try_new(ratio).expect("in range");
        shape.squeeze = WheelSqueeze::try_new(squeeze).expect("in range");
        squeezed.push(shape);
    }
    let shapes = [WheelShape::default(), picker(), magnified(1.5), inward];
    for shape in shapes.into_iter().chain(squeezed) {
        for (view, item) in [(216.0, 32.0), (800.0, 32.0), (800.0, 480.0), (100.0, 300.0)] {
            let geometry = WheelGeometry::try_new(&shape, extent(item), view, CROSS)
                .expect("a finite viewport");
            for step in 0..=20 {
                let offset = (100.0 + f64::from(step) / 20.0) * item;
                let in_sight = |slot: &usize| {
                    geometry.pose(*slot, offset).is_some_and(|pose| {
                        pose.main < view && pose.main + pose.main_scale * item > 0.0
                    })
                };
                let expected: Vec<usize> = (0..200).filter(in_sight).collect();
                let window: Vec<usize> = geometry.window(offset, 200).collect();
                assert_eq!(window, expected, "{shape:?}, {item} in {view} at {offset}");
                most = most.max(window.len());
            }
        }
    }
    assert!(
        most > 27,
        "Flutter's window holds 27 of the tall viewport: {most}"
    );
}

/// Paint, the semantics node, the input region and a hit agree on every item in sight, a magnifier
/// and a cylinder off the axis included.
pub(super) fn harness_wheel_semantics_rect_follows_its_transform() {
    let mut leaning = magnified(1.2);
    leaning.off_axis_fraction = WheelOffAxisFraction::try_new(-0.4).expect("in range");
    for (case, shape) in [
        ("a picker", picker()),
        ("a magnifier", magnified(1.5)),
        ("off the axis", leaning),
    ] {
        let config = config(shape);
        let offset = 330.0;
        let run = shown(config, 20, offset);
        for index in 7..=13 {
            let pose = geometry(&config).pose(index, offset).expect("in sight");
            assert_stands(AxisDirection::TopToBottom, &run, index, &pose, case);
        }
    }
}

/// An item half in the magnified band is painted once, with one region and one semantics node.
pub(super) fn harness_wheel_item_across_the_band_edge_reports_its_regions_once() {
    let config = config(magnified(1.5));
    let offset = 10.5 * ITEM;
    let run = shown(config, 20, offset);
    let mut in_sight = 0;
    for index in 0..20 {
        let Some(pose) = geometry(&config).pose(index, offset) else {
            continue;
        };
        if geometry(&config).window(offset, 20).contains(&index) {
            in_sight += 1;
            if matches!(index, 10 | 11) {
                assert_stands(
                    AxisDirection::TopToBottom,
                    &run,
                    index,
                    &pose,
                    "across the edge",
                );
            }
        }
    }
    assert_eq!(regions(&run).len(), in_sight);
}

/// A box that lays one sliver out under the constraints it was made with, and reports whether the
/// sliver had a layout to keep: a child whose layout failed has none.
#[derive(Debug)]
struct Host(SliverConstraints, Rc<Cell<bool>>);

impl Inspect for Host {
    fn kind(&self) -> &'static str {
        "Host"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl RenderBox for Host {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> RenderResult<Size> {
        ctx.layout_sliver_child(0, self.0)?;
        self.1.set(ctx.settled_sliver_child(0).is_some());
        Ok(ctx.constrain(Size::new(CROSS, VIEW)))
    }
}

/// An unbounded viewport or cross axis is a layout error and not a transform with no numbers in it
/// (Flutter's #31650).
pub(super) fn harness_wheel_under_unbounded_constraints_is_a_layout_error() {
    let laid_out = |main: f64, cross: f64| {
        let constraints = sliver::vertical()
            .viewport_main_axis_extent(main)
            .remaining_paint_extent(main)
            .cross_axis_extent(cross)
            .build();
        let settled = Rc::new(Cell::new(false));
        let wheel = sliver_node(RenderSliverWheel::new(config(picker()), 3));
        let host = Host(constraints, Rc::clone(&settled));
        let _run = RenderTester::mount(box_node(host).child(wheel))
            .with_size(Size::new(CROSS, VIEW))
            .run_layout();
        settled.get()
    };
    assert!(
        laid_out(VIEW, CROSS),
        "precondition: a bounded one lays out"
    );
    assert!(!laid_out(VIEW, f64::INFINITY), "an unbounded cross axis");
    assert!(!laid_out(f64::INFINITY, CROSS), "an unbounded viewport");
}

/// A change of the item count lays the wheel out again (Flutter's #58144).
pub(super) fn harness_wheel_relays_out_when_its_item_count_changes() {
    let mut run = shown(config(picker()), 12, 10.0 * ITEM);
    let id = run.id("wheel");
    assert_eq!(run.sliver_geometry(id).scroll_extent, 11.0 * ITEM + VIEW);
    assert_eq!(
        painted(&run, 11).len(),
        1,
        "precondition: item 11 is in sight"
    );
    run.update::<RenderSliverWheel>(id, |wheel| {
        assert_eq!(wheel.set_item_count(12), RenderUpdateImpact::NONE);
        assert!(wheel.set_item_count(11).needs_layout());
        let same = *wheel.config();
        assert_eq!(wheel.set_config(same), RenderUpdateImpact::NONE);
        assert!(wheel.set_config(config(magnified(1.5))).needs_layout());
    });
    run.pump();
    assert_eq!(run.sliver_geometry(id).scroll_extent, 10.0 * ITEM + VIEW);
    assert_eq!(painted(&run, 11), [], "no item past the count is shown");
    assert_eq!(painted(&run, 10).len(), 1);
}

/// A wheel along any axis stands as the vertical one does, turned.
pub(super) fn harness_wheel_lays_out_along_the_horizontal_axis() {
    let config = config(magnified(1.5));
    let offset = 330.0;
    for axis in AXES {
        let run = tester(axis, wheel(axis, config, 20, offset)).run_frame();
        for index in 7..=13 {
            let pose = geometry(&config).pose(index, offset).expect("in sight");
            assert_stands(axis, &run, index, &pose, "turned");
        }
    }
}

/// What a frame lays out follows from the viewport and not from the count, the run of a looping
/// wheel included.
pub(super) fn harness_wheel_lays_out_its_window_whatever_the_item_count() {
    // `ceil(216 * 1.45 / 32) + 3`.
    const MOST: usize = 13;
    let asked = |count: usize, slot: usize, part: f64| {
        let sliver = sliver_node(RenderSliverWheel::new(config(picker()), count)).label("wheel");
        let axis = AxisDirection::TopToBottom;
        let offset = (slot as f64 + part) * ITEM;
        let mut run = tester(axis, viewport(axis, offset, [sliver])).run_frame();
        let id = run.id("wheel");
        let (wanted, _) = take_demand::<RenderSliverWheel>(run.owner_mut(), id).expect("laid out");
        assert!(
            wanted.contains(&slot),
            "{count}: the item at the centre is asked for"
        );
        wanted.len()
    };
    for part in [0.0, 0.25, 0.5, 0.75] {
        let of_20 = asked(20, 9, part);
        assert!(of_20 <= MOST, "{part}: {of_20} items");
        assert_eq!(asked(10_000_000, 5_000_000, part), of_20, "{part}");
        assert_eq!(asked(1 << 31, 1 << 30, part), of_20, "{part}");
    }
}

/// The items past one from the centre share one group and at most two are on the way to it; an
/// opaque wheel has no group.
pub(super) fn harness_wheel_paints_at_most_three_opacity_groups() {
    let mut faded = config(picker());
    faded.off_center_opacity = WheelOpacity::try_new(0.5).expect("in range");
    let groups = |config, offset: f64| shown(config, 20, offset).paint().opacities();
    assert_eq!(groups(faded, 10.0 * ITEM), [0.5], "at rest");
    for part in 1..8 {
        let found = groups(faded, (10.0 + f64::from(part) / 8.0) * ITEM);
        assert_eq!(
            found.len(),
            if part == 4 { 2 } else { 3 },
            "{part}/8 of the way: {found:?}"
        );
        assert_eq!(found[0], 0.5, "{part}/8 of the way: {found:?}");
        assert_eq!(
            groups(config(picker()), (10.0 + f64::from(part) / 8.0) * ITEM),
            [0.0_f64; 0]
        );
    }
    // Every item in sight is drawn once, in a group or out of one.
    let between = 10.25 * ITEM;
    let run = shown(faded, 20, between);
    for index in geometry(&faded).window(between, 20) {
        assert_eq!(painted(&run, index).len(), 1, "item {index} is drawn once");
    }
    // An item no one sees is still there for a hit and for a reader.
    faded.off_center_opacity = WheelOpacity::try_new(0.0).expect("in range");
    let run = shown(faded, 20, 10.0 * ITEM);
    let pose = geometry(&faded).pose(8, 10.0 * ITEM).expect("in sight");
    let at = posed(AxisDirection::TopToBottom, &pose);
    assert!(hits(&run, 8, at.center()) && published_as(&run, "item8").is_some());
}

/// Moves the viewport of `run` to `offset`, past its range too, as a drag does.
fn pull(run: &mut FrameRun, offset: f64) {
    let (position, writer) = ScrollPosition::with_writer(0.0);
    let port = run.id("viewport");
    run.update::<RenderViewport<ScrollPosition>>(port, |viewport| {
        let _impact = viewport.set_offset(position);
    });
    run.pump();
    writer.set_pixels(offset, OffsetWriteCause::UserInput);
    run.update::<RenderViewport<ScrollPosition>>(port, |_| {});
    run.pump();
}

/// Pulled past its first item the wheel turns on: the first item stands as far past the centre as
/// it was pulled, and the wheel still fills the viewport.
pub(super) fn harness_wheel_pulled_past_its_first_item_keeps_its_window() {
    let config = config(picker());
    for axis in AXES {
        for (offset, items) in [(-40.0, 0..=2), (19.0 * ITEM + 40.0, 17..=19)] {
            let mut run = tester(axis, wheel(axis, config, 20, 0.0)).run_frame();
            pull(&mut run, offset);
            for index in items {
                let pose = geometry(&config).pose(index, offset).expect("in sight");
                assert_stands(axis, &run, index, &pose, "pulled");
            }
            let sliver = run.sliver_geometry(run.id("wheel"));
            assert_eq!(sliver.paint_extent, VIEW, "{axis:?}: {sliver:?}");
        }
    }
}

/// Under a box that takes a part of the window the wheel paints in the rest of it.
pub(super) fn harness_wheel_under_a_box_paints_in_what_is_left_of_the_window() {
    let axis = AxisDirection::TopToBottom;
    let header = Size::new(CROSS, 100.0);
    let items = [0, 1].map(|index| {
        let leaf = box_node(RenderColoredBox::new([1.0; 4], Size::ZERO));
        seen_child(LABELS[index], leaf).with_parent_data_seed(
            ParentDataSeed::SliverMultiBoxAdaptor(SliverMultiBoxAdaptorParentData::new(index)),
        )
    });
    let wheel = sliver_node(RenderSliverWheel::new(config(picker()), 2)).label("wheel");
    let slivers = [
        sliver_node(RenderSliverToBoxAdapter::new())
            .child(box_node(RenderColoredBox::new([1.0; 4], header))),
        wheel.children(items),
    ];
    let run = tester(axis, viewport(axis, 0.0, slivers)).run_frame();
    let sliver = run.sliver_geometry(run.id("wheel"));
    assert_eq!(
        (sliver.paint_extent, sliver.layout_extent),
        (VIEW - 100.0, VIEW - 100.0),
        "{sliver:?}"
    );
    assert_eq!(sliver.scroll_extent, ITEM + VIEW, "{sliver:?}");
}

/// A wheel without items, or in a viewport of no extent, shows nothing, and items that come give it
/// its range.
pub(super) fn harness_wheel_without_items_has_no_extent_and_shows_nothing() {
    let mut run = shown(config(picker()), 0, 0.0);
    let id = run.id("wheel");
    assert_eq!(run.sliver_geometry(id).scroll_extent, 0.0);
    assert!(regions(&run).is_empty() && run.draw_list().iter().next().is_none());
    run.update::<RenderSliverWheel>(id, |wheel| {
        let _impact = wheel.set_item_count(3);
    });
    run.pump();
    assert_eq!(run.sliver_geometry(id).scroll_extent, 2.0 * ITEM + VIEW);
}

/// A viewport of no extent shows no item and keeps the range, so the wheel stands where it stood once
/// the viewport has an extent again.
pub(super) fn harness_wheel_in_a_viewport_of_no_extent_keeps_its_place() {
    let mut run = shown(config(picker()), 20, 10.0 * ITEM);
    run.owner_mut()
        .set_root_constraints(Some(BoxConstraints::tight(Size::new(CROSS, 0.0))));
    run.pump();
    let sliver = run.sliver_geometry(run.id("wheel"));
    assert_eq!(
        (sliver.scroll_extent, sliver.paint_extent),
        (19.0 * ITEM, 0.0)
    );
    assert!(regions(&run).is_empty(), "nothing is in sight");
    // A pinned item is laid out at its place in the content all the same, and announced.
    let id = run.id("wheel");
    run.update::<RenderSliverWheel>(id, |wheel| {
        let _impact = wheel.set_pinned(&[12]);
    });
    run.pump();
    assert!(wheel_publishes(&run, id, 12) && !wheel_publishes(&run, id, 10));
    let item = run.owner().render_tree().children(id)[12];
    assert_eq!(run.offset(item).dy, 1.5 * ITEM);
    run.owner_mut()
        .set_root_constraints(Some(BoxConstraints::tight(Size::new(CROSS, VIEW))));
    run.pump();
    let pose = geometry(&config(picker()))
        .pose(10, 10.0 * ITEM)
        .expect("in sight");
    assert_stands(AxisDirection::TopToBottom, &run, 10, &pose, "opened again");
}

/// At rest the item at the centre stands under no scale, at an extent no device pixel ends on: the
/// viewport rests a hair off it, and the wheel does not.
pub(super) fn harness_wheel_at_rest_draws_its_centre_item_under_no_scale() {
    let mut config = config(picker());
    config.item_extent = extent(33.3);
    let axis = AxisDirection::TopToBottom;
    let mut run = tester(axis, wheel(axis, config, 20, 0.0)).run_frame();
    run.owner_mut()
        .set_device_pixel_ratio(DevicePixelRatio::try_new(1.5).expect("in range"));
    let port = run.id("viewport");
    for index in [1, 7, 10] {
        run.update::<RenderViewport<ScrollPosition>>(port, |viewport| {
            let _ = viewport.set_offset(ScrollPosition::fixed(index as f64 * 33.3));
        });
        run.pump();
        let (item, sliver) = (run.id(LABELS[index]), run.id("wheel"));
        let item = run
            .owner()
            .render_tree()
            .parent(item)
            .expect("under its region");
        let item = run
            .owner()
            .render_tree()
            .parent(item)
            .expect("under its container");
        let step = run.owner().transform_to(item, sliver).expect("laid out");
        let top = VIEW / 2.0 - 33.3 / 2.0;
        assert_eq!(step, Matrix4::translation(0.0, top, 0.0), "item {index}");
    }
}

/// The magnifier enlarges the item at the centre alike along the axis and across it.
pub(super) fn harness_wheel_magnifies_its_centre_item_evenly_on_both_axes() {
    let run = shown(config(magnified(1.5)), 20, 10.0 * ITEM);
    let expected = Rect::from_ltrb(
        CROSS / 2.0 * (1.0 - 1.5),
        VIEW / 2.0 - ITEM * 0.75,
        CROSS / 2.0 * (1.0 + 1.5),
        VIEW / 2.0 + ITEM * 0.75,
    );
    let drawn = painted(&run, 10);
    assert!(
        drawn.len() == 1 && close(drawn[0], expected),
        "{drawn:?}, not {expected:?}"
    );
    let plain = geometry(&config(picker()))
        .pose(11, 10.0 * ITEM)
        .expect("in sight");
    let next = geometry(&config(magnified(1.5)))
        .pose(11, 10.0 * ITEM)
        .expect("in sight");
    assert!(
        next.main > plain.main + 6.0,
        "the next item is pushed out from {plain:?}: {next:?}"
    );
}

/// The edges of an item go where the matrix of Flutter's
/// `MatrixUtils.createCylindricalProjectionTransform` sends them, in the middle of the item.
pub(super) fn harness_wheel_projects_an_items_edges_as_a_perspective_matrix_does() {
    let geometry = geometry(&config(picker()));
    let radius = VIEW * 1.07 / 2.0;
    let mut perspective = Matrix4::IDENTITY;
    perspective.m[11] = -0.003;
    perspective.m[14] = -radius;
    perspective.m[15] = 0.003 * radius + 1.0;
    for slot in 6..=14 {
        let offset = 10.2 * ITEM;
        let flat = slot as f64 * ITEM - offset;
        let angle = -2.0 * flat * (1.0_f64 / 1.07).asin() / (VIEW * 1.45);
        let matrix =
            perspective * Matrix4::rotation_x(angle) * Matrix4::translation(0.0, 0.0, radius);
        let pose = geometry.pose(slot, offset).expect("in sight");
        for (along, edge) in [(-0.5, pose.main), (0.5, pose.main + pose.main_scale * ITEM)] {
            let (_, y) = matrix
                .project_plane_point(0.0, along * ITEM)
                .expect("in front of the viewer");
            assert!(
                (VIEW / 2.0 + y - edge).abs() < 1e-9,
                "slot {slot}, edge {along}: {edge}, not {}",
                VIEW / 2.0 + y
            );
        }
    }
}

/// Whatever the parameters admitted, a pose is finite and no edge of an item passes the other. The
/// item that Flutter's projection sends through infinity (480 px on a small cylinder) is one of
/// them.
pub(super) fn harness_wheel_poses_are_finite_and_ordered_for_every_admitted_geometry() {
    let mut seen = 0;
    for ratio in [0.01, 0.5, 1.0, 2.0, 100.0] {
        for perspective in [0.0, 0.003, 0.01] {
            for squeeze in [0.01, 1.0, 1.45, 100.0] {
                for magnification in [0.01, 1.0, 1.5, 100.0] {
                    let mut shape = WheelShape::default();
                    shape.diameter_ratio = WheelDiameterRatio::try_new(ratio).expect("in range");
                    shape.perspective = WheelPerspective::try_new(perspective).expect("in range");
                    shape.squeeze = WheelSqueeze::try_new(squeeze).expect("in range");
                    shape.magnification =
                        WheelMagnification::try_new(magnification).expect("in range");
                    for (item, view) in [(1.0, 1e-3), (32.0, 216.0), (480.0, 800.0), (1e7, 1e9)] {
                        let geometry = WheelGeometry::try_new(&shape, extent(item), view, CROSS)
                            .expect("a finite viewport");
                        let case = format!("{shape:?}, {item} in {view}");
                        // Three items to each side of the centre.
                        for degree in -90..=90 {
                            let offset = (20.0 + f64::from(degree) / 30.0) * item;
                            let pose = |slot| geometry.pose(slot, offset);
                            let Some(at) = pose(20) else { continue };
                            seen += 1;
                            assert!(
                                [at.main, at.main_scale, at.cross, at.cross_scale]
                                    .iter()
                                    .all(|value| value.is_finite()),
                                "{case}: {at:?}"
                            );
                            assert!(
                                at.main_scale > 0.0 && at.cross_scale > 0.0,
                                "{case}: {at:?}"
                            );
                            assert!(
                                at.cross_scale <= magnification.max(1.0) + 1e-9,
                                "{case}: {at:?}"
                            );
                            // Perspective enlarges nothing more than twice (ADR-0544 §2.4).
                            assert!(
                                at.main_scale <= 2.0 * magnification.max(1.0) + 1e-9,
                                "{case}: {at:?}"
                            );
                        }
                    }
                }
            }
        }
    }
    assert!(seen > 10_000, "most of the items are in sight: {seen}");
}

/// A pinned item the wheel turned out of sight or left behind is laid out at a finite place and
/// published, and neither painted nor hit (ADR-0265).
pub(super) fn harness_wheel_keeps_a_pinned_item_out_of_sight() {
    let mut shape = WheelShape::default();
    shape.diameter_ratio = WheelDiameterRatio::try_new(0.5).expect("in range");
    let config = config(shape);
    // Left behind, and one past the edge of the cylinder, which the window ends at.
    for index in [0, 14] {
        let mut run = shown(config, 20, 10.0 * ITEM);
        assert!(!geometry(&config).window(10.0 * ITEM, 20).contains(&index));
        assert!(
            published_as(&run, LABELS[index]).is_none(),
            "precondition: not published"
        );
        let id = run.id("wheel");
        run.update::<RenderSliverWheel>(id, |wheel| {
            let _impact = wheel.set_pinned(&[index]);
        });
        run.pump();
        assert!(
            published_as(&run, LABELS[index]).is_some(),
            "item {index} is published"
        );
        assert_eq!(painted(&run, index), [], "item {index} is not painted");
        assert_eq!(painted(&run, 10).len(), 1, "the wheel shows the others");
    }
}

/// The slot an offset names is the nearest, clamped to the wheel, exact at the far end of a run of
/// 2^31.
#[test]
fn a_slot_and_its_offset_answer_each_other() {
    let geometry = geometry(&config(picker()));
    let slots = NonZeroUsize::new(1 << 31).expect("not zero");
    for slot in [0, 1, 1 << 30, (1 << 31) - 1] {
        let rest = geometry.offset_of(slot);
        for off in [-0.49, 0.0, 0.49] {
            assert_eq!(
                geometry.slot_at(rest + off * ITEM, slots),
                slot,
                "{slot} and {off}"
            );
        }
        let pose = geometry.pose(slot, rest).expect("at the centre");
        assert_eq!((pose.main_scale, pose.distance), (1.0, 0.0), "{slot}");
    }
    assert_eq!(geometry.slot_at(-1e9, slots), 0);
    assert_eq!(geometry.slot_at(1e300, slots), (1 << 31) - 1);
    assert_eq!(geometry.settled(ITEM + 0.2, 0.25), ITEM);
    assert_eq!(geometry.settled(ITEM + 0.3, 0.25), ITEM + 0.3);
}

/// A wheel has a geometry over a finite viewport and a finite extent across, and no other.
#[test]
fn a_wheel_has_no_geometry_without_a_finite_viewport() {
    let shape = picker();
    let over = |main: f64, cross: f64| WheelGeometry::try_new(&shape, extent(ITEM), main, cross);
    assert!(over(VIEW, CROSS).is_some() && over(VIEW, 0.0).is_some());
    for main in [f64::NAN, f64::INFINITY, 0.0, -1.0] {
        assert!(over(main, CROSS).is_none(), "a viewport of {main}");
    }
    for cross in [f64::NAN, f64::INFINITY, -1.0] {
        assert!(over(VIEW, cross).is_none(), "{cross} across");
    }
}

/// An offset that is no number, or past every slot, shows nothing and gives no pose with a number
/// missing in it.
#[test]
fn an_offset_that_is_no_number_shows_no_slot() {
    let geometry = geometry(&config(picker()));
    for offset in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(geometry.window(offset, 20), 0..0, "{offset}");
        assert_eq!(geometry.pose(3, offset), None, "{offset}");
    }
}

/// The window of a wheel that is all but flat is found from where its items meet the viewport's
/// edges. A search over all that faces the viewer would walk some 10^11 slots here and not end.
#[test]
fn an_almost_flat_wheel_finds_its_window_at_once() {
    let mut shape = WheelShape::default();
    shape.diameter_ratio = WheelDiameterRatio::try_new(1e10).expect("in range");
    shape.perspective = WheelPerspective::try_new(0.0).expect("in range");
    let geometry = geometry(&config(shape));
    let middle = 1_usize << 40;
    let window = geometry.window(geometry.offset_of(middle), usize::MAX);
    // Half of the viewport is 3.375 items, the half of the centre one among them.
    assert_eq!(window, middle - 3..middle + 4);
}

/// A parameter outside its range is refused with the range in the message.
#[test]
fn a_wheel_parameter_out_of_range_is_refused() {
    for value in [f64::NAN, f64::INFINITY, 0.0, -1.0] {
        assert!(WheelItemExtent::try_new(value).is_err(), "{value}");
        assert!(WheelDiameterRatio::try_new(value).is_err(), "{value}");
        assert!(WheelSqueeze::try_new(value).is_err(), "{value}");
        assert!(WheelMagnification::try_new(value).is_err(), "{value}");
    }
    assert!(WheelPerspective::try_new(0.0).is_ok() && WheelPerspective::try_new(0.011).is_err());
    assert!(WheelOpacity::try_new(1.0).is_ok() && WheelOpacity::try_new(1.1).is_err());
    assert!(WheelOffAxisFraction::try_new(-0.4).is_ok());
    let error = WheelPerspective::try_new(0.5).expect_err("too strong");
    assert_eq!(
        error.to_string(),
        "a wheel's perspective is 0.5, outside 0..=0.01"
    );
}
