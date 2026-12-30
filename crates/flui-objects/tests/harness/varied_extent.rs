//! Rows of `RenderSliverVariedExtentList`
//! (`crates/flui-objects/src/sliver/sliver_varied_extent_list.rs`): an item's extent is its
//! delegate's answer, asked once per item between two invalidations, stored and read back as
//! stored, and its child is laid out tight at exactly that extent; a known count up to
//! `EAGER_EXTENT_LIMIT` asks every item in one layout, any other count asks its window; an
//! answer that is not finite or is negative fails the layout; a run of zero extents or an
//! endless count builds a bounded window. The last row holds `RenderSliverList`, which walks
//! the same band with the measured extent source, to its own rule.
//!
//! The render tester services no child request, so a row seeds the children it reads with their
//! logical indices, as the element tree stamps them, and the walk requests the rest.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use flui_foundation::geometry::{Axis, Offset, Size};
use flui_objects::{
    EAGER_EXTENT_LIMIT, ItemExtentDelegate, ItemExtentDimensions, Placement, PlacementSlot,
    RenderColoredBox, RenderShrinkWrappingViewport, RenderSliverList, RenderSliverToBoxAdapter,
    RenderSliverVariedExtentList, RenderViewport,
};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::{AxisDirection, BoxConstraints};
use flui_rendering::lazy::IndexBand;
use flui_rendering::parent_data::SliverMultiBoxAdaptorParentData;
use flui_rendering::testing::{
    FrameRun, ParentDataSeed, Probe, RenderTester, TreeNode, box_node, sliver_node,
};
use flui_rendering::view::{CacheExtentStyle, ScrollPosition};

use super::lazy_demand::{LazySliverObject, take_demand, take_wanted};
use super::sliver_testing::{FailingBox, Failure, assert_refused_extent, reported};

/// What an [`Extents`] answers for an index under some dimensions.
type Answer = Rc<dyn Fn(usize, &ItemExtentDimensions) -> f64>;

/// The indices a delegate was asked for, in order.
type Asked = Rc<RefCell<Vec<usize>>>;

/// A delegate that answers by a function, says whether that function reads the dimensions,
/// answers `should_relayout` with `relayout`, and records each index it is asked for.
pub(super) struct Extents {
    answer: Answer,
    depends: bool,
    relayout: bool,
    asked: Asked,
}

impl Extents {
    /// Every item `extent`, whatever the dimensions.
    pub(super) fn fixed(extent: f64) -> Self {
        Self::by(move |_, _| extent).independent()
    }

    /// Answers by `answer`, which reads the dimensions.
    fn by(answer: impl Fn(usize, &ItemExtentDimensions) -> f64 + 'static) -> Self {
        Self {
            answer: Rc::new(answer),
            depends: true,
            relayout: false,
            asked: Rc::default(),
        }
    }

    /// The same answers, which ignore the dimensions.
    fn independent(mut self) -> Self {
        self.depends = false;
        self
    }

    /// The same answers, recorded into `asked`.
    fn recorded(mut self, asked: &Asked) -> Self {
        self.asked = Rc::clone(asked);
        self
    }

    /// The same answers, from a delegate that says it replaces its predecessor's.
    fn replacing(mut self) -> Self {
        self.relayout = true;
        self
    }
}

impl fmt::Debug for Extents {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Extents")
            .field("depends", &self.depends)
            .finish_non_exhaustive()
    }
}

impl ItemExtentDelegate for Extents {
    fn extent(&self, index: usize, dimensions: &ItemExtentDimensions) -> f64 {
        self.asked.borrow_mut().push(index);
        (self.answer)(index, dimensions)
    }

    fn depends_on_dimensions(&self) -> bool {
        self.depends
    }

    fn should_relayout(&self, _old: &dyn ItemExtentDelegate) -> bool {
        self.relayout
    }
}

/// The answers of an [`Extents`] from a delegate of another type.
#[derive(Debug)]
struct Retyped(Extents);

impl ItemExtentDelegate for Retyped {
    fn extent(&self, index: usize, dimensions: &ItemExtentDimensions) -> f64 {
        self.0.extent(index, dimensions)
    }

    fn depends_on_dimensions(&self) -> bool {
        self.0.depends_on_dimensions()
    }

    fn should_relayout(&self, old: &dyn ItemExtentDelegate) -> bool {
        self.0.should_relayout(old)
    }
}

/// The labels of the seeded children, by position.
const LABELS: [&str; 6] = ["item0", "item1", "item2", "item3", "item4", "item5"];

/// The list over `count` items whose extents `extents` gives, labelled `list`, holding a child
/// for each `(index, height)` of `seeded` ([`with_seeds`]).
fn list(extents: Extents, count: usize, seeded: &[(usize, f64)]) -> TreeNode {
    with_seeds(
        sliver_node(RenderSliverVariedExtentList::new(Rc::new(extents), count)).label("list"),
        seeded,
    )
}

/// `sliver` holding a child for each `(index, height)` of `seeded`, labelled by its position in
/// `seeded`: a box 300 wide and `height` high when it sizes itself.
fn with_seeds(sliver: TreeNode, seeded: &[(usize, f64)]) -> TreeNode {
    seeded
        .iter()
        .zip(LABELS)
        .fold(sliver, |node, (&(index, height), label)| {
            node.child(
                box_node(RenderColoredBox::red(300.0, height))
                    .label(label)
                    .with_parent_data_seed(ParentDataSeed::SliverMultiBoxAdaptor(
                        SliverMultiBoxAdaptorParentData::new(index),
                    )),
            )
        })
}

/// `sliver` in a viewport scrolled to `pixels`, labelled `viewport`.
fn scrolled(pixels: f64, sliver: TreeNode) -> TreeNode {
    scrolled_along(AxisDirection::TopToBottom, pixels, sliver)
}

/// `sliver` in a viewport whose main axis runs along `axis`, scrolled to `pixels`, labelled
/// `viewport`.
fn scrolled_along(axis: AxisDirection, pixels: f64, sliver: TreeNode) -> TreeNode {
    let cross = match axis.axis() {
        Axis::Vertical => AxisDirection::LeftToRight,
        Axis::Horizontal => AxisDirection::TopToBottom,
    };
    box_node(RenderViewport::with_offset(
        axis,
        cross,
        ScrollPosition::fixed(pixels),
    ))
    .label("viewport")
    .child(sliver)
}

/// `sliver` in a viewport along `axis` scrolled to `pixels`, whose cache extent is `cache`
/// logical pixels, labelled `viewport`.
fn cached(axis: AxisDirection, pixels: f64, cache: f64, sliver: TreeNode) -> TreeNode {
    let mut viewport = RenderViewport::with_offset(
        axis,
        AxisDirection::LeftToRight,
        ScrollPosition::fixed(pixels),
    );
    let _impact = viewport.set_cache_extent(cache, CacheExtentStyle::Pixel);
    box_node(viewport).label("viewport").child(sliver)
}

/// Where the node labelled `label` is painted in the window: its offset and its ancestors'.
fn in_window(run: &FrameRun, label: &str) -> Offset {
    let mut origin = Offset::ZERO;
    let mut at = Some(run.id(label));
    while let Some(node) = at {
        origin += run.offset(node);
        at = run.owner().render_tree().parent(node);
    }
    origin
}

/// The scroll offset the list was last laid out at.
fn list_scroll_offset(run: &FrameRun) -> f64 {
    let (constraints, _) = run
        .owner()
        .sliver_layout(run.id("list"))
        .expect("the list was laid out");
    constraints.scroll_offset
}

/// `tree` laid out and painted in a 300×400 window.
fn frame(tree: TreeNode) -> FrameRun {
    RenderTester::mount(tree)
        .with_size(Size::new(300.0, 400.0))
        .run_frame()
}

/// Scrolls the viewport labelled `viewport` to `pixels` and runs a frame.
fn scroll_to(run: &mut FrameRun, pixels: f64) {
    let viewport = run.id("viewport");
    run.update::<RenderViewport<ScrollPosition>>(viewport, |viewport| {
        let _impact = viewport.set_offset(ScrollPosition::fixed(pixels));
    });
    run.pump();
}

/// Lays the window out at `size` and runs a frame.
fn resize(run: &mut FrameRun, size: Size) {
    run.owner_mut()
        .set_root_constraints(Some(BoxConstraints::tight(size)));
    run.pump();
}

/// Takes what `asked` holds.
fn take(asked: &Asked) -> Vec<usize> {
    std::mem::take(&mut *asked.borrow_mut())
}

/// `indices` in ascending order, repeats kept.
fn sorted(mut indices: Vec<usize>) -> Vec<usize> {
    indices.sort_unstable();
    indices
}

/// The absent indices the last walk wanted, ascending, unless they were already read.
fn requested(run: &mut FrameRun) -> Vec<usize> {
    let list = run.id("list");
    take_wanted::<RenderSliverVariedExtentList>(run.owner_mut(), list)
}

