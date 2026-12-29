//! What one service of a lazy host builds, keeps and gives back, read between two layout passes.

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_foundation::panic::payload_text;
use flui_rendering::lazy::MAX_BUILT_PER_SERVICE;
use flui_view::element::{ItemBuilder, SliverList};
use flui_view::testing::lazy_page::LazyPage;
use flui_view::testing::lazy_window::{LazyWindow, lazy_window};
use flui_view::{BoxedView, ViewExt};

use crate::failed_inserts::no_error_view;
use crate::lazy_rows::{Calls, Row, Shown, datum_at, numbered};

/// A page of one sliver of `count` rows that commits `window`.
fn page_of(window: LazyWindow, count: usize, builder: ItemBuilder<usize>) -> LazyPage {
    LazyPage::new(vec![lazy_window(window, count, builder).boxed()])
}

/// The message of the panic that leaves `run`.
#[track_caller]
fn failure(run: impl FnOnce()) -> String {
    let payload = catch_unwind(AssertUnwindSafe(run)).expect_err("the panic goes on");
    payload_text(payload.as_ref())
        .expect("a panic with a message")
        .to_owned()
}

/// Rows of which those of `failing` cannot be made while the cell is set. The error view cannot
/// either, on a page [`without_error_views`], so the panic leaves the service.
fn failing_at(failing: usize, fails: &Rc<Cell<bool>>) -> ItemBuilder<usize> {
    let fails = Rc::clone(fails);
    Rc::new(move |index| -> Option<BoxedView> {
        let row = Row {
            datum: index,
            fails: if index == failing {
                Rc::clone(&fails)
            } else {
                Rc::default()
            },
            ..Row::default()
        };
        Some(row.boxed())
    })
}

fn without_error_views(mut page: LazyPage) -> LazyPage {
    page.owner.capabilities_mut().error_view_builder = Some(no_error_view);
    page
}

/// A child is built for each key the last layout wanted, and sits at that key.
#[test]
fn a_keyed_request_builds_the_child_for_its_key() {
    let mut page = page_of(LazyWindow::new(3..6).keeping(1), 10, numbered());
    page.layout();
    assert_eq!(page.wanted(0), Some(vec![1, 3, 4, 5]));

    assert!(page.service(), "the service built");

    let shown: Vec<_> = page
        .residents(0)
        .into_iter()
        .map(|(index, child)| (index, datum_at(&page, child)))
        .collect();
    assert_eq!(shown, [(1, 1), (3, 3), (4, 4), (5, 5)]);
    page.layout();
    assert_eq!(page.wanted(0), Some(vec![]), "nothing is wanted twice");
}

/// A service drops the children the region has left and no other, once a layout has read the data
/// it judges: those the region holds, and the one it
/// keeps outside its run, stay the elements they were.
#[test]
fn a_retain_set_drops_only_the_children_outside_it() {
    let sliver = |window| vec![lazy_window(window, 10, numbered()).boxed()];
    let mut page = LazyPage::new(sliver(LazyWindow::new(0..8)));
    page.frame();
    let before = page.residents(0);
    assert_eq!(before.len(), 8);

    page.show(sliver(LazyWindow::new(3..5).keeping(1)));
    page.layout();
    assert!(page.service());
    assert_eq!(
        page.residents(0),
        before,
        "a kept key: the next region judges"
    );
    page.layout();
    assert!(page.service(), "the service evicted");

    assert_eq!(page.residents(0), [before[1], before[3], before[4]]);
    for (index, child) in [before[0], before[2], before[5], before[6], before[7]] {
        assert!(page.tree.get(child).is_none(), "{index} left the tree");
    }
}

