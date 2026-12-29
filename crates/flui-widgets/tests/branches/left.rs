//! What the scopes in a branched run hear of the edit that takes the run, or a
//! slot of it, off.

use super::*;

#[derive(Routable, Debug, Clone, PartialEq)]
enum Site {
    #[route("/")]
    Home,
    #[nest("/tabs", branches)]
    Tabs(Nested<Tab>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum Tab {
    #[nest("/one")]
    One(Nested<PageRoute>),
    #[nest("/two")]
    Two(Nested<PageRoute>),
    #[nest("/user/:user")]
    User { user: u32, route: Nested<PageRoute> },
}

/// The router, and the scopes that heard their page leave.
#[derive(Default)]
struct Left {
    router: RefCell<Option<RouterHandle<Site>>>,
    heard: RefCell<Vec<String>>,
}

impl Left {
    fn hears(self: &Rc<Self>, name: String, child: impl IntoView) -> BoxedView {
        let left = Rc::clone(self);
        PopScope::new(child)
            .on_pop_invoked(move |_ctx, pop| {
                assert_eq!(pop.outcome(), PopOutcome::Popped);
                left.heard.borrow_mut().push(name.clone());
            })
            .boxed()
    }

    fn tab(self: &Rc<Self>, name: String) -> BoxedView {
        let left = Rc::clone(self);
        let shell = name.clone();
        let outlet = Outlet::new(move |route: &PageRoute, _: &dyn BuildContext| {
            let name = format!("{name}{}", route.to_path());
            left.hears(name, SizedBox::new(10.0, 10.0))
        });
        self.hears(shell, outlet)
    }

    fn tabs(self: &Rc<Self>, keeps: bool) -> BoxedView {
        let left = Rc::clone(self);
        let page = move |tab: &Tab, _: &dyn BuildContext| match tab {
            Tab::One(_) => left.tab("one".to_owned()),
            Tab::Two(_) => left.tab("two".to_owned()),
            Tab::User { user, .. } => left.tab(format!("user/{user}")),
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
    left: Rc<Left>,
    closed: Rc<Cell<bool>>,
}

impl Opened {
    fn new(keeps: bool) -> Self {
        let left = Rc::new(Left::default());
        let closed = Rc::new(Cell::new(false));
        let (built, shut) = (Rc::clone(&left), Rc::clone(&closed));
        let router = Router::new(Site::Home, move |route: &Site, ctx: &dyn BuildContext| {
            *built.router.borrow_mut() = Router::<Site>::of(ctx).ok();
            match route {
                Site::Home => SizedBox::new(10.0, 10.0).boxed(),
                Site::Tabs(_) => built.tabs(keeps),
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
        Self { t, left, closed }
    }

    fn router(&self) -> RouterHandle<Site> {
        let router = self.left.router.borrow().clone();
        router.expect("a page was built")
    }

    fn settle(&mut self) {
        for _ in 0..10 {
            self.t.pump_for(FRAME);
        }
    }

    fn go(&mut self, location: &str) {
        assert_eq!(self.router().go(location), Ok(()));
        self.settle();
    }

    fn push(&mut self, location: &str) {
        let route = Site::from_url(&location.parse().expect("a location"));
        let route = route.expect("a location of the site");
        assert_eq!(self.router().push(route), Ok(()));
        self.settle();
    }

    /// The pages of `/tabs/user/7` under those of `/tabs/user/3`.
    fn on_two_users(keeps: bool) -> Self {
        let mut app = Self::new(keeps);
        app.go("/tabs/user/7");
        app.push("/tabs/user/3");
        app.push("/tabs/user/3/item/1");
        app.left.heard.borrow_mut().clear();
        app
    }

    /// The scopes `edit` told, in order, before a frame ran.
    fn told_by(&self, edit: impl FnOnce(&RouterHandle<Site>)) -> Vec<String> {
        edit(&self.router());
        self.left.heard.take()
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
        app.left.heard.borrow_mut().clear();
        let heard = app.told_by(|router| assert_eq!(router.go("/"), Ok(())));
        // The branch parked is dropped, not popped.
        assert_eq!(heard, ["two/item/2", "two/", "two", "tabs"], "{keeps}");
        assert_eq!(app.stack(), ["/"]);
        app.t.finish();
    }
}

/// Red-check: the slot leaves with nobody told.
/// ```diff
/// src/router/edit.rs
/// -         self.tell_slots(&mut retired.0, &mut failure);
/// +         let _ = &mut retired;
/// ```
#[test]
fn a_go_that_takes_a_slot_off_tells_its_pages_and_its_shell() {
    for keeps in [false, true] {
        let mut app = Opened::on_two_users(keeps);
        let heard = app.told_by(|router| assert_eq!(router.go("/tabs/user/7"), Ok(())));
        let expected = ["user/3/item/1", "user/3/", "user/3"];
        assert_eq!(heard, expected, "with `Branches`: {keeps}");
        assert_eq!(app.stack(), ["/", "/tabs/user/7"]);
        app.settle();
        assert_eq!(app.left.heard.take(), Vec::<String>::new());
        app.t.finish();
    }
}

/// Red-check: a slot is told as a part of the page around it alone.
/// ```diff
/// src/router/placement.rs
/// -         inside.push(Inside::Slot(part.clone()));
/// +         let _ = part;
/// ```
#[test]
fn a_go_that_takes_a_run_off_with_two_slots_tells_each_shell_after_its_pages() {
    for keeps in [false, true] {
        let app = Opened::on_two_users(keeps);
        let heard = app.told_by(|router| assert_eq!(router.go("/"), Ok(())));
        let expected = [
            "user/3/item/1",
            "user/3/",
            "user/3",
            "user/7/",
            "user/7",
            "tabs",
        ];
        assert_eq!(heard, expected, "with `Branches`: {keeps}");
        app.t.finish();
    }
}

/// Red-check: the cut of a guard tells nobody in the slot.
/// ```diff
/// src/router/recheck.rs
/// -         self.tell_slots(&mut retired.0, &mut first);
/// +         let _ = &mut retired;
/// ```
#[test]
fn a_recheck_that_cuts_a_slot_tells_it() {
    for keeps in [false, true] {
        let app = Opened::on_two_users(keeps);
        app.closed.set(true);
        let heard = app.told_by(|router| assert_eq!(router.recheck(), Ok(Recheck::Cut)));
        let expected = ["user/3/item/1", "user/3/", "user/3"];
        assert_eq!(heard, expected, "with `Branches`: {keeps}");
        assert_eq!(app.stack(), ["/", "/tabs/user/7"]);
        app.t.finish();
    }
}

/// Red-check: a slot that another takes the place of is told as if it popped.
/// ```diff
/// src/router/placement.rs
/// -             if let Some(within) = within.filter(|within| self.is_cut(*within, old)) {
/// +             if let Some(within) = within {
/// ```
#[test]
fn a_slot_a_go_replaces_hears_nothing() {
    for keeps in [false, true] {
        let mut app = Opened::on_two_users(keeps);
        let heard = app.told_by(|router| assert_eq!(router.go("/tabs/user/8"), Ok(())));
        assert_eq!(heard, Vec::<String>::new(), "with `Branches`: {keeps}");
        assert_eq!(app.stack(), ["/", "/tabs/user/8"]);
        app.settle();
        assert_eq!(app.left.heard.take(), Vec::<String>::new());
        app.t.finish();
    }
}