/// Each item lies at the sum of the extents before it, along each of the four axis directions:
/// answers of 10, 20, 30, … place the six children 0, 10, 30, 60, 100 and 150 from the
/// viewport's leading edge, each laid out at its answer along the main axis and the viewport's
/// cross extent across it, and the scroll extent of the known count is their exact sum. An
/// answer read from the viewport's main-axis extent follows it: a quarter of a 400 high window
/// is 100, and of a 600 high one 150; under a shrink-wrapping viewport with an unbounded main
/// axis the extent it reads is infinite, and a delegate answers 50 there.
pub(super) fn harness_varied_extent_list_places_items_at_the_sum_of_their_extents() {
    const WINDOW: Size = Size::new(300.0, 400.0);
    let seeded: Vec<(usize, f64)> = (0..6).map(|index| (index, 50.0)).collect();
    for axis in [
        AxisDirection::TopToBottom,
        AxisDirection::BottomToTop,
        AxisDirection::LeftToRight,
        AxisDirection::RightToLeft,
    ] {
        let extents = Extents::by(|index, _| 10.0 * (index as f64 + 1.0));
        let run = frame(scrolled_along(axis, 0.0, list(extents, 6, &seeded)));
        let mut before = 0.0;
        for (index, label) in LABELS.iter().enumerate() {
            let extent = 10.0 * (index as f64 + 1.0);
            let (expected, size) = match axis {
                AxisDirection::TopToBottom => {
                    (Offset::new(0.0, before), Size::new(WINDOW.width, extent))
                }
                AxisDirection::BottomToTop => (
                    Offset::new(0.0, WINDOW.height - before - extent),
                    Size::new(WINDOW.width, extent),
                ),
                AxisDirection::LeftToRight => {
                    (Offset::new(before, 0.0), Size::new(extent, WINDOW.height))
                }
                AxisDirection::RightToLeft => (
                    Offset::new(WINDOW.width - before - extent, 0.0),
                    Size::new(extent, WINDOW.height),
                ),
            };
            assert_eq!(
                in_window(&run, label),
                expected,
                "{axis:?}: {label} lies at the sum before it"
            );
            assert_eq!(run.box_geometry(run.id(label)), size, "{axis:?}: {label}");
            before += extent;
        }
        assert_eq!(
            run.sliver_geometry(run.id("list")).scroll_extent,
            210.0,
            "{axis:?}"
        );
    }

    let quarter = Extents::by(|_, dimensions| dimensions.viewport_main_axis_extent / 4.0);
    let mut run = frame(scrolled(0.0, list(quarter, 6, &seeded)));
    assert_eq!(run.offset(run.id("item1")).dy, 100.0, "a quarter of 400");
    resize(&mut run, Size::new(WINDOW.width, 600.0));
    assert_eq!(
        run.offset(run.id("item1")).dy,
        150.0,
        "a quarter of 600, asked again when only the main axis changed"
    );

    // A shrink-wrapping viewport under an unbounded main axis hands an infinite viewport extent,
    // where a delegate that reads it answers something finite.
    let seen = Rc::new(Cell::new(0.0));
    let read = Rc::clone(&seen);
    let quarter_or_fixed = Extents::by(move |_, dimensions| {
        read.set(dimensions.viewport_main_axis_extent);
        if dimensions.viewport_main_axis_extent.is_finite() {
            dimensions.viewport_main_axis_extent / 4.0
        } else {
            50.0
        }
    });
    let run = RenderTester::mount(
        box_node(RenderShrinkWrappingViewport::new(
            AxisDirection::TopToBottom,
        ))
        .child(list(quarter_or_fixed, 6, &seeded)),
    )
    .with_constraints(BoxConstraints::new(300.0, 300.0, 0.0, f64::INFINITY))
    .run_frame();
    assert_eq!(
        seen.get(),
        f64::INFINITY,
        "a shrink-wrapping viewport's extent"
    );
    assert_eq!(run.offset(run.id("item1")).dy, 50.0);
    assert_eq!(run.sliver_geometry(run.id("list")).scroll_extent, 300.0);
}

/// A child that would be 30 high under an answer of 100 is laid out 100 high, and the next
/// item starts 100 later: the child's own size is neither used nor stored.
pub(super) fn harness_varied_extent_list_gives_a_child_its_extent_whatever_the_child_wants() {
    let run = frame(scrolled(
        0.0,
        list(Extents::fixed(100.0), 3, &[(0, 30.0), (1, 30.0)]),
    ));
    assert_eq!(run.box_geometry(run.id("item0")), Size::new(300.0, 100.0));
    assert_eq!(run.offset(run.id("item1")).dy, 100.0);
    assert_eq!(run.sliver_geometry(run.id("list")).scroll_extent, 300.0);
}

/// A counting delegate over 100,000 items is asked for each index at most once while the list
/// scrolls back and forth; an invalidation (a change of dimensions the delegate reads, a
/// delegate that replaces its predecessor's answers, one of another type) asks again, at most once
/// more each; a new delegate that keeps its predecessor's answers asks nothing, and so does the
/// delegate the list holds handed on again, though it says it replaces any other.
pub(super) fn harness_varied_extent_list_asks_the_delegate_once_per_item_between_invalidations() {
    const COUNT: usize = 100_000;
    let asked = Asked::default();
    let answer = |index: usize, _: &ItemExtentDimensions| [30.0, 50.0, 70.0][index % 3];
    let mut run = frame(scrolled(
        0.0,
        list(Extents::by(answer).recorded(&asked), COUNT, &[]),
    ));
    let once = |asked: Vec<usize>, when: &str| {
        let mut sorted = asked.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(
            sorted.len(),
            asked.len(),
            "{when}: an index is asked once; asked {asked:?}"
        );
        assert!(!asked.is_empty(), "{when}: the walk asks its window");
    };
    let mut since_invalidation = take(&asked);
    for pixels in [
        1_000.0, 5_000.0, 3_000.0, 200_000.0, 4_900.0, 0.0, 200_100.0,
    ] {
        scroll_to(&mut run, pixels);
        since_invalidation.extend(take(&asked));
    }
    once(since_invalidation, "scrolled");

    resize(&mut run, Size::new(200.0, 400.0));
    let after_resize = take(&asked);
    once(after_resize.clone(), "after a resize the delegate reads");
    scroll_to(&mut run, 1_000.0);
    scroll_to(&mut run, 0.0);
    let mut since_resize = after_resize;
    since_resize.extend(take(&asked));
    once(since_resize, "scrolled after the resize");

    let list_id = run.id("list");
    run.update::<RenderSliverVariedExtentList>(list_id, |list| {
        let _impact = list.set_delegate(Rc::new(Extents::by(answer).recorded(&asked)));
    });
    run.pump();
    assert_eq!(
        take(&asked),
        Vec::<usize>::new(),
        "a delegate that keeps the answers asks nothing"
    );

    run.update::<RenderSliverVariedExtentList>(list_id, |list| {
        let _impact = list.set_delegate(Rc::new(Extents::by(answer).recorded(&asked).replacing()));
    });
    run.pump();
    once(take(&asked), "after a delegate that replaces the answers");

    run.update::<RenderSliverVariedExtentList>(list_id, |list| {
        let _impact = list.set_delegate(Rc::new(Retyped(Extents::by(answer).recorded(&asked))));
    });
    run.pump();
    once(take(&asked), "after a delegate of another type");

    let held: Rc<dyn ItemExtentDelegate> =
        Rc::new(Extents::by(answer).recorded(&asked).replacing());
    let mut run = frame(scrolled(
        0.0,
        sliver_node(RenderSliverVariedExtentList::new(Rc::clone(&held), 50)).label("list"),
    ));
    assert!(!take(&asked).is_empty(), "precondition: asked");
    let list_id = run.id("list");
    run.update::<RenderSliverVariedExtentList>(list_id, |list| {
        assert_eq!(
            list.set_delegate(Rc::clone(&held)),
            RenderUpdateImpact::NONE,
            "the delegate the list holds is no change"
        );
    });
    run.pump();
    assert_eq!(
        take(&asked),
        Vec::<usize>::new(),
        "the delegate the list holds, handed on again, asks nothing though it replaces any other"
    );
}

/// One layout asks at most the eager limit: a known count at the limit asks every item in its
/// first layout and again in the layout after a resize the delegate reads, and its scroll
/// extent is exact; a count one above it asks only its window in each, and its scroll extent
/// is an estimate.
pub(super) fn harness_varied_extent_list_asks_at_most_its_budget_in_one_layout() {
    let answer =
        |index: usize, _: &ItemExtentDimensions| if index.is_multiple_of(2) { 40.0 } else { 60.0 };
    let window = 40;

    let asked = Asked::default();
    let mut run = frame(scrolled(
        0.0,
        list(
            Extents::by(answer).recorded(&asked),
            EAGER_EXTENT_LIMIT,
            &[],
        ),
    ));
    let every: Vec<usize> = (0..EAGER_EXTENT_LIMIT).collect();
    assert_eq!(sorted(take(&asked)), every, "every item, once");
    assert_eq!(
        run.sliver_geometry(run.id("list")).scroll_extent,
        50.0 * EAGER_EXTENT_LIMIT as f64,
        "the scroll extent of every answer"
    );
    resize(&mut run, Size::new(200.0, 400.0));
    assert_eq!(
        sorted(take(&asked)),
        every,
        "a resize asks every item again, once"
    );

    let asked = Asked::default();
    let mut run = frame(scrolled(
        0.0,
        list(
            Extents::by(answer).recorded(&asked),
            EAGER_EXTENT_LIMIT + 1,
            &[],
        ),
    ));
    let first = take(&asked);
    assert!(
        !first.is_empty() && first.len() <= window,
        "above the limit the first layout asks its window: {} answers",
        first.len()
    );
    resize(&mut run, Size::new(200.0, 400.0));
    let resized = take(&asked);
    assert!(
        !resized.is_empty() && resized.len() <= window,
        "above the limit a resize asks the window again: {} answers",
        resized.len()
    );
}

/// A delegate that says its answers ignore the dimensions is asked nothing again when the
/// window is resized, for a count below the eager limit and one above it; one that reads them
/// is asked again.
pub(super) fn harness_varied_extent_list_with_fixed_answers_asks_nothing_again_on_a_resize() {
    for count in [50, EAGER_EXTENT_LIMIT + 1] {
        for depends in [false, true] {
            let asked = Asked::default();
            let extents = Extents::by(|_, _| 50.0).recorded(&asked);
            let extents = if depends {
                extents
            } else {
                extents.independent()
            };
            let mut run = frame(scrolled(0.0, list(extents, count, &[])));
            assert!(!take(&asked).is_empty(), "{count}: precondition: asked");
            resize(&mut run, Size::new(200.0, 400.0));
            assert_eq!(
                take(&asked).is_empty(),
                !depends,
                "{count} items, answers that read the dimensions: {depends}"
            );
        }
    }
}