/// New children go between the residents, before the first and after the last of them.
#[test]
fn a_service_merges_new_children_between_its_residents() {
    let builder = numbered();
    let sliver = |window| vec![lazy_window(window, 10, Rc::clone(&builder)).boxed()];
    let mut page = LazyPage::new(sliver(LazyWindow::new(4..6).keeping(2)));
    page.frame();
    let before = page.residents(0);
    assert_eq!(page.rows(0), [2, 4, 5]);

    page.show(sliver(LazyWindow::new(1..8)));
    page.layout();
    assert!(page.service());

    let after = page.residents(0);
    assert_eq!(page.rows(0), [1, 2, 3, 4, 5, 6, 7]);
    assert_eq!([after[1], after[3], after[4]], before[..]);
    page.layout();
    assert_eq!(page.wanted(0), Some(vec![]), "each child is at its index");
}

/// A mount that unwinds in the middle of a merge loses no child: the ones mounted before it and
/// the residents the merge had not come to stand in the map, and the next frame builds the rest.
#[test]
fn a_mount_that_unwinds_leaves_every_mounted_child_in_the_map() {
    let fails = Rc::new(Cell::new(true));
    let builder = failing_at(3, &fails);
    let sliver = |window| vec![lazy_window(window, 10, Rc::clone(&builder)).boxed()];
    let mut page = without_error_views(LazyPage::new(sliver(LazyWindow::new(5..7).keeping(1))));
    page.frame();
    let before = page.residents(0);
    assert_eq!(page.rows(0), [1, 5, 6]);

    page.show(sliver(LazyWindow::new(0..8)));
    page.layout();
    let _ = failure(|| {
        page.service();
    });

    assert_eq!(page.rows(0), [0, 1, 2, 5, 6]);
    let after = page.residents(0);
    assert_eq!([after[1], after[3], after[4]], before[..]);
    let children = page
        .tree
        .iter_nodes()
        .filter(|(_, node)| node.parent() == Some(page.host(0)))
        .count();
    assert_eq!(children, 5, "no child is in the tree and in no map");

    fails.set(false);
    page.frame();
    assert_eq!(page.rows(0), [0, 1, 2, 3, 4, 5, 6, 7]);
}

/// A service builds at most a thousand children. The keys it did not come to go back to the
/// demand, and the host stays owed until a service leaves none.
#[test]
fn a_service_builds_at_most_its_cap_and_gives_the_rest_back() {
    const WINDOW: usize = 2_500;
    let calls = Calls::default();
    let mut page = page_of(LazyWindow::new(0..WINDOW), WINDOW, calls.builder(|_| true));
    page.layout();
    calls.take();

    let mut built = 0;
    for expected in [MAX_BUILT_PER_SERVICE, MAX_BUILT_PER_SERVICE, 500] {
        assert!(page.service(), "the service built");
        built += expected;
        assert_eq!(calls.take().len(), expected, "one call a child");
        assert_eq!(page.residents(0).len(), built);
        let rest: Vec<usize> = (built..WINDOW).collect();
        if rest.is_empty() {
            assert!(!page.is_owed(0), "a host with nothing left is not owed");
        } else {
            assert_eq!(page.wanted(0), Some(rest));
            assert!(page.is_owed(0), "a host with keys left is owed");
        }
        assert!(page.waits_for_layout(0), "the built children are laid out");
    }
    page.layout();
    assert!(!page.service(), "a full window has nothing to serve");
}

/// A key the builder has no child for is no build, so a run of holes longer than the cap does not
/// hide the rows behind it.
#[test]
fn a_window_whose_first_thousand_keys_are_declined_fills_behind_them() {
    const WINDOW: usize = 1_600;
    const HOLES: usize = 1_200;
    let calls = Calls::default();
    let builder = calls.builder(|index| index >= HOLES);
    let mut page = page_of(LazyWindow::new(0..WINDOW), WINDOW, builder);
    page.layout();
    calls.take();

    assert!(page.service(), "the service built and declined");
    assert_eq!(calls.take().len(), WINDOW, "each key is asked once");
    assert_eq!(page.rows(0), (HOLES..WINDOW).collect::<Vec<_>>());

    page.layout();
    assert_eq!(page.wanted(0), Some(vec![]), "a declined key is not wanted");
    for (index, child) in page.residents(0) {
        let row = page.render_id(child).expect("a row has a render object");
        let laid_out = page.pipeline.with(|pipeline| {
            !pipeline
                .render_tree()
                .get(row)
                .expect("live")
                .needs_layout()
        });
        assert!(laid_out, "row {index} was laid out");
    }
    assert!(!page.service(), "the window has all it can have");
    assert_eq!(calls.take(), [0; 0]);
}

