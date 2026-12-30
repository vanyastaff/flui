//! A lazy object's demand (ADR-0453 §1, §2 and §4): what a key and a region are, what a layout
//! pass states, what reaches the host and when, which hosts the pipeline names, and how a
//! child's position reads back from its parent data.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::geometry::Size;
use flui_foundation::inspect::{Fields, Inspect};
use flui_foundation::{Leaf, RenderId, Variable};
use flui_objects::RenderStack;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::BoxLayoutContext;
use flui_rendering::error::RenderError;
use flui_rendering::layout::Mounted;
use flui_rendering::lazy::{
    AxisRuns, CellIndex, CellParentData, CellRegion, IndexBand, KeyRegion, LazyDemand, LazyKey,
    LazyParentData, LazySlot, MAX_ABSENT_KEYS, lazy_slot_of,
};
use flui_rendering::parent_data::{BoxParentData, SliverMultiBoxAdaptorParentData, SliverSlot};
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::storage::RenderEntry;
use flui_rendering::testing::unwind::{Trigger, panics_once_under, unwinds_under};
use flui_rendering::traits::RenderBox;
use flui_rendering::{ChildLayout, RenderResult, RenderUpdateImpact, TextContextHandle};

use crate::common::fresh_layout_pipeline;

const fn cell(row: usize, column: usize) -> CellIndex {
    CellIndex { row, column }
}

/// How a layout ends, after its pass has named its keys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Then {
    #[default]
    Retains,
    ReturnsEarly,
    /// The child's layout unwinds while the pass is open.
    ChildUnwinds,
}

/// What the next layout of an [`Asker`] states.
#[derive(Debug)]
struct Statement<K: LazyKey> {
    wants: Vec<K>,
    region: K::Region,
    then: Then,
}

/// What an [`Asker`] states next, and what each key it wanted was answered.
type Script<K> = (Statement<K>, Vec<ChildLayout>);

/// A box that states one demand in each layout, as its script says.
#[derive(Debug)]
struct Asker<K: LazyKey> {
    demand: LazyDemand<K>,
    script: Rc<RefCell<Script<K>>>,
}

impl<K: LazyKey> Inspect for Asker<K> {
    fn kind(&self) -> &'static str {
        "Asker"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl<K: LazyKey> RenderBox for Asker<K> {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> RenderResult<Size> {
        let mut script = self.script.borrow_mut();
        let (statement, answers) = &mut *script;
        answers.clear();
        let mut pass = ctx.demand_pass(&mut self.demand);
        for &key in &statement.wants {
            answers.push(pass.want(key));
        }
        match statement.then {
            Then::Retains => ctx.retain(pass, statement.region),
            Then::ReturnsEarly => {
                return Err(RenderError::contract_violation(
                    "Asker",
                    "a pass that ends early",
                ));
            }
            Then::ChildUnwinds => {
                let constraints = ctx.constraints().loosen();
                ctx.layout_child(0, constraints)?;
                ctx.retain(pass, statement.region);
            }
        }
        Ok(ctx.constraints().biggest())
    }
}

/// An [`Asker`] as the root of a pipeline.
struct Host<K: LazyKey> {
    owner: PipelineOwner,
    id: RenderId,
    script: Rc<RefCell<Script<K>>>,
}

impl<K: LazyKey> Host<K> {
    fn new() -> Self {
        let mut owner = fresh_layout_pipeline();
        let script = Rc::new(RefCell::new((
            Statement {
                wants: Vec::new(),
                region: K::Region::default(),
                then: Then::Retains,
            },
            Vec::new(),
        )));
        let id = owner.set_root_render_object(Box::new(Asker {
            demand: LazyDemand::new(),
            script: Rc::clone(&script),
        }));
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, 100.0))));
        Self { owner, id, script }
    }

    /// Lays the host out once, stating `wants` and `region`, and answers what each key was told.
    fn pass(&mut self, wants: impl IntoIterator<Item = K>, region: K::Region) -> Vec<ChildLayout> {
        self.pass_then(wants, region, Then::Retains)
    }

    fn pass_then(
        &mut self,
        wants: impl IntoIterator<Item = K>,
        region: K::Region,
        then: Then,
    ) -> Vec<ChildLayout> {
        self.script.borrow_mut().0 = Statement {
            wants: wants.into_iter().collect(),
            region,
            then,
        };
        self.owner.mark_needs_layout(self.id);
        // A pass that does not finish fails the layout; what the demand holds then is the test's.
        let trigger = Trigger::Event {
            target: "flui_rendering::pipeline::owner::subtree_arena",
            level: tracing::Level::ERROR,
        };
        let laid_out = panics_once_under(trigger, || self.owner.layout_pass().run_layout());
        assert_eq!(laid_out.is_ok(), then == Then::Retains, "{laid_out:?}");
        std::mem::take(&mut self.script.borrow_mut().1)
    }

    fn demand<R>(&mut self, read: impl FnOnce(&mut LazyDemand<K>) -> R) -> R {
        let mut answer = None;
        let _none = self
            .owner
            .update_render_object::<Asker<K>>(self.id, |object| {
                answer = Some(read(&mut object.demand));
                RenderUpdateImpact::NONE
            })
            .expect("the host is live");
        answer.expect("the update ran")
    }

    fn take(&mut self) -> Option<(K::Region, Vec<K>)> {
        self.demand(|demand| {
            let mut wanted = Vec::new();
            demand.take(&mut wanted).map(|region| (region, wanted))
        })
    }

    fn pending(&self) -> Vec<RenderId> {
        let mut hosts = Vec::new();
        self.owner.copy_pending_lazy_hosts(&mut hosts);
        hosts
    }
}