/// The delegate is never asked for an index at or past the count the list holds: not when the
/// cache extent reaches past the last item of a short list, not at the end of a list above the
/// eager limit, and not after the count shrinks; the count it holds already is no change.
pub(super) fn harness_varied_extent_list_never_asks_for_an_index_at_or_past_its_count() {
    let past = |log: &[usize], count: usize, case: &str| {
        let past: Vec<usize> = log
            .iter()
            .copied()
            .filter(|&index| index >= count)
            .collect();
        assert_eq!(past, Vec::<usize>::new(), "{case}: asked past {count}");
    };
    let asked = Asked::default();
    let _short = frame(scrolled(
        0.0,
        list(Extents::fixed(10.0).recorded(&asked), 3, &[]),
    ));
    past(&take(&asked), 3, "a short list");

    let count = EAGER_EXTENT_LIMIT + 3;
    let mut run = frame(scrolled(
        0.0,
        list(Extents::fixed(50.0).recorded(&asked), count, &[]),
    ));
    scroll_to(&mut run, 50.0 * count as f64 - 100.0);
    let log = take(&asked);
    assert!(
        log.contains(&(count - 1)),
        "precondition: the window reaches the last item"
    );
    past(&log, count, "the end of a long list");

    let mut run = frame(scrolled(
        0.0,
        list(Extents::fixed(50.0).recorded(&asked), 20, &[]),
    ));
    let _ = take(&asked);
    let list_id = run.id("list");
    run.update::<RenderSliverVariedExtentList>(list_id, |list| {
        let _impact = list.set_item_count(5);
        let _impact = list.set_delegate(Rc::new(Extents::fixed(50.0).recorded(&asked).replacing()));
    });
    run.pump();
    let after = take(&asked);
    assert_eq!(
        after,
        vec![0, 1, 2, 3, 4],
        "a shrunk list asks its five items"
    );
    run.update::<RenderSliverVariedExtentList>(list_id, |list| {
        assert_eq!(
            list.set_item_count(5),
            RenderUpdateImpact::NONE,
            "the count it holds is no change"
        );
    });
}

/// An answer of 100.0 is the child's extent exactly, after items whose offsets do not subtract
/// back to it: the extent is read as stored, never as the difference of two offsets. A pinned
/// item outside the band is laid out at its answer too, in this list and in `RenderSliverList`
/// ([`pinned_at_its_stored_extent`]), and so it is in a list above the eager limit after a
/// replaced delegate forgets every answer the index held.
pub(super) fn harness_varied_extent_list_lays_an_item_out_at_exactly_its_extent() {
    const AT: usize = 282;
    let extents = Extents::by(|index, _| if index == AT { 100.0 } else { 0.1 });
    let run = frame(scrolled(
        0.0,
        list(extents, AT + 2, &[(AT, 30.0), (AT + 1, 30.0)]),
    ));
    let item = run.id("item0");
    let next = run.id("item1");
    let between = run.offset(next).dy - run.offset(item).dy;
    assert_ne!(
        between, 100.0,
        "precondition: the two offsets do not subtract back to the answer"
    );
    assert_eq!(run.box_geometry(item), Size::new(300.0, 100.0));

    let answers = |index: usize, _: &ItemExtentDimensions| [1_000.1, 100.0, 50.0][index];
    pinned_at_its_stored_extent::<RenderSliverVariedExtentList>("the varied-extent list", || {
        list(Extents::by(answers), 3, &[(0, 30.0), (1, 30.0), (2, 30.0)])
    });
    pinned_at_its_stored_extent::<RenderSliverList>("RenderSliverList", || {
        with_seeds(
            sliver_node(RenderSliverList::new(3, 50.0)).label("list"),
            &[(0, 1_000.1), (1, 100.0), (2, 50.0)],
        )
    });

    // Above the eager limit a replacement forgets every answer, and the walk asks only its band:
    // the pinned row 1 outside it is asked again and laid out at its answer, not the estimate.
    let answers = |index: usize, _: &ItemExtentDimensions| if index == 1 { 120.0 } else { 50.0 };
    let mut run = frame(scrolled(
        0.0,
        list(
            Extents::by(answers),
            EAGER_EXTENT_LIMIT + 1,
            &[(0, 30.0), (1, 30.0), (2, 30.0)],
        ),
    ));
    let list_id = run.id("list");
    run.update::<RenderSliverVariedExtentList>(list_id, |list| {
        let _impact = list.set_pinned(&[1]);
    });
    scroll_to(&mut run, 5_000.0);
    let pinned = run.id("item1");
    assert_eq!(
        run.box_geometry(pinned),
        Size::new(300.0, 120.0),
        "precondition: pinned outside the band at its answer"
    );
    // Each replacement answers row 1 otherwise: the answer held for it belongs to the delegate
    // that gave it and is forgotten with the index's.
    let asked = Asked::default();
    for row_1 in [150.0, 170.0] {
        run.update::<RenderSliverVariedExtentList>(list_id, |list| {
            let _impact = list.set_delegate(Rc::new(
                Extents::by(move |index, _| if index == 1 { row_1 } else { 50.0 })
                    .recorded(&asked)
                    .replacing(),
            ));
        });
        run.pump();
        assert!(
            !take(&asked).contains(&0),
            "precondition: the walk asks no row near the start"
        );
        assert_eq!(
            run.box_geometry(pinned),
            Size::new(300.0, row_1),
            "the pinned row is asked again after the answers are forgotten"
        );
    }
    scroll_to(&mut run, 0.0);
    assert!(
        !take(&asked).contains(&1),
        "the band that reaches the pinned row stores the answer held for it, asking nothing again"
    );
    assert_eq!(
        run.offset(run.id("item2")).dy,
        50.0 + 170.0,
        "row 1 stored at its answer"
    );
    scroll_to(&mut run, 5_000.0);
    assert!(
        !take(&asked).contains(&1),
        "a pinned row the index holds an answer for is not asked again"
    );
}

/// Item 1 of `sliver`, whose items are 1000.1, 100 and 50 long and whose seeded children are
/// labelled by index, is laid out and painted at its stored extent of 100 when it is pinned
/// outside the band, exactly as it is in the band: its offsets subtract to 99.99999999999989.
/// The viewport runs bottom to top, where a child's paint offset reads its extent, scrolled to
/// 500, with a cache that reaches item 1 and then with none.
fn pinned_at_its_stored_extent<T: LazySliverObject>(case: &str, sliver: impl Fn() -> TreeNode) {
    let run = frame(cached(AxisDirection::TopToBottom, 0.0, 2_000.0, sliver()));
    assert_eq!(
        run.offset(run.id("item1")).dy,
        1_000.1,
        "{case}: precondition: item 1 placed in the band"
    );
    let between = run.offset(run.id("item2")).dy - run.offset(run.id("item1")).dy;
    assert_ne!(
        between, 100.0,
        "{case}: precondition: item 1's offsets do not subtract back to its extent"
    );

    let mut run = frame(cached(AxisDirection::BottomToTop, 0.0, 2_000.0, sliver()));
    let list_id = run.id("list");
    run.update::<T>(list_id, |list| {
        let _impact = list.set_pinned(&[1]);
    });
    scroll_to(&mut run, 500.0);
    assert_eq!(
        list_scroll_offset(&run),
        500.0,
        "{case}: precondition: scrolled to 500"
    );
    let item = run.id("item1");
    let in_band = (run.offset(item), run.box_geometry(item));
    assert_eq!(in_band.1, Size::new(300.0, 100.0), "{case}: in the band");

    let viewport = run.id("viewport");
    run.update::<RenderViewport<ScrollPosition>>(viewport, |viewport| {
        let _impact = viewport.set_cache_extent(0.0, CacheExtentStyle::Pixel);
    });
    run.pump();
    assert_eq!(
        (run.offset(item), run.box_geometry(item)),
        in_band,
        "{case}: pinned outside the band, where it is laid out and painted"
    );
}

/// An answer that is NaN, infinite or negative fails the list's layout, below the eager limit
/// and above it: the walk poisons the list and publishes no geometry of the refused answer, so
/// a list mounted with it has none and a list whose new delegate refuses keeps the geometry it
/// last committed. A delegate that answers again lifts the refusal. Two finite answers whose
/// sum overflows leave an infinite band mean, which re-hints nothing.
pub(super) fn harness_varied_extent_list_refuses_a_non_finite_extent() {
    let refusing = |refused: f64| {
        Extents::by(move |index, _| if index == 2 { refused } else { 50.0 }).replacing()
    };
    for refused in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0] {
        for count in [5, EAGER_EXTENT_LIMIT + 1] {
            let (run, log) = reported(|| frame(scrolled(0.0, list(refusing(refused), count, &[]))));
            assert_refused_extent(&log, "RenderSliverVariedExtentList", 2, refused, "mounted");
            let list_id = run.id("list");
            assert!(
                run.owner().is_layout_poisoned(list_id),
                "{refused} in {count} items: the layout fails"
            );
            assert_eq!(
                run.try_sliver_geometry(list_id),
                None,
                "{refused} in {count} items: no geometry is published"
            );
        }

        let mut run = frame(scrolled(0.0, list(Extents::fixed(50.0), 5, &[])));
        let list_id = run.id("list");
        let committed = run.sliver_geometry(list_id);
        run.update::<RenderSliverVariedExtentList>(list_id, |list| {
            let _impact = list.set_delegate(Rc::new(refusing(refused)));
        });
        let (_, log) = reported(|| run.pump());
        assert_refused_extent(
            &log,
            "RenderSliverVariedExtentList",
            2,
            refused,
            "a new delegate",
        );
        assert!(
            run.owner().is_layout_poisoned(list_id),
            "{refused}: the new delegate's refusal fails the layout"
        );
        assert_eq!(
            run.sliver_geometry(list_id),
            committed,
            "{refused}: no geometry of the refused answer is published"
        );
        run.update::<RenderSliverVariedExtentList>(list_id, |list| {
            let _impact = list.set_delegate(Rc::new(Extents::fixed(60.0).replacing()));
        });
        run.pump();
        assert!(
            !run.owner().is_layout_poisoned(list_id),
            "{refused}: lifted"
        );
        assert_eq!(run.sliver_geometry(list_id).scroll_extent, 300.0);
    }

    // Two finite answers whose sum overflows: the band's mean is infinite, and the estimate of
    // the 6,000 unasked rows above the window keeps its finite value, so the window stays put.
    let huge = f64::MAX / 1.5;
    let run_of = move |index: usize, _: &ItemExtentDimensions| {
        if index == 6_003 || index == 6_004 {
            huge
        } else {
            50.0
        }
    };
    let mut run = frame(scrolled(0.0, list(Extents::by(run_of), 20_000, &[])));
    scroll_to(&mut run, 300_000.0);
    let offset = list_scroll_offset(&run);
    assert_eq!(
        offset, 300_000.0,
        "an infinite band mean re-hints nothing above the window"
    );
}