/// A window of holes is asked for once, laid out once more and then left alone.
#[test]
fn a_host_whose_keys_are_all_declined_comes_to_rest() {
    const WINDOW: usize = 1_600;
    let calls = Calls::default();
    let mut page = page_of(LazyWindow::new(0..WINDOW), WINDOW, calls.builder(|_| false));
    page.layout();
    calls.take();

    assert!(page.service(), "the first refusals are work");
    assert_eq!(calls.take().len(), WINDOW);
    assert!(page.waits_for_layout(0));
    page.layout();
    assert_eq!(page.wanted(0), Some(vec![]));

    assert!(!page.service(), "nothing changed since");
    assert!(!page.waits_for_layout(0));
    assert!(!page.is_owed(0));
    let passes = page.window(0, |window| window.layouts());
    for _ in 0..3 {
        page.frame();
    }
    assert!(calls.take().is_empty(), "a hole is not asked about again");
    assert_eq!(page.window(0, |window| window.layouts()), passes);
}

/// A new builder may have what the old one had not: the pass after the update wants the declined
/// keys again.
#[test]
fn a_replaced_builder_is_asked_again_for_the_keys_it_declined() {
    let sliver = |holds: fn(usize) -> bool| {
        let builder = Calls::default().builder(holds);
        vec![lazy_window(LazyWindow::new(0..4), 4, builder).boxed()]
    };
    let mut page = LazyPage::new(sliver(|index| index != 2));
    page.frame();
    assert_eq!(page.rows(0), [0, 1, 3]);
    assert!(!page.is_owed(0));

    page.show(sliver(|_| true));
    page.layout();
    assert_eq!(page.wanted(0), Some(vec![2]));
    page.service();
    assert_eq!(page.rows(0), [0, 1, 2, 3]);
}

/// The source of a list ends at the first index it has no item for: the builder is not called for
/// an index past it, though the same service was asked for it.
#[test]
fn a_list_ends_at_the_first_key_its_builder_declines() {
    let calls = Calls::default();
    let list = SliverList::new(10, 20.0, calls.builder(|index| index != 3));
    let mut page = LazyPage::new(vec![list.boxed()]);
    page.layout();
    calls.take();

    assert!(page.service());

    assert_eq!(calls.take(), [0, 1, 2, 3]);
    assert_eq!(page.rows(0), [0, 1, 2]);
    page.frame();
    assert!(calls.take().is_empty(), "the list ends at three items");
}

/// Where a list ended is the answer of its last builder alone: one that has more items is asked for
/// those past the old end.
#[test]
fn a_list_that_ended_goes_on_when_its_builder_has_more() {
    let list = |end: usize| {
        let builder = Calls::default().builder(move |index| index < end);
        vec![SliverList::new(10, 20.0, builder).boxed()]
    };
    let mut page = LazyPage::new(list(3));
    page.frame();
    assert_eq!(page.rows(0), [0, 1, 2]);

    page.show(list(8));
    page.frame();
    assert_eq!(page.rows(0), (0..8).collect::<Vec<_>>());
}

/// A service that cannot build the whole window builds what the viewport shows of it first.
#[test]
fn a_service_past_its_cap_builds_the_shown_keys_first() {
    const WINDOW: usize = 3_000;
    let window = LazyWindow::new(0..WINDOW).showing(1_000..2_000);
    let mut page = page_of(window, WINDOW, numbered());
    page.layout();

    page.service();
    assert_eq!(page.rows(0), (1_000..2_000).collect::<Vec<_>>());

    page.service();
    assert_eq!(page.rows(0), (0..2_000).collect::<Vec<_>>());
}

