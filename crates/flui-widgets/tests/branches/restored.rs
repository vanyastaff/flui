//! A Router opened on a saved stack and what was parked in it.

use flui_widgets::{ParkedRun, ParkedRunError};

use super::*;

/// A parked run of `locations`, in the branched run of depth `depth` that starts
/// at the parent's entry `place`.
pub(super) fn parked(place: usize, depth: usize, locations: &[&str]) -> ParkedRun<AppRoute> {
    ParkedRun::new(place, depth, locations.iter().map(|it| at(it)).collect())
}

pub(super) fn stack(locations: &[&str]) -> Restore<AppRoute> {
    Restore::new(locations.iter().map(|it| at(it)).collect())
}

/// `run` built from what an application reads of it.
fn rewritten_run(run: &ParkedRun<AppRoute>) -> ParkedRun<AppRoute> {
    let mut written = ParkedRun::new(run.at(), run.depth(), run.entries().to_vec());
    for start in run.run_starts() {
        written.start_run(*start).expect("what a Router reads fits");
    }
    for inside in run.parked() {
        let fits = written.park(rewritten_run(inside));
        fits.expect("what a Router reads fits");
    }
    written
}

impl App {
    /// What an application saves of the Router, put together again from its
    /// parts.
    pub(super) fn saved(&self) -> Restore<AppRoute> {
        let saved = self.router().save();
        let mut written = Restore::new(saved.stack().to_vec());
        for start in saved.run_starts() {
            written.start_run(*start).expect("what a Router reads fits");
        }
        for run in saved.parked() {
            let fits = written.park(rewritten_run(run));
            fits.expect("what a Router reads fits");
        }
        assert_eq!(format!("{written:?}"), format!("{saved:?}"));
        written
    }

    /// The stack, the run starts and what is parked in it, printed.
    pub(super) fn state(&self) -> String {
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
        let saved = app.router().save();
        let runs = saved.parked();
        assert_eq!(runs.len(), 1);
        assert_eq!((runs[0].at(), runs[0].depth()), (1, 1));
        assert_eq!(runs[0].entries(), [at("/"), at("/item/1")]);

        let mut reopened = App::restoring(app.saved());
        assert_eq!(reopened.state(), app.state());
        assert_eq!(reopened.stack(), ["/about", "/search", "/search/item/2"]);
        // `Branches` keeps the pages of every tab, those restored included.
        let mounted = reopened
            .page_log
            .mounted
            .borrow()
            .contains_key("feed/item/1");
        assert_eq!(mounted, keeps);
        reopened.push("/");
        assert_eq!(reopened.stack(), ["/about", "/", "/item/1"]);
        assert_eq!(reopened.current(), ["feed/item/1"]);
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
    let tabs = app
        .page_log
        .tabs
        .borrow()
        .clone()
        .expect("the tabs' handle");
    // The branched run inside, by its place in the handle's own stack.
    let saved = tabs.save();
    let inside = saved.parked();
    assert_eq!((inside[0].at(), inside[0].depth()), (0, 1));
    assert_eq!(inside[0].entries().len(), 2);

    app.push("/search");
    assert_eq!(
        tabs.save().parked().len(),
        0,
        "the tabs' own branches are above it"
    );
    let saved = app.router().save();
    let runs = saved.parked();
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
    app.page_log.refuses.borrow_mut().push("/item/1");
    let refused = app.router().push(at("/"));
    assert!(matches!(refused, Err(RouterError::Refused { .. })));
    assert_eq!(app.router().recheck(), Ok(Recheck::Cut));
    assert_eq!(app.router().save().parked()[0].entries(), [at("/")]);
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
        let window = TestWindow::new(WindowSpec::new(200, 200));
        let mut t = Tester::mount_in(router, window);
        t.pump_for(FRAME);
        let router = read.take().expect("a page was built");
        let len = router.save().parked().len();
        t.finish();
        len
    };
    assert_eq!(open("/search/item/2"), 1);
    assert_eq!(open("/search"), 0);
}