/// A row of zero extent takes no room in the window, so it is never built, and a run of zero
/// extents asks a bounded number of answers: no child is requested when every extent is zero,
/// for a count below the eager limit, which asks every answer, for one above it, which asks a
/// thousand answers past its first window in a layout, and in a shrink-wrapping viewport,
/// whose main axis is unbounded. Wherever a run of more than a thousand zero extents lies, the
/// visible rows past it are built and none of its rows is: at the list's start, below visible
/// rows (rows 0..6 at 50 px, then 2,000 zero rows, so rows 2,006 and 2,007 fill the window's
/// last 100 px), in a list scrolled past such a run, and in a count above the eager limit,
/// whose walk asks the run. A resident of a zero row is still laid out, at zero, and rows of
/// 0.1 px build the thousand from the first visible row.
pub(super) fn harness_varied_extent_list_of_zero_extents_builds_a_bounded_window() {
    const BOUND: usize = 1_000;
    for count in [5_000, 1_000_000] {
        let asked = Asked::default();
        let mut run = frame(scrolled(
            0.0,
            list(Extents::fixed(0.0).recorded(&asked), count, &[]),
        ));
        let built = requested(&mut run);
        assert!(
            built.is_empty(),
            "{count} zero extents: {} children requested",
            built.len()
        );
        let asked = take(&asked).len();
        assert!(
            if count <= 10_000 {
                asked == count
            } else {
                asked <= BOUND + 20
            },
            "{count} zero extents: {asked} answers asked"
        );
    }
    let mut run = RenderTester::mount(
        box_node(RenderShrinkWrappingViewport::new(
            AxisDirection::TopToBottom,
        ))
        .child(list(Extents::fixed(0.0), 5_000, &[])),
    )
    .with_constraints(BoxConstraints::new(300.0, 300.0, 0.0, f64::INFINITY))
    .run_frame();
    let built = requested(&mut run);
    assert!(
        built.is_empty(),
        "a shrink-wrapping viewport: {} children requested",
        built.len()
    );

    for (count, zero, pixels, visible) in [
        (5_000, 0..1_500, 0.0, 1_500..1_508),
        (5_000, 6..2_006, 0.0, 2_006..2_008),
        (10_000, 5_000..6_500, 250_100.0, 6_502..6_510),
        (20_000, 6..906, 0.0, 906..908),
    ] {
        let collapsed = zero.clone();
        let extents = Extents::by(move |index, _| {
            if collapsed.contains(&index) {
                0.0
            } else {
                50.0
            }
        });
        let mut run = frame(scrolled(pixels, list(extents, count, &[])));
        let built = requested(&mut run);
        assert!(
            built.len() <= BOUND
                && visible.clone().all(|index| built.contains(&index))
                && !built.iter().any(|index| zero.contains(index)),
            "zero extents over {zero:?} at {pixels}: {} children requested, the first {:?}, \
             the visible rows {visible:?} expected among them and no zero row",
            built.len(),
            built.first()
        );
    }

    // A resident of a zero row is still laid out, at zero.
    let run = frame(scrolled(
        0.0,
        list(
            Extents::by(|index, _| if index == 3 { 0.0 } else { 50.0 }),
            10,
            &[(3, 30.0)],
        ),
    ));
    assert_eq!(
        run.box_geometry(run.id("item0")),
        Size::new(300.0, 0.0),
        "a resident of a zero row"
    );

    // Rows of 0.1 px: the thousand the band holds are counted from the first visible row, not
    // from the cache before it, which a thousand such rows do not cross.
    let mut run = frame(scrolled(300.0, list(Extents::fixed(0.1), 10_000, &[])));
    let built = requested(&mut run);
    assert!(
        built.len() <= BOUND && built.contains(&3_000) && !built.contains(&1_000),
        "rows of 0.1 px at 300: {} children requested, the first {:?}",
        built.len(),
        built.first()
    );

    // A list above the eager limit mounted at 5,000, whose first query at the 50 px first
    // estimate covers rows from 95 with row 100 visible, and whose rows answer 0.1 px: the
    // widened query covers thousands of rows, and the cut counted from row 100 starts above
    // the rows it covered, which leaves the span before them empty. The rows of the first
    // query above row 100 are requested before the band moves past them.
    let mut run = frame(scrolled(5_000.0, list(Extents::fixed(0.1), 20_000, &[])));
    assert!(
        !run.owner().is_layout_poisoned(run.id("list")),
        "rows of 0.1 px mounted at 5,000: the layout does not fail"
    );
    let built = requested(&mut run);
    assert!(
        !built.is_empty() && built.len() <= BOUND + 20,
        "rows of 0.1 px mounted at 5,000: {} children requested",
        built.len()
    );
}

/// An endless source (`usize::MAX`) asks only the items its window reaches, at the top and a
/// million pixels down, where the window covers about twenty 50 px items, and keeps that
/// band. Rows whose answers raise the estimate of the rows above the window reach back over
/// them only as far as the band's limit.
pub(super) fn harness_varied_extent_list_with_an_endless_source_asks_only_its_window() {
    let asked = Asked::default();
    let mut run = frame(scrolled(
        0.0,
        list(Extents::fixed(50.0).recorded(&asked), usize::MAX, &[]),
    ));
    let top = take(&asked);
    assert!(
        !top.is_empty() && top.iter().all(|&index| index < 20),
        "the top window: {top:?}"
    );
    scroll_to(&mut run, 1_000_000.0);
    let deep = take(&asked);
    assert!(
        !deep.is_empty() && deep.iter().all(|&index| (19_990..20_020).contains(&index)),
        "a window a million pixels down: {deep:?}"
    );
    let (Some(&first), Some(&last)) = (deep.iter().min(), deep.iter().max()) else {
        unreachable!("the deep window asks something");
    };
    let list_id = run.id("list");
    let (_, band) = take_demand::<RenderSliverVariedExtentList>(run.owner_mut(), list_id)
        .expect("the deep layout settles a band");
    assert_eq!(
        band.showing(first..last + 1),
        IndexBand::new(first..last + 1),
        "the list keeps the band it asked"
    );

    let asked = Asked::default();
    let mut run = frame(scrolled(
        0.0,
        list(
            Extents::by(|index, _| if index < 1_000 { 0.1 } else { 2.0 }).recorded(&asked),
            usize::MAX,
            &[],
        ),
    ));
    let _ = take(&asked);
    scroll_to(&mut run, 10_000.0);
    let reached = take(&asked);
    assert!(
        !reached.is_empty()
            && reached.len() <= 2_000
            && reached.iter().all(|&index| index >= 90_000),
        "rows of 2 below rows of 0.1 raise the estimate above the deep window, which then \
         reaches back over the rows above it only as far as the band's limit: {} answers, the \
         lowest {:?}",
        reached.len(),
        reached.iter().min()
    );
}

/// A list mounted at a deep offset asks only the window there, not every item above it; after
/// an eager layout a jump asks nothing and lands exactly on the item at the offset. A list mounted
/// at an offset lands exactly there, its delegate replaced before its first layout or not.
pub(super) fn harness_varied_extent_list_restores_a_deep_offset_without_walking_from_zero() {
    let asked = Asked::default();
    let _run = frame(scrolled(
        2_000_000.0,
        list(Extents::fixed(50.0).recorded(&asked), 100_000, &[]),
    ));
    let restored = take(&asked);
    assert!(
        !restored.is_empty() && restored.iter().all(|&index| index >= 39_990),
        "a deep restore asks its window: {} answers, the lowest {:?}",
        restored.len(),
        restored.iter().min()
    );

    let asked = Asked::default();
    let mut run = frame(scrolled(
        0.0,
        list(
            Extents::by(|index, _| if index.is_multiple_of(2) { 40.0 } else { 60.0 })
                .recorded(&asked),
            EAGER_EXTENT_LIMIT,
            &[(8_000, 50.0), (8_001, 50.0)],
        ),
    ));
    assert_eq!(take(&asked).len(), EAGER_EXTENT_LIMIT);
    scroll_to(&mut run, 8_000.0 * 50.0);
    assert_eq!(take(&asked), Vec::<usize>::new(), "a jump asks nothing");
    assert_eq!(
        run.offset(run.id("item0")).dy,
        0.0,
        "the jump lands on item 8000"
    );
    assert_eq!(run.offset(run.id("item1")).dy, 40.0);

    let mut replaced = RenderSliverVariedExtentList::new(Rc::new(Extents::fixed(50.0)), 100);
    let _impact = replaced.set_delegate(Rc::new(Extents::fixed(30.0).replacing()));
    let run = frame(scrolled(
        1_500.0,
        with_seeds(sliver_node(replaced).label("list"), &[(50, 30.0)]),
    ));
    assert_eq!(
        (list_scroll_offset(&run), run.offset(run.id("item0")).dy),
        (1_500.0, 0.0),
        "a list whose delegate was replaced before its first layout lands on item 50"
    );
}

/// Items above the first visible one that are first asked when a jump reaches them move
/// nothing on screen: answers of 80 for the three items above item 5000, whose estimates were
/// 50, are returned as a scroll-offset correction, and item 5000 stays at the top. An eager
/// list resized to answers of 20 for 30 keeps its first visible item at the top too.
pub(super) fn harness_varied_extent_list_keeps_the_visible_items_in_place_when_items_above_are_first_asked()
 {
    const ANCHOR: usize = 5_000;
    let extents = Extents::by(|index, _| {
        if (ANCHOR - 3..ANCHOR).contains(&index) {
            80.0
        } else {
            50.0
        }
    });
    let mut run = frame(scrolled(
        0.0,
        list(
            extents,
            20_000,
            &[(ANCHOR - 1, 50.0), (ANCHOR, 50.0), (ANCHOR + 1, 50.0)],
        ),
    ));
    scroll_to(&mut run, ANCHOR as f64 * 50.0);
    let near = |actual: f64, expected: f64, what: &str| {
        assert!(
            (actual - expected).abs() < 1e-6,
            "{what}: at {actual}, expected {expected}"
        );
    };
    near(
        run.offset(run.id("item1")).dy,
        0.0,
        "the first visible item",
    );
    near(run.offset(run.id("item0")).dy, -80.0, "the item above it");
    near(run.offset(run.id("item2")).dy, 50.0, "the item below it");

    let extents = Extents::by(|_, dimensions| dimensions.cross_axis_extent / 10.0);
    let mut run = frame(scrolled(
        1_500.0,
        list(extents, 100, &[(49, 50.0), (50, 50.0)]),
    ));
    near(
        run.offset(run.id("item1")).dy,
        0.0,
        "precondition: item 50 at the top",
    );
    resize(&mut run, Size::new(200.0, 400.0));
    near(
        run.offset(run.id("item1")).dy,
        0.0,
        "after the resize, item 50",
    );
    near(
        run.offset(run.id("item0")).dy,
        -20.0,
        "after the resize, item 49",
    );
}

