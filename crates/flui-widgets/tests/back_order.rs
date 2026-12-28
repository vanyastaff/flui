//! What one Back takes, in which order (ADR-0443 §3), for each way a Back
//! reaches the application: the Back key, a system Back and a
//! `NavigationOp::Pop`.
//!
//! # Scenarios
//!
//! A table of applications, each with what every Back in turn leaves: a run, a
//! branch, a popup, a shell that refuses, and Routers built in a page or in a
//! shell's chrome, one of them hidden. The window's `handles_back` answers for a
//! Router beside the one that holds the focus. A Router under a global key
//! takes Backs while it is in a page, and none while it is beside the Back root.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::Offset;
use flui_foundation::{ChangeNotifier, IdMint, Listenable, PressId};
use flui_interaction::testing::input::KeyEventBuilder;
use flui_platform::PlatformInput;
use flui_platform::input::keyboard::{Code, Key, KeyPress, KeyState, NamedKey};
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_testing::replay::PointerScript;
use flui_view::navigation::{NavigationIntent, NavigationOp};
use flui_widgets::prelude::*;
use flui_widgets::{
    AnimatedBuilder, Column, Nested, Offstage, Outlet, PageHandle, PopScope, PopupRoute, Restore,
    Row, SizedBox, WidgetsApp,
};

const FRAME: Duration = Duration::from_millis(50);

#[derive(Routable, Debug, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    /// A page with Routers of its own.
    #[route("/flow")]
    Flow,
    #[nest("/settings")]
    Settings(Nested<PaneRoute>),
    #[nest("/tabs", branches)]
    Tabs(Nested<TabRoute>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum PaneRoute {
    #[route("/")]
    Index,
    #[route("/more")]
    More,
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum TabRoute {
    #[nest("/feed")]
    Feed(Nested<PaneRoute>),
    #[nest("/search")]
    Search(Nested<PaneRoute>),
}

/// The pages of a Router built in a page.
#[derive(Routable, Debug, Clone, PartialEq)]
enum StepRoute {
    #[route("/")]
    First,
    #[route("/second")]
    Second,
}

type Captured<R> = Rc<RefCell<Option<RouterHandle<R>>>>;

/// What the pages of the application saw, and how they are built.
#[derive(Default)]
struct Seen {
    router: Captured<AppRoute>,
    /// The innermost page built last.
    page: RefCell<Option<PageHandle>>,
    /// The Routers of the `Flow` page, or of the settings' chrome.
    steps: Vec<Captured<StepRoute>>,
    /// Whether those Routers are kept out of sight.
    hidden: bool,
    /// Whether the scope of the settings' shell refuses.
    refuses: bool,
}

impl Seen {
    /// The paths on the stack, then the depth of each inner Router.
    fn state(&self) -> String {
        let router = self.router.borrow();
        let stack = router.as_ref().expect("a page was built").stack();
        let stack: Vec<_> = stack.iter().map(|it| it.to_path().to_string()).collect();
        let steps: Vec<_> = self.steps.iter().map(depth).collect();
        format!("{} {steps:?}", stack.join(" "))
    }

    fn steps(&self) -> Vec<BoxedView> {
        self.steps
            .iter()
            .map(|captured| {
                if self.hidden {
                    Offstage::new().child(steps(captured)).boxed()
                } else {
                    steps(captured)
                }
            })
            .collect()
    }
}

fn depth(captured: &Captured<StepRoute>) -> usize {
    let router = captured.borrow();
    router.as_ref().expect("a step was built").stack().len()
}

/// A Router built in a page, open on its second step.
fn steps(captured: &Captured<StepRoute>) -> BoxedView {
    let captured = Rc::clone(captured);
    let router = Router::new(StepRoute::First, move |_, ctx: &dyn BuildContext| {
        *captured.borrow_mut() = Router::<StepRoute>::of(ctx).ok();
        SizedBox::new(100.0, 100.0).boxed()
    })
    .restore(Restore::new(vec![StepRoute::First, StepRoute::Second]));
    SizedBox::new(100.0, 100.0).child(router).boxed()
}

fn panes(seen: &Rc<Seen>) -> BoxedView {
    let seen = Rc::clone(seen);
    Outlet::new(move |_: &PaneRoute, ctx: &dyn BuildContext| {
        *seen.page.borrow_mut() = PageHandle::of(ctx);
        SizedBox::new(100.0, 100.0).boxed()
    })
    .boxed()
}

fn application(seen: &Rc<Seen>, stack: &[&str]) -> WidgetsApp {
    let seen = Rc::clone(seen);
    let stack = stack.iter().map(|it| at(it)).collect();
    let page = move |route: &AppRoute, ctx: &dyn BuildContext| {
        *seen.router.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        match route {
            AppRoute::Home => SizedBox::new(100.0, 100.0).boxed(),
            AppRoute::Flow => Row::new(seen.steps()).boxed(),
            AppRoute::Settings(_) => {
                let mut chrome = seen.steps();
                let panes = SizedBox::new(100.0, 100.0).child(panes(&seen));
                chrome.push(panes.boxed());
                PopScope::new(Row::new(chrome))
                    .can_pop(!seen.refuses)
                    .boxed()
            }
            AppRoute::Tabs(_) => {
                let seen = Rc::clone(&seen);
                Outlet::new(move |_: &TabRoute, _: &dyn BuildContext| panes(&seen)).boxed()
            }
        }
    };
    WidgetsApp::router(Router::new(AppRoute::Home, page).restore(Restore::new(stack)))
}

fn at(location: &str) -> AppRoute {
    AppRoute::parse(location).expect("a location of the application")
}

fn settle(host: &mut HeadlessHost) {
    for _ in 0..10 {
        let _ = host.pump(FRAME);
    }
}

fn open(app: &WidgetsApp) -> HeadlessHost {
    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    host.attach(app).expect("a fresh window");
    settle(&mut host);
    host
}

fn handles_back(host: &HeadlessHost) -> bool {
    host.window().system_navigation_state().handles_back
}

/// A way for a Back to reach the application.
type Way = fn(&mut HeadlessHost, PressId);

const WAYS: [(&str, Way); 3] = [
    ("the Back key", |host, press| {
        let key = KeyEventBuilder::new(Code::BrowserBack).key(Key::Named(NamedKey::GoBack));
        for state in [KeyState::Down(KeyPress::First), KeyState::Up] {
            let key = key.clone().state(state).build().with_press(press);
            host.dispatch(PlatformInput::Keyboard(key));
        }
    }),
    ("a system Back", |host, _| {
        assert!(host.simulate_system_back(host.primary_window()));
    }),
    ("a pop intent", |host, _| {
        let pop = NavigationIntent::new(NavigationOp::Pop);
        assert_eq!(host.navigate(host.primary_window(), pop), Ok(()));
    }),
];

struct Case {
    name: &'static str,
    stack: &'static [&'static str],
    /// What is done before the first Back.
    then: fn(&Seen),
    seen: fn() -> Seen,
    /// The state after each Back in turn.
    leaves: &'static [&'static str],
}

