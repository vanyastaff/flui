//! Two runs of one variant and prefix that a page dismissed from between them
//! left side by side, saved and opened again.

use flui_widgets::{ParkedRunError, RunStart, RunStartError};

use super::restored::{parked, stack};
use super::*;

impl App {
    /// Take the page that stands between two runs off the stack.
    fn dismiss_between(&mut self) {
        let page = self.page_log.between.take().expect("the page was built");
        assert_eq!(page.dismiss(), Ok(true));
        self.settle();
    }
}

/// Two shells of the tabs on the stack, the lower on the feed and the upper on
/// the shop, with a search parked in the upper one.
fn two_shells() -> App {
    let mut app = App::open(&["/", "/item/1", "/about", "/search"]);
    app.push("/search/item/2");
    app.push("/shop");
    app.dismiss_between();
    assert_eq!(app.stack(), ["/", "/item/1", "/shop"]);
    app
}

#[test]
fn two_runs_side_by_side_restore_as_two() {
    for keeps in [false, true] {
        let _keeping = super::kept::Keeping::set(keeps);
        let mut app = two_shells();
        let saved = app.router().save();
        assert_eq!(saved.run_starts(), [RunStart::new(2, 1)]);
        assert_eq!(saved.parked()[0].at(), 2);

        // As it was read, and as an application writes it down.
        for restore in [saved, app.saved()] {
            let mut reopened = App::restoring(restore);
            assert_eq!(reopened.state(), app.state());
            assert_eq!(reopened.stack(), ["/", "/item/1", "/shop"]);
            reopened.push("/search");
            assert_eq!(
                reopened.stack(),
                ["/", "/item/1", "/search", "/search/item/2"]
            );
        }
        app.push("/search");
        let mut reopened = App::restoring(app.saved());
        assert_eq!(reopened.state(), app.state());
        // The upper shell leaves whole, and the lower one shows its own tab.
        for left in [3, 2] {
            assert_eq!(reopened.router().pop(), Ok(true));
            reopened.settle();
            assert_eq!(reopened.stack().len(), left);
        }
        assert_eq!(reopened.current(), ["feed/item/1"]);
        assert_eq!(reopened.state(), stack_state(&["/", "/item/1"]));
    }
}

fn stack_state(locations: &[&str]) -> String {
    format!("{:?}", stack(locations))
}

/// The two runs are of one branch, whose stack is parked.
#[test]
fn two_runs_side_by_side_in_a_parked_run_restore_as_two() {
    let mut app = App::open(&["/library", "/library/detail"]);
    app.push("/library/sale");
    app.push("/library/sale/item/3");
    app.push("/library");
    app.dismiss_between();
    let start = |depth| [RunStart::new(1, depth)];
    let on_top = app.router().save();
    assert_eq!(on_top.run_starts(), start(3));
    assert_eq!(
        (on_top.parked()[0].at(), on_top.parked()[0].depth()),
        (1, 3)
    );
    // A handle of a run counts the depth from its own level.
    let library = app.page_log.library.borrow().clone().expect("the handle");
    assert_eq!(library.save().run_starts(), start(1));
    let tabs = app.page_log.tabs.borrow().clone().expect("the handle");
    assert_eq!(tabs.save().run_starts(), start(2));

    app.push("/search");
    let saved = app.router().save();
    assert_eq!(saved.run_starts(), []);
    let library = &saved.parked()[0];
    assert_eq!(library.entries(), [at("/library"), at("/library")]);
    assert_eq!(library.run_starts(), start(3));
    assert_eq!(
        library.parked()[0].entries(),
        [at("/library/sale"), at("/library/sale/item/3")]
    );

    let mut reopened = App::restoring(app.saved());
    assert_eq!(reopened.state(), app.state());
    for location in ["/library", "/library/sale"] {
        app.push(location);
        reopened.push(location);
        assert_eq!(reopened.stack(), app.stack());
        assert_eq!(reopened.state(), app.state());
    }
    assert_eq!(
        reopened.stack(),
        ["/library", "/library/sale", "/library/sale/item/3"]
    );
}