/// The items no layout has asked are estimated at the mean of the answers: of every answer in a
/// list the eager limit covers, of the band's above it, and only a layout that asks something
/// moves that estimate. A list of 100 items of 20 grown to 20,000 estimates the items added at
/// 20, and a list above the eager limit scrolled back to the rows it asked first keeps the scroll
/// extent the deep window's answers gave it. A list of 100 whose new delegate answers 40 while it
/// is scrolled, grown to 20,000, estimates the items added at 40, and one whose new delegate
/// answers 20 and 100 at offset 0, where no correction is owed, at the mean of all 100 answers.
pub(super) fn harness_varied_extent_list_estimates_unasked_items_at_the_mean_of_its_answers() {
    let mut run = frame(scrolled(0.0, list(Extents::fixed(20.0), 100, &[])));
    let list_id = run.id("list");
    run.update::<RenderSliverVariedExtentList>(list_id, |list| {
        let _impact = list.set_item_count(20_000);
    });
    run.pump();
    assert_eq!(
        run.sliver_geometry(list_id).scroll_extent,
        20.0 * 20_000.0,
        "the items added are estimated at the mean of the answers"
    );

    let asked = Asked::default();
    let mut run = frame(scrolled(
        0.0,
        list(
            Extents::by(|index, _| if index < 10_000 { 20.0 } else { 80.0 }).recorded(&asked),
            20_000,
            &[],
        ),
    ));
    let list_id = run.id("list");
    scroll_to(&mut run, 300_000.0);
    assert!(
        take(&asked).iter().any(|&index| index >= 10_000),
        "precondition: the deep window asks rows of 80"
    );
    let deep = run.sliver_geometry(list_id).scroll_extent;
    scroll_to(&mut run, 0.0);
    assert_eq!(
        take(&asked),
        Vec::<usize>::new(),
        "precondition: the top rows were asked by the first layout"
    );
    assert_eq!(
        run.sliver_geometry(list_id).scroll_extent,
        deep,
        "a layout that asks nothing keeps the estimate"
    );

    // A layout that forgets the answers and returns its correction alone walks no band; the
    // items a larger count adds are still estimated at the mean of the new answers.
    let mut run = frame(scrolled(0.0, list(Extents::fixed(20.0), 100, &[])));
    let list_id = run.id("list");
    scroll_to(&mut run, 1_000.0);
    run.update::<RenderSliverVariedExtentList>(list_id, |list| {
        let _impact = list.set_delegate(Rc::new(Extents::fixed(40.0).replacing()));
    });
    run.pump();
    assert_eq!(
        list_scroll_offset(&run),
        2_000.0,
        "precondition: row 50 kept at the top"
    );
    run.update::<RenderSliverVariedExtentList>(list_id, |list| {
        let _impact = list.set_item_count(20_000);
    });
    run.pump();
    assert_eq!(
        run.sliver_geometry(list_id).scroll_extent,
        40.0 * 20_000.0,
        "after an invalidation the items added are estimated at the mean of the new answers"
    );

    // At offset 0 a replacement owes no correction, and the estimate is still the mean of every
    // answer, not of the band's: rows 0..10 answer 20 and the other 90 answer 100, a mean of 92,
    // while the band the 400 px viewport and its cache show averages far less.
    let mut run = frame(scrolled(0.0, list(Extents::fixed(20.0), 100, &[])));
    let list_id = run.id("list");
    run.update::<RenderSliverVariedExtentList>(list_id, |list| {
        let _impact = list.set_delegate(Rc::new(
            Extents::by(|index, _| if index < 10 { 20.0 } else { 100.0 }).replacing(),
        ));
    });
    run.pump();
    assert_eq!(
        run.sliver_geometry(list_id).scroll_extent,
        10.0 * 20.0 + 90.0 * 100.0,
        "precondition: every row answered"
    );
    run.update::<RenderSliverVariedExtentList>(list_id, |list| {
        let _impact = list.set_item_count(20_000);
    });
    run.pump();
    assert_eq!(
        run.sliver_geometry(list_id).scroll_extent,
        92.0 * 20_000.0,
        "with no correction owed the items added are estimated at the mean of every answer"
    );

    // A list above the eager limit whose walk asks the last item it held no answer for is
    // answered throughout, and estimates the items a larger count adds at the mean of every
    // answer, not of the band that asked last: the last of 10,001 rows answers 10,000.
    let last = EAGER_EXTENT_LIMIT;
    let answers = move |index: usize, _: &ItemExtentDimensions| match index {
        0..10 => 20.0,
        _ if index == last => 10_000.0,
        _ => 100.0,
    };
    let mut run = frame(scrolled(0.0, list(Extents::by(answers), last, &[])));
    let list_id = run.id("list");
    run.update::<RenderSliverVariedExtentList>(list_id, |list| {
        let _impact = list.set_item_count(last + 1);
    });
    run.pump();
    let total = 10.0 * 20.0 + (last - 10) as f64 * 100.0 + 10_000.0;
    scroll_to(&mut run, total - 200.0);
    scroll_to(&mut run, 0.0);
    assert_eq!(
        run.sliver_geometry(list_id).scroll_extent,
        total,
        "precondition: every row answered"
    );
    run.update::<RenderSliverVariedExtentList>(list_id, |list| {
        let _impact = list.set_item_count(20_000);
    });
    run.pump();
    let mean = total / (last + 1) as f64;
    let expected = total + (20_000 - last - 1) as f64 * mean;
    let scroll_extent = run.sliver_geometry(list_id).scroll_extent;
    assert!(
        (scroll_extent - expected).abs() <= expected * 1e-9,
        "the items added are estimated at the mean of every answer: {scroll_extent} for {expected}"
    );
}

/// The list's FLIP placement over authored extents: when the owner hands two items each other's
/// slots, each is painted where its slot was and slides to where it is laid out. While the walk
/// still requests a child the roster change is not applied, so a push the owner makes for the
/// same generation afterwards still slides.
pub(super) fn harness_varied_extent_list_placement_slides_moved_children_into_place() {
    let (clock, driver, motion) = super::placement_clock();
    let slots: Rc<[Rc<PlacementSlot>]> = super::placement_slots(4).into();
    let mut sliver = RenderSliverVariedExtentList::new(Rc::new(Extents::fixed(48.0)), 3);
    let _impact = sliver.set_placement(Some(&Placement::new(
        clock.clone(),
        motion.clone(),
        Rc::clone(&slots),
        0,
    )));
    let node = [(0, "a"), (1, "b")].into_iter().fold(
        sliver_node(sliver).label("list"),
        |node, (index, label)| {
            node.child(super::seeded(
                box_node(RenderColoredBox::red(300.0, 48.0)),
                label,
                index,
            ))
        },
    );
    let mut run = frame(scrolled(0.0, node));
    let (a, b, list_id) = (run.id("a"), run.id("b"), run.id("list"));
    assert_eq!((run.offset(a).dy, run.offset(b).dy), (0.0, 48.0));

    let swapped_slots: Rc<[Rc<PlacementSlot>]> = Rc::from([
        Rc::clone(&slots[1]),
        Rc::clone(&slots[0]),
        Rc::clone(&slots[2]),
        Rc::clone(&slots[3]),
    ]);
    let swapped = Placement::new(clock, motion, swapped_slots, 1);
    run.update::<RenderSliverVariedExtentList>(list_id, |list| {
        let _impact = list.set_placement(Some(&swapped));
    });
    run.pump();
    assert_eq!(
        (run.offset(a).dy, run.offset(b).dy),
        (48.0, 0.0),
        "the slide starts where each slot was"
    );
    driver.tick_at(std::time::Duration::from_millis(50));
    run.pump();
    assert_eq!(
        (run.offset(a).dy, run.offset(b).dy),
        (24.0, 24.0),
        "half way, both meet in the middle"
    );
    driver.tick_at(std::time::Duration::from_millis(100));
    run.pump();
    assert_eq!((run.offset(a).dy, run.offset(b).dy), (0.0, 48.0), "landed");

    assert!(
        !requested(&mut run).is_empty(),
        "precondition: the walk requests the third item"
    );
    // Item 0 holds the second slot under the swapped roster.
    slots[1].displace(Offset::new(0.0, 40.0), 1);
    run.update::<RenderSliverVariedExtentList>(list_id, |list| {
        let _impact = list.set_item_count(4);
    });
    run.pump();
    assert_eq!(
        run.offset(a),
        Offset::new(0.0, 40.0),
        "a push for the generation a pass with a request left armed slides"
    );
}

