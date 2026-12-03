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
    RenderColoredBox, RenderShrinkWrappingViewport, RenderSliverList, RenderSliverVariedExtentList,
    RenderViewport,
};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::{AxisDirection, BoxConstraints};
use flui_rendering::parent_data::SliverMultiBoxAdaptorParentData;
use flui_rendering::testing::{
    FrameRun, ParentDataSeed, Probe, RenderTester, TreeNode, box_node, sliver_node,
};
use flui_rendering::view::{CacheExtentStyle, ScrollPosition};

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

/// The distinct indices the walk requested since the last call.
fn requested(run: &mut FrameRun) -> Vec<usize> {
    let mut indices: Vec<usize> = run
        .owner_mut()
        .take_pending_child_requests()
        .into_iter()
        .map(|(_, index)| index)
        .collect();
    indices.sort_unstable();
    indices.dedup();
    indices
}

/// Each item lies at the sum of the extents before it, along each of the four axis directions:
/// answers of 10, 20, 30, … place the six children 0, 10, 30, 60, 100 and 150 from the
/// viewport's leading edge, each laid out at its answer along the main axis and the viewport's
/// cross extent across it, and the scroll extent of the known count is their exact sum. An
/// answer read from the viewport's main-axis extent follows it: a quarter of a 400 high window
/// is 100, and of a 600 high one 150.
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
    assert_eq!(take(&asked).len(), EAGER_EXTENT_LIMIT, "every item, once");
    assert_eq!(
        run.sliver_geometry(run.id("list")).scroll_extent,
        50.0 * EAGER_EXTENT_LIMIT as f64,
        "the scroll extent of every answer"
    );
    resize(&mut run, Size::new(200.0, 400.0));
    assert_eq!(
        take(&asked).len(),
        EAGER_EXTENT_LIMIT,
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
    let past = |asked: &Asked, count: usize, case: &str| {
        let past: Vec<usize> = take(asked)
            .into_iter()
            .filter(|&index| index >= count)
            .collect();
        assert_eq!(past, Vec::<usize>::new(), "{case}: asked past {count}");
    };
    let asked = Asked::default();
    let _short = frame(scrolled(
        0.0,
        list(Extents::fixed(10.0).recorded(&asked), 3, &[]),
    ));
    past(&asked, 3, "a short list");

    let count = EAGER_EXTENT_LIMIT + 3;
    let mut run = frame(scrolled(
        0.0,
        list(Extents::fixed(50.0).recorded(&asked), count, &[]),
    ));
    scroll_to(&mut run, 50.0 * count as f64 - 100.0);
    assert!(
        take(&asked).contains(&(count - 1)),
        "precondition: the window reaches the last item"
    );
    past(&asked, count, "the end of a long list");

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
/// ([`pinned_at_its_stored_extent`]).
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
}

/// Item 1 of `sliver`, whose items are 1000.1, 100 and 50 long and whose seeded children are
/// labelled by index, is laid out and painted at its stored extent of 100 when it is pinned
/// outside the band, exactly as it is in the band: its offsets subtract to 99.99999999999989.
/// The viewport runs bottom to top, where a child's paint offset reads its extent, scrolled to
/// 500, with a cache that reaches item 1 and then with none.
fn pinned_at_its_stored_extent<T: PinnedIndices + 'static>(
    case: &str,
    sliver: impl Fn() -> TreeNode,
) {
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
        let _impact = list.pin(&std::collections::BTreeSet::from([1]));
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
    let _ = requested(&mut run);
    assert_eq!(
        (run.offset(item), run.box_geometry(item)),
        in_band,
        "{case}: pinned outside the band, where it is laid out and painted"
    );
}

/// A lazy list that keeps pinned residents outside its band.
trait PinnedIndices {
    /// Pins `indices`.
    fn pin(&mut self, indices: &std::collections::BTreeSet<usize>) -> RenderUpdateImpact;
}

impl PinnedIndices for RenderSliverVariedExtentList {
    fn pin(&mut self, indices: &std::collections::BTreeSet<usize>) -> RenderUpdateImpact {
        self.set_pinned_indices(indices)
    }
}

