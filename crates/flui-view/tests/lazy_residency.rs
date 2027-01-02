//! Which children a lazy host keeps: those its region holds, and those a lease holds outside it,
//! wherever the data moves them, until the lease ends.

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_foundation::ElementId;
use flui_foundation::ValueKey;
use flui_foundation::ViewKey;
use flui_rendering::lazy::MAX_BUILT_PER_SERVICE;
use flui_view::element::{ElementKind, ItemBuilder, LazyMultiBoxRender};
use flui_view::testing::lazy_page::LazyPage;
use flui_view::testing::lazy_window::{LazyWindow, lazy_window};
use flui_view::{
    BoxedView, BuildContext, GlobalKey, IntoView, LifecycleContext, StatefulView, StatelessView,
    View, ViewExt, ViewState,
};

use crate::lazy_rows::{Adapter, Component, Leases, Row, WidthBox, datum_at, numbered, rows};

/// A sliver that commits `window` over a row for each datum of `data`, keyed by it, which finds a
/// moved row through its key.
fn keyed(window: LazyWindow, data: &[usize], leases: &Leases) -> BoxedView {
    let positions = data.to_vec();
    lazy_window(window, data.len(), rows(data, true, leases))
        .find_index_by_key(move |key: &dyn ViewKey| {
            positions
                .iter()
                .position(|&datum| ValueKey::new(datum).key_eq(key))
        })
        .boxed()
}

/// The same without keys.
fn unkeyed(window: LazyWindow, data: &[usize], leases: &Leases) -> BoxedView {
    lazy_window(window, data.len(), rows(data, false, leases)).boxed()
}

/// A list that a [`GlobalKey`] moves with its state.
#[derive(Clone)]
struct Moving {
    key: GlobalKey<MovingState>,
    list: BoxedView,
}

struct MovingState;

impl StatefulView for Moving {
    type State = MovingState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> MovingState {
        MovingState
    }
}

impl ViewState<Moving> for MovingState {
    fn build(&self, view: &Moving, _ctx: &dyn BuildContext) -> impl IntoView {
        view.list.clone()
    }
}

impl View for Moving {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        Some(&self.key)
    }
}

/// The keys the host last named as pinned outside its region.
fn pinned(page: &LazyPage) -> Vec<usize> {
    page.window(0, |window| window.pinned().to_vec())
}

/// A held row outside the region shows the data its index has now, like a row inside it.
#[test]
fn a_held_child_outside_the_region_is_updated_by_a_reconcile() {
    let leases = Leases::default();
    let list = |window, data: &[usize]| vec![unkeyed(window, data, &leases)];
    let mut page = LazyPage::new(list(LazyWindow::new(0..3), &[10, 11, 12, 13, 14, 15]));
    page.frame();
    let (_, held) = page.residents(0)[0];
    let _lease = leases.hold(10);

    page.show(list(LazyWindow::new(3..5), &[90, 91, 92, 93, 94, 95]));
    page.frame();

    assert_eq!(page.rows(0), [0, 3, 4], "the held row stays, alone");
    assert_eq!(page.residents(0)[0].1, held);
    assert_eq!(datum_at(&page, held), 90);
}

/// Two rows that take each other's index both keep their elements: neither overwrites the other.
#[test]
fn two_keyed_children_moved_onto_each_other_are_swapped() {
    let leases = Leases::default();
    let list = |data: &[usize]| vec![keyed(LazyWindow::new(0..3), data, &leases)];
    let mut page = LazyPage::new(list(&[10, 11, 12]));
    page.frame();
    let before = page.residents(0);

    page.show(list(&[11, 10, 12]));
    page.frame();

    let after = page.residents(0);
    assert_eq!(after, [(0, before[1].1), (1, before[0].1), before[2]]);
    let shown: Vec<usize> = after.iter().map(|&(_, row)| datum_at(&page, row)).collect();
    assert_eq!(shown, [11, 10, 12]);
}