/// A mount that unwinds takes no key with it: the demand holds the key that failed and those after
/// it, and the host is owed and laid out again.
#[test]
fn a_service_that_unwinds_gives_its_unbuilt_keys_back_and_keeps_its_host_pending() {
    let fails = Rc::new(Cell::new(true));
    let mut page = without_error_views(page_of(LazyWindow::new(0..5), 5, failing_at(2, &fails)));
    page.layout();

    let message = failure(|| {
        page.service();
    });

    assert_eq!(message, "the error view cannot be made");
    assert_eq!(page.rows(0), [0, 1]);
    assert_eq!(page.wanted(0), Some(vec![2, 3, 4]));
    assert!(page.is_owed(0));
    assert!(page.waits_for_layout(0));

    fails.set(false);
    page.service();
    assert_eq!(page.rows(0), [0, 1, 2, 3, 4], "no layout came between");
}

/// A page may be laid out before its list shrinks and served after it. The builder indexes the new
/// data, so it is asked for no key past their end.
#[test]
fn a_key_past_a_count_that_shrank_after_the_layout_is_not_asked_for() {
    let calls = Calls::default();
    let list = |count| {
        let builder = calls.builder(|_| true);
        vec![lazy_window(LazyWindow::new(4..8), count, builder).boxed()]
    };
    let mut page = LazyPage::new(list(10));
    page.layout();

    page.show(list(6));
    page.service();

    assert_eq!(calls.take(), [4, 5]);
    assert_eq!(page.rows(0), [4, 5]);
}

/// A key a service heard `None` for stays declined when a later one stops the service.
#[test]
fn a_service_that_unwinds_hands_over_the_keys_it_had_declined() {
    let fails = Rc::new(Cell::new(true));
    let failing = failing_at(3, &fails);
    let asked = Rc::new(Cell::new(0));
    let count = Rc::clone(&asked);
    let builder: ItemBuilder<usize> = Rc::new(move |index| {
        if index == 1 {
            count.set(count.get() + 1);
            return None;
        }
        failing(index)
    });
    let mut page = without_error_views(page_of(LazyWindow::new(0..5), 5, builder));
    page.layout();
    let _ = failure(|| {
        page.service();
    });

    fails.set(false);
    page.layout();
    let wanted = page.wanted(0).expect("the pass committed");
    assert!(!wanted.contains(&1) && wanted.contains(&3), "{wanted:?}");
    page.service();

    assert_eq!(page.rows(0), [0, 2, 3, 4]);
    assert_eq!(asked.get(), 1);
}

/// The host before the one whose service unwinds is laid out again for the children it got. The one
/// after it keeps its demand whole, and the next pass serves it.
#[test]
fn a_service_that_unwinds_marks_the_hosts_before_it_and_leaves_those_after_it_untaken() {
    let fails = Rc::new(Cell::new(true));
    let sliver = |builder| lazy_window(LazyWindow::new(0..3), 3, builder).boxed();
    let slivers = vec![
        sliver(numbered()),
        sliver(failing_at(1, &fails)),
        sliver(numbered()),
    ];
    let mut page = without_error_views(LazyPage::new(slivers));
    page.layout();

    let _ = failure(|| {
        page.service();
    });

    assert_eq!(page.rows(0), [0, 1, 2]);
    assert!(page.waits_for_layout(0), "the first host worked");
    assert!(!page.is_owed(0));
    assert_eq!(page.wanted(1), Some(vec![1, 2]));
    assert_eq!(page.rows(2), [0; 0]);
    assert_eq!(page.wanted(2), Some(vec![0, 1, 2]));
    assert!(page.is_owed(2));

    fails.set(false);
    page.service();
    assert_eq!(page.rows(1), [0, 1, 2]);
    assert_eq!(page.rows(2), [0, 1, 2]);
}