/// What was saved without run starts opens as the routes read.
#[test]
fn a_stack_saved_without_run_starts_opens_as_one_run() {
    let mut one_branch = stack(&["/", "/item/1", "/item/2"]);
    let search = parked(0, 1, &["/search"]);
    one_branch.park(search).expect("it fits");
    let app = App::restoring(one_branch);
    assert_eq!(app.stack(), ["/", "/item/1", "/item/2"]);
    assert_eq!(app.router().save().run_starts(), []);
    assert_eq!(app.router().save().parked().len(), 1);

    let app = App::restoring(stack(&["/", "/item/1", "/shop"]));
    assert_eq!(app.stack(), ["/shop"], "one run shows one branch");
}

#[test]
fn a_run_start_is_refused_by_kind() {
    use RunStartError::{AfterPark, NotOneRun, Started};
    let locations = ["/about", "/", "/item/1", "/search", "/settings", "/library"];
    let mut restore = stack(&locations);
    // The bottom entry, one past the top, one whose entry below is of no run or
    // of another variant, and depths the two have no run in common at.
    for (place, depth) in [
        (0, 1),
        (6, 1),
        (1, 1),
        (4, 1),
        (5, 1),
        (2, 0),
        (2, 3),
        (3, 2),
    ] {
        let refused = NotOneRun { at: place, depth };
        let start = RunStart::new(place, depth);
        assert_eq!(restore.start_run(start), Err(refused));
    }
    assert_eq!(
        restore.start_run(RunStart::new(usize::MAX, usize::MAX)),
        Err(NotOneRun {
            at: usize::MAX,
            depth: usize::MAX
        })
    );
    // In any order.
    for start in [RunStart::new(3, 1), RunStart::new(2, 2)] {
        assert_eq!(restore.start_run(start), Ok(()));
    }
    assert_eq!(
        restore.start_run(RunStart::new(2, 1)),
        Err(Started { at: 2 })
    );
    let starts = [RunStart::new(2, 2), RunStart::new(3, 1)];
    assert_eq!(restore.run_starts(), starts);
    restore.park(parked(3, 1, &["/"])).expect("the upper tabs");
    assert_eq!(restore.start_run(RunStart::new(2, 1)), Err(AfterPark));
    assert_eq!(restore.run_starts(), starts);
    let before = format!("{restore:?}");
    assert_eq!(App::restoring(restore).state(), before);

    // The entries of a parked run are in the branched run it is parked in.
    let mut feed = parked(1, 1, &["/", "/item/1"]);
    let above = NotOneRun { at: 1, depth: 1 };
    assert_eq!(feed.start_run(RunStart::new(1, 1)), Err(above));
    assert_eq!(feed.start_run(RunStart::new(1, 2)), Ok(()));
}

/// A start that a hidden entry has is that of the first entry shown above it.
#[test]
fn a_run_starts_with_the_first_entry_the_router_opens() {
    let mut restore = stack(&["/", "/search", "/shop"]);
    restore.start_run(RunStart::new(1, 1)).expect("it fits");
    // The search is hidden, and the shop is the bottom of the upper run.
    let feed = || parked(2, 1, &["/"]);
    restore.park(feed()).expect("it fits");
    let app = App::restoring(restore);
    let saved = app.router().save();
    assert_eq!(saved.stack(), [at("/"), at("/shop")]);
    assert_eq!(saved.run_starts(), [RunStart::new(1, 1)]);
    assert_eq!(saved.parked()[0].at(), 1);
}

/// A stack opened with `start` in it, saved again.
fn opened_with(locations: &[&str], start: RunStart) -> Restore<AppRoute> {
    let mut restore = stack(locations);
    restore.start_run(start).expect("it fits");
    App::restoring(restore).saved()
}

/// A start parts runs of its depth and below, and those outside them stay one.
#[test]
fn a_run_start_leaves_the_runs_outside_it_whole() {
    let inside = RunStart::new(1, 2);
    let saved = opened_with(&["/search", "/search/item/2", "/"], inside);
    assert_eq!(saved.stack(), [at("/")], "one run of tabs shows one branch");
    let saved = opened_with(&["/search", "/search/item/2"], inside);
    assert_eq!(saved.run_starts(), [inside]);
    let mut restore = saved;
    let feed = parked(0, 1, &["/"]);
    restore.park(feed).expect("the tabs are one run");

    // Two starts under one shown entry: the outer one parts more.
    let mut restore = stack(&["/", "/library", "/library/sale", "/shop"]);
    for start in [RunStart::new(1, 1), RunStart::new(2, 2)] {
        restore.start_run(start).expect("it fits");
    }
    let saved = App::restoring(restore).saved();
    assert_eq!(saved.stack(), [at("/"), at("/shop")]);
    assert_eq!(saved.run_starts(), [RunStart::new(1, 1)]);
}