impl PinnedIndices for RenderSliverList {
    fn pin(&mut self, indices: &std::collections::BTreeSet<usize>) -> RenderUpdateImpact {
        self.set_pinned_indices(indices)
    }
}

/// An answer that is NaN, infinite or negative fails the list's layout, below the eager limit
/// and above it: the walk poisons the list and publishes no geometry of the refused answer, so
/// a list mounted with it has none and a list whose new delegate refuses keeps the geometry it
/// last committed. A delegate that answers again lifts the refusal.
pub(super) fn harness_varied_extent_list_refuses_a_non_finite_extent() {
    let refusing = |refused: f64| {
        Extents::by(move |index, _| if index == 2 { refused } else { 50.0 }).replacing()
    };
    for refused in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0] {
        for count in [5, EAGER_EXTENT_LIMIT + 1] {
            let run = frame(scrolled(0.0, list(refusing(refused), count, &[])));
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
        run.pump();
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
}

/// Every extent zero builds a bounded window: exactly a thousand children are requested in a
/// viewport, for a count below the eager limit and one above it, and in a shrink-wrapping
/// viewport, whose main axis is unbounded. A run of zero extents longer than the bound keeps
/// the band on the visible rows after it, at the list's start and below the run.
pub(super) fn harness_varied_extent_list_of_zero_extents_builds_a_bounded_window() {
    const BOUND: usize = 1_000;
    for count in [5_000, 1_000_000] {
        let mut run = frame(scrolled(0.0, list(Extents::fixed(0.0), count, &[])));
        let built = requested(&mut run);
        assert!(
            built.len() == BOUND,
            "{count} zero extents: {} children requested",
            built.len()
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
        built.len() == BOUND,
        "a shrink-wrapping viewport: {} children requested",
        built.len()
    );

    // A run of more than a thousand zero extents that the band reaches does not take the band
    // from the visible rows after it: at the top of a list whose first 1,500 rows are zero, and
    // in a list scrolled to 100 px past such a run, whose cache reaches back across it.
    for (count, zero, pixels, visible) in [
        (5_000, 0..1_500, 0.0, 1_500..1_508),
        (10_000, 5_000..6_500, 250_100.0, 6_502..6_510),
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
            built.len() <= BOUND && visible.clone().all(|index| built.contains(&index)),
            "zero extents over {zero:?} at {pixels}: {} children requested, the first {:?}, \
             the visible rows {visible:?} expected among them",
            built.len(),
            built.first()
        );
    }
}

/// An endless source (`usize::MAX`) asks only the items its window reaches, at the top and a
/// million pixels down, where the window covers about twenty 50 px items, and retains that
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
    let _ = run.owner_mut().take_pending_retain_bands();
    scroll_to(&mut run, 1_000_000.0);
    let deep = take(&asked);
    assert!(
        !deep.is_empty() && deep.iter().all(|&index| (19_990..20_020).contains(&index)),
        "a window a million pixels down: {deep:?}"
    );
    let (Some(&first), Some(&last)) = (deep.iter().min(), deep.iter().max()) else {
        unreachable!("the deep window asks something");
    };
    assert_eq!(
        run.owner_mut().take_pending_retain_bands().last(),
        Some(&(run.id("list"), first, last + 1)),
        "the list retains the band it asked"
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
        reached.len() <= 2_000 && reached.iter().all(|&index| index >= 90_000),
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

/// The items no layout has asked are estimated at the mean of the answers in the band, and only
/// a layout that asks something moves that estimate: a list of 100 items of 20 grown to 20,000
/// estimates the items added at 20, and a list above the eager limit scrolled back to the rows
/// it asked first keeps the scroll extent the deep window's answers gave it. A list of 100 whose
/// new delegate answers 40 while it is scrolled, grown to 20,000, estimates the items added at 40.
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

    let swapped = Placement::new(
        clock,
        motion,
        vec![
            Rc::clone(&slots[1]),
            Rc::clone(&slots[0]),
            Rc::clone(&slots[2]),
            Rc::clone(&slots[3]),
        ]
        .into(),
        1,
    );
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