/// A lease follows its row: the row stays, at the index its item has now, and leaves with the
/// lease from there.
#[test]
fn a_held_child_that_moved_is_held_at_its_new_key() {
    let leases = Leases::default();
    let list = |data: &[usize]| vec![keyed(LazyWindow::new(4..6), data, &leases)];
    let mut page = LazyPage::new(vec![keyed(
        LazyWindow::new(0..3),
        &[10, 11, 12, 13, 14, 15],
        &leases,
    )]);
    page.frame();
    let (_, held) = page.residents(0)[0];
    let lease = leases.hold(10);
    page.show(list(&[10, 11, 12, 13, 14, 15]));
    page.frame();
    assert_eq!(page.rows(0), [0, 4, 5]);

    page.show(list(&[8, 9, 10, 11, 12, 13]));
    page.frame();
    assert_eq!(page.rows(0), [2, 4, 5]);
    assert_eq!(page.residents(0)[0].1, held);
    assert_eq!(datum_at(&page, held), 10);

    drop(lease);
    page.frame();
    assert_eq!(page.rows(0), [4, 5]);
}

/// A row whose item moved out of the region follows it only while something holds it.
#[test]
fn a_keyed_child_moved_outside_the_region_stays_only_under_a_lease() {
    for holds in [true, false] {
        let leases = Leases::default();
        let list = |data: &[usize]| vec![keyed(LazyWindow::new(0..3), data, &leases)];
        let mut page = LazyPage::new(list(&[10, 11, 12, 13, 14, 15]));
        page.frame();
        let (_, moved) = page.residents(0)[1];
        let _lease = holds.then(|| leases.hold(11));

        page.show(list(&[10, 12, 13, 14, 15, 11]));
        page.frame();

        if holds {
            assert_eq!(page.rows(0), [0, 1, 2, 5]);
            assert_eq!(page.residents(0)[3].1, moved);
        } else {
            assert_eq!(page.rows(0), [0, 1, 2]);
            assert!(page.tree.get(moved).is_none(), "nothing held the row");
        }
    }
}

/// The host names a pinned row by the index it has after the data moved, not the one it was pinned
/// at.
#[test]
fn the_pinned_keys_follow_a_pinned_child_that_moved() {
    let leases = Leases::default();
    let mut page = LazyPage::new(vec![keyed(
        LazyWindow::new(0..3),
        &[10, 11, 12, 13, 14, 15],
        &leases,
    )]);
    page.frame();
    let pin = leases.pin(10);
    let list = |data: &[usize]| vec![keyed(LazyWindow::new(4..6), data, &leases)];
    page.show(list(&[10, 11, 12, 13, 14, 15]));
    page.frame();
    assert_eq!(pinned(&page), [0]);

    page.show(list(&[8, 9, 10, 11, 12, 13]));
    page.frame();
    assert_eq!(pinned(&page), [2]);

    drop(pin);
    page.frame();
    assert_eq!(pinned(&page), [0; 0]);
    assert_eq!(page.rows(0), [4, 5]);
}

/// The region's own walk lays a pinned row inside it out, so the host does not name it as well.
#[test]
fn a_pinned_child_inside_the_region_is_not_among_the_pinned_keys() {
    let leases = Leases::default();
    let data = [10, 11, 12, 13, 14, 15];
    let list = |window| vec![unkeyed(window, &data, &leases)];
    let mut page = LazyPage::new(list(LazyWindow::new(0..3).keeping(5)));
    page.frame();
    let _pins = [leases.pin(10), leases.pin(12), leases.pin(15)];
    page.frame();
    assert_eq!(pinned(&page), [0; 0], "each lies in the region");

    page.show(list(LazyWindow::new(1..4)));
    page.frame();
    assert_eq!(page.rows(0), [0, 1, 2, 3, 5]);
    assert_eq!(pinned(&page), [0, 5], "two lie outside it now");
}

/// A key the region keeps outside its run is built because the region holds it, and leaves when
/// the region holds it no more. No lease is part of it.
#[test]
fn a_kept_key_is_built_and_kept_by_the_region_alone() {
    let builder = numbered();
    let list = |window| vec![lazy_window(window, 9, Rc::clone(&builder)).boxed()];
    let mut page = LazyPage::new(list(LazyWindow::new(4..6).keeping(1)));
    page.frame();
    assert_eq!(page.rows(0), [1, 4, 5]);
    let (_, kept) = page.residents(0)[0];

    page.show(list(LazyWindow::new(5..7).keeping(1)));
    page.frame();
    assert_eq!(page.rows(0), [1, 5, 6]);
    assert_eq!(page.residents(0)[0].1, kept);

    page.show(list(LazyWindow::new(5..7)));
    page.frame();
    assert_eq!(page.rows(0), [5, 6]);
    assert!(page.tree.get(kept).is_none());
}