#[test]
fn an_index_band_holds_its_run_and_its_kept_index() {
    let last = usize::MAX;
    for (band, held, left_out) in [
        (IndexBand::new(3..6), vec![3, 5], vec![2, 6, 0, last]),
        (
            IndexBand::new(3..6).keeping(Some(1)),
            vec![1, 3, 5],
            vec![0, 2, 6],
        ),
        (
            IndexBand::new(4..4).keeping(Some(1)),
            vec![1],
            vec![3, 4, 5],
        ),
        (IndexBand::new(4..4), vec![], vec![0, 3, 4, 5, last]),
        (IndexBand::default(), vec![], vec![0, 1, last]),
        (IndexBand::new(0..last), vec![0, last - 1], vec![last]),
        (
            IndexBand::new(0..0).keeping(Some(last)),
            vec![last],
            vec![last - 1, 0],
        ),
    ] {
        for key in held {
            assert!(band.contains(key), "{band:?} holds {key}");
        }
        for key in left_out {
            assert!(!band.contains(key), "{band:?} leaves {key} out");
        }
    }
}

#[test]
fn a_cell_region_holds_the_product_of_its_runs() {
    let last = usize::MAX;
    let table = CellRegion::new(
        AxisRuns::new(10..12).leading(0..1).trailing(99..100),
        AxisRuns::new(5..7).leading(0..2),
    );
    let rows = [0, 10, 11, 99];
    let columns = [0, 1, 5, 6];
    for row in [0, 1, 9, 10, 11, 12, 98, 99, 100, last] {
        for column in [0, 1, 2, 4, 5, 6, 7, last] {
            assert_eq!(
                table.contains(cell(row, column)),
                rows.contains(&row) && columns.contains(&column),
                "({row}, {column})"
            );
        }
    }
    let empty = CellRegion::new(AxisRuns::new(3..3), AxisRuns::new(0..last));
    assert!(!empty.contains(cell(3, 0)));
    assert!(!CellRegion::default().contains(cell(0, 0)));
    let whole = CellRegion::new(AxisRuns::new(0..last), AxisRuns::new(0..last));
    assert!(whole.contains(cell(last - 1, last - 1)) && !whole.contains(cell(last, 0)));
}

