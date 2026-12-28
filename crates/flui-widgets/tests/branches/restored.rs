//! A Router opened on a saved stack and what was parked in it.

use flui_widgets::{ParkedRun, ParkedRunError};

use super::*;

/// A parked run of `locations`, in the branched run of depth `depth` that starts
/// at the parent's entry `place`.
fn parked(place: usize, depth: usize, locations: &[&str]) -> ParkedRun<AppRoute> {
    ParkedRun::new(place, depth, locations.iter().map(|it| at(it)).collect())
}

fn stack(locations: &[&str]) -> Restore<AppRoute> {
    Restore::new(locations.iter().map(|it| at(it)).collect())
}

impl App {
    /// What an application saves of the Router, put together again.
    fn saved(&self) -> Restore<AppRoute> {
        let router = self.router();
        let mut saved = Restore::new(router.stack());
        for run in router.parked() {
            saved.park(run).expect("what a Router reads fits");
        }
        saved
    }

    /// The stack and what is parked in it, printed.
    fn state(&self) -> String {
        format!("{:?}", self.saved())
    }
}

#[test]
fn parked_runs_restore() {
    for keeps in [false, true] {
        KEEPS.set(keeps);
        let mut app = App::open(&["/about", "/"]);
        app.push("/item/1");
        app.push("/search");
        app.push("/search/item/2");
        let runs = app.router().parked();
        assert_eq!(runs.len(), 1);
        assert_eq!((runs[0].at(), runs[0].depth()), (1, 1));
        assert_eq!(runs[0].entries(), [at("/"), at("/item/1")]);

        let mut reopened = App::restoring(app.saved());
        assert_eq!(reopened.state(), app.state());
        assert_eq!(reopened.stack(), ["/about", "/search", "/search/item/2"]);
        reopened.push("/");
        assert_eq!(reopened.stack(), ["/about", "/", "/item/1"]);
        app.push("/");
        assert_eq!(reopened.state(), app.state());
        KEEPS.set(false);
    }
}

#[test]
fn parked_runs_inside_a_parked_run_restore() {
    let mut app = App::open(&["/shop"]);
    app.push("/shop/item/1");
    app.push("/shop/sale");
    app.push("/shop/sale/item/2");
    let tabs = app.seen.tabs.borrow().clone().expect("the tabs' handle");
    // The branched run inside, by its place in the handle's own stack.
    let inside = tabs.parked();
    assert_eq!((inside[0].at(), inside[0].depth()), (0, 1));
    assert_eq!(inside[0].entries().len(), 2);

    app.push("/search");
    assert_eq!(
        tabs.parked().len(),
        0,
        "the tabs' own branches are above it"
    );
    let runs = app.router().parked();
    assert_eq!((runs.len(), runs[0].depth()), (1, 1));
    let inside = &runs[0].parked()[0];
    assert_eq!((inside.at(), inside.depth()), (0, 2));
    assert_eq!(inside.entries(), [at("/shop"), at("/shop/item/1")]);

    let mut reopened = App::restoring(app.saved());
    assert_eq!(reopened.state(), app.state());
    // Neither the root of the shop nor that of its new section was left shown:
    // the sale is.
    reopened.push("/shop/sale");
    app.push("/shop/sale");
    assert_eq!(reopened.state(), app.state());
    reopened.push("/shop");
    app.push("/shop");
    assert_eq!(reopened.state(), app.state());
    assert_eq!(reopened.stack(), app.stack());
}