fn with_steps(count: usize) -> Seen {
    Seen {
        steps: (0..count).map(|_| Captured::default()).collect(),
        ..Seen::default()
    }
}

const CASES: [Case; 8] = [
    Case {
        name: "two levels",
        stack: &["/", "/settings", "/settings/more"],
        then: |_| {},
        seen: Seen::default,
        leaves: &["/ /settings []", "/ []"],
    },
    Case {
        name: "a branch",
        stack: &["/", "/tabs/feed", "/tabs/feed/more"],
        then: |seen| {
            let router = seen.router.borrow().clone().expect("the router");
            for location in ["/tabs/search", "/tabs/search/more"] {
                router.push(at(location)).expect("a push");
            }
        },
        seen: Seen::default,
        leaves: &["/ /tabs/search []", "/ []"],
    },
    Case {
        name: "a popup",
        stack: &["/", "/settings", "/settings/more"],
        then: |seen| {
            let page = seen.page.borrow().clone().expect("the page");
            let popup = PopupRoute::<()>::new(|_, _, _| SizedBox::new(10.0, 10.0).boxed());
            drop(page.push_popup(popup).expect("a popup"));
        },
        seen: Seen::default,
        leaves: &["/ /settings /settings/more []", "/ /settings []", "/ []"],
    },
    Case {
        name: "a shell that refuses",
        stack: &["/", "/settings", "/settings/more"],
        then: |_| {},
        seen: || Seen {
            refuses: true,
            ..Seen::default()
        },
        leaves: &["/ /settings []", "/ /settings []"],
    },
    Case {
        name: "a Router in the top page",
        stack: &["/", "/flow"],
        then: |_| {},
        seen: || with_steps(1),
        leaves: &["/ /flow [1]", "/ [1]"],
    },
    Case {
        name: "a Router in the shell's chrome",
        stack: &["/", "/settings", "/settings/more"],
        then: |_| {},
        seen: || with_steps(1),
        // Nothing holds the focus, and the `Outlet` is mounted after the chrome.
        leaves: &["/ /settings [2]", "/ /settings [1]", "/ [1]"],
    },
    Case {
        name: "two Routers with no focus",
        stack: &["/", "/flow"],
        then: |_| {},
        seen: || with_steps(2),
        // The one mounted last comes first.
        leaves: &["/ /flow [2, 1]", "/ /flow [1, 1]", "/ [1, 1]"],
    },
    Case {
        name: "a hidden Router",
        stack: &["/", "/flow"],
        then: |_| {},
        seen: || Seen {
            hidden: true,
            ..with_steps(1)
        },
        leaves: &["/ [2]"],
    },
];

#[test]
fn back_pops_the_innermost_entry_first() {
    let presses = IdMint::<PressId>::default();
    for case in &CASES {
        for (way, back) in WAYS {
            let seen = Rc::new((case.seen)());
            let mut host = open(&application(&seen, case.stack));
            (case.then)(&seen);
            settle(&mut host);
            for (index, leaves) in case.leaves.iter().enumerate() {
                back(&mut host, presses.next().expect("a fresh mint"));
                settle(&mut host);
                let name = case.name;
                assert_eq!(seen.state(), *leaves, "{name}, {way}, Back {}", index + 1);
            }
        }
    }
}