/// `Branches` builds the pages of a tab it does not show, so what is parked is
/// guarded before the first frame.
#[test]
fn a_restored_parked_run_is_cut_before_a_page_of_it_is_built() {
    // What the guard refuses, or redirects, and what is parked then.
    let cases = [
        ("/item/1", r#"[["/"], ["/shop", "/shop/item/3"]]"#, 1),
        ("/", r#"[["/shop", "/shop/item/3"]]"#, 1),
        (
            "/shop/sale",
            r#"[["/", "/item/1", "/item/2"], ["/shop", "/shop/item/3"]]"#,
            0,
        ),
        ("/shop", r#"[["/", "/item/1", "/item/2"]]"#, 0),
    ];
    for (refused, left, inside) in cases {
        for (keeps, redirects) in [(false, false), (true, false), (true, true)] {
            KEEPS.set(keeps);
            let mut restore = stack(&["/search"]);
            let feed = parked(0, 1, &["/", "/item/1", "/item/2"]);
            restore.park(feed).expect("it fits");
            let mut shop = parked(0, 1, &["/shop", "/shop/item/3"]);
            shop.park(parked(0, 2, &["/shop/sale"])).expect("it fits");
            restore.park(shop).expect("it fits");
            let page_log = PageLog::default();
            page_log.refuses.borrow_mut().push(refused);
            page_log.redirects.set(redirects);
            let app = App::opening(restore, page_log);
            KEEPS.set(false);

            let case = format!("{refused}, kept: {keeps}, redirected: {redirects}");
            assert_eq!(app.stack(), ["/search"], "{case}");
            let saved = app.router().save();
            let runs = saved.parked();
            let paths = |run: &ParkedRun<AppRoute>| -> Vec<String> {
                let entries = run.entries().iter();
                entries.map(|it| it.to_path().to_string()).collect()
            };
            let parked: Vec<_> = runs.iter().map(paths).collect();
            assert_eq!(format!("{parked:?}"), left, "{case}");
            let shops = runs.iter().map(|run| run.parked().len()).sum::<usize>();
            assert_eq!(shops, inside, "{case}");
            let page = match refused {
                "/" => "feed/",
                "/shop" => "new/",
                "/shop/sale" => "sale/",
                _ => "feed/item/1",
            };
            assert!(!app.page_log.pages.borrow().contains_key(page), "{case}");
        }
    }
}

/// Entries that one above them hides are not opened, so what is parked is
/// checked against the runs without them.
#[test]
fn a_parked_run_fits_the_runs_the_router_opens_on() {
    use ParkedRunError::{ActiveBranch, NoBranchedRun};
    let sale = &["/shop/sale"][..];
    let mut restore = stack(&["/shop", "/search", "/shop/item/1"]);
    for inside in [1, 2] {
        let refused = NoBranchedRun {
            at: inside,
            depth: 2,
        };
        assert_eq!(restore.park(parked(inside, 2, sale)), Err(refused));
    }
    // Hidden, though it is of a branched variant.
    let mut covered = stack(&["/shop", "/search"]);
    let refused = NoBranchedRun { at: 0, depth: 2 };
    assert_eq!(covered.park(parked(0, 2, sale)), Err(refused));
    restore.park(parked(0, 2, sale)).expect("the one shop");
    let app = App::restoring(restore);
    assert_eq!(app.stack(), ["/shop", "/shop/item/1"]);
    assert_eq!(app.router().save().parked().len(), 1);
    let _fits = app.saved();

    let mut restore = stack(&["/shop", "/shop/sale", "/search", "/shop/item/1"]);
    assert_eq!(
        restore.park(parked(0, 2, &["/shop/item/9"])),
        Err(ActiveBranch { branch: 0 })
    );
    // The branch shown is that of the run's top entry.
    let mut restore = stack(&["/team/1", "/team/1/sale", "/about"]);
    assert_eq!(
        restore.park(parked(1, 2, &["/team/1/sale/item/1"])),
        Err(ActiveBranch { branch: 1 })
    );
    restore.park(parked(1, 2, &["/team/1"])).expect("it fits");
}

/// A branch is parked once for each run it is a branch of.
#[test]
fn one_branch_parks_in_two_runs() {
    let mut restore = stack(&["/search", "/about", "/shop"]);
    restore.park(parked(0, 1, &["/"])).expect("the lower tabs");
    restore.park(parked(2, 1, &["/"])).expect("the upper tabs");
    // The search is the tabs' branch 1, and the sale the shop's.
    restore.park(parked(2, 1, &["/search"])).expect("it fits");
    restore
        .park(parked(2, 2, &["/shop/sale"]))
        .expect("it fits");
    let before = format!("{restore:?}");
    let app = App::restoring(restore);
    assert_eq!(app.state(), before);
}

/// Of a parked run too, the entries that one above them hides do not open.
#[test]
fn a_restored_parked_run_opens_one_branch_of_each_run_inside_it() {
    let mut restore = stack(&["/search"]);
    let shop = parked(0, 1, &["/shop", "/shop/sale"]);
    restore.park(shop).expect("it fits");
    let app = App::restoring(restore);
    assert_eq!(
        app.router().save().parked()[0].entries(),
        [at("/shop/sale")]
    );
}

/// The guard may leave out the bottom entry a parked run is attached by.
#[test]
fn a_restored_parked_run_stays_with_what_is_left_of_its_branched_run() {
    let mut restore = stack(&["/", "/item/1"]);
    restore.park(parked(0, 1, &["/search"])).expect("it fits");
    let page_log = PageLog::default();
    page_log.refuses.borrow_mut().push("/");
    let app = App::opening(restore, page_log);
    assert_eq!(app.stack(), ["/item/1"]);
    let saved = app.router().save();
    let runs = saved.parked();
    assert_eq!((runs.len(), runs[0].at()), (1, 0));
    assert_eq!(runs[0].entries(), [at("/search")]);
}

/// A handle of a run that is itself parked reads what is parked inside it.
#[test]
fn a_handle_of_a_parked_run_reads_what_is_parked_in_it() {
    let mut app = App::open(&["/library"]);
    app.push("/library/sale");
    let library = app.page_log.library.borrow().clone().expect("the handle");
    let read = |library: &RouterHandle<LibraryRoute>| {
        let saved = library.save();
        let runs = saved.parked();
        assert_eq!(runs.len(), 1);
        (runs[0].at(), runs[0].depth(), runs[0].entries().to_vec())
    };
    let shown = read(&library);
    assert_eq!((shown.0, shown.1, shown.2.len()), (0, 1, 1));
    app.push("/search");
    assert_eq!(read(&library), shown);
}

/// The guard hears of what is parked after the stack, an outer run before those
/// inside it, for the cause the stack has.
#[test]
fn a_restored_parked_run_is_guarded_after_the_stack() {
    let mut restore = stack(&["/search", "/search/item/2"]);
    let mut shop = parked(0, 1, &["/shop"]);
    shop.park(parked(0, 2, &["/shop/sale"])).expect("it fits");
    restore.park(shop).expect("it fits");
    restore.park(parked(0, 1, &["/"])).expect("it fits");
    let app = App::restoring(restore);
    let asked = app.page_log.opened.take();
    let expected = ["/search", "/search/item/2", "/shop", "/shop/sale", "/"];
    let expected = expected.map(|it| (it.to_owned(), NavigationCause::Restore));
    assert_eq!(asked, expected);
}

thread_local! {
    /// How often a [`Shop`] was printed or compared.
    static SHOPS_READ: Cell<u32> = const { Cell::new(0) };
}

/// The parameter of a branched run's prefix, which counts how often it is read.
#[derive(Debug, Clone)]
struct Shop(u32);

impl std::fmt::Display for Shop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        SHOPS_READ.set(SHOPS_READ.get() + 1);
        self.0.fmt(f)
    }
}

impl std::str::FromStr for Shop {
    type Err = std::num::ParseIntError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.parse().map(Self)
    }
}