#[test]
fn a_restored_parked_run_is_refused_by_kind() {
    use ParkedRunError::{ActiveBranch, BranchParked, Empty, MixedRun, NoBranchedRun};
    let feed = &["/", "/item/1"][..];
    // The stack, a run already parked, and the run refused.
    let on_the_stack = [
        (parked(5, 1, feed), NoBranchedRun { at: 5, depth: 1 }),
        (parked(0, 1, feed), NoBranchedRun { at: 0, depth: 1 }),
        // Inside the run, and not its bottom entry.
        (parked(2, 1, feed), NoBranchedRun { at: 2, depth: 1 }),
        (parked(1, 0, feed), NoBranchedRun { at: 1, depth: 0 }),
        // A nest without branches.
        (parked(1, 2, feed), NoBranchedRun { at: 1, depth: 2 }),
        (
            parked(1, usize::MAX, feed),
            NoBranchedRun {
                at: 1,
                depth: usize::MAX,
            },
        ),
        (parked(1, 1, &[]), Empty),
        (parked(1, 1, &["/settings"]), MixedRun { index: 0 }),
        (parked(1, 1, &["/", "/about"]), MixedRun { index: 1 }),
        (parked(1, 1, &["/", "/shop"]), MixedRun { index: 1 }),
        (
            parked(1, 1, &["/search/item/7"]),
            ActiveBranch { branch: 1 },
        ),
        (parked(1, 1, &["/shop/sale"]), BranchParked { branch: 3 }),
    ];
    let mut restore = stack(&["/about", "/search", "/search/item/2"]);
    restore.park(parked(1, 1, &["/shop"])).expect("it fits");
    let before = format!("{restore:?}");
    for (run, why) in on_the_stack {
        let case = format!("{run:?}");
        assert_eq!(restore.park(run), Err(why), "{case}");
        assert_eq!(format!("{restore:?}"), before, "{case}");
    }

    let sale = &["/shop/sale"][..];
    let inside = [
        // The run it is parked in, one level too high.
        (parked(0, 1, feed), NoBranchedRun { at: 0, depth: 1 }),
        (parked(1, 2, sale), NoBranchedRun { at: 1, depth: 2 }),
        (parked(0, 2, &[]), Empty),
        (
            parked(0, 2, &["/shop/sale", "/shop"]),
            MixedRun { index: 1 },
        ),
        (parked(0, 2, &["/team/1/sale"]), MixedRun { index: 0 }),
        (parked(0, 2, &["/shop/item/3"]), ActiveBranch { branch: 0 }),
    ];
    let mut shop = parked(1, 1, &["/shop", "/shop/item/1"]);
    for (run, why) in inside {
        let case = format!("{run:?}");
        assert_eq!(shop.park(run), Err(why), "{case}");
    }
    shop.park(parked(0, 2, sale)).expect("it fits");
    assert_eq!(
        shop.park(parked(0, 2, sale)),
        Err(BranchParked { branch: 1 })
    );
    assert_eq!(shop.parked().len(), 1);
}

/// A run is of one value of its prefix.
#[test]
fn a_run_parked_under_another_prefix_value_is_refused() {
    let mut restore = stack(&["/team/1/sale"]);
    let other = parked(0, 2, &["/team/2"]);
    assert_eq!(
        restore.park(other),
        Err(ParkedRunError::MixedRun { index: 0 })
    );
    restore.park(parked(0, 2, &["/team/1"])).expect("it fits");
}

#[test]
fn a_restored_parked_run_is_guarded_as_it_comes_back() {
    let mut restore = stack(&["/search"]);
    let feed = parked(0, 1, &["/", "/item/1"]);
    restore.park(feed).expect("it fits");
    let mut app = App::restoring(restore);
    app.seen.refuses.borrow_mut().push("/item/1");
    let refused = app.router().push(at("/"));
    assert!(matches!(refused, Err(RouterError::Refused { .. })));
    assert_eq!(app.router().recheck(), Ok(Recheck::Cut));
    assert_eq!(app.router().parked()[0].entries(), [at("/")]);
    app.push("/");
    assert_eq!(app.stack(), ["/"]);
}

/// A run stays with its branched run as long as the guard leaves an entry of it.
#[test]
fn a_restored_parked_run_leaves_with_its_branched_run() {
    let open = |refuses: &'static str| {
        let mut restore = stack(&["/about", "/search", "/search/item/2"]);
        let feed = parked(1, 1, &["/item/1"]);
        restore.park(feed).expect("it fits");
        let page = |_: &AppRoute, _: &dyn BuildContext| SizedBox::new(10.0, 10.0).boxed();
        let read = Rc::new(RefCell::new(None));
        let sink = Rc::clone(&read);
        let router = Router::new(
            at("/about"),
            move |route: &AppRoute, ctx: &dyn BuildContext| {
                *sink.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
                page(route, ctx)
            },
        )
        .restore(restore)
        .guard(move |navigation| {
            if navigation.to().to_path().as_str() == refuses {
                Guard::Refuse
            } else {
                Guard::Allow
            }
        });
        let mut host = HeadlessHost::new(HeadlessWindow::new(200, 200));
        host.attach(&router).expect("a fresh window");
        let _ = host.pump(FRAME);
        let router = read.take().expect("a page was built");
        router.parked().len()
    };
    assert_eq!(open("/search/item/2"), 1);
    assert_eq!(open("/search"), 0);
}