#[test]
fn a_region_says_which_keys_it_shows() {
    let band = IndexBand::new(5..20).showing(8..12).keeping(Some(2));
    let shown: Vec<_> = (0..25).filter(|&key| band.shows(key)).collect();
    assert_eq!(shown, [2, 8, 9, 10, 11], "the shown run and the kept index");
    // A shown run wider than the band shows no key the band leaves out.
    let clipped = IndexBand::new(5..7).showing(0..100);
    assert_eq!(
        (0..100)
            .filter(|&key| clipped.shows(key))
            .collect::<Vec<_>>(),
        [5, 6]
    );

    let untold = IndexBand::new(5..8);
    assert!(
        (0..10).all(|key| untold.shows(key) == untold.contains(key)),
        "a band told no shown part shows every key it contains"
    );

    let table = CellRegion::new(
        AxisRuns::new(10..20).leading(0..1).showing(12..14),
        AxisRuns::new(10..20).trailing(40..41).showing(15..16),
    );
    for (key, shown) in [
        (cell(12, 15), true),
        (cell(13, 15), true),
        (cell(14, 15), false),
        (cell(12, 16), false),
        (cell(0, 15), true),
        (cell(0, 16), false),
        (cell(12, 40), true),
        (cell(0, 40), true),
        (cell(11, 40), false),
    ] {
        assert!(table.contains(key), "{key:?} is in the region");
        assert_eq!(table.shows(key), shown, "{key:?}");
    }
}

#[test]
fn cell_indices_order_by_row_then_column() {
    let mut cells = [cell(1, 0), cell(0, 9), cell(1, 2), cell(0, 3)];
    cells.sort_unstable();
    assert_eq!(cells, [cell(0, 3), cell(0, 9), cell(1, 0), cell(1, 2)]);
}

#[test]
fn lazy_slots_order_by_index_or_by_row_then_column() {
    let mut slots = [
        LazySlot::Index(SliverSlot::identity(9)),
        LazySlot::Index(SliverSlot::unindexed(2)),
        LazySlot::Index(SliverSlot::unindexed(4).with_semantic(Some(0))),
    ];
    slots.sort_unstable();
    assert_eq!(
        slots.map(<usize as LazyKey>::of_slot),
        [Some(2), Some(4), Some(9)]
    );
    let mut cells = [cell(2, 0), cell(0, 5), cell(0, 1)].map(LazySlot::Cell);
    cells.sort_unstable();
    assert_eq!(
        cells,
        [cell(0, 1), cell(0, 5), cell(2, 0)].map(LazySlot::Cell)
    );
    assert_eq!(<usize as LazyKey>::of_slot(cells[0]), None);
    assert_eq!(<CellIndex as LazyKey>::of_slot(slots[0]), None);
}

#[test]
fn retain_drops_the_wanted_keys_its_region_does_not_hold() {
    let mut host = Host::<usize>::new();
    let region = IndexBand::new(5..8).keeping(Some(1));
    host.pass([9, 6, 1, 4, 5], region);
    assert_eq!(host.take(), Some((region, vec![1, 5, 6])));
}

#[test]
fn a_demand_is_taken_once_and_in_ascending_order() {
    let mut host = Host::<CellIndex>::new();
    let region = CellRegion::new(AxisRuns::new(0..9), AxisRuns::new(0..9));
    assert_eq!(
        host.demand(|demand| demand.region()),
        None,
        "no pass committed"
    );
    assert_eq!(host.take(), None);
    host.pass([cell(2, 1), cell(0, 3), cell(2, 1), cell(1, 0)], region);
    assert_eq!(host.demand(|demand| demand.region()), Some(region));
    assert_eq!(
        host.take(),
        Some((region, vec![cell(0, 3), cell(1, 0), cell(2, 1)]))
    );
    assert_eq!(host.take(), None, "nothing committed since");
    assert_eq!(
        host.demand(|demand| demand.region()),
        Some(region),
        "the region stays"
    );
}