/// A jump made in the frame of an invalidation or a count change lands where it was aimed: the
/// correction that keeps the visible item in place is charged to the item visible at the
/// jump's offset, not to the one an earlier layout showed. An eager list of 5,000 uneven rows
/// scrolled to row 3000 jumps to the top in the frame a delegate replaces its answers, and a
/// list of 20,000 scrolled deep jumps to the top in the frame it shrinks to 100 rows, whose
/// rows above the old window are first asked then; each lands at 0.
pub(super) fn harness_varied_extent_list_lands_a_jump_made_in_the_frame_of_an_invalidation() {
    let jump_to_top = |run: &mut FrameRun, change: &dyn Fn(&mut RenderSliverVariedExtentList)| {
        let viewport = run.id("viewport");
        run.update::<RenderViewport<ScrollPosition>>(viewport, |viewport| {
            let _impact = viewport.set_offset(ScrollPosition::fixed(0.0));
        });
        let list_id = run.id("list");
        run.update::<RenderSliverVariedExtentList>(list_id, |list| change(list));
        run.pump();
    };

    let uneven = |index: usize, _: &ItemExtentDimensions| if index < 2_500 { 40.0 } else { 80.0 };
    let mut run = frame(scrolled(
        0.0,
        list(Extents::by(uneven), 5_000, &[(0, 30.0)]),
    ));
    let row_3000 = 2_500.0 * 40.0 + 500.0 * 80.0;
    scroll_to(&mut run, row_3000);
    assert_eq!(list_scroll_offset(&run), row_3000, "precondition: row 3000");
    jump_to_top(&mut run, &|list| {
        let _impact = list.set_delegate(Rc::new(Extents::fixed(100.0).replacing()));
    });
    assert_eq!(
        list_scroll_offset(&run),
        0.0,
        "a jump in the frame of a new delegate"
    );
    assert_eq!(run.offset(run.id("item0")).dy, 0.0);
    assert_eq!(run.sliver_geometry(run.id("list")).scroll_extent, 500_000.0);

    let early = |index: usize, _: &ItemExtentDimensions| if index < 50 { 80.0 } else { 40.0 };
    let mut run = frame(scrolled(0.0, list(Extents::by(early), 20_000, &[])));
    scroll_to(&mut run, 600_000.0);
    jump_to_top(&mut run, &|list| {
        let _impact = list.set_item_count(100);
    });
    assert_eq!(
        list_scroll_offset(&run),
        0.0,
        "a jump in the frame of a shrink below the eager limit"
    );
    assert_eq!(
        run.sliver_geometry(run.id("list")).scroll_extent,
        50.0 * 80.0 + 50.0 * 40.0
    );
}

/// A delegate that panics fails the layout it panics in, which the pipeline contains: the list
/// is poisoned and publishes no geometry, the answers asked before the panic are kept and not
/// asked again, and once the delegate answers the list lays out with an exact scroll extent.
pub(super) fn harness_varied_extent_list_recovers_from_a_delegate_that_panics() {
    let panics = Rc::new(Cell::new(true));
    let asked = Asked::default();
    let panicking = Rc::clone(&panics);
    let extents = Extents::by(move |index, _| {
        assert!(
            !(panicking.get() && index == 10),
            "the delegate panics at row 10"
        );
        50.0
    })
    .recorded(&asked);
    let mut run = frame(scrolled(0.0, list(extents, 20, &[])));
    let list_id = run.id("list");
    assert!(
        run.owner().is_layout_poisoned(list_id),
        "the panic fails the layout"
    );
    assert_eq!(run.try_sliver_geometry(list_id), None, "no geometry");
    assert_eq!(take(&asked), (0..=10).collect::<Vec<usize>>());

    panics.set(false);
    run.update::<RenderSliverVariedExtentList>(list_id, |_| {});
    run.pump();
    assert!(!run.owner().is_layout_poisoned(list_id), "recovered");
    assert_eq!(
        take(&asked),
        (10..20).collect::<Vec<usize>>(),
        "the answers asked before the panic are kept"
    );
    assert_eq!(run.sliver_geometry(list_id).scroll_extent, 1_000.0);
}

/// A count change keeps the answers of the items that stay and asks only what it adds: an
/// answered list of 20 grown to 30 asks rows 20 to 29, and a list of 20,000 above the eager
/// limit shrunk to 100 asks only the rows of those 100 its first window did not reach; each
/// ends with an exact scroll extent.
pub(super) fn harness_varied_extent_list_asks_only_the_items_a_count_change_adds() {
    let answer =
        |index: usize, _: &ItemExtentDimensions| if index.is_multiple_of(2) { 40.0 } else { 60.0 };
    let set_count = |run: &mut FrameRun, count: usize| {
        let list_id = run.id("list");
        run.update::<RenderSliverVariedExtentList>(list_id, |list| {
            let _impact = list.set_item_count(count);
        });
        run.pump();
    };

    let asked = Asked::default();
    let mut run = frame(scrolled(
        0.0,
        list(Extents::by(answer).recorded(&asked), 20, &[]),
    ));
    assert_eq!(take(&asked).len(), 20, "precondition: every row asked");
    set_count(&mut run, 30);
    assert_eq!(take(&asked), (20..30).collect::<Vec<usize>>(), "grown");
    assert_eq!(run.sliver_geometry(run.id("list")).scroll_extent, 1_500.0);

    let asked = Asked::default();
    let mut run = frame(scrolled(
        0.0,
        list(Extents::by(answer).recorded(&asked), 20_000, &[]),
    ));
    let window = take(&asked);
    assert!(
        !window.is_empty() && window.len() < 100,
        "precondition: the first window asks some of the first 100 rows"
    );
    set_count(&mut run, 100);
    let shrunk = take(&asked);
    assert!(
        shrunk
            .iter()
            .all(|index| *index < 100 && !window.contains(index)),
        "shrunk: asked {shrunk:?} after {window:?}"
    );
    let mut every: Vec<usize> = window.into_iter().chain(shrunk).collect();
    every.sort_unstable();
    assert_eq!(
        every,
        (0..100).collect::<Vec<usize>>(),
        "every row asked once"
    );
    assert_eq!(run.sliver_geometry(run.id("list")).scroll_extent, 5_000.0);

    // A windowed list scrolled to 4000 shrinks into the eager limit: the rows above its first
    // visible row are asked at last, and the correction keeps that row where it was shown.
    let item_offset = |run: &FrameRun, index: usize| {
        run.owner()
            .render_object::<RenderSliverVariedExtentList>(run.id("list"))
            .expect("the list is a varied-extent list")
            .item_offset(index)
            .expect("the index is in the list")
    };
    let taller_head = |index: usize, _: &ItemExtentDimensions| if index < 50 { 80.0 } else { 40.0 };
    let mut run = frame(scrolled(
        4_000.0,
        list(Extents::by(taller_head), 20_000, &[]),
    ));
    let before = list_scroll_offset(&run);
    let first = (0..100)
        .take_while(|index| item_offset(&run, *index) <= before)
        .last()
        .expect("precondition: a row starts at or above the scroll offset");
    let shown_at = item_offset(&run, first) - before;
    set_count(&mut run, 100);
    let after = list_scroll_offset(&run);
    assert_ne!(
        after, before,
        "precondition: the rows above were taller than estimated"
    );
    assert_eq!(
        item_offset(&run, first) - after,
        shown_at,
        "row {first} stays where it was shown"
    );
}

/// `RenderSliverList` walks the band with the measured source: a child laid out with an
/// unbounded main axis keeps its own height, 30, 70, 50 and 120, the next item starts where it
/// ends, and the scroll extent of a fully measured list is their sum.
pub(super) fn harness_sliver_list_records_each_child_at_its_own_extent() {
    let heights = [30.0, 70.0, 50.0, 120.0];
    let node = heights.iter().zip(LABELS).enumerate().fold(
        sliver_node(RenderSliverList::new(heights.len(), 50.0)).label("list"),
        |node, (index, (&height, label))| {
            node.child(
                box_node(RenderColoredBox::red(300.0, height))
                    .label(label)
                    .with_parent_data_seed(ParentDataSeed::SliverMultiBoxAdaptor(
                        SliverMultiBoxAdaptorParentData::new(index),
                    )),
            )
        },
    );
    let run = frame(scrolled(0.0, node));
    let mut offset = 0.0;
    for (&height, label) in heights.iter().zip(LABELS) {
        let id = run.id(label);
        assert_eq!(run.offset(id).dy, offset, "{label}");
        assert_eq!(run.box_geometry(id), Size::new(300.0, height), "{label}");
        offset += height;
    }
    assert_eq!(run.sliver_geometry(run.id("list")).scroll_extent, 270.0);
}

/// A measured list estimates the rows it has not laid out at the mean of the band that last taught
/// it a size. Scrolled between rows of 20 and rows of 100 it knows, it keeps its extent: were each
/// band to set its own mean, the extent would change with each scroll, and an offset taken from one
/// estimate would bring the other band in sight.
pub(super) fn harness_sliver_list_keeps_its_estimate_over_rows_it_has_measured() {
    const ROWS: usize = 1_000;
    let deep = 500;
    let seeded: Vec<(usize, f64)> = (0..3)
        .map(|index| (index, 20.0))
        .chain((deep..deep + 3).map(|index| (index, 100.0)))
        .collect();
    let node = with_seeds(
        sliver_node(RenderSliverList::new(ROWS, 50.0)).label("list"),
        &seeded,
    );
    let mut run = frame(scrolled(0.0, node));
    let list = run.id("list");
    let top = |run: &FrameRun, index| {
        let list = run.owner().render_object::<RenderSliverList>(list);
        list.expect("a list").item_offset(index).expect("a row")
    };
    let extent = |run: &FrameRun| run.sliver_geometry(list).scroll_extent;

    let first = extent(&run);
    let to_deep = top(&run, deep);
    scroll_to(&mut run, to_deep);
    let learned = extent(&run);
    assert_ne!(
        first, learned,
        "precondition: the deep rows set another mean"
    );
    for pixels in [0.0, top(&run, deep), 0.0] {
        scroll_to(&mut run, pixels);
        assert_eq!(extent(&run), learned, "at {pixels}");
    }
}

/// A row first laid out after the estimate shrank, in the pass that widened the band, counts in the
/// mean the next layout takes: the list learned its height though that pass had read the estimate.
pub(super) fn harness_sliver_list_counts_a_row_the_widened_band_measured() {
    const ROWS: usize = 1_000;
    let seeded: Vec<(usize, f64)> = (0..4)
        .map(|index| (index, 10.0))
        .chain([(4, 100.0), (5, 100.0)])
        .collect();
    let node = with_seeds(
        sliver_node(RenderSliverList::new(ROWS, 200.0)).label("list"),
        &seeded,
    );
    let mut run = frame(scrolled(0.0, node));
    let list = run.id("list");
    run.update::<RenderSliverList>(list, |_| {});
    run.pump();
    let measured = 4.0 * 10.0 + 2.0 * 100.0;
    assert_eq!(
        run.sliver_geometry(list).scroll_extent,
        measured + (ROWS - 6) as f64 * measured / 6.0
    );
}