/// A frame that may build no child still evicts by the region of its last pass, and the keys it
/// wanted wait for the service that builds.
#[test]
fn an_evict_only_service_leaves_the_wanted_keys_for_the_next_build() {
    let builder = numbered();
    let sliver = |window| vec![lazy_window(window, 10, Rc::clone(&builder)).boxed()];
    let mut page = LazyPage::new(sliver(LazyWindow::new(0..4)));
    page.frame();
    assert_eq!(page.rows(0), [0, 1, 2, 3]);

    page.owner.set_lazy_band_pass_budget_for_test(0);
    page.show(sliver(LazyWindow::new(2..7)));
    page.frame();

    assert_eq!(
        page.rows(0),
        [2, 3],
        "the region left two, and none is built"
    );
    assert_eq!(page.wanted(0), Some(vec![4, 5, 6]));
    assert!(page.is_owed(0));

    assert!(page.service());
    assert_eq!(page.rows(0), [2, 3, 4, 5, 6]);
}

/// A pass reads the hosts it copied one by one: one whose render object left while an earlier host
/// was served is passed over, and those after it are served.
#[test]
fn a_host_removed_during_a_service_pass_is_passed_over() {
    type Removal = Option<Box<dyn FnOnce()>>;
    let removes: Rc<RefCell<Removal>> = Rc::default();
    let asked = Calls::default();
    let sliver = |builder| lazy_window(LazyWindow::new(0..2), 2, builder).boxed();
    let first = {
        let removes = Rc::clone(&removes);
        Rc::new(move |index| -> Option<BoxedView> {
            if let Some(remove) = removes.take() {
                remove();
            }
            Some(Shown { datum: index }.boxed())
        })
    };
    let slivers = vec![
        sliver(first),
        sliver(asked.builder(|_| true)),
        sliver(numbered()),
    ];
    let mut page = LazyPage::new(slivers);
    page.layout();
    asked.take();
    let gone = page
        .render_id(page.host(1))
        .expect("the host has a render object");
    let pipeline = page.pipeline.clone();
    *removes.borrow_mut() = Some(Box::new(move || {
        assert_eq!(pipeline.remove_render_object(gone), 1);
    }));

    assert!(page.service());

    assert_eq!(page.rows(0), [0, 1]);
    assert_eq!(asked.take(), [0; 0], "nothing serves the host that left");
    assert_eq!(page.rows(2), [0, 1]);
}

/// A service that finds every wanted child in place changes nothing: it marks no host, wakes
/// nobody and asks its frame for no further pass.
#[test]
fn a_settled_service_marks_nothing_and_spends_no_band_pass() {
    let mut page = page_of(LazyWindow::new(0..4), 4, numbered());
    page.frame();
    let host = page.render_id(page.host(0)).expect("a render object");
    let passes = page.window(0, |window| window.layouts());

    page.pipeline
        .with_mut(|pipeline| pipeline.mark_needs_layout(host));
    page.layout();
    assert!(page.is_owed(0), "each pass states a demand");
    let wakes = Arc::new(AtomicUsize::new(0));
    {
        let wakes = Arc::clone(&wakes);
        page.pipeline.with_mut(|pipeline| {
            pipeline.set_on_need_visual_update(move || {
                wakes.fetch_add(1, Ordering::Relaxed);
            });
        });
    }
    assert!(!page.service(), "no pass of the frame's budget is spent");
    assert!(!page.waits_for_layout(0));
    assert!(!page.is_owed(0), "the demand was met");
    assert_eq!(wakes.load(Ordering::Relaxed), 0);

    page.pipeline
        .with_mut(|pipeline| pipeline.mark_needs_layout(host));
    page.frame();
    assert_eq!(
        page.window(0, |window| window.layouts()),
        passes + 2,
        "a frame whose service settles lays the host out once"
    );
}