#[test]
fn a_pass_dropped_without_retain_leaves_the_last_demand() {
    let region = IndexBand::new(0..4);
    for then in [Then::ReturnsEarly, Then::ChildUnwinds] {
        let mut host = Host::<usize>::new();
        host.owner
            .insert_child_render_object::<BoxProtocol>(host.id, Box::new(Unwinds))
            .expect("the host is live");
        host.pass([0, 1], region);
        assert_eq!(host.pending(), [host.id]);
        host.owner.settle_lazy_host(host.id);

        host.pass_then([7, 8], IndexBand::new(7..9), then);
        assert_eq!(host.pending(), [], "{then:?} names no host");
        assert_eq!(host.take(), Some((region, vec![0, 1])), "{then:?}");

        // What the dropped pass named is not in the next one, whose region would hold it.
        let wider = IndexBand::new(0..9);
        host.pass([3], wider);
        assert_eq!(host.take(), Some((wider, vec![3])), "{then:?}");
    }
}

/// A child whose layout panics. The walk contains that, and reports it from inside its parent's
/// layout, where a subscriber that panics unwinds the parent.
#[derive(Debug)]
struct Unwinds;

impl Inspect for Unwinds {
    fn kind(&self) -> &'static str {
        "Unwinds"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl RenderBox for Unwinds {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        _: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        panic!("a child layout that unwinds")
    }
}

#[test]
fn the_later_of_two_passes_is_the_demand() {
    let mut host = Host::<usize>::new();
    host.pass([0, 1, 2], IndexBand::new(0..3));
    host.pass([11], IndexBand::new(10..12));
    assert_eq!(host.take(), Some((IndexBand::new(10..12), vec![11])));
    assert_eq!(host.take(), None);
}

#[test]
fn a_committed_pass_names_its_host_once() {
    let mut host = Host::<usize>::new();
    let region = IndexBand::new(0..3);
    assert_eq!(host.pending(), []);
    host.pass([0], region);
    host.pass([0], region);
    assert_eq!(host.pending(), [host.id], "two passes before one read");
    assert!(host.owner.is_pending_lazy_host(host.id));

    host.owner.settle_lazy_host(host.id);
    assert_eq!(host.pending(), []);
    host.pass([], region);
    assert_eq!(
        host.pending(),
        [host.id],
        "a pass whose region equals the last"
    );
}

/// A stack over an [`Asker`] and a child whose failure the walk reports.
fn a_stack_of_an_asker_and_a_failing_child() -> (PipelineOwner, RenderId, RenderId) {
    let mut owner = fresh_layout_pipeline();
    let root = owner.set_root_render_object(Box::new(Mounted::new(RenderStack::new())));
    let region = IndexBand::new(0..3);
    let asker = owner
        .insert_child_render_object::<BoxProtocol>(
            root,
            Box::new(Asker::<usize> {
                demand: LazyDemand::new(),
                script: Rc::new(RefCell::new((
                    Statement {
                        wants: vec![1],
                        region,
                        then: Then::Retains,
                    },
                    Vec::new(),
                ))),
            }),
        )
        .expect("the root is live");
    owner
        .insert_child_render_object::<BoxProtocol>(root, Box::new(Unwinds))
        .expect("the root is live");
    (owner, root, asker)
}

#[test]
fn a_walk_that_unwinds_keeps_the_hosts_it_recorded() {
    let (mut owner, root, asker) = a_stack_of_an_asker_and_a_failing_child();
    unwinds_under(
        Trigger::Event {
            target: "flui_rendering::pipeline::owner::subtree_arena",
            level: tracing::Level::DEBUG,
        },
        || {
            owner
                .layout_pass()
                .layout_dirty_root(root, BoxConstraints::tight(Size::new(100.0, 100.0)))
        },
    );
    assert!(owner.is_pending_lazy_host(asker));
}

#[test]
fn a_removed_node_leaves_the_set_of_hosts() {
    let (mut owner, root, asker) = a_stack_of_an_asker_and_a_failing_child();
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, 100.0))));
    owner
        .layout_pass()
        .run_layout()
        .expect("the stack lays out");
    assert!(owner.is_pending_lazy_host(asker));
    // Under its parent's removal too, where it is one node of many.
    assert!(owner.remove_render_object(root) > 1);
    assert!(!owner.is_pending_lazy_host(asker));
    let mut hosts = vec![root];
    owner.copy_pending_lazy_hosts(&mut hosts);
    assert_eq!(hosts, []);
}

