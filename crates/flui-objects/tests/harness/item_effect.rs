//! Rows of the item effects of the four lazy slivers (`crates/flui-objects/src/sliver/item_effect.rs`,
//! ADR-0544 §5): an effect decides how an item is seen from its place in the viewport, and paint, a
//! hit, the semantics node and the input region of the item lie where the effect has it. The layout
//! stays: the geometry of the sliver is the one it has without an effect.
//!
//! Every row runs on `RenderSliverList`, `RenderSliverVariedExtentList`, `RenderSliverFixedExtentList`
//! and `RenderSliverGrid`. The render tester services no child request, so a row seeds the children it
//! reads with their logical indices.

use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::{Axis, Matrix4, Point, Rect, Size};
use flui_layer::Layer;
use flui_objects::{
    ItemAppearance, ItemEffect, ItemExtentDelegate, ItemExtentDimensions, ItemProgress, Placement,
    RenderColoredBox, RenderSliverFixedExtentList, RenderSliverGrid, RenderSliverList,
    RenderSliverMainAxisGroup, RenderSliverVariedExtentList, RenderViewport, StickyRows,
};
use flui_painting::DrawOp;
use flui_painting::styling::Color;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::{AxisDirection, MovesAlong, SliverGeometry};
use flui_rendering::delegates::SliverGridDelegateWithFixedCrossAxisCount;
use flui_rendering::input_regions::InputRegion;
use flui_rendering::parent_data::SliverMultiBoxAdaptorParentData;
use flui_rendering::testing::{
    FrameRun, ParentDataSeed, Probe, RenderTester, TreeNode, box_node, inspect, sliver_node,
};
use flui_rendering::view::ScrollPosition;

use super::shown::{published_as, seen_child};
use super::sliver_testing::{AXES, filler, sized, viewport};
use super::{placement_clock, placement_slots};

/// The viewport along the scroll axis and across it, and an item's extent along it.
const MAIN: f64 = 200.0;
const CROSS: f64 = 100.0;
const ITEM: f64 = 40.0;
const COUNT: usize = 12;
const LABELS: [&str; COUNT] = [
    "item0", "item1", "item2", "item3", "item4", "item5", "item6", "item7", "item8", "item9",
    "item10", "item11",
];

/// Shows an item as the function has it.
#[derive(Debug)]
struct By(fn(ItemProgress) -> ItemAppearance);

impl ItemEffect for By {
    fn appearance(&self, progress: ItemProgress) -> ItemAppearance {
        (self.0)(progress)
    }

    fn should_relayout(&self, old: &dyn ItemEffect) -> bool {
        (old as &dyn Any)
            .downcast_ref::<Self>()
            .is_none_or(|old| !std::ptr::fn_addr_eq(old.0, self.0))
    }
}

fn by(appearance: fn(ItemProgress) -> ItemAppearance) -> Rc<dyn ItemEffect> {
    Rc::new(By(appearance))
}

fn scaled(by: f64) -> ItemAppearance {
    ItemAppearance::default().with_transform(Matrix4::scaling(by, by, 1.0))
}

/// Half as large where an edge of the viewport cuts the item, else as laid out.
fn halved_at_an_edge(progress: ItemProgress) -> ItemAppearance {
    if progress.leading < 0.0 || progress.trailing > 1.0 {
        scaled(0.5)
    } else {
        ItemAppearance::default()
    }
}

/// [`ITEM`] for every item.
#[derive(Debug)]
struct Even;

impl ItemExtentDelegate for Even {
    fn extent(&self, _index: usize, _dimensions: &ItemExtentDimensions) -> f64 {
        ITEM
    }

    fn depends_on_dimensions(&self) -> bool {
        false
    }

    fn should_relayout(&self, _old: &dyn ItemExtentDelegate) -> bool {
        false
    }
}

/// The sliver a row runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Measured,
    Authored,
    Fixed,
    /// Two tiles across.
    Grid,
}

const KINDS: [Kind; 4] = [Kind::Measured, Kind::Authored, Kind::Fixed, Kind::Grid];

