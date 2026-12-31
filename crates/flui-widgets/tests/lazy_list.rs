//! Integration tests for the lazy-sliver backend.
//!
//! Exercises the correctness paths the single-node `LeafBox` harness misses.
//! Every test but the pass-budget one below drives frames of a UI runtime through the scenario
//! `Tester`; a frame calls `service_child_requests` after `run_frame`.
//!
//! # Frame sequence (per frame)
//!
//! 1. `build_scope`: drains the element-level dirty heap.
//! 2. `run_frame`: layout, in which the sliver states the keys it wants and the region it keeps.
//! 3. `service_child_requests`: calls `ChildManager::service` of each host whose demand is owed
//!    (evict what left the region, build what is wanted), runs a second
//!    `build_scope` for freshly-scheduled children, marks the sliver dirty,
//!    and finalizes inactive elements through their complete owned child graph.
//!
//! So the two frames a mount presents build the visible band and lay it out, and a change the
//! test makes settles in the frame that presents it.
//!
//! `lazy_list_view_builder_exhausted_pass_budget_defers_the_rest_to_the_next_frame` stays on the
//! widget harness: it sets the build owner's lazy-band pass budget and reads an unlaid item's
//! size, which the Tester does not expose (the `lay_out` entry of `docs/gaps.md`).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::common::{LaidOut, lay_out, tight};
use flui_foundation::geometry::Size;
use flui_objects::{RenderConstrainedBox, RenderSliverList};
use flui_rendering::delegates::SliverGridDelegateWithFixedCrossAxisCount;
use flui_rendering::layout::Mounted;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{Tester, find};
use flui_view::{BoxedView, ViewExt};
use flui_widgets::prelude::*;
use flui_widgets::{ItemExtentDelegate, ItemExtentDimensions};

/// `view` under the 200 × 200 fixture the lists here lay out in.
fn constrained(view: impl IntoView) -> Constrain {
    Constrain::tight(Size::new(200.0, 200.0)).child(view)
}

/// `view` in a window of exactly 200 × 200.
fn show(view: impl IntoView) -> Tester {
    Tester::mount(constrained(view))
}

/// Whether the semantics tree names an element `label`.
fn announces(t: &mut Tester, label: &str) -> bool {
    !t.find_all(&find::text(label).all()).is_empty()
}

// ============================================================================
// Stateful items — init on entering the band, dispose on leaving it
// ============================================================================