/// New data may replace every row at once. A service mounts no more of the new ones than its cap,
/// evicts all of the old ones, and the keys it left go to the next.
#[test]
fn data_replaced_whole_is_mounted_over_as_many_services_as_the_cap_asks() {
    const ROWS: usize = MAX_BUILT_PER_SERVICE + 500;
    let leases = Leases::default();
    let list = |first: usize| {
        let data: Vec<_> = (first..first + ROWS).collect();
        vec![keyed(LazyWindow::new(0..ROWS), &data, &leases)]
    };
    let mut page = LazyPage::new(list(0));
    page.layout();
    while page.service() {
        page.layout();
    }
    assert_eq!(page.rows(0).len(), ROWS, "premise: the window is full");

    page.show(list(ROWS));
    page.layout();
    assert!(page.service());
    assert_eq!(page.rows(0), (0..MAX_BUILT_PER_SERVICE).collect::<Vec<_>>());
    assert_eq!(
        page.wanted(0),
        Some((MAX_BUILT_PER_SERVICE..ROWS).collect::<Vec<_>>())
    );

    assert!(page.service());
    let shown: Vec<_> = page
        .residents(0)
        .iter()
        .map(|&(_, row)| datum_at(&page, row))
        .collect();
    assert_eq!(shown, (ROWS..2 * ROWS).collect::<Vec<_>>());
}

/// A row that skips its rebuild when it is given again with the same datum.
#[derive(Clone, PartialEq, StatelessView)]
struct Settled {
    datum: usize,
}

impl StatelessView for Settled {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        WidthBox { datum: self.datum }
    }
}

/// A service that brings new data evicts nothing by a region that keeps a row, since the region is
/// of the old data. It says that it has work left when a row is to leave, so that a layout follows.
#[test]
fn a_service_that_puts_an_eviction_off_asks_for_the_next_layout() {
    let list = |window| {
        let builder: ItemBuilder<usize> = Rc::new(|datum| Some(Settled { datum }.boxed()));
        vec![lazy_window(window, 9, builder).boxed()]
    };
    let wide = || LazyWindow::new(3..6).keeping(1);
    let mut page = LazyPage::new(list(wide()));
    page.frame();
    assert_eq!(page.rows(0), [1, 3, 4, 5]);

    page.show(list(wide()));
    page.layout();
    assert!(!page.service(), "no row changes and none is to leave");

    page.show(list(LazyWindow::new(3..5).keeping(1)));
    page.layout();
    assert!(page.service(), "the row at 5 is to leave");
    assert_eq!(page.rows(0), [1, 3, 4, 5], "not by this region");
    page.mark_needs_layout(0);
    page.layout();
    page.service();
    assert_eq!(page.rows(0), [1, 3, 4]);
}

/// A row put in above moves the rows under it past the region of a layout that had not measured
/// it, though the viewport still shows them. They stay while a service builds what the region
/// lacks, and the first that builds nothing judges them.
#[test]
fn a_moved_row_is_judged_once_the_rows_above_it_are_built() {
    const DATA: [usize; 5] = [10, 11, 12, 13, 14];
    let leases = Leases::default();
    let mut page = LazyPage::new(vec![keyed(LazyWindow::new(0..3), &DATA, &leases)]);
    page.frame();
    let kept = page.residents(0);

    let with_two_above = [&[8, 9], &DATA[..]].concat();
    page.show(vec![keyed(LazyWindow::new(0..2), &with_two_above, &leases)]);
    page.layout();
    assert!(page.service());
    assert_eq!(page.rows(0), [0, 1, 2, 3, 4], "the reconcile took none out");

    let show = |page: &mut LazyPage, window| {
        let _impact = page.window(0, |render| render.update(&window));
        page.mark_needs_layout(0);
        page.layout();
    };
    show(&mut page, LazyWindow::new(4..7));
    assert!(page.service());
    assert_eq!(
        page.rows(0),
        [2, 3, 4, 5, 6],
        "a service that built spares the moved rows alone"
    );

    show(&mut page, LazyWindow::new(3..7));
    assert!(page.service(), "row 2 leaves");
    assert_eq!(page.rows(0), [3, 4, 5, 6]);
    assert_eq!(
        page.residents(0)[..2],
        [(3, kept[1].1), (4, kept[2].1)],
        "the others moved with their elements"
    );
}