impl Kind {
    fn across(self) -> usize {
        if self == Self::Grid { 2 } else { 1 }
    }

    /// Where item `index` is laid out in the content, along the axis and across it.
    fn laid_out(self, index: usize) -> ((f64, f64), (f64, f64)) {
        let main = (index / self.across()) as f64 * ITEM;
        let wide = CROSS / self.across() as f64;
        let cross = (index % self.across()) as f64 * wide;
        ((main, main + ITEM), (cross, cross + wide))
    }

    fn node(self, effect: Option<&Rc<dyn ItemEffect>>) -> TreeNode {
        macro_rules! with_effect {
            ($sliver:expr) => {{
                let mut sliver = $sliver;
                let _impact = sliver.set_item_effect(effect);
                sliver_node(sliver)
            }};
        }
        match self {
            Self::Measured => with_effect!(RenderSliverList::new(COUNT, ITEM)),
            Self::Authored => {
                with_effect!(RenderSliverVariedExtentList::new(Rc::new(Even), COUNT))
            }
            Self::Fixed => with_effect!(RenderSliverFixedExtentList::new(ITEM, COUNT)),
            Self::Grid => {
                let delegate =
                    SliverGridDelegateWithFixedCrossAxisCount::new(2).with_main_axis_extent(ITEM);
                with_effect!(RenderSliverGrid::new(delegate, COUNT))
            }
        }
        .label("sliver")
    }

    fn set(self, run: &mut FrameRun, effect: Option<&Rc<dyn ItemEffect>>) -> RenderUpdateImpact {
        let id = run.id("sliver");
        let mut impact = RenderUpdateImpact::NONE;
        macro_rules! set_on {
            ($sliver:ty) => {
                run.update::<$sliver>(id, |sliver| impact = sliver.set_item_effect(effect))
            };
        }
        match self {
            Self::Measured => set_on!(RenderSliverList),
            Self::Authored => set_on!(RenderSliverVariedExtentList),
            Self::Fixed => set_on!(RenderSliverFixedExtentList),
            Self::Grid => set_on!(RenderSliverGrid),
        }
        run.pump();
        impact
    }
}

fn colour(index: usize) -> Color {
    Color::rgb(200, u8::try_from(index).expect("a small index"), 0)
}

/// Every item of a sliver of `kind` along `axis`, under `sliver`.
fn with_items(kind: Kind, axis: AxisDirection, sliver: TreeNode) -> TreeNode {
    let wide = CROSS / kind.across() as f64;
    sliver.children((0..COUNT).map(|index| {
        let leaf = box_node(RenderColoredBox::new(
            [200.0 / 255.0, index as f32 / 255.0, 0.0, 1.0],
            sized(axis, ITEM, wide),
        ));
        seen_child(LABELS[index], leaf).with_parent_data_seed(
            ParentDataSeed::SliverMultiBoxAdaptor(SliverMultiBoxAdaptorParentData::new(index)),
        )
    }))
}