#[derive(Clone, StatefulView)]
struct ProbeItem {
    index: usize,
    log: Rc<std::cell::RefCell<Vec<(usize, &'static str)>>>,
}

struct ProbeItemState {
    index: usize,
    log: Rc<std::cell::RefCell<Vec<(usize, &'static str)>>>,
}

impl StatefulView for ProbeItem {
    type State = ProbeItemState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> ProbeItemState {
        ProbeItemState {
            index: self.index,
            log: Rc::clone(&self.log),
        }
    }
}

impl ViewState<ProbeItem> for ProbeItemState {
    fn init_state(&mut self, _ctx: &dyn LifecycleContext) {
        self.log.borrow_mut().push((self.index, "init"));
    }
    fn build(&self, _view: &ProbeItem, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(200.0, 48.0)
    }
    fn dispose(&mut self) {
        self.log.borrow_mut().push((self.index, "dispose"));
    }
}

/// Replacing the outer host retires residents of both lazy levels exactly once.
pub(crate) fn replacing_nested_lazy_hosts_disposes_every_resident_once() {
    let log = Rc::new(std::cell::RefCell::new(Vec::new()));
    let captured = Rc::clone(&log);
    let outer = ListView::builder(2, 160.0, move |outer| {
        let captured = Rc::clone(&captured);
        Some(
            SizedBox::new(200.0, 160.0)
                .child(
                    ListView::builder(10, 48.0, move |inner| {
                        Some(
                            ProbeItem {
                                index: outer * 100 + inner,
                                log: Rc::clone(&captured),
                            }
                            .boxed(),
                        )
                    })
                    .repaint_boundaries(false),
                )
                .boxed(),
        )
    })
    .repaint_boundaries(false);
    let mut t = show(outer);
    let residents: Vec<_> = log
        .borrow()
        .iter()
        .filter(|(_, what)| *what == "init")
        .map(|(index, _)| *index)
        .collect();
    assert!(
        residents.len() >= 6,
        "both nested lazy hosts must have built visible children: {residents:?}"
    );
    t.replace_root(constrained(SizedBox::new(200.0, 200.0)));
    let entries = log.borrow();
    for index in residents {
        assert_eq!(
            entries
                .iter()
                .filter(|(i, what)| *i == index && *what == "dispose")
                .count(),
            1,
            "nested resident {index} must retire exactly once before its host"
        );
    }
    t.finish();
}

/// Stateful rows initialise on entry and dispose once on band eviction or host replacement.
pub(crate) fn lazy_list_view_builder_stateful_items_init_and_dispose_with_the_band() {
    const ITEM_COUNT: usize = 100;
    const ITEM_EXTENT: f64 = 48.0;
    let log: Rc<std::cell::RefCell<Vec<(usize, &'static str)>>> =
        Rc::new(std::cell::RefCell::new(Vec::new()));
    let list = {
        let log = Rc::clone(&log);
        move |offset: f64| {
            let log = Rc::clone(&log);
            ListView::builder(ITEM_COUNT, ITEM_EXTENT, move |i| {
                (i < ITEM_COUNT).then(|| {
                    ProbeItem {
                        index: i,
                        log: Rc::clone(&log),
                    }
                    .boxed()
                })
            })
            .repaint_boundaries(false)
            .controller(ScrollController::with_initial_scroll_offset(offset))
        }
    };
    let mut t = show(list(0.0));

    let inits_at_start: Vec<usize> = log
        .borrow()
        .iter()
        .filter(|(_, what)| *what == "init")
        .map(|(i, _)| *i)
        .collect();
    assert!(
        inits_at_start.contains(&0) && inits_at_start.contains(&4),
        "visible items must have initialised state by the end of the mount; got {inits_at_start:?}"
    );
    assert!(
        !inits_at_start.contains(&50),
        "an off-band item must not have been created; got {inits_at_start:?}"
    );
    assert!(
        log.borrow().iter().all(|(_, what)| *what != "dispose"),
        "nothing is disposed before the band moves"
    );

    t.replace_root(constrained(list(50.0 * ITEM_EXTENT)));
    let entries = log.borrow().clone();
    let disposed: Vec<usize> = entries
        .iter()
        .filter(|(_, what)| *what == "dispose")
        .map(|(i, _)| *i)
        .collect();
    assert!(
        disposed.contains(&0) && disposed.contains(&4),
        "items that left the band must be disposed in the frame that moved it; got {disposed:?}"
    );
    let inits_after: Vec<usize> = entries
        .iter()
        .filter(|(_, what)| *what == "init")
        .map(|(i, _)| *i)
        .collect();
    assert!(
        inits_after.contains(&50) && inits_after.contains(&54),
        "items of the new band must initialise in that same frame; got {inits_after:?}"
    );
    for index in &disposed {
        assert!(
            inits_after.contains(index),
            "index {index} was disposed without ever being initialised"
        );
    }
    // Resident set discipline: no index is initialised twice without a
    // dispose in between.
    let mut live = rustc_hash::FxHashSet::default();
    for (i, what) in &entries {
        match *what {
            "init" => assert!(
                live.insert(*i),
                "index {i} initialised twice while resident"
            ),
            "dispose" => assert!(live.remove(i), "index {i} disposed while not resident"),
            _ => unreachable!(),
        }
    }
    t.replace_root(constrained(SizedBox::new(200.0, 200.0)));
    let entries = log.borrow().clone();
    for index in live {
        assert_eq!(
            entries
                .iter()
                .filter(|(i, what)| *i == index && *what == "dispose")
                .count(),
            1,
            "replacing the lazy host must dispose resident {index} exactly once"
        );
    }
    t.finish();
}

// ============================================================================
// Estimate adaptation — a wrong seed estimate must not cost a frame per band
// generation, nor trip the frame's pass bound
// ============================================================================

/// Content whose measured extents keep falling faster than the mean can
/// follow — every item past the entry point is half the height of the one
/// before — cannot settle inside the frame's lazy-band budget. That is the
/// deferral path, and it must stay a deferral: no `BUG:` panic in a debug
/// build, and the band completes over the following frames exactly as the
/// old post-paint service path would have.
pub(crate) fn lazy_list_view_builder_pathological_extents_defer_instead_of_panicking() {
    pathological_extents_defer(0);
}

/// The same list under nine pass-through `LayoutBuilder`s: the nesting and
/// the band share the frame's fixpoint, and neither the nine builder passes
/// nor the band's passes count against its bound (ADR-0308).
pub(crate) fn lazy_list_view_builder_pathological_extents_under_nested_layout_builders_defer_instead_of_panicking()
 {
    if crate::common::is_not_for_recomputation("the list makes its scroll position at each build") {
        return;
    }
    pathological_extents_defer(9);
}

fn pathological_extents_defer(nesting: usize) {
    const ITEM_COUNT: usize = 400;
    const ENTRY: usize = 25;
    const SEED: f64 = 200.0;
    let list: Rc<dyn Fn() -> flui_view::BoxedView> = Rc::new(|| {
        let height_of = |i: usize| -> f64 {
            if i < ENTRY {
                SEED
            } else {
                (SEED / 2_f64.powi((i - ENTRY) as i32 + 1)).max(0.25)
            }
        };
        // A passive viewport at a fixed offset: a scroll view would clamp
        // the entry offset to its shrinking estimate, and the band under
        // test is the sliver's alone.
        let rows = SliverList::new(
            ITEM_COUNT,
            SEED,
            Rc::new(move |i| {
                (i < ITEM_COUNT).then(|| {
                    RepaintBoundary::new()
                        .child(SizedBox::new(200.0, height_of(i)))
                        .boxed()
                })
            }),
        );
        Viewport::new(
            flui_rendering::view::ScrollPosition::fixed(ENTRY as f64 * SEED),
            (rows,),
        )
        .boxed()
    });
    let mut t = Tester::mount(
        Constrain::tight(Size::new(200.0, 600.0))
            .child(crate::layout_builder::inside_layout_builders(nesting, list)),
    );
    // Whatever the first frame managed, the following frames finish the band.
    for _ in 0..12 {
        t.pump();
    }
    // Past the entry point the remaining 375 items sum to under 200 px, so a
    // settled band reaches the list's end: every one of them is resident,
    // each a 200 px wide box shorter than the seed under the fixture's
    // 600 px one. The 25 items above the entry are never measured (they stay
    // hinted), so the total extent is deliberately not asserted here.
    let mut frame = t.frame();
    let resident_items = frame
        .render_all::<Mounted<RenderConstrainedBox>>()
        .iter()
        .filter(|item| {
            item.size
                .is_some_and(|size| size.width == 200.0 && size.height < SEED)
        })
        .count();
    assert!(
        resident_items >= ITEM_COUNT - ENTRY,
        "the band must reach the list's end over a few frames; resident items={resident_items}"
    );
    let geometry = frame
        .only::<RenderSliverList>()
        .expect("one sliver list")
        .sliver
        .expect("the sliver list is laid out");
    assert!(
        geometry.scroll_extent.is_finite() && geometry.scroll_extent > 0.0,
        "geometry must stay sane while the band settles; {geometry:?}"
    );
    t.finish();
}

/// The lazy-band pass budget is a deferral, never a panic. With the budget
/// forced to a single pass, the frame that mounts a 20× over-estimated list
/// services exactly one band generation inside its fixpoint; the widened
/// band is picked up by the frame's post-paint safety net — built, but not
/// laid out until the next frame — and that next frame completes it. The
/// default budget settles the same scene in one frame (the test above), so
/// the knob is what makes this path observable.
pub(crate) fn lazy_list_view_builder_exhausted_pass_budget_defers_the_rest_to_the_next_frame() {
    const ITEM_COUNT: usize = 1000;
    const SEED_ESTIMATE: f64 = 200.0;
    const ACTUAL: f64 = 10.0;
    let list = || {
        ListView::builder(ITEM_COUNT, SEED_ESTIMATE, |i| {
            (i < ITEM_COUNT).then(|| {
                SizedBox::new(200.0, ACTUAL)
                    .child(Text::new(format!("item{i}")))
                    .boxed()
            })
        })
        .repaint_boundaries(false)
    };
    let mut laid = lay_out(SizedBox::square(10.0), tight(200.0, 600.0));
    laid.with_build_owner_mut(|owner| owner.set_lazy_band_pass_budget_for_test(1));

    laid.pump_widget(list());
    // `try_size`: a deferred item exists in the render tree (the safety net
    // built it) but has no geometry until the next frame lays it out.
    let laid_out = |laid: &LaidOut, i: usize| -> Option<f64> {
        laid.find_text(&format!("item{i}"))
            .and_then(|id| laid.try_size(id))
            .map(|size| size.height)
    };
    assert!(
        laid_out(&laid, 0).is_some_and(|h| h > 0.0),
        "the first band generation is serviced and laid out within the budget"
    );
    let deferred = laid_out(&laid, 30);
    assert!(
        deferred.is_none_or(|h| h == 0.0),
        "an item the widened band requested past the budget must not be laid out \
         this frame (deferred, not panicked); item30 height={deferred:?}"
    );

    laid.tick();
    assert!(
        laid_out(&laid, 30).is_some_and(|h| h > 0.0),
        "the deferred generation completes on the next frame"
    );
}

// ============================================================================
// Keyed identity — insert, reorder, duplicate keys, and a GlobalKey graft
// ============================================================================

/// A keyed item whose state records which data id it was created for and
/// how many times `init_state` ran across the whole test.
#[derive(Clone, StatefulView)]
struct KeyedRow {
    id: u32,
    #[view(key)]
    key: flui_foundation::ValueKey<u32>,
    inits: Rc<std::cell::RefCell<Vec<u32>>>,
}

struct KeyedRowState {
    born_as: u32,
    log: Rc<std::cell::RefCell<Vec<u32>>>,
}

impl StatefulView for KeyedRow {
    type State = KeyedRowState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> KeyedRowState {
        KeyedRowState {
            born_as: self.id,
            log: Rc::clone(&self.inits),
        }
    }
}

impl ViewState<KeyedRow> for KeyedRowState {
    fn init_state(&mut self, _ctx: &dyn LifecycleContext) {
        // One entry per STATE created: a preserved element never adds a
        // second entry for its id, a remounted one does.
        self.log.borrow_mut().push(self.born_as);
    }
    fn build(&self, _view: &KeyedRow, _ctx: &dyn BuildContext) -> impl IntoView {
        // The paragraph carries the STATE's id (what the element was born as),
        // so a remounted element reads differently from a preserved one.
        SizedBox::new(200.0, 48.0).child(Text::new(format!("row{}", self.born_as)))
    }
}

type Data = Rc<std::cell::RefCell<Vec<u32>>>;

fn keyed_list(
    data: &Data,
    inits: &Rc<std::cell::RefCell<Vec<u32>>>,
    with_callback: bool,
) -> ListView {
    let snapshot: Vec<u32> = data.borrow().clone();
    let count = snapshot.len();
    let inits = Rc::clone(inits);
    let rows = snapshot.clone();
    let list = ListView::builder(count, 48.0, move |i| {
        rows.get(i).map(|&id| {
            KeyedRow {
                id,
                key: flui_foundation::ValueKey::new(id),
                inits: Rc::clone(&inits),
            }
            .boxed()
        })
    });
    if with_callback {
        let rows = snapshot;
        list.find_index_by_key(move |key| {
            (key as &dyn std::any::Any)
                .downcast_ref::<flui_foundation::ValueKey<u32>>()
                .and_then(|k| rows.iter().position(|id| id == k.value()))
        })
    } else {
        list
    }
}

/// The id every on-stage row's STATE was born as, in list order.
fn born_ids(t: &mut Tester, ids: &[u32]) -> Vec<u32> {
    let mut found: Vec<(f64, u32)> = Vec::new();
    for &id in ids {
        if announces(t, &format!("row{id}")) {
            found.push((t.rect(&find::text(format!("row{id}"))).y, id));
        }
    }
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    found.into_iter().map(|(_, id)| id).collect()
}

/// A keyed row whose data moves far away while the viewport jumps to its
/// new place in the same frame keeps its state: the reconcile relocates it
/// before the band eviction judges it by its NEW index. Evicting first
/// destroyed it and mounted a fresh row at the destination.
pub(crate) fn lazy_list_view_builder_keyed_row_moving_with_the_viewport_keeps_state() {
    const EXTENT: f64 = 48.0;
    let data: Data = Rc::new(std::cell::RefCell::new((0..100).collect()));
    let inits = Rc::new(std::cell::RefCell::new(Vec::new()));
    let mut t = show(keyed_list(&data, &inits, true));
    assert_eq!(born_ids(&mut t, &[0, 1, 2]), vec![0, 1, 2]);

    // Row 1 moves to index 60; the viewport jumps there in the same frame.
    {
        let mut d = data.borrow_mut();
        let row = d.remove(1);
        d.insert(60, row);
    }
    t.replace_root(constrained(keyed_list(&data, &inits, true).controller(
        ScrollController::with_initial_scroll_offset(58.0 * EXTENT),
    )));
    let top = t.rect(&find::text("row1")).y;
    assert!(
        (0.0..200.0).contains(&top),
        "row 1 is on screen at its new index; top={top}"
    );
    // Its state is the one it was born with: the element moved, it was not
    // remounted — a remount would read `row1` too (the id is the data), so
    // the evidence is the state log: exactly one state ever created for id 1.
    let states_for_1 = inits.borrow().iter().filter(|&&id| id == 1).count();
    assert_eq!(
        states_for_1, 1,
        "row 1's state must be created once and carried to its new index"
    );
    t.finish();
}

/// A key finder or an item builder that panics with a payload whose own drop
/// panics is contained: the payload is destroyed under containment, the
/// frame completes, and the list still lays out.
pub(crate) fn lazy_list_view_builder_callback_panics_are_contained_with_their_payloads() {
    struct DropPanics;
    impl Drop for DropPanics {
        fn drop(&mut self) {
            panic!("the callback's payload panics in its drop");
        }
    }

    let data: Data = Rc::new(std::cell::RefCell::new((0..10).collect()));
    let inits = Rc::new(std::cell::RefCell::new(Vec::new()));
    let mut t = show(keyed_list(&data, &inits, false));
    assert_eq!(born_ids(&mut t, &[0, 1, 2]), vec![0, 1, 2]);

    // Row 1 moves; resolving the residents' new indexes calls the finder.
    {
        let mut d = data.borrow_mut();
        let row = d.remove(1);
        d.insert(5, row);
    }
    let rows: Vec<u32> = data.borrow().clone();
    let inits_for_rows = Rc::clone(&inits);
    let asked = Rc::new(Cell::new(false));
    let finder_asked = Rc::clone(&asked);
    let list = ListView::builder(rows.len(), 48.0, move |i| {
        rows.get(i).map(|&id| {
            KeyedRow {
                id,
                key: flui_foundation::ValueKey::new(id),
                inits: Rc::clone(&inits_for_rows),
            }
            .boxed()
        })
    })
    .find_index_by_key(move |_| {
        finder_asked.set(true);
        std::panic::panic_any(DropPanics)
    });
    t.replace_root(constrained(list));

    assert!(asked.get(), "the rebuild asked the key finder");
    assert!(
        announces(&mut t, "row0"),
        "the list still lays out after the contained lookup"
    );

    // An item builder that panics the same way is replaced by an error view
    // for its index; the other rows still build.
    let rows: Vec<u32> = data.borrow().clone();
    let built = Rc::new(Cell::new(false));
    let builder_ran = Rc::clone(&built);
    t.replace_root(constrained(ListView::builder(rows.len(), 48.0, move |i| {
        if i == 1 {
            builder_ran.set(true);
            std::panic::panic_any(DropPanics);
        }
        rows.get(i).map(|&id| {
            KeyedRow {
                id,
                key: flui_foundation::ValueKey::new(id),
                inits: Rc::clone(&inits),
            }
            .boxed()
        })
    })));
    assert!(built.get(), "the rebuild built the panicking index");
    assert!(
        announces(&mut t, "row0"),
        "the list still lays out after the contained build"
    );
    t.finish();
}

// ============================================================================
// Pinned rows — laid out and announced while scrolled away
// ============================================================================

/// A row that pins itself on mount and parks the lease where the test can
/// drop it.
#[derive(Clone, StatefulView)]
struct PinnedRow {
    lease: Rc<RefCell<Option<flui_view::KeepAliveLease>>>,
    disposed: Rc<Cell<bool>>,
}

struct PinnedRowState {
    lease: Rc<RefCell<Option<flui_view::KeepAliveLease>>>,
    disposed: Rc<Cell<bool>>,
}

impl StatefulView for PinnedRow {
    type State = PinnedRowState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> PinnedRowState {
        PinnedRowState {
            lease: Rc::clone(&self.lease),
            disposed: Rc::clone(&self.disposed),
        }
    }
}

impl ViewState<PinnedRow> for PinnedRowState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        *self.lease.borrow_mut() = Some(ctx.keep_alive_handle().pin());
    }
    fn build(&self, _view: &PinnedRow, _ctx: &dyn BuildContext) -> impl IntoView {
        Semantics::new()
            .container(true)
            .label("pinned")
            .child(SizedBox::new(200.0, 48.0))
    }
    fn dispose(&mut self) {
        self.disposed.set(true);
    }
}

/// A pinned row scrolled far out of the band keeps its state and its place in
/// the accessibility tree; releasing the pin evicts it on the next frame,
/// with no scroll to prompt a relayout.
pub(crate) fn a_pinned_row_stays_announced_until_its_pin_is_released() {
    use flui_widgets::{ScrollController, ScrollView};

    let lease = Rc::new(RefCell::new(None));
    let disposed = Rc::new(Cell::new(false));
    let row = {
        let (lease, disposed) = (Rc::clone(&lease), Rc::clone(&disposed));
        Rc::new(move |i: usize| {
            (i < 500).then(|| {
                if i == 0 {
                    PinnedRow {
                        lease: Rc::clone(&lease),
                        disposed: Rc::clone(&disposed),
                    }
                    .boxed()
                } else {
                    SizedBox::new(200.0, 48.0).boxed()
                }
            })
        })
    };
    let scroll = ScrollController::new();
    let list = ListView::builder(500, 48.0, move |i| row(i)).controller(scroll.clone());
    let mut t = show(list);
    t.pump();
    t.pump();
    assert!(lease.borrow().is_some(), "precondition: row 0 took its pin");

    scroll.jump_to(10_000.0).expect("no build is running");
    for _ in 0..3 {
        t.pump();
    }
    assert!(!disposed.get(), "the band eviction keeps a pinned row");
    assert!(
        announces(&mut t, "pinned"),
        "a pinned row stays in the accessibility tree while scrolled away"
    );

    drop(lease.borrow_mut().take());
    for _ in 0..3 {
        t.pump();
    }
    assert!(
        disposed.get(),
        "a released pin lets the next band eviction drop the row"
    );
    assert!(
        !announces(&mut t, "pinned"),
        "the released row leaves the tree"
    );
    t.finish();
}

/// Where a scroll view stands as an item, for
/// [`a_scroll_view_is_an_item_of_each_scrolling_host`].
#[derive(Clone, Copy, Debug)]
enum ItemHost {
    /// `ListView::builder`, whose rows are measured.
    MeasuredList,
    /// The same with no repaint boundary around each row.
    MeasuredListWithoutBoundaries,
    /// `ListView::new`, whose rows are all one extent.
    FixedExtentList,
    /// `ListView::varied_extent`, whose rows are the extents its delegate states.
    VariedExtentList,
    /// `GridView::builder`, one tile to a run.
    Grid,
    /// A `Column` in a scroll view, whose children are measured with no list around them.
    ScrolledColumn,
}

impl ItemHost {
    const ALL: [Self; 6] = [
        Self::MeasuredList,
        Self::MeasuredListWithoutBoundaries,
        Self::FixedExtentList,
        Self::VariedExtentList,
        Self::Grid,
        Self::ScrolledColumn,
    ];