/// A Router in the shell beside the `Outlet` is asked before the run while it
/// holds the focus, and on the run's last page; the window answers for it.
#[test]
fn back_asks_a_local_router_in_the_shells_chrome() {
    let seen = Rc::new(with_steps(1));
    let mut host = open(&application(&seen, &["/settings", "/settings/more"]));
    let window = host.primary_window();
    let step = seen.steps[0].borrow().clone().expect("the chrome's Router");
    // The page it pushes takes the focus.
    step.push(StepRoute::Second).expect("a push");
    settle(&mut host);
    assert_eq!(seen.state(), "/settings /settings/more [3]");
    for leaves in [
        "/settings /settings/more [2]",
        "/settings /settings/more [1]",
        "/settings [1]",
    ] {
        assert!(handles_back(&host));
        assert!(host.simulate_system_back(window));
        settle(&mut host);
        assert_eq!(seen.state(), leaves);
    }
    assert!(!handles_back(&host));
    assert!(!host.simulate_system_back(window), "nothing is left");

    let seen = Rc::new(with_steps(1));
    let mut host = open(&application(&seen, &["/settings"]));
    assert!(handles_back(&host), "the run is on its last page");
    assert!(host.simulate_system_back(host.primary_window()));
    settle(&mut host);
    assert_eq!(seen.state(), "/settings [1]");

    // The focus goes before the latest activation: a tap in the chrome moves
    // no focus out of the run's page.
    let seen = Rc::new(with_steps(1));
    let mut host = open(&application(&seen, &["/settings"]));
    let router = seen.router.borrow().clone().expect("the router");
    router.push(at("/settings/more")).expect("a push");
    settle(&mut host);
    host.run_script(&PointerScript::tap(Offset::new(50.0, 200.0)));
    settle(&mut host);
    assert!(host.simulate_system_back(host.primary_window()));
    settle(&mut host);
    assert_eq!(seen.state(), "/settings [2]");
}

/// The Router activated last has nothing to pop, and the one beside it has.
#[test]
fn handles_back_while_a_sibling_local_router_can_pop() {
    let seen = Rc::new(with_steps(2));
    let mut host = open(&application(&seen, &["/flow"]));
    let window = host.primary_window();
    assert!(host.simulate_system_back(window));
    settle(&mut host);
    assert_eq!(seen.state(), "/flow [2, 1]");
    assert!(handles_back(&host));
    assert!(host.simulate_system_back(window));
    settle(&mut host);
    assert_eq!(seen.state(), "/flow [1, 1]");
    assert!(!handles_back(&host));
}

/// Its child, under a global key.
#[derive(Clone, StatelessView)]
struct Kept {
    #[view(key)]
    key: flui_view::GlobalKey<()>,
    child: BoxedView,
}

impl StatelessView for Kept {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.child.clone()
    }
}

/// A Router that a global key moves out of the page is no longer asked by the
/// page's navigator, and is asked again once it is back.
#[test]
fn a_router_moved_out_of_a_page_takes_no_back_until_it_returns() {
    let captured = Captured::<StepRoute>::default();
    let outside = Rc::new(Cell::new(false));
    let toggle = Rc::new(ChangeNotifier::new());
    let key = flui_view::GlobalKey::<()>::new();
    // The Router, where `outside` says it is, else nothing.
    let place = {
        let (captured, outside) = (Rc::clone(&captured), Rc::clone(&outside));
        let toggle = Rc::clone(&toggle);
        move |here: bool| {
            let (captured, outside) = (Rc::clone(&captured), Rc::clone(&outside));
            let key = key.clone();
            let toggle = Rc::clone(&toggle) as Rc<dyn Listenable>;
            AnimatedBuilder::new(toggle, move || {
                if outside.get() == here {
                    let (key, child) = (key.clone(), steps(&captured));
                    Kept { key, child }.boxed()
                } else {
                    SizedBox::new(10.0, 10.0).boxed()
                }
            })
            .boxed()
        }
    };
    let app = WidgetsApp::new(place(false)).builder(move |_, child| {
        let home = SizedBox::new(200.0, 200.0).child(child.expect("the home page"));
        Column::new(vec![home.boxed(), place(true)]).boxed()
    });
    let mut host = open(&app);
    let window = host.primary_window();
    assert!(handles_back(&host));
    let router = captured.borrow().clone().expect("the Router");

    outside.set(true);
    toggle.notify_listeners();
    settle(&mut host);
    assert!(!handles_back(&host));
    assert!(!host.simulate_system_back(window));
    assert_eq!(depth(&captured), 2, "it moved with its pages");

    outside.set(false);
    toggle.notify_listeners();
    settle(&mut host);
    assert!(handles_back(&host));
    assert!(host.simulate_system_back(window));
    settle(&mut host);
    // The Router mounted first, not one built anew in its place.
    assert_eq!(router.stack().len(), 1);
}
