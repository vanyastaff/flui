//! What the scopes in a branched run hear of the edit that takes the run, or a
//! slot of it, off.

use super::*;

#[derive(Routable, Debug, Clone, PartialEq)]
enum Site {
    #[route("/")]
    Home,
    #[nest("/tabs", branches)]
    Tabs(Nested<Tab>),
    #[route("/other")]
    Other,
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum Tab {
    #[nest("/one")]
    One(Nested<PageRoute>),
    #[nest("/two")]
    Two(Nested<PageRoute>),
    #[nest("/user/:user")]
    User { user: u32, route: Nested<PageRoute> },
    #[nest("/deep/:deep", branches)]
    Deep { deep: u32, route: Nested<Section> },
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum Section {
    #[nest("/new")]
    New(Nested<PageRoute>),
    #[nest("/sale")]
    Sale(Nested<PageRoute>),
}

/// The router, and the scopes that heard their page leave.
#[derive(Default)]
struct LeaveLog {
    router: RefCell<Option<RouterHandle<Site>>>,
    heard: RefCell<Vec<String>>,
    /// Run once by the next scope that hears, after it is recorded.
    does: RefCell<Option<Box<dyn FnOnce()>>>,
}

impl LeaveLog {
    fn hears(self: &Rc<Self>, name: String, child: impl IntoView) -> BoxedView {
        let leave_log = Rc::clone(self);
        PopScope::new(child)
            .on_pop_invoked(move |_ctx, pop| {
                assert_eq!(pop.outcome(), PopOutcome::Popped);
                leave_log.heard.borrow_mut().push(name.clone());
                let does = leave_log.does.borrow_mut().take();
                if let Some(does) = does {
                    does();
                }
            })
            .boxed()
    }

    fn tab(self: &Rc<Self>, name: String) -> BoxedView {
        let leave_log = Rc::clone(self);
        let shell = name.clone();
        let outlet = Outlet::new(move |route: &PageRoute, _: &dyn BuildContext| {
            let name = format!("{name}{}", route.to_path());
            leave_log.hears(name, SizedBox::new(10.0, 10.0))
        });
        self.hears(shell, outlet)
    }

    fn sections(self: &Rc<Self>, name: String, keeps: bool) -> BoxedView {
        let (leave_log, under) = (Rc::clone(self), name.clone());
        let page = move |section: &Section, _: &dyn BuildContext| match section {
            Section::New(_) => leave_log.tab(format!("{under}/new")),
            Section::Sale(_) => leave_log.tab(format!("{under}/sale")),
        };
        let shown = if keeps {
            Branches::new(page).boxed()
        } else {
            Outlet::new(page).boxed()
        };
        self.hears(name, shown)
    }

    fn tabs(self: &Rc<Self>, keeps: bool) -> BoxedView {
        let leave_log = Rc::clone(self);
        let page = move |tab: &Tab, _: &dyn BuildContext| match tab {
            Tab::One(_) => leave_log.tab("one".to_owned()),
            Tab::Two(_) => leave_log.tab("two".to_owned()),
            Tab::User { user, .. } => leave_log.tab(format!("user/{user}")),
            Tab::Deep { deep, .. } => leave_log.sections(format!("deep/{deep}"), keeps),
        };
        let shown = if keeps {
            Branches::new(page).boxed()
        } else {
            Outlet::new(page).boxed()
        };
        self.hears("tabs".to_owned(), shown)
    }
}

/// The application on `/`, with its branches in `Branches` or in an `Outlet`,
/// and a guard that refuses `/tabs/user/3` once `closed` says so.
struct Opened {
    t: Tester,
    leave_log: Rc<LeaveLog>,
    closed: Rc<Cell<bool>>,
}

impl Opened {
    fn new(keeps: bool) -> Self {
        let leave_log = Rc::new(LeaveLog::default());
        let closed = Rc::new(Cell::new(false));
        let (built, shut) = (Rc::clone(&leave_log), Rc::clone(&closed));
        let router = Router::new(Site::Home, move |route: &Site, ctx: &dyn BuildContext| {
            *built.router.borrow_mut() = Router::<Site>::of(ctx).ok();
            match route {
                Site::Home => SizedBox::new(10.0, 10.0).boxed(),
                Site::Tabs(_) => built.tabs(keeps),
                Site::Other => built.hears("other".to_owned(), SizedBox::new(10.0, 10.0)),
            }
        })
        .guard(move |navigation| {
            let to = navigation.to().to_path();
            if shut.get() && to.as_str().starts_with("/tabs/user/3") {
                Guard::Refuse
            } else {
                Guard::Allow
            }
        });
        let mut t = Tester::mount(router);
        t.pump_for(FRAME);
        Self {
            t,
            leave_log,
            closed,
        }
    }

    fn router(&self) -> RouterHandle<Site> {
        let router = self.leave_log.router.borrow().clone();
        router.expect("a page was built")
    }

    fn settle(&mut self) {
        self.t.settle();
    }

    fn go(&mut self, location: &str) {
        assert_eq!(self.router().go(location), Ok(()));
        self.settle();
    }

    fn push(&mut self, location: &str) {
        let route = Site::parse(location).expect("a location of the site");
        assert_eq!(self.router().push(route), Ok(()));
        self.settle();
    }

    /// On `/`, then the last of `stack`, each pushed over the one before.
    fn on(stack: &[&str], keeps: bool) -> Self {
        let mut app = Self::new(keeps);
        for location in stack {
            app.push(location);
        }
        app.leave_log.heard.borrow_mut().clear();
        app
    }

    /// The scopes `edit` told, in order, before a frame ran.
    fn told_by(&self, edit: impl FnOnce(&RouterHandle<Site>)) -> Vec<String> {
        edit(&self.router());
        self.leave_log.heard.take()
    }

    fn stack(&self) -> Vec<String> {
        let stack = self.router().stack();
        stack.iter().map(|it| it.to_path().to_string()).collect()
    }
}

#[test]
fn a_go_that_takes_a_branched_run_off_tells_the_branch_shown() {
    for keeps in [false, true] {
        let mut app = Opened::new(keeps);
        app.go("/tabs/one/item/1");
        app.go("/tabs/two/item/2");
        app.leave_log.heard.borrow_mut().clear();
        let heard = app.told_by(|router| assert_eq!(router.go("/"), Ok(())));
        // The branch parked is dropped, not popped.
        assert_eq!(heard, ["two/item/2", "two/", "two", "tabs"], "{keeps}");
        assert_eq!(app.stack(), ["/"]);
        app.t.finish();
    }
}

/// Each edit tells the same scopes in the same order whether `Branches` shows
/// the shells or an `Outlet` does.
///
/// Red-check: a slot leaves with nobody told.
/// ```diff
/// src/router/placement.rs
/// -                 slots && self.tell_slots(run)
/// +                 false
/// ```
#[test]
fn a_go_that_takes_a_slot_off_tells_its_pages_and_its_shell() {
    let on_two = &["/tabs/user/7", "/tabs/user/3", "/tabs/user/3/item/1"][..];
    let of_three = &["user/3/item/1", "user/3/", "user/3"][..];
    let cases: [(&str, &[&str], &str, &[&str]); 7] = [
        ("the slot alone", on_two, "/tabs/user/7", of_three),
        (
            "for a page of the slot below",
            on_two,
            "/tabs/user/7/item/1",
            of_three,
        ),
        (
            "with a page of the slot below",
            &["/tabs/user/7", "/tabs/user/7/item/1", "/tabs/user/3"],
            "/tabs/user/7",
            &["user/3/", "user/3", "user/7/item/1"],
        ),
        (
            "two slots",
            &["/tabs/user/7", "/tabs/user/3", "/tabs/user/5"],
            "/tabs/user/7",
            &["user/5/", "user/5", "user/3/", "user/3"],
        ),
        (
            "a slot that holds branches",
            &["/tabs/deep/1/new", "/tabs/deep/2/new"],
            "/tabs/deep/1/new",
            &["deep/2/new/", "deep/2/new", "deep/2"],
        ),
        (
            "with the run around it",
            on_two,
            "/",
            &[
                "user/3/item/1",
                "user/3/",
                "user/3",
                "user/7/",
                "user/7",
                "tabs",
            ],
        ),
        ("replaced", on_two, "/tabs/user/8", &[]),
    ];
    for (case, stack, to, expected) in cases {
        for keeps in [false, true] {
            let mut app = Opened::on(stack, keeps);
            let heard = app.told_by(|router| assert_eq!(router.go(to), Ok(())));
            assert_eq!(heard, expected, "{case}, with `Branches`: {keeps}");
            assert_eq!(app.stack().last().map(String::as_str), Some(to), "{case}");
            app.settle();
            assert!(app.leave_log.heard.take().is_empty(), "{case}: told once");
            app.t.finish();
        }
    }
}

#[test]
fn a_recheck_that_cuts_a_slot_tells_it() {
    for keeps in [false, true] {
        let app = Opened::on(
            &["/tabs/user/7", "/tabs/user/3", "/tabs/user/3/item/1"],
            keeps,
        );
        app.closed.set(true);
        let heard = app.told_by(|router| assert_eq!(router.recheck(), Ok(Recheck::Cut)));
        let expected = ["user/3/item/1", "user/3/", "user/3"];
        assert_eq!(heard, expected, "with `Branches`: {keeps}");
        assert_eq!(app.stack(), ["/", "/tabs/user/7"]);
        app.t.finish();
    }
}

#[test]
fn a_scope_of_a_slot_may_navigate_as_it_hears_and_a_panic_there_keeps_the_rest() {
    let stack = &["/tabs/user/7", "/tabs/user/3", "/tabs/user/3/item/1"];
    let of_three = ["user/3/item/1", "user/3/", "user/3"];
    let app = Opened::on(stack, true);
    let router = app.router();
    *app.leave_log.does.borrow_mut() = Some(Box::new(move || {
        assert_eq!(router.go("/"), Ok(()));
    }));
    let heard = app.told_by(|router| assert_eq!(router.go("/tabs/user/7"), Ok(())));
    let mut expected = of_three.to_vec();
    expected.extend(["user/7/", "user/7", "tabs"]);
    assert_eq!(heard, expected);
    assert_eq!(app.stack(), ["/"]);
    app.t.finish();

    let app = Opened::on(stack, true);
    *app.leave_log.does.borrow_mut() = Some(Box::new(|| panic!("a scope fails")));
    let heard = app.told_by(|router| {
        let went = flui_foundation::panic::catch(|| router.go("/tabs/user/7"));
        assert!(went.is_err(), "the panic of the scope is resumed");
    });
    assert_eq!(heard, of_three);
    assert_eq!(app.stack(), ["/", "/tabs/user/7"]);
    let heard = app.told_by(|router| assert_eq!(router.go("/"), Ok(())));
    assert_eq!(heard, ["user/7/", "user/7", "tabs"]);
    app.t.finish();
}

/// Red-check: the slot's scopes wait for the next edit, and `Branches` drops
/// them before it.
/// ```diff
/// src/router/placement.rs
/// -         if failure.is_held() {
/// +         if false {
/// ```
#[test]
fn a_page_above_that_panics_as_it_leaves_keeps_nothing_from_a_slot() {
    let mut app = Opened::on(&["/tabs/user/7", "/tabs/user/3", "/other"], true);
    *app.leave_log.does.borrow_mut() = Some(Box::new(|| panic!("a scope fails")));
    let heard = app.told_by(|router| {
        let went = flui_foundation::panic::catch(|| router.go("/tabs/user/7"));
        assert!(went.is_err(), "the panic of the scope is resumed");
    });
    assert_eq!(heard, ["other", "user/3/", "user/3"]);
    app.settle();
    app.go("/");
    assert_eq!(app.leave_log.heard.take(), ["user/7/", "user/7", "tabs"]);
    app.t.finish();
}