    /// Whether the host leaves an item's extent along `axis` to the item.
    fn measures(self) -> bool {
        matches!(
            self,
            Self::MeasuredList | Self::MeasuredListWithoutBoundaries | Self::ScrolledColumn
        )
    }

    /// This host scrolling along `axis` over the two items `item` builds, each 60 along it where
    /// the host states the extent.
    fn over(self, axis: Axis, item: impl Fn(usize) -> BoxedView + 'static) -> BoxedView {
        const ITEMS: usize = 2;
        let build = move |index: usize| (index < ITEMS).then(|| item(index));
        let all = |build: &dyn Fn(usize) -> Option<BoxedView>| -> Vec<BoxedView> {
            (0..ITEMS).filter_map(build).collect()
        };
        match self {
            Self::MeasuredList => ListView::builder(ITEMS, 60.0, build)
                .scroll_direction(axis)
                .boxed(),
            Self::MeasuredListWithoutBoundaries => ListView::builder(ITEMS, 60.0, build)
                .repaint_boundaries(false)
                .scroll_direction(axis)
                .boxed(),
            Self::FixedExtentList => ListView::new(60.0, all(&build))
                .scroll_direction(axis)
                .boxed(),
            Self::VariedExtentList => ListView::varied_extent(ITEMS, SixtyEach, build)
                .scroll_direction(axis)
                .boxed(),
            Self::Grid => GridView::builder(
                SliverGridDelegateWithFixedCrossAxisCount::new(1).with_main_axis_extent(60.0),
                ITEMS,
                build,
            )
            .scroll_direction(axis)
            .boxed(),
            Self::ScrolledColumn => {
                let line = match axis {
                    Axis::Vertical => Column::new(all(&build)).boxed(),
                    Axis::Horizontal => Row::new(all(&build)).boxed(),
                };
                SingleChildScrollView::new()
                    .scroll_direction(axis)
                    .child(line)
                    .boxed()
            }
        }
    }
}

/// An extent of 60 for every item.
#[derive(Debug)]
struct SixtyEach;

impl ItemExtentDelegate for SixtyEach {
    fn extent(&self, _index: usize, _dimensions: &ItemExtentDimensions) -> f64 {
        60.0
    }