fn tester(
    kind: Kind,
    axis: AxisDirection,
    pixels: f64,
    effect: Option<&Rc<dyn ItemEffect>>,
) -> RenderTester {
    let sliver = with_items(kind, axis, kind.node(effect));
    RenderTester::mount(viewport(axis, pixels, [sliver]))
        .with_size(sized(axis, MAIN, CROSS))
        .with_semantics_enabled()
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

/// `span` scrolled by `pixels` and shrunk about its middle by `scale`.
fn shrunk((start, end): (f64, f64), pixels: f64, scale: f64) -> (f64, f64) {
    let (middle, half) = (f64::midpoint(start, end) - pixels, (end - start) / 2.0);
    (middle - half * scale, middle + half * scale)
}

/// The rectangle from `main.0` to `main.1` along `axis` and `cross.0` to `cross.1` across it.
fn in_viewport(axis: AxisDirection, main: (f64, f64), cross: (f64, f64)) -> Rect {
    let (left, right) = cross;
    match axis {
        AxisDirection::TopToBottom => Rect::from_ltrb(left, main.0, right, main.1),
        AxisDirection::BottomToTop => Rect::from_ltrb(left, MAIN - main.1, right, MAIN - main.0),
        AxisDirection::LeftToRight => Rect::from_ltrb(main.0, left, main.1, right),
        AxisDirection::RightToLeft => Rect::from_ltrb(MAIN - main.1, left, MAIN - main.0, right),
    }
}

/// Item `index` of `kind`, at a scale of `scale` about its middle, is painted, published, reported as
/// an input region and hit there, and not hit just outside it along the axis.
fn assert_stands(
    run: &FrameRun,
    kind: Kind,
    axis: AxisDirection,
    pixels: f64,
    index: usize,
    scale: f64,
) {
    let (main, cross) = kind.laid_out(index);
    let (main, cross) = (shrunk(main, pixels, scale), shrunk(cross, 0.0, scale));
    let expected = in_viewport(axis, main, cross);
    let case = format!("{kind:?} {axis:?}, item {index}");
    let drawn = painted(run, index);
    assert_eq!(drawn.len(), 1, "{case}: painted once");
    assert!(
        close(drawn[0], expected),
        "{case}: {drawn:?}, not {expected:?}"
    );
    let window = Rect::from_origin_size(Point::ZERO, sized(axis, MAIN, CROSS));
    let seen = expected
        .intersect(&window)
        .expect("some of it is in the window");
    let (published, _) = published_as(run, LABELS[index]).expect("published");
    assert!(
        close(published, seen),
        "{case}: published at {published:?}, not {seen:?}"
    );
    let regions = run.owner().input_regions();
    assert!(
        regions
            .iter()
            .map(InputRegion::rect)
            .any(|region| close(region, seen)),
        "{case}: a region at {seen:?}"
    );
    let id = run.id(LABELS[index]);
    let hits = |point: Point| run.hit(point.x, point.y).contains(&id);
    assert!(hits(seen.center()), "{case}: hit at its middle");
    let across = f64::midpoint(cross.0, cross.1);
    for beyond in [main.0 - 0.5, main.1 + 0.5] {
        if (0.0..MAIN).contains(&beyond) {
            let point = in_viewport(axis, (beyond, beyond), (across, across)).center();
            assert!(!hits(point), "{case}: hit outside, at {point:?}");
        }
    }
}

/// The items the viewport's edges cut are half as large about their own middle, and the rest stand as
/// they are laid out.
#[test]
fn harness_item_effect_scales_an_item_at_the_viewport_edge() {
    const PIXELS: f64 = 20.0;
    let effect = by(halved_at_an_edge);
    for kind in KINDS {
        for axis in AXES {
            let run = tester(kind, axis, PIXELS, Some(&effect)).run_frame();
            for index in 0..COUNT {
                let (main, _) = kind.laid_out(index);
                let (starts, ends) = (main.0 - PIXELS, main.1 - PIXELS);
                if ends - ITEM / 4.0 <= 0.0 || starts + ITEM / 4.0 >= MAIN {
                    continue;
                }
                let cut = starts < 0.0 || ends > MAIN;
                assert_stands(&run, kind, axis, PIXELS, index, if cut { 0.5 } else { 1.0 });
            }
        }
    }
}

/// Keeps every progress it is asked about.
#[derive(Clone, Debug, Default)]
struct ProgressLog(Rc<RefCell<Vec<(f64, f64)>>>);

impl ItemEffect for ProgressLog {
    fn appearance(&self, progress: ItemProgress) -> ItemAppearance {
        let progress = (progress.leading, progress.trailing);
        self.0.borrow_mut().push(progress);
        ItemAppearance::default()
    }

    fn should_relayout(&self, _old: &dyn ItemEffect) -> bool {
        false
    }
}

/// Progress is the item's place in the viewport, whatever stands before its sliver, and content that
/// grows against the axis has it from the same edge.
#[test]
fn harness_item_effect_reads_the_place_of_an_item_in_the_viewport() {
    let asked = |run: &dyn Fn(TreeNode) -> TreeNode, kind: Kind, axis: AxisDirection| {
        let effect = ProgressLog::default();
        let shared: Rc<dyn ItemEffect> = Rc::new(effect.clone());
        let sliver = with_items(kind, axis, kind.node(Some(&shared)));
        let _run = RenderTester::mount(run(sliver))
            .with_size(sized(axis, MAIN, CROSS))
            .run_frame();
        effect.0.borrow().clone()
    };
    let has = |asked: &[(f64, f64)], place: (f64, f64)| {
        asked
            .iter()
            .any(|at| (at.0 - place.0).abs() < 1e-9 && (at.1 - place.1).abs() < 1e-9)
    };
    for kind in KINDS {
        for axis in AXES {
            let at_rest = asked(&|sliver| viewport(axis, 20.0, [sliver]), kind, axis);
            // 20 px past the first item's start: it runs from -20 to 20 of 200.
            assert!(has(&at_rest, (-0.1, 0.1)), "{kind:?} {axis:?}: {at_rest:?}");
            let below = asked(
                &|sliver| viewport(axis, 20.0, [filler(axis, 80.0), sliver]),
                kind,
                axis,
            );
            // A filler of 80 px leaves it from 60 to 100.
            assert!(has(&below, (0.3, 0.5)), "{kind:?} {axis:?}: {below:?}");
            let reversed = asked(
                &|sliver| {
                    let mut port = RenderViewport::with_offset(
                        axis,
                        match axis.axis() {
                            Axis::Vertical => AxisDirection::LeftToRight,
                            Axis::Horizontal => AxisDirection::TopToBottom,
                        },
                        ScrollPosition::fixed(-60.0),
                    );
                    let _impact = port.set_center(Some(1));
                    box_node(port).child(sliver).child(filler(axis, 80.0))
                },
                kind,
                axis,
            );
            // The reverse half ends 60 px in, so its first item runs from 20 to 60.
            assert!(
                has(&reversed, (0.1, 0.3)),
                "{kind:?} {axis:?}: {reversed:?}"
            );
        }
    }
}

/// A header held at the leading edge stands there as laid out, over rows an effect has shrunk, and is
/// painted last.
#[test]
fn harness_item_effect_leaves_a_stuck_header_in_place_over_its_rows() {
    let effect = by(|_| scaled(0.5));
    let rows = Rc::new(StickyRows::try_new([0]).expect("increasing"));
    let axis = AxisDirection::TopToBottom;
    for kind in [Kind::Measured, Kind::Authored] {
        let sliver = if kind == Kind::Measured {
            let mut list = RenderSliverList::new(COUNT, ITEM);
            let _impact = list.set_sticky_rows(Some(&rows)) | list.set_item_effect(Some(&effect));
            sliver_node(list)
        } else {
            let mut list = RenderSliverVariedExtentList::new(Rc::new(Even), COUNT);
            let _impact = list.set_sticky_rows(Some(&rows)) | list.set_item_effect(Some(&effect));
            sliver_node(list)
        };
        let sliver = with_items(kind, axis, sliver.label("sliver"));
        let run = RenderTester::mount(viewport(axis, 60.0, [sliver]))
            .with_size(sized(axis, MAIN, CROSS))
            .with_semantics_enabled()
            .run_frame();
        let header = Rect::from_ltrb(0.0, 0.0, CROSS, ITEM);
        assert_eq!(painted(&run, 0), [header], "{kind:?}");
        assert_eq!(
            run.draw_list().colors().last(),
            Some(&colour(0)),
            "{kind:?}"
        );
        // Under it row 2 runs from 20 to 60: at half its size from 30 to 50.
        assert_stands(&run, kind, axis, 60.0, 3, 0.5);
        assert_eq!(painted(&run, 2), [Rect::from_ltrb(25.0, 30.0, 75.0, 50.0)]);
        assert!(run.hit(50.0, 35.0).contains(&run.id(LABELS[0])), "{kind:?}");
    }
}

/// With no effect, and with one taken away, every item is drawn, published and hit where it is laid
/// out, and the whole list is painted in the order of its items under no opacity.
#[test]
fn harness_a_sliver_without_an_effect_shows_its_items_as_laid_out() {
    let effect = by(|_| scaled(0.5).with_opacity(0.5));
    for kind in KINDS {
        for axis in AXES {
            let plain = |run: &FrameRun| {
                for index in 0..5 {
                    assert_stands(run, kind, axis, 0.0, index, 1.0);
                }
                let shown = (0..COUNT).filter(|&index| !painted(run, index).is_empty());
                assert_eq!(
                    run.draw_list().colors(),
                    shown.map(colour).collect::<Vec<_>>(),
                    "{kind:?} {axis:?}"
                );
                assert!(run.paint().opacities().is_empty(), "{kind:?} {axis:?}");
            };
            let mut run = tester(kind, axis, 0.0, None).run_frame();
            plain(&run);
            assert_eq!(
                kind.set(&mut run, Some(&effect)),
                RenderUpdateImpact::LAYOUT
            );
            assert_stands(&run, kind, axis, 0.0, 1, 0.5);
            assert_eq!(kind.set(&mut run, None), RenderUpdateImpact::LAYOUT);
            plain(&run);
        }
    }
}

/// An item moved aside is hit where it is seen and not where it is laid out, by a layout alone.
#[test]
fn harness_item_effect_is_hit_through_its_transform() {
    let effect = by(|_| {
        ItemAppearance::default().with_transform(Matrix4::translation(1_000.0, 1_000.0, 0.0))
    });
    let aside =
        by(|_| ItemAppearance::default().with_transform(Matrix4::translation(30.0, 30.0, 0.0)));
    for kind in KINDS {
        let axis = AxisDirection::TopToBottom;
        let run = tester(kind, axis, 0.0, Some(&aside)).run_layout();
        let (main, cross) = kind.laid_out(0);
        let hit =
            |x: f64, y: f64| inspect::hit_path(run.owner(), x, y).contains(&run.id(LABELS[0]));
        assert!(
            hit(cross.0 + 31.0, main.0 + 31.0),
            "{kind:?}: where it is seen"
        );
        assert!(
            !hit(cross.0 + 5.0, main.0 + 5.0),
            "{kind:?}: where it is laid out"
        );
        let away = tester(kind, axis, 0.0, Some(&effect)).run_layout();
        assert!(
            !inspect::hit_path(away.owner(), cross.0 + 5.0, main.0 + 5.0)
                .contains(&away.id(LABELS[0])),
            "{kind:?}"
        );
    }
}

/// The geometry of the sliver, the scroll extent among it, is the one it has without an
/// effect.
#[test]
fn harness_item_effect_leaves_the_scroll_extent_unchanged() {
    let effect = by(|_| scaled(0.25).with_opacity(0.0));
    let geometry =
        |kind: Kind, axis: AxisDirection, effect: Option<&Rc<dyn ItemEffect>>| -> SliverGeometry {
            let run = tester(kind, axis, 20.0, effect).run_frame();
            run.sliver_geometry(run.id("sliver"))
        };
    for kind in KINDS {
        for axis in AXES {
            assert_eq!(
                geometry(kind, axis, Some(&effect)),
                // What it does to an item changes with the offset.
                geometry(kind, axis, None).with_moves_along(MovesAlong::NOT),
                "{kind:?} {axis:?}"
            );
        }
    }
}

/// An item under a transform that is not finite is not shown at all, its neighbours are, and it is
/// back once the effect gives it a place.
#[test]
fn harness_item_effect_with_a_non_finite_transform_hides_the_item() {
    let effect = by(|progress| {
        if progress.leading == 0.0 {
            scaled(f64::NAN)
        } else {
            ItemAppearance::default()
        }
    });
    let axis = AxisDirection::TopToBottom;
    for kind in KINDS {
        let mut run = tester(kind, axis, 0.0, Some(&effect)).run_frame();
        for (index, label) in LABELS.into_iter().enumerate().take(kind.across()) {
            let (_, cross) = kind.laid_out(index);
            assert!(painted(&run, index).is_empty(), "{kind:?}: painted");
            assert!(published_as(&run, label).is_none(), "{kind:?}: published");
            let hit = run.hit(cross.0 + 5.0, 5.0);
            assert!(!hit.contains(&run.id(label)), "{kind:?}: hit");
        }
        assert_stands(&run, kind, axis, 0.0, kind.across(), 1.0);
        let _impact = kind.set(&mut run, Some(&by(|_| ItemAppearance::default())));
        assert_stands(&run, kind, axis, 0.0, 0, 1.0);
    }
}

/// An opacity is held to 0 to 1 and is 1 where it is not a number. Nothing of an item at 0 is seen, and it
/// is hit and published all the same. Neighbours at one opacity share a group.
#[test]
fn harness_item_effect_fades_an_item_and_keeps_it_for_a_hit_and_a_reader() {
    let axis = AxisDirection::TopToBottom;
    let shown = |kind: Kind, effect: fn(ItemProgress) -> ItemAppearance| {
        tester(kind, axis, 0.0, Some(&by(effect))).run_frame()
    };
    for kind in KINDS {
        for whole in [
            |_: ItemProgress| ItemAppearance::default().with_opacity(f32::NAN),
            |_: ItemProgress| ItemAppearance::default().with_opacity(7.0),
        ] {
            assert!(
                shown(kind, whole).paint().opacities().is_empty(),
                "{kind:?}"
            );
        }
        let half = shown(kind, |_| ItemAppearance::default().with_opacity(0.5));
        assert_eq!(half.paint().opacities(), [0.5], "{kind:?}: one group");
        let gone = shown(kind, |_| ItemAppearance::default().with_opacity(-1.0));
        assert_eq!(
            gone.paint().opacities(),
            [0.0],
            "{kind:?}: nothing of it is seen"
        );
        assert!(
            published_as(&gone, LABELS[1]).is_some(),
            "{kind:?}: published"
        );
        let (main, cross) = kind.laid_out(1);
        assert!(
            gone.hit(cross.0 + 5.0, main.0 + 5.0)
                .contains(&gone.id(LABELS[1])),
            "{kind:?}: hit"
        );
    }
}

/// An effect of the same type that shows the same is no change; one that says it differs, and one of
/// another type whatever it says, lay the sliver out again.
#[test]
fn harness_item_effect_that_shows_the_same_lays_nothing_out() {
    let axis = AxisDirection::TopToBottom;
    for kind in KINDS {
        let first = by(halved_at_an_edge);
        let mut run = tester(kind, axis, 0.0, Some(&first)).run_frame();
        let same = by(halved_at_an_edge);
        assert_eq!(
            kind.set(&mut run, Some(&first)),
            RenderUpdateImpact::NONE,
            "{kind:?}"
        );
        assert_eq!(
            kind.set(&mut run, Some(&same)),
            RenderUpdateImpact::NONE,
            "{kind:?}"
        );
        let other = by(|_| scaled(0.5));
        assert_eq!(
            kind.set(&mut run, Some(&other)),
            RenderUpdateImpact::LAYOUT,
            "{kind:?}"
        );
        let progress_log: Rc<dyn ItemEffect> = Rc::new(ProgressLog::default());
        assert_eq!(
            kind.set(&mut run, Some(&progress_log)),
            RenderUpdateImpact::LAYOUT,
            "{kind:?}"
        );
    }
}

/// An item that slides to a new place after a change of the list's roster is shown through the effect
/// where the slide has it.
#[test]
fn harness_item_effect_shows_a_sliding_item_where_the_slide_has_it() {
    let effect = by(|_| scaled(0.5));
    let (clock, driver, motion) = placement_clock();
    let slots = placement_slots(2);
    let axis = AxisDirection::TopToBottom;
    let mut list = RenderSliverList::new(2, ITEM);
    let _impact = list.set_item_effect(Some(&effect))
        | list.set_placement(Some(&Placement::new(
            clock.clone(),
            motion.clone(),
            slots.clone().into(),
            0,
        )));
    let rows = (0..2).map(|index| {
        let leaf = box_node(RenderColoredBox::new(
            [200.0 / 255.0, index as f32 / 255.0, 0.0, 1.0],
            Size::new(CROSS, ITEM),
        ));
        leaf.label(LABELS[index])
            .with_parent_data_seed(ParentDataSeed::SliverMultiBoxAdaptor(
                SliverMultiBoxAdaptorParentData::new(index),
            ))
    });
    let sliver = sliver_node(list).label("sliver").children(rows);
    let mut run = RenderTester::mount(viewport(axis, 0.0, [sliver]))
        .with_size(sized(axis, MAIN, CROSS))
        .run_frame();
    let middle = |run: &FrameRun, index: usize| painted(run, index)[0].center().y;
    assert_eq!((middle(&run, 0), middle(&run, 1)), (20.0, 60.0));
    let swapped = Placement::new(
        clock,
        motion,
        vec![Rc::clone(&slots[1]), Rc::clone(&slots[0])].into(),
        1,
    );
    run.update::<RenderSliverList>(run.id("sliver"), |list| {
        let _impact = list.set_placement(Some(&swapped));
    });
    run.pump();
    assert_eq!(
        (middle(&run, 0), middle(&run, 1)),
        (60.0, 20.0),
        "the slide starts where each item was"
    );
    driver.tick_at(Duration::from_millis(50));
    run.pump();
    let halfway = middle(&run, 0);
    assert!(halfway > 20.0 && halfway < 60.0, "{halfway}");
    assert_eq!(
        painted(&run, 0)[0].height(),
        ITEM / 2.0,
        "scaled as it slides"
    );
}

/// An effect that draws an item past the edge of the viewport is clipped there, however short the
/// content, also inside a group of slivers; content that fits is not clipped without one.
#[test]
fn harness_item_effect_past_the_edge_of_short_content_is_clipped() {
    let effect =
        by(|_| ItemAppearance::default().with_transform(Matrix4::translation(0.0, -30.0, 0.0)));
    let axis = AxisDirection::TopToBottom;
    for kind in KINDS {
        for grouped in [false, true] {
            for held in [None, Some(&effect)] {
                let sliver = with_items(kind, axis, kind.node(held));
                let content = if grouped {
                    sliver_node(RenderSliverMainAxisGroup::new()).child(sliver)
                } else {
                    sliver
                };
                let run = RenderTester::mount(viewport(axis, 0.0, [content]).label("viewport"))
                    .with_size(Size::new(CROSS, 4.0 * MAIN))
                    .run_frame();
                let port = run
                    .owner()
                    .render_object::<RenderViewport<ScrollPosition>>(run.id("viewport"))
                    .expect("a viewport");
                assert_eq!(
                    port.has_visual_overflow(),
                    held.is_some(),
                    "{kind:?}, grouped: {grouped}"
                );
            }
        }
    }
}

/// An item tilted under a camera states its box, which says how large it is drawn.
#[test]
fn harness_item_effect_states_the_box_of_a_tilted_item() {
    let tilted = by(|_| {
        let tilt = Matrix4::camera_at(600.0) * Matrix4::rotation_x(0.4);
        ItemAppearance::default().with_transform(tilt)
    });
    for kind in KINDS {
        let run = tester(kind, AxisDirection::TopToBottom, 0.0, Some(&tilted)).run_frame();
        let tree = run.layer_tree().expect("a painted frame");
        let extents: Vec<_> = tree
            .iter()
            .filter_map(|(_, node)| match node.layer() {
                Layer::Transform(layer) if layer.transform().has_perspective_row() => {
                    Some(layer.extent())
                }
                _ => None,
            })
            .collect();
        let item = Rect::from_xywh(0.0, 0.0, CROSS / kind.across() as f64, ITEM);
        assert!(!extents.is_empty(), "{kind:?}");
        assert!(
            extents.iter().all(|&extent| extent == Some(item)),
            "{kind:?}: {extents:?}"
        );
    }
}