/// A change of answers keeps the point of the list the viewport showed when it began, through
/// the orders of events that interrupt it. 100 rows of 40 px scrolled to 2,000, row 50 on top,
/// take a delegate answering 80 px:
///
/// - that refuses row 60, or panics there, in its first layout and answers once laid out
///   again: the list lands at 4,000, row 50 on top, as an uninterrupted change does; finished
///   after a scroll to 2,010, still inside row 50 as it lay, it lands at 4,010, as far into
///   row 50 as the scroll put it; after a scroll to 3,000, which names another row, it owes
///   nothing; and after the count shrank to 40 rows it moves by the list's end against row
///   50's leading edge;
/// - with the list followed by another sliver and scrolled 1,000 px past the list's end: the
///   list's offset grows by the whole 4,000 px the list grew, so the sliver after it stays put;
/// - while an earlier sliver's child fails, so the viewport lays out over a stand-in: it applies
///   the correction in that pass and keeps it, and a second delegate answering 120 px is
///   corrected the same way, so row 50 is on top at 4,000 and then at 6,000.
///
/// And 100 rows of 100 px mounted at 2,500, whose delegate panics at row 10 in the first layout,
/// land exactly at 2,500 once it answers: a layout that showed nothing owes nothing.
///
/// The correction a walk's own answers make stays owed while its layout does not return: after
/// a walk that fails part-way and after a pinned row that refuses once the walk returned, the
/// next layout puts the row the jump showed on top, and one a scroll moved inside that row
/// stays as far into it as the scroll put it; a scroll to another row owes nothing. A walk
/// that returns its correction in a pass over a failed sliver has it applied in that pass, a
/// change that fails reports what its answers moved so far, and a correction its offset
/// cannot hold is returned once.
pub(super) fn harness_varied_extent_list_keeps_the_point_it_shows_across_an_interrupted_change() {
    let replace = |run: &mut FrameRun, extents: Extents| {
        let list_id = run.id("list");
        run.update::<RenderSliverVariedExtentList>(list_id, |list| {
            let _impact = list.set_delegate(Rc::new(extents.replacing()));
        });
    };
    let relay_out = |run: &mut FrameRun| {
        let list_id = run.id("list");
        run.update::<RenderSliverVariedExtentList>(list_id, |_| {});
        run.pump();
    };

    for refusal in ["refuses", "panics"] {
        let failing = Rc::new(Cell::new(true));
        let mut run = frame(scrolled(2_000.0, list(Extents::fixed(40.0), 100, &[])));
        assert_eq!(list_scroll_offset(&run), 2_000.0, "{refusal}: precondition");
        let fails = Rc::clone(&failing);
        replace(
            &mut run,
            Extents::by(move |index, _| {
                if fails.get() && index == 60 {
                    assert!(refusal != "panics", "the delegate panics at row 60");
                    f64::NAN
                } else {
                    80.0
                }
            }),
        );
        run.pump();
        assert!(
            run.owner().is_layout_poisoned(run.id("list")),
            "{refusal}: precondition, the change fails part-way"
        );
        failing.set(false);
        relay_out(&mut run);
        assert_eq!(
            list_scroll_offset(&run),
            4_000.0,
            "{refusal}: row 50 stays on top"
        );
    }

    // A change refused part-way at 2,000 keeps row 50, which lay from 2,000 to 2,040. The
    // layout that finishes it at 2,010, inside that row, returns the 2,000 px its answers moved
    // row 50 and lands 10 px into it. One scrolled to 3,000 names a row whose place before the
    // change is not known: it shows what 3,000 holds. One finished after the count shrank below
    // row 50 moves by the list's end against row 50's leading edge, which the viewport clamps
    // to the end of its content.
    for (case, scrolled_to, count, expected) in [
        ("scrolled inside the row", 2_010.0, 100, 4_010.0),
        ("scrolled to another row", 3_000.0, 100, 3_000.0),
        ("shrunk", 2_000.0, 40, 40.0 * 80.0 - 400.0),
    ] {
        let failing = Rc::new(Cell::new(true));
        let mut run = frame(scrolled(2_000.0, list(Extents::fixed(40.0), 100, &[])));
        let fails = Rc::clone(&failing);
        replace(
            &mut run,
            Extents::by(move |index, _| {
                if fails.get() && index == 60 {
                    f64::NAN
                } else {
                    80.0
                }
            }),
        );
        run.pump();
        assert!(
            run.owner().is_layout_poisoned(run.id("list")),
            "{case}: precondition, the change fails part-way"
        );
        failing.set(false);
        let list_id = run.id("list");
        run.update::<RenderSliverVariedExtentList>(list_id, |list| {
            let _impact = list.set_item_count(count);
        });
        scroll_to(&mut run, scrolled_to);
        assert_eq!(list_scroll_offset(&run), expected, "{case}");
    }

    // A walk that fails part-way leaves the correction of the answers it stored. 20,000 rows
    // of 50 px jump to 300,000, row 6,000 on top; rows 5,995 to 5,999 answer 100 (250 px above
    // row 6,000), rows 6,001 to 6,010 answer 25, so the band's mean stays 50, and row 6,011
    // refuses. Laid out again at 300,000, the list owes those 250 px, so row 6,000 stays on
    // top, and laid out at 300,020, inside row 6,000 as it lay, it is 20 px into it; scrolled
    // to 400,000 instead, which names another row, it owes nothing.
    let failed_walk = || {
        let refusing = Rc::new(Cell::new(true));
        let refuses = Rc::clone(&refusing);
        let mut run = frame(scrolled(
            0.0,
            list(
                Extents::by(move |index, _| match index {
                    5_995..=5_999 => 100.0,
                    6_011 if refuses.get() => f64::NAN,
                    6_001..=6_010 => 25.0,
                    _ => 50.0,
                }),
                20_000,
                &[],
            ),
        ));
        scroll_to(&mut run, 300_000.0);
        assert!(
            run.owner().is_layout_poisoned(run.id("list")),
            "a failed walk: precondition, the walk fails at row 6,011"
        );
        (run, refusing)
    };

    let (mut run, refusing) = failed_walk();
    refusing.set(false);
    let list_id = run.id("list");
    run.update::<RenderSliverVariedExtentList>(list_id, |_| {});
    run.pump();
    assert!(
        !run.owner().is_layout_poisoned(list_id),
        "a failed walk at the same offset: precondition, laid out"
    );
    // The correction leaves a fraction, and the viewport stands on the nearest whole pixel.
    let from_the_top = item_offset(&run, 6_000) - list_scroll_offset(&run);
    assert!(
        from_the_top.abs() <= 0.5,
        "a failed walk at the same offset: row 6,000 stays on top, {from_the_top} from it"
    );

    let (mut run, refusing) = failed_walk();
    refusing.set(false);
    scroll_to(&mut run, 300_020.0);
    let into_the_row = list_scroll_offset(&run) - item_offset(&run, 6_000);
    assert!(
        (into_the_row - 20.0).abs() <= 0.5,
        "a failed walk, then an offset inside the row: {into_the_row} px into row 6,000, not 20"
    );

    let (mut run, _refusing) = failed_walk();
    scroll_to(&mut run, 400_000.0);
    assert!(
        !run.owner().is_layout_poisoned(run.id("list")),
        "a failed walk, then another offset: precondition, laid out"
    );
    assert_eq!(
        list_scroll_offset(&run),
        400_000.0,
        "a failed walk, then another row's offset: nothing owed"
    );

    // The same correction left by a layout that fails after its walk returned: at 600,000 the
    // walk stores rows 11,995 to 11,999 at 100, and the pinned row 1 outside the band then
    // refuses. Laid out again at 600,000 once row 1 answers, row 12,000 stays on top.
    let refusing = Rc::new(Cell::new(true));
    let refuses = Rc::clone(&refusing);
    let mut run = frame(scrolled(
        300_000.0,
        list(
            Extents::by(move |index, _| match index {
                1 if refuses.get() => f64::NAN,
                11_995..=11_999 => 100.0,
                12_001..=12_010 => 25.0,
                _ => 50.0,
            }),
            20_000,
            &[(1, 30.0)],
        ),
    ));
    let list_id = run.id("list");
    run.update::<RenderSliverVariedExtentList>(list_id, |list| {
        let _impact = list.set_pinned(&[1]);
    });
    scroll_to(&mut run, 600_000.0);
    assert!(
        run.owner().is_layout_poisoned(list_id),
        "a failure after the walk: precondition, the pinned row refuses"
    );
    refusing.set(false);
    run.update::<RenderSliverVariedExtentList>(list_id, |_| {});
    run.pump();
    assert!(
        !run.owner().is_layout_poisoned(list_id),
        "a failure after the walk: precondition, laid out"
    );
    let from_the_top = item_offset(&run, 12_000) - list_scroll_offset(&run);
    assert!(
        from_the_top.abs() <= 0.5,
        "a failure after the walk: row 12,000 stays on top, {from_the_top} from it"
    );

    // The same correction returned by a walk that succeeded, in a pass the viewport lays out
    // over a failed sliver above the list: the viewport applies the correction in that pass and
    // keeps it, though it publishes no dimensions. Row 6,000 is on top, and the next frame
    // finds it there. The jump walks rows 5,995 to 5,999 at 100 and rows 6,001 to 6,010 at 25,
    // which moves row 6,000 and leaves the estimate at 50; or every row from 5,995 on at 100,
    // which moves the estimate, and with it every row above the band.
    let around_the_top = |index: usize, _: &ItemExtentDimensions| match index {
        5_995..=5_999 => 100.0,
        6_001..=6_010 => 25.0,
        _ => 50.0,
    };
    let from_the_band_on =
        |index: usize, _: &ItemExtentDimensions| if index >= 5_995 { 100.0 } else { 50.0 };
    stopped_pass_keeps_the_row_a_jump_showed("the estimate stays", Extents::by(around_the_top));
    stopped_pass_keeps_the_row_a_jump_showed("the estimate moves", Extents::by(from_the_band_on));

    // A change that fails reports what its answers moved so far: 100 rows of 40 px under a
    // sliver whose child fails, scrolled to row 50, answer 80 px, and the 2,000 px that moves
    // row 50 are applied. A delegate answering 120 px that refuses row 99 then fails the change
    // it begins, and the list reports the 2,000 px its answers moved row 50 before the refusal.
    let failure = Rc::new(Cell::new(Failure::None));
    let mut run = frame(
        box_node(RenderViewport::with_offset(
            AxisDirection::TopToBottom,
            AxisDirection::LeftToRight,
            ScrollPosition::fixed(2_050.0),
        ))
        .label("viewport")
        .child(
            sliver_node(RenderSliverToBoxAdapter::new()).child(
                box_node(FailingBox {
                    size: Size::new(300.0, 50.0),
                    failure: Rc::clone(&failure),
                })
                .label("failing"),
            ),
        )
        .child(list(Extents::fixed(40.0), 100, &[])),
    );
    failure.set(Failure::Unrecoverable);
    let failing = run.id("failing");
    run.update::<FailingBox>(failing, |_| {});
    run.pump();
    replace(&mut run, Extents::fixed(80.0));
    run.pump();
    assert_eq!(
        list_scroll_offset(&run),
        4_000.0,
        "a failed change: precondition, the first change is applied"
    );
    replace(
        &mut run,
        Extents::by(|index, _| if index == 99 { f64::NAN } else { 120.0 }),
    );
    run.pump();
    let list_id = run.id("list");
    assert!(
        run.owner().is_layout_poisoned(list_id),
        "a failed change: precondition, row 99 refuses"
    );
    let snapshot = flui_rendering::testing::inspect::render_snapshot(run.owner());
    let reported = snapshot
        .find_by_kind("RenderSliverVariedExtentList")
        .unique()
        .expect("one varied-extent list")
        .fact_as::<f64>("pending_correction")
        .expect("the list reports the correction it owes");
    assert_eq!(
        reported, 2_000.0,
        "a failed change: the list reports what its answers moved row 50"
    );

    // Only a 64-bit index reaches an offset where f64 drops a pixel: 2e14 rows of 50 px.
    #[cfg(target_pointer_width = "64")]
    {
        // A walk's correction that its offset cannot hold moves nothing and is returned once:
        // an endless list of 50 px rows scrolled to 1e16, where the row above the first visible
        // one answers 51 px, returns 1 px, which leaves the offset where it was, and the layout
        // the viewport runs after it returns no correction.
        let first = 200_000_000_000_000_usize;
        let mut run = frame(scrolled(
            0.0,
            list(
                Extents::by(move |index, _| if index == first - 1 { 51.0 } else { 50.0 }),
                usize::MAX,
                &[],
            ),
        ));
        scroll_to(&mut run, 1e16);
        let list_id = run.id("list");
        assert!(
            !run.owner().is_layout_poisoned(list_id) && list_scroll_offset(&run) == 1e16,
            "a correction lost to rounding: precondition, laid out at 1e16"
        );
        assert_eq!(
            run.sliver_geometry(list_id).scroll_offset_correction,
            None,
            "a correction lost to rounding: the last layout returns none"
        );
    }

    let mut run = frame(
        box_node(RenderViewport::with_offset(
            AxisDirection::TopToBottom,
            AxisDirection::LeftToRight,
            ScrollPosition::fixed(5_000.0),
        ))
        .label("viewport")
        .child(list(Extents::fixed(40.0), 100, &[]))
        .child(
            sliver_node(RenderSliverToBoxAdapter::new())
                .child(box_node(RenderColoredBox::red(300.0, 10_000.0)).label("after")),
        ),
    );
    let after = in_window(&run, "after");
    replace(&mut run, Extents::fixed(80.0));
    run.pump();
    assert_eq!(list_scroll_offset(&run), 9_000.0, "past the end");
    assert_eq!(
        in_window(&run, "after"),
        after,
        "the sliver after the list stays put"
    );

    // Past the end the point is the list's end, for the walk's answers too: 20,000 rows of
    // 50 px, the last answering 51, are laid out at their start and then 10 px past the end
    // the estimate gives. The walk asks the last row, in the cache above the viewport, the end
    // moves by 1, and the list returns that 1 on the walk's geometry.
    let mut run = frame(
        box_node(RenderViewport::with_offset(
            AxisDirection::TopToBottom,
            AxisDirection::LeftToRight,
            ScrollPosition::fixed(0.0),
        ))
        .label("viewport")
        .child(list(
            Extents::by(|index, _| if index == 19_999 { 51.0 } else { 50.0 }),
            20_000,
            &[],
        ))
        .child(
            sliver_node(RenderSliverToBoxAdapter::new())
                .child(box_node(RenderColoredBox::red(300.0, 10_000.0)).label("after")),
        ),
    );
    scroll_to(&mut run, 1_000_010.0);
    assert_eq!(
        item_offset(&run, 19_999) + 51.0,
        1_000_001.0,
        "past the end, the walk's answers: precondition, the last row was asked"
    );
    assert_eq!(
        list_scroll_offset(&run),
        1_000_011.0,
        "past the end, the walk's answers: the offset moves with the end"
    );
    assert_eq!(
        in_window(&run, "after").dy,
        -10.0,
        "past the end, the walk's answers: the sliver after the list stays put"
    );

    let failure = Rc::new(Cell::new(Failure::None));
    let mut run = frame(
        box_node(RenderViewport::with_offset(
            AxisDirection::TopToBottom,
            AxisDirection::LeftToRight,
            ScrollPosition::fixed(2_050.0),
        ))
        .label("viewport")
        .child(
            sliver_node(RenderSliverToBoxAdapter::new()).child(
                box_node(FailingBox {
                    size: Size::new(300.0, 50.0),
                    failure: Rc::clone(&failure),
                })
                .label("failing"),
            ),
        )
        .child(list(Extents::fixed(40.0), 100, &[])),
    );
    assert_eq!(
        list_scroll_offset(&run),
        2_000.0,
        "a pass over a failed sliver: precondition"
    );
    failure.set(Failure::Unrecoverable);
    let failing = run.id("failing");
    run.update::<FailingBox>(failing, |_| {});
    run.pump();
    replace(&mut run, Extents::fixed(80.0));
    run.pump();
    assert_eq!(
        list_scroll_offset(&run),
        50.0 * 80.0,
        "a pass over a failed sliver: the correction is applied in it, row 50 on top"
    );
    // A second change while the sliver above still fails is corrected the same way.
    replace(&mut run, Extents::fixed(120.0));
    run.pump();
    assert_eq!(
        list_scroll_offset(&run),
        50.0 * 120.0,
        "a pass over a failed sliver: a second change, row 50 on top"
    );
    failure.set(Failure::None);
    run.update::<FailingBox>(failing, |_| {});
    run.pump();
    assert_eq!(
        list_scroll_offset(&run),
        50.0 * 120.0,
        "a pass over a failed sliver: recovered, row 50 stays on top"
    );

    let panics = Rc::new(Cell::new(true));
    let panicking = Rc::clone(&panics);
    let mut run = frame(scrolled(
        2_500.0,
        list(
            Extents::by(move |index, _| {
                assert!(
                    !(panicking.get() && index == 10),
                    "the delegate panics at row 10"
                );
                100.0
            }),
            100,
            &[],
        ),
    ));
    assert!(
        run.owner().is_layout_poisoned(run.id("list")),
        "mounted at 2,500: precondition, the first layout fails"
    );
    panics.set(false);
    relay_out(&mut run);
    assert_eq!(list_scroll_offset(&run), 2_500.0, "mounted at 2,500");
}