#[test]
fn an_unwired_pass_commits_nothing() {
    let answers = Rc::new(RefCell::new((
        Statement {
            wants: vec![0, 1],
            region: IndexBand::new(0..2),
            then: Then::Retains,
        },
        Vec::new(),
    )));
    let seen = Rc::new(RefCell::new(Vec::new()));
    let mut entry = RenderEntry::<BoxProtocol>::new(Box::new(Reported {
        asker: Asker {
            demand: LazyDemand::new(),
            script: Rc::clone(&answers),
        },
        region: Rc::clone(&seen),
    }));
    let text = TextContextHandle::standalone();
    entry
        .layout_leaf_only(
            BoxConstraints::tight(Size::new(1.0, 1.0)),
            text.source(),
            false,
        )
        .expect("the box lays out");
    assert_eq!(answers.borrow().1, [ChildLayout::Unwired; 2]);
    assert_eq!(*seen.borrow(), [None], "the demand holds no region");
}

/// An [`Asker`] that hands out the region its demand holds after a layout.
#[derive(Debug)]
struct Reported {
    asker: Asker<usize>,
    region: Rc<RefCell<Vec<Option<IndexBand>>>>,
}

impl Inspect for Reported {
    fn kind(&self) -> &'static str {
        "Reported"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl RenderBox for Reported {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> RenderResult<Size> {
        let laid_out = self.asker.perform_layout(ctx);
        self.region.borrow_mut().push(self.asker.demand.region());
        laid_out
    }
}

#[test]
fn a_box_layout_states_a_demand() {
    // A box with no child is laid out through the walk's leaf context, one with a child through
    // the driver's.
    let mut host = Host::<CellIndex>::new();
    let region = CellRegion::new(AxisRuns::new(0..2), AxisRuns::new(0..2));
    assert_eq!(host.pass([cell(1, 1)], region), [ChildLayout::Scheduled]);
    assert_eq!(host.take(), Some((region, vec![cell(1, 1)])));
    assert_eq!(host.pending(), [host.id]);

    host.owner.settle_lazy_host(host.id);
    host.owner
        .insert_child_render_object::<BoxProtocol>(
            host.id,
            Box::new(Mounted::new(RenderStack::new())),
        )
        .expect("the host is live");
    assert_eq!(host.pass([cell(0, 1)], region), [ChildLayout::Scheduled]);
    assert_eq!(host.take(), Some((region, vec![cell(0, 1)])));
    assert_eq!(host.pending(), [host.id]);
}

#[test]
fn a_pass_names_every_key_its_window_lacks() {
    let mut host = Host::<usize>::new();
    let region = IndexBand::new(0..1_500);
    let answers = host.pass(0..1_500, region);
    assert_eq!(answers, vec![ChildLayout::Scheduled; 1_500]);
    assert_eq!(host.take(), Some((region, (0..1_500).collect())));
}

#[test]
fn a_pass_past_the_bound_records_no_more_and_answers_as_before() {
    let mut host = Host::<usize>::new();
    let region = IndexBand::new(0..usize::MAX);
    let answers = host.pass(0..MAX_ABSENT_KEYS + 2, region);
    assert!(
        answers
            .iter()
            .all(|&answer| answer == ChildLayout::Scheduled)
    );
    let (_, wanted) = host.take().expect("the pass committed");
    assert_eq!(wanted.len(), MAX_ABSENT_KEYS);
    assert_eq!(wanted.last(), Some(&(MAX_ABSENT_KEYS - 1)));
}

#[test]
fn a_declined_key_answers_no_child_and_is_not_wanted_again() {
    use ChildLayout::{NoChild, Scheduled};

    let region = IndexBand::new(0..100);
    let declined = [2, 3, 7, 40];
    for order in [
        (0..10).chain(38..42).collect::<Vec<_>>(),
        vec![40, 1, 7, 7, 2, 90, 3, 0],
        vec![90, 40],
        vec![41, 40, 3, 2],
    ] {
        let mut host = Host::<usize>::new();
        host.pass(0..50, region);
        host.take().expect("the pass committed");
        assert!(host.demand(|demand| demand.decline(&declined)));
        assert!(
            !host.demand(|demand| demand.decline(&declined)),
            "keys it holds are nothing new"
        );

        let answers = host.pass(order.iter().copied(), region);
        let expected: Vec<_> = order
            .iter()
            .map(|key| {
                if declined.contains(key) {
                    NoChild
                } else {
                    Scheduled
                }
            })
            .collect();
        assert_eq!(answers, expected, "{order:?}");
        let mut owed: Vec<_> = order
            .into_iter()
            .filter(|key| !declined.contains(key))
            .collect();
        owed.sort_unstable();
        assert_eq!(host.take(), Some((region, owed)));
    }
}

#[test]
fn a_declined_key_its_next_region_does_not_hold_is_forgotten() {
    use ChildLayout::{NoChild, Scheduled};

    let mut host = Host::<usize>::new();
    host.pass(0..6, IndexBand::new(0..6));
    assert!(host.demand(|demand| demand.decline(&[1, 4])));
    assert!(
        !host.demand(|demand| demand.decline(&[6, 99])),
        "a key the region does not hold is left out"
    );
    assert_eq!(
        host.pass([1, 4], IndexBand::new(0..6)),
        [NoChild, NoChild],
        "the same region"
    );

    host.pass([], IndexBand::new(3..9));
    assert_eq!(
        host.pass([1, 4], IndexBand::new(0..9)),
        [Scheduled, NoChild],
        "1 scrolled out and is asked again; 4 stayed"
    );
}

#[test]
fn keys_declined_out_of_order_are_all_held() {
    use ChildLayout::{NoChild, Scheduled};

    let mut host = Host::<usize>::new();
    let region = IndexBand::new(0..50);
    host.pass(0..50, region);
    for keys in [[40, 41], [2, 40], [7, 20]] {
        assert!(
            host.demand(|demand| demand.decline(&keys)),
            "{keys:?} has a key it does not hold"
        );
    }
    assert!(!host.demand(|demand| demand.decline(&[2, 7, 20, 40, 41])));
    assert_eq!(
        host.pass([41, 2, 3, 20, 7, 40], region),
        [NoChild, NoChild, Scheduled, NoChild, NoChild, NoChild]
    );
}

#[test]
fn forgetting_the_declined_keys_makes_them_wanted_again() {
    let mut host = Host::<usize>::new();
    let region = IndexBand::new(0..3);
    host.pass(0..3, region);
    assert!(!host.demand(LazyDemand::forget_declined), "it holds none");
    host.demand(|demand| demand.decline(&[0, 2]));
    assert!(host.demand(LazyDemand::forget_declined));
    assert_eq!(host.pass(0..3, region), [ChildLayout::Scheduled; 3]);
    assert_eq!(host.take(), Some((region, vec![0, 1, 2])));
}

#[test]
fn the_declined_keys_stop_at_the_bound() {
    let mut host = Host::<usize>::new();
    let region = IndexBand::new(0..usize::MAX);
    host.pass([], region);
    let bound: Vec<_> = (0..MAX_ABSENT_KEYS).collect();
    assert!(host.demand(|demand| demand.decline(&bound)));
    assert!(
        !host.demand(|demand| demand.decline(&[MAX_ABSENT_KEYS])),
        "a key it could not hold changes nothing"
    );
    assert_eq!(
        host.pass([MAX_ABSENT_KEYS - 1, MAX_ABSENT_KEYS], region),
        [ChildLayout::NoChild, ChildLayout::Scheduled],
        "the key past the bound is asked for in every pass"
    );
}

#[test]
fn restored_keys_are_taken_again() {
    let mut host = Host::<usize>::new();
    let region = IndexBand::new(0..9);
    let mut nothing = Vec::new();
    host.demand(|demand| demand.restore(&mut nothing));
    assert_eq!(
        host.take(),
        None,
        "a demand no pass stated has nothing to give back"
    );

    host.pass(0..5, region);
    host.take().expect("the pass committed");
    let mut unbuilt = vec![3, 4];
    host.demand(|demand| demand.restore(&mut unbuilt));
    assert!(unbuilt.is_empty(), "the buffer comes back empty");
    assert_eq!(host.take(), Some((region, vec![3, 4])));
    assert_eq!(host.take(), None);

    host.demand(|demand| demand.restore(&mut unbuilt));
    assert_eq!(
        host.take(),
        Some((region, vec![])),
        "the region answers with no key too"
    );
}

#[test]
fn a_pass_committed_after_a_take_stands_over_a_restore() {
    let mut host = Host::<usize>::new();
    host.pass(0..5, IndexBand::new(0..5));
    host.take().expect("the pass committed");
    let later = IndexBand::new(20..22);
    host.pass([20], later);
    let mut unbuilt = vec![3, 4];
    host.demand(|demand| demand.restore(&mut unbuilt));
    assert!(unbuilt.is_empty(), "cleared either way");
    assert_eq!(host.take(), Some((later, vec![20])));
}

#[test]
fn lazy_slot_of_reads_an_index_and_a_cell_from_their_parent_data() {
    let separator = SliverMultiBoxAdaptorParentData::with_semantic_index(7, None);
    assert_eq!(
        lazy_slot_of(&separator),
        Some(LazySlot::Index(SliverSlot::unindexed(7)))
    );
    assert_eq!(separator.key(), 7);
    let corner = CellParentData::new(cell(2, 5));
    assert_eq!(lazy_slot_of(&corner), Some(LazySlot::Cell(cell(2, 5))));
    assert_eq!(corner.key(), cell(2, 5));
    assert_eq!(lazy_slot_of(&BoxParentData::default()), None);
}

/// A pipeline over one node, whose parent data a test stamps.
struct Stamped {
    owner: PipelineOwner,
    id: RenderId,
}

impl Stamped {
    fn new() -> Self {
        let mut owner = fresh_layout_pipeline();
        let id = owner.set_root_render_object(Box::new(Mounted::new(RenderStack::new())));
        Self { owner, id }
    }