impl PartialEq for Shop {
    fn eq(&self, other: &Self) -> bool {
        SHOPS_READ.set(SHOPS_READ.get() + 1);
        self.0 == other.0
    }
}

impl Eq for Shop {}

#[derive(Routable, Debug, Clone, PartialEq)]
enum MallRoute {
    #[nest("/shop/:shop", branches)]
    Shop { shop: Shop, tab: Nested<TabRoute> },
}

/// What a run of a restore reads does not grow with the stack around it: twice
/// the shops, each with a parked tab, read their prefixes about twice as often, and
/// not four times.
///
/// Red-check: each run reads the whole level again.
/// ```diff
/// src/router/restore.rs
/// -        let placed = if let Some(placed) = self.placed.get() {
/// +        let placed = if let Some(placed) = None {
/// ```
#[test]
fn a_restore_reads_its_stack_once_for_all_that_is_parked() {
    let reads = |shops: u32| {
        let at = |shop: u32, tab: &str| -> MallRoute {
            MallRoute::parse(&format!("/shop/{shop}{tab}")).expect("a location")
        };
        let mut restore = Restore::new((0..shops).map(|shop| at(shop, "")).collect());
        let parked: Vec<_> = (0..shops)
            .map(|shop| ParkedRun::new(shop as usize, 1, vec![at(shop, "/search")]))
            .collect();
        SHOPS_READ.set(0);
        for run in parked {
            restore.park(run).expect("the run fits");
        }
        SHOPS_READ.get()
    };
    let (some, twice) = (reads(16), reads(32));
    assert!(some > 0, "a prefix is read");
    assert!(twice < 3 * some, "{some} reads grew to {twice}");
}