/// A frame out of passes evicts and builds nothing, so the rows above a moved one are not laid out
/// yet. The moved one waits for the service that builds them.
#[test]
fn an_evict_only_service_leaves_a_moved_row_for_the_next_build() {
    const DATA: [usize; 3] = [10, 11, 12];
    let leases = Leases::default();
    let mut page = LazyPage::new(vec![keyed(LazyWindow::new(0..3), &DATA, &leases)]);
    page.frame();
    let kept = page.residents(0);

    let with_two_above = [&[8, 9], &DATA[..]].concat();
    page.owner.set_lazy_band_pass_budget_for_test(1);
    page.show(vec![keyed(LazyWindow::new(0..2), &with_two_above, &leases)]);
    page.frame();
    assert_eq!(page.rows(0), [0, 1, 2, 3, 4]);
    let now = page.residents(0);
    let elements =
        |rows: &[(usize, ElementId)]| -> Vec<_> { rows.iter().map(|&(_, row)| row).collect() };
    assert_eq!(elements(&now[2..]), elements(&kept));

    page.frame();
    page.service();
    assert_eq!(page.rows(0), [0, 1], "and leaves once nothing is owed");
}

/// A page may be laid out before the data moves and served after it, which is what a layout builder
/// that rebuilds the list does. The key the region keeps is then another item's, and the kept child
/// stays for the layout that names its new key, wherever it stood and however often the data moved.
#[test]
fn a_kept_child_whose_item_moved_after_the_layout_stays() {
    const DATA: [usize; 8] = [10, 11, 12, 13, 14, 15, 16, 17];
    let above = |more: &[usize]| [more, &DATA].concat();
    // The kept row of the first frame, what the layout reads and what the service reads.
    let cases = [
        ("outside the run", 1, DATA.to_vec(), above(&[9])),
        ("at the run's edge", 4, DATA.to_vec(), DATA[1..].to_vec()),
        ("moved twice", 1, above(&[9]), above(&[8, 9])),
        ("moved and moved back", 1, above(&[9]), DATA.to_vec()),
    ];
    for (case, first, laid, served) in cases {
        let leases = Leases::default();
        let header = DATA[first];
        let list = |data: &[usize]| {
            let row = data.iter().position(|&datum| datum == header);
            let window = LazyWindow::new(4..6).keeping(row.expect("the header is in the data"));
            vec![keyed(window, data, &leases)]
        };
        let mut page = LazyPage::new(list(&DATA));
        page.frame();
        let element = |page: &LazyPage| {
            let mut rows = page.residents(0).into_iter();
            rows.find_map(|(_, row)| (datum_at(page, row) == header).then_some(row))
        };
        let kept = element(&page).expect("the header is built");

        page.show(list(&laid));
        page.mark_needs_layout(0);
        page.layout();
        page.show(list(&served));
        page.service();
        page.frame();

        assert_eq!(element(&page), Some(kept), "{case}");
        let mut expected = vec![4, 5];
        expected.extend(served.iter().position(|&datum| datum == header));
        expected.sort_unstable();
        expected.dedup();
        assert_eq!(page.rows(0), expected, "{case}: the others left");
    }
}

/// A host that a `GlobalKey` moved has attached its render object again, and lays out for the end of
/// a lease all the same.
#[test]
fn a_moved_host_is_laid_out_for_the_end_of_a_lease() {
    let leases = Leases::default();
    let key = GlobalKey::new();
    let list = |window| {
        Moving {
            key: key.clone(),
            list: unkeyed(window, &[10, 11, 12, 13, 14, 15], &leases),
        }
        .boxed()
    };
    let parked = LazyWindow::new(3..5);
    let mut page = LazyPage::new(vec![list(LazyWindow::new(0..3))]);
    page.frame();
    let lease = leases.hold(10);
    let moving = page.host(0);
    let host = page.element(moving).child_ids()[0];

    page.show(vec![list(parked.clone())]);
    page.frame();
    page.show(vec![Component::over(list(parked)).boxed()]);
    page.frame();
    let above = page.host(0);
    assert_eq!(page.element(above).child_ids(), [moving], "the list moved");
    let rows = |page: &LazyPage| -> Vec<usize> {
        let residents = page.residents_of(host).into_iter();
        residents.map(|(index, _)| index).collect()
    };
    assert_eq!(rows(&page), [0, 3, 4], "with its parked row");

    drop(lease);
    page.frame();

    assert_eq!(rows(&page), [3, 4]);
}

