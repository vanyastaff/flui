//! What the scopes in a branched run hear of the edit that takes the run off.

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

    fn tab(self: &Rc<Self>, name: &'static str) -> BoxedView {
        let left = Rc::clone(self);
        let outlet = Outlet::new(move |route: &PageRoute, _: &dyn BuildContext| {
            let name = format!("{name}{}", route.to_path());
            left.hears(name, SizedBox::new(10.0, 10.0))
        });
        self.hears(name.to_owned(), outlet)
    }

    fn tabs(self: &Rc<Self>, keeps: bool) -> BoxedView {
        let left = Rc::clone(self);
        let page = move |tab: &Tab, _: &dyn BuildContext| match tab {
            Tab::One(_) => left.tab("one"),
            Tab::Two(_) => left.tab("two"),
        };
        let shown = if keeps {
            Branches::new(page).boxed()
        } else {
            Outlet::new(page).boxed()
        };
        self.hears("tabs".to_owned(), shown)
    }
}

#[test]
fn a_go_that_takes_a_branched_run_off_tells_the_branch_shown() {
    for keeps in [false, true] {
        let left = Rc::new(Left::default());
        let built = Rc::clone(&left);
        let router = Router::new(Site::Home, move |route: &Site, ctx: &dyn BuildContext| {
            *built.router.borrow_mut() = Router::<Site>::of(ctx).ok();
            match route {
                Site::Home => SizedBox::new(10.0, 10.0).boxed(),
                Site::Tabs(_) => built.tabs(keeps),
            }
        });
        let mut t = Tester::mount(router);
        t.pump_for(FRAME);
        let router = left.router.borrow().clone().expect("a page was built");
        for location in ["/tabs/one/item/1", "/tabs/two/item/2"] {
            assert_eq!(router.go(location), Ok(()));
            for _ in 0..10 {
                t.pump_for(FRAME);
            }
        }
        left.heard.borrow_mut().clear();
        assert_eq!(router.go("/"), Ok(()));
        // The branch parked is dropped, not popped.
        let heard = ["two/item/2", "two/", "two", "tabs"];
        assert_eq!(left.heard.take(), heard, "with `Branches`: {keeps}");
        assert_eq!(router.stack(), [Site::Home]);
        t.finish();
    }
}