/// A list of 20,000 rows answering `extents`, under a sliver whose box has failed, jumps to
/// row 6,000 by the estimate: the pass the viewport lays out over the failed sliver applies the
/// correction the walk's answers ask for and keeps it, so row 6,000 is on top in that pass and
/// in the next frame, and the list owes nothing after either.
fn stopped_pass_keeps_the_row_a_jump_showed(rule: &str, extents: Extents) {
    let failure = Rc::new(Cell::new(Failure::None));
    let mut run = frame(
        box_node(RenderViewport::with_offset(
            AxisDirection::TopToBottom,
            AxisDirection::LeftToRight,
            ScrollPosition::fixed(0.0),
        ))
        .label("viewport")
        .child(
            sliver_node(RenderSliverToBoxAdapter::new()).child(
                box_node(FailingBox {
                    size: Size::new(300.0, 50.0),
                    failure: Rc::clone(&failure),
                })
                .label("failing"),
            ),
        )
        .child(list(extents, 20_000, &[])),
    );
    failure.set(Failure::Unrecoverable);
    let failing = run.id("failing");
    run.update::<FailingBox>(failing, |_| {});
    run.pump();
    scroll_to(&mut run, 300_050.0);
    let list_id = run.id("list");
    assert!(
        run.owner().is_layout_poisoned(failing),
        "{rule}: precondition, the sliver above the list fails"
    );
    assert_ne!(
        item_offset(&run, 6_000),
        300_000.0,
        "{rule}: precondition, the walk's answers moved row 6,000"
    );
    for when in ["the pass that returned it", "the next frame"] {
        let apart = (list_scroll_offset(&run) - item_offset(&run, 6_000)).abs();
        assert!(
            apart <= 0.5,
            "{rule}, {when}: row 6,000 is on top, and it is {apart} px away"
        );
        assert_eq!(
            run.sliver_geometry(list_id).scroll_offset_correction,
            None,
            "{rule}, {when}: the correction is returned once"
        );
        let snapshot = flui_rendering::testing::inspect::render_snapshot(run.owner());
        let reported = snapshot
            .find_by_kind("RenderSliverVariedExtentList")
            .unique()
            .expect("one varied-extent list")
            .fact_as::<f64>("pending_correction")
            .expect("the list reports the correction it owes");
        assert_eq!(reported, 0.0, "{rule}, {when}: nothing is owed");
        run.update::<RenderSliverVariedExtentList>(list_id, |_| {});
        run.pump();
    }
}

/// Where item `index` of the list labelled `list` starts.
fn item_offset(run: &FrameRun, index: usize) -> f64 {
    run.owner()
        .render_object::<RenderSliverVariedExtentList>(run.id("list"))
        .expect("the list is a varied-extent list")
        .item_offset(index)
        .expect("the index is in the list")
}