/// The end of the last lease is enough: the next frame lays the host out, though nothing scrolled
/// and nothing rebuilt, and the row it parked leaves with its render object.
#[test]
fn releasing_the_last_hold_lays_its_host_out_and_the_child_leaves() {
    let leases = Leases::default();
    let data = [10, 11, 12, 13, 14, 15];
    let list = |window| vec![unkeyed(window, &data, &leases)];
    let mut page = LazyPage::new(list(LazyWindow::new(0..3)));
    page.frame();
    let (_, held) = page.residents(0)[0];
    let lease = leases.hold(10);
    page.show(list(LazyWindow::new(3..5)));
    page.frame();
    assert_eq!(page.rows(0), [0, 3, 4], "the row is parked");
    let render = page.render_id(held).expect("a render object");

    drop(lease);
    page.frame();

    assert_eq!(page.rows(0), [3, 4]);
    assert!(page.tree.get(held).is_none());
    let attached = page
        .pipeline
        .with(|pipeline| pipeline.render_tree().get(render).is_some());
    assert!(!attached, "its render object left too");
}

/// The layouts the sliver at `place` has had, after one pass.
fn layouts(page: &mut LazyPage, place: usize) -> usize {
    page.layout();
    page.window(place, |window| window.layouts())
}

/// A holder that drops one of its leases holds still, so no layout is owed.
#[test]
fn a_release_that_leaves_its_holder_holding_marks_nothing() {
    let leases = Leases::default();
    let list = unkeyed(LazyWindow::new(0..3), &[10, 11, 12], &leases);
    let mut page = LazyPage::new(vec![list]);
    page.frame();
    let [first, second] = [leases.hold(10), leases.hold(10)];
    let settled = layouts(&mut page, 0);

    drop(first);
    assert_eq!(layouts(&mut page, 0), settled, "one lease is left");
    drop(second);
    assert_eq!(layouts(&mut page, 0), settled + 1, "the last one ended");
}

/// A host is laid out for a lease from its first build on: no service has to come first.
#[test]
fn a_host_watches_from_its_mount_and_not_from_a_service() {
    let leases = Leases::default();
    let holder = Row {
        datum: 70,
        leases: leases.clone(),
        ..Row::default()
    };
    let mut page = LazyPage::new(vec![
        lazy_window(LazyWindow::new(0..0), 3, numbered()).boxed(),
        Adapter {
            child: holder.boxed(),
        }
        .boxed(),
    ]);
    let settled = layouts(&mut page, 0);

    let _pin = leases.pin(70);

    assert_eq!(layouts(&mut page, 0), settled + 1);
}

/// However many leases end between two services, each host is marked once for all of them; the
/// first to end after the next service began marks each again.
#[test]
fn many_releases_between_two_services_mark_each_host_once() {
    const HOLDERS: usize = 200;
    const HOSTS: usize = 2;
    /// The wakes a page of holders causes as it unmounts, and those of a release after it.
    fn wakes_of(holds: bool) -> (usize, usize) {
        let leases = Leases::default();
        let row = |datum| Row {
            datum,
            leases: leases.clone(),
            ..Row::default()
        };
        let adapter = |datum| {
            Adapter {
                child: row(datum).boxed(),
            }
            .boxed()
        };
        let hosts =
            || (0..HOSTS).map(|_| lazy_window(LazyWindow::new(0..2), 2, numbered()).boxed());
        let staying = || std::iter::once(adapter(HOLDERS));
        let mut page = LazyPage::new(
            hosts()
                .chain(staying())
                .chain((0..HOLDERS).map(adapter))
                .collect(),
        );
        page.frame();
        let late = leases.hold(HOLDERS);
        // They outlive their holders: the unmount of a holder ends its leases.
        let held: Vec<_> = (0..HOLDERS)
            .filter(|_| holds)
            .map(|datum| leases.hold(datum))
            .collect();

        let wakes = Arc::new(AtomicUsize::new(0));
        page.pipeline.with_mut(|pipeline| {
            let wakes = Arc::clone(&wakes);
            pipeline.set_on_need_visual_update(move || {
                wakes.fetch_add(1, Ordering::Relaxed);
            });
        });
        page.show(hosts().chain(staying()).collect());
        page.frame();
        let unmounting = wakes.swap(0, Ordering::Relaxed);
        drop(held);

        page.frame();
        wakes.store(0, Ordering::Relaxed);
        drop(late);
        (unmounting, wakes.load(Ordering::Relaxed))
    }
    let (with_leases, late) = wakes_of(true);
    let (without, _) = wakes_of(false);
    assert_eq!(
        with_leases,
        without + HOSTS,
        "one mark a host for {HOLDERS}"
    );
    assert_eq!(late, HOSTS, "a later release marks each host again");
}