/// The start of a hidden entry in a branch that is not opened parts nothing of
/// the branch that is.
#[test]
fn a_run_start_in_a_branch_not_opened_is_dropped() {
    let between = |bottom, top| {
        let mut restore = stack(&[bottom, "/library", "/library/sale", top]);
        restore.start_run(RunStart::new(2, 2)).expect("it fits");
        restore
    };
    // The shop is one run, from the bottom entry up.
    let mut restore = between("/shop", "/shop/item/1");
    let sale = |place| parked(place, 2, &["/shop/sale"]);
    let refused = ParkedRunError::NoBranchedRun { at: 3, depth: 2 };
    assert_eq!(restore.park(sale(3)), Err(refused));
    restore.park(sale(0)).expect("the shop's bottom entry");
    let saved = App::restoring(restore).saved();
    assert_eq!(saved.stack(), [at("/shop"), at("/shop/item/1")]);
    assert_eq!(saved.run_starts(), []);
    // It shows one branch.
    let saved = App::restoring(between("/shop/sale", "/shop")).saved();
    assert_eq!(saved.stack(), [at("/shop")]);
    assert_eq!(saved.run_starts(), []);
}

/// The lower of two runs ends where the upper one starts, so a branch the upper
/// one shows may be parked in it.
#[test]
fn the_lower_run_ends_where_the_upper_starts() {
    let mut restore = stack(&["/", "/shop"]);
    restore.start_run(RunStart::new(1, 1)).expect("it fits");
    restore.park(parked(0, 1, &["/shop"])).expect("it fits");
    let before = format!("{restore:?}");
    assert_eq!(format!("{:?}", restore.clone()), before);
    assert!(before.contains("run_starts: [RunStart"), "{before}");
    assert_eq!(App::restoring(restore).state(), before);
}

/// Two branches of a run parked inside another open where a start parts them.
#[test]
fn a_run_start_in_a_parked_run_keeps_both_branches() {
    let mut shop = parked(0, 1, &["/shop", "/shop/sale"]);
    shop.start_run(RunStart::new(1, 2)).expect("it fits");
    let mut restore = stack(&["/search"]);
    restore.park(shop).expect("it fits");
    let before = format!("{restore:?}");
    assert_eq!(App::restoring(restore).state(), before);
}

/// Runs the routes show apart need no start.
#[test]
fn a_run_of_another_variant_is_saved_without_a_start() {
    let app = App::open(&["/settings", "/", "/search"]);
    assert_eq!(app.saved().run_starts(), []);
    let app = App::open(&["/settings", "/"]);
    assert_eq!(app.saved().run_starts(), []);
}

/// A handle kept after its run left saves the route its `stack` answers.
#[test]
fn a_handle_of_a_run_that_left_saves_its_last_route() {
    let mut app = App::open(&["/about", "/search"]);
    let tabs = app.page_log.tabs.borrow().clone().expect("the handle");
    assert_eq!(app.router().pop(), Ok(true));
    app.settle();
    let saved = tabs.save();
    assert_eq!(saved.stack(), tabs.stack());
    assert_eq!(saved.stack().len(), 1);
}

/// A start that goes in after a refused run is seen by the next one: it parts the entries, so the
/// one below shows a branch of its own.
///
/// Red-check: how the entries stood before the start is kept.
/// ```diff
/// src/router/restore.rs
/// -        self.placed = OnceCell::new();
/// ```
#[test]
fn a_start_after_a_refused_run_places_the_next() {
    let mut restore = stack(&["/", "/search"]);
    let refused = restore.park(parked(0, 1, &["/search"]));
    let at_none = ParkedRunError::NoBranchedRun { at: 0, depth: 1 };
    assert_eq!(refused, Err(at_none), "one run, opened at its top entry");
    let parted = restore.start_run(RunStart::new(1, 1));
    parted.expect("the two are in one run");
    let attached = restore.park(parked(0, 1, &["/search"]));
    attached.expect("the entry below is a run of its own");
}
