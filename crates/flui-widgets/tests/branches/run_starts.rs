//! Two runs of one variant and prefix that a page dismissed from between them
//! left side by side, saved and opened again.

use flui_widgets::{RunStart, RunStartError};

use super::restored::{parked, stack};
use super::*;

impl App {
    /// Take the page that stands between two runs off the stack.
    fn dismiss_between(&mut self) {
        let page = self.seen.between.take().expect("the page was built");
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
        KEEPS.set(keeps);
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
        KEEPS.set(false);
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
    let library = app.seen.library.borrow().clone().expect("the handle");
    assert_eq!(library.save().run_starts(), start(1));
    let tabs = app.seen.tabs.borrow().clone().expect("the handle");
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