    fn should_relayout(&self, _old: &dyn ItemExtentDelegate) -> bool {
        false
    }
}

/// A scroll view with no size of its own around it is an item of every scrolling host, along
/// the host's axis or across it: its cards are laid out at their size, painted and published to
/// semantics, and what does not fit is there to scroll. A host that measures its items finds the
/// scroll view as large as its cards.
pub(crate) fn a_scroll_view_is_an_item_of_each_scrolling_host() {
    for host in ItemHost::ALL {
        for (host_axis, item_axis) in [
            (Axis::Vertical, Axis::Horizontal),
            (Axis::Vertical, Axis::Vertical),
            (Axis::Horizontal, Axis::Vertical),
            (Axis::Horizontal, Axis::Horizontal),
        ] {
            let case = format!("{host:?} along {host_axis:?}, items along {item_axis:?}");
            let controllers = [ScrollController::new(), ScrollController::new()];
            let of_item = controllers.clone();
            // Three cards of 90 along the item's own axis and 40 across it.
            let mut t = show(host.over(host_axis, move |item| {
                let size = match item_axis {
                    Axis::Horizontal => Size::new(90.0, 40.0),
                    Axis::Vertical => Size::new(40.0, 90.0),
                };
                let cards: Vec<BoxedView> = (0..3)
                    .map(|card| {
                        SizedBox::new(size.width, size.height)
                            .child(Text::new(format!("{item}.{card}")))
                            .boxed()
                    })
                    .collect();
                let line = match item_axis {
                    Axis::Horizontal => Row::new(cards).boxed(),
                    Axis::Vertical => Column::new(cards).boxed(),
                };
                SingleChildScrollView::new()
                    .controller(of_item[item].clone())
                    .scroll_direction(item_axis)
                    .child(line)
                    .boxed()
            }));
            t.pump();

            let drawn: Vec<String> = t
                .frame()
                .draw_list()
                .texts()
                .into_iter()
                .map(str::to_owned)
                .collect();
            assert!(
                drawn.iter().any(|text| text == "0.0"),
                "{case}: the first card is painted, of {drawn:?}"
            );
            assert!(
                announces(&mut t, "0.0"),
                "{case}: the first card is published to semantics"
            );

            // What the item's own axis leaves it: the window across the host, the stated extent
            // or the cards' own along it.
            let along = match (host_axis == item_axis, host.measures()) {
                (false, _) => 200.0,
                (true, false) => 60.0,
                (true, true) => 270.0,
            };
            assert_eq!(
                (
                    controllers[0].viewport_dimension_pixels(),
                    controllers[0].max_scroll_extent(),
                ),
                (along, 270.0 - along),
                "{case}: the item's extent along its own axis, and what is left to scroll"
            );

            if host_axis != item_axis {
                // Both items hold the same cards, so their first cards stand one item apart.
                let [first, second] = ["0.0", "1.0"].map(|card| t.rect(&find::text(card)));
                let apart = match host_axis {
                    Axis::Vertical => second.y - first.y,
                    Axis::Horizontal => second.x - first.x,
                };
                assert_eq!(
                    apart,
                    if host.measures() { 40.0 } else { 60.0 },
                    "{case}: the item's extent across its own axis"
                );
            }
            t.finish();
        }
    }
}

/// A `ListView` refuses an extent it can't lay out where it's created, so the
/// panic names the caller's line, not a later frame.
pub(crate) fn a_list_view_refuses_an_unusable_extent_where_it_is_created() {
    fn refusal(make: impl FnOnce()) -> Option<String> {
        let payload = flui_foundation::panic::catch(make).err()?;
        payload
            .payload()
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| {
                payload
                    .payload()
                    .downcast_ref::<&str>()
                    .map(|s| (*s).to_owned())
            })
    }
    for extent in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let fixed = refusal(|| drop(ListView::new(extent, Vec::<BoxedView>::new())));
        assert!(
            fixed
                .as_deref()
                .is_some_and(|m| m.starts_with("item_extent must be finite and positive")),
            "ListView::new({extent}): {fixed:?}"
        );
        let lazy = refusal(|| drop(ListView::builder(3, extent, |_| None)));
        assert!(
            lazy.as_deref()
                .is_some_and(|m| m.starts_with("item_extent_estimate must be finite and positive")),
            "ListView::builder(_, {extent}, _): {lazy:?}"
        );
    }
    assert_eq!(
        refusal(|| drop(ListView::new(1.0, Vec::<BoxedView>::new()))),
        None
    );
    assert_eq!(refusal(|| drop(ListView::builder(3, 1.0, |_| None))), None);
}