    fn stamp(&mut self, slot: LazySlot) {
        let _none = self
            .owner
            .update_parent_data(self.id, |data| {
                slot.stamp(data);
                RenderUpdateImpact::NONE
            })
            .expect("the node is live");
    }

    fn data<T: flui_rendering::ParentData + Clone>(&self) -> Option<T> {
        let node = self
            .owner
            .render_tree()
            .get(self.id)
            .expect("the node is live");
        node.parent_data()?.downcast_ref::<T>().cloned()
    }
}

#[test]
fn a_stamp_rewrites_a_position_in_place_and_keeps_the_layout_offset() {
    let mut node = Stamped::new();
    let _none = node
        .owner
        .update_parent_data(node.id, |data| {
            data.set(Box::new(
                SliverMultiBoxAdaptorParentData::new(1).with_layout_offset(48.0),
            ));
            RenderUpdateImpact::NONE
        })
        .expect("the node is live");
    node.stamp(LazySlot::Index(SliverSlot::unindexed(4)));
    let data = node
        .data::<SliverMultiBoxAdaptorParentData>()
        .expect("the data is of its kind");
    assert_eq!((data.index, data.semantic_index), (4, None));
    assert_eq!(
        data.layout_offset, 48.0,
        "what the parent's layout wrote stays"
    );
}

#[test]
fn a_stamp_of_the_other_kind_replaces_the_parent_data() {
    let mut node = Stamped::new();
    node.stamp(LazySlot::Index(SliverSlot::identity(3)));
    assert_eq!(
        node.data::<SliverMultiBoxAdaptorParentData>(),
        Some(SliverMultiBoxAdaptorParentData::new(3)),
        "over no data at all"
    );
    node.stamp(LazySlot::Cell(cell(1, 2)));
    assert_eq!(
        node.data::<CellParentData>(),
        Some(CellParentData::new(cell(1, 2)))
    );
    node.stamp(LazySlot::Cell(cell(4, 0)));
    assert_eq!(
        node.data::<CellParentData>(),
        Some(CellParentData::new(cell(4, 0)))
    );
    node.stamp(LazySlot::Index(SliverSlot::identity(3)));
    assert_eq!(
        node.data::<SliverMultiBoxAdaptorParentData>(),
        Some(SliverMultiBoxAdaptorParentData::new(3))
    );
}
