//! [`WidgetsApp::router`] (ADR-0330 §2): the app's routing subtree is a typed
//! `Router`, whose navigator is the app's only one and whose stack survives a
//! rebuild of the app.
//!
//! # Shape
//!
//! The router form mounts `Router` as the routing subtree, bare, below
//! `Localizations` and the `builder` hook; the home form wraps its one page's
//! navigator in a `FocusScope`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::TextDirection;
use flui_interaction::focus::FocusScopeNode;
use flui_painting::styling::Color;
use flui_platform::Locale;
use flui_protocol::geometry::LogicalPoint;
use flui_testing::scenario::Tester;
use flui_testing::scenario::gesture::tap_at;
use flui_widgets::__test_access::NavigatorHandle;

use crate::widgets_app::OnNavigator;
use flui_widgets::Focus;
use flui_widgets::prelude::*;
use flui_widgets::{
    ColoredBox, Directionality, FocusScope, Localizations, RouterError, Row, SizedBox, Text,
    WidgetsApp,
};

use crate::common::{in_window, texts_at};

const FRAME: Duration = Duration::from_millis(50);

#[derive(Routable, Debug, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    #[route("/note/:id")]
    Note { id: u32 },
}

/// What `Router::of` answered.
type Acquired = Result<RouterHandle<AppRoute>, RouterError>;

/// What the Home page's state saw in `init_state` and `build`.
#[derive(Clone, Default)]
struct Probe {
    handle: Rc<RefCell<Option<Acquired>>>,
    nearest: Rc<RefCell<Option<NavigatorHandle>>>,
    root: Rc<RefCell<Option<NavigatorHandle>>>,
    inits: Rc<Cell<usize>>,
    direction: Rc<Cell<Option<TextDirection>>>,
    locale: Rc<RefCell<Option<Locale>>>,
    focus_scope: Rc<RefCell<Option<Rc<FocusScopeNode>>>>,
}

impl Probe {
    fn handle(&self) -> RouterHandle<AppRoute> {
        self.handle
            .borrow()
            .clone()
            .expect("the Home page was mounted")
            .expect("a Router<AppRoute> is above the Home page")
    }
}

/// The Home page: a button over the whole page that pushes `Note 1`.
#[derive(Clone)]
struct Home {
    probe: Probe,
}

impl View for Home {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

impl StatefulView for Home {
    type State = HomeState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> HomeState {
        HomeState {
            probe: self.probe.clone(),
        }
    }
}

struct HomeState {
    probe: Probe,
}

impl ViewState<Home> for HomeState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        let probe = &self.probe;
        probe.inits.set(probe.inits.get() + 1);
        *probe.handle.borrow_mut() = Some(Router::<AppRoute>::of(ctx));
        *probe.nearest.borrow_mut() = NavigatorHandle::maybe_of(ctx);
        *probe.root.borrow_mut() = NavigatorHandle::maybe_of_root(ctx);
    }

    fn build(&self, _view: &Home, ctx: &dyn BuildContext) -> impl IntoView {
        self.probe.direction.set(Directionality::maybe_of(ctx));
        *self.probe.locale.borrow_mut() = Localizations::maybe_locale_of(ctx);
        *self.probe.focus_scope.borrow_mut() = Some(FocusScope::of(ctx));
        let router = self.probe.handle();
        RawButton::new(
            Semantics::new()
                .label("Open the note")
                .child(ColoredBox::new(Color::rgb(10, 20, 30))),
        )
        .on_pressed(move |_ctx| {
            router
                .push(AppRoute::Note { id: 1 })
                .expect("BUG: Home's button fires only while its Router is mounted");
        })
    }
}

/// The page builder; `version` tags the Note page's text.
fn router(probe: &Probe, version: u32, initial: &str) -> Router<AppRoute> {
    let probe = probe.clone();
    Router::from_location(initial, move |route: &AppRoute, _ctx| match route {
        AppRoute::Home => Home {
            probe: probe.clone(),
        }
        .boxed(),
        AppRoute::Note { id } => Text::new(format!("v{version} Note {id}"))
            .into_view()
            .boxed(),
    })
    .expect("a known location")
}

fn mount(app: WidgetsApp) -> Tester {
    in_window(app, 400, 400)
}

/// Pump well past the 300 ms default transition.
fn settle(t: &mut Tester) {
    for _ in 0..10 {
        t.pump_for(FRAME);
    }
}

fn laid_out_text(t: &mut Tester, label: &str) -> bool {
    !texts_at(t, label).is_empty()
}

fn tap(t: &mut Tester) {
    t.perform(&tap_at(LogicalPoint::new(10.0, 10.0)));
    settle(t);
}

#[test]
pub(crate) fn widgets_app_router_navigates_by_handle_and_the_url_follows() {
    let probe = Probe::default();
    let mut t = mount(WidgetsApp::router(router(&probe, 1, "/")));
    settle(&mut t);
    let handle = probe.handle();
    assert_eq!(handle.location().expect("an entry").as_str(), "/");

    tap(&mut t);
    assert_eq!(handle.location().expect("an entry").as_str(), "/note/1");
    assert!(laid_out_text(&mut t, "v1 Note 1"));

    // Home is covered: a second tap at the same point pushes nothing.
    tap(&mut t);
    assert_eq!(handle.pop(), Ok(true));
    settle(&mut t);
    assert_eq!(
        handle.location().expect("an entry").as_str(),
        "/",
        "one Note page was pushed"
    );
    assert!(!handle.can_pop());
    assert!(!laid_out_text(&mut t, "v1 Note 1"));
    assert_eq!(probe.inits.get(), 1, "Home kept its state under the Note");
    t.finish();
}

/// The pushed page's controls, in reading order.
const CONTROLS: [&str; 4] = ["Back", "Save", "Share", "Reload"];

/// A page whose focusable controls sit in a row, each a few single-child
/// levels below the route like a real button's `Focus`.
fn controls_router(probe: &Probe) -> Router<AppRoute> {
    let probe = probe.clone();
    Router::from_location("/", move |route: &AppRoute, _ctx| match route {
        AppRoute::Home => Home {
            probe: probe.clone(),
        }
        .boxed(),
        AppRoute::Note { .. } => Row::new(
            CONTROLS
                .iter()
                .map(|&label| {
                    SizedBox::new(40.0, 40.0)
                        .child(
                            ColoredBox::new(Color::rgb(1, 2, 3))
                                .child(Focus::new(SizedBox::new(30.0, 30.0)).debug_label(label)),
                        )
                        .into_view()
                        .boxed()
                })
                .collect::<Vec<_>>(),
        )
        .into_view()
        .boxed(),
    })
    .expect("a known location")
}

/// The control focused once `controls_router`'s page is pushed in a fresh
/// mount.
fn first_focus_of_pushed_page() -> Option<String> {
    let probe = Probe::default();
    let mut t = mount(WidgetsApp::router(controls_router(&probe)));
    settle(&mut t);
    tap(&mut t);
    assert_eq!(
        probe.handle().location().expect("an entry").as_str(),
        "/note/1"
    );
    let focused = t
        .platform()
        .focus_manager()
        .primary_focus()
        .and_then(|node| node.debug_label().map(str::to_owned));
    t.finish();
    focused
}

/// A pushed route focuses its first control in reading order, the same one
/// in every mount, whatever the process mounted before.
///
/// The route requests focus before its page builds, and the first control
/// to attach takes it. The controls attach as their elements first build;
/// the build drain ordered same-depth elements by depth alone, so which
/// sibling subtree built first followed the heap's arrangement of
/// everything else queued (hash-ordered inherited dependents among them) and
/// changed between mounts and runs.
#[test]
pub(crate) fn a_pushed_route_focuses_its_first_control_in_every_mount() {
    let first = first_focus_of_pushed_page();
    // Process history: an unrelated app mounted, navigated and dropped
    // advances the global focus-node counter and the hashers' seeds.
    {
        let probe = Probe::default();
        let mut t = mount(WidgetsApp::router(router(&probe, 1, "/")));
        settle(&mut t);
        tap(&mut t);
        assert_eq!(probe.handle().pop(), Ok(true));
        settle(&mut t);
        t.finish();
    }
    let second = first_focus_of_pushed_page();
    assert_eq!(
        first.as_deref(),
        Some(CONTROLS[0]),
        "the pushed page focuses its first control"
    );
    assert_eq!(second, first, "a later mount focuses the same control");
}

// The home and router forms are one view type, so the switch updates the
// shell in place: its state lets go of the home page's navigator, and the
// home form coming back makes a fresh one.
#[test]
pub(crate) fn switching_widgets_app_from_home_to_router_releases_the_navigator() {
    let first = OnNavigator(Rc::default());
    let mut t = mount(WidgetsApp::new(first.clone()));
    let handle = first.handle();
    assert!(handle.is_mounted());

    let probe = Probe::default();
    t.replace_root(WidgetsApp::router(router(&probe, 1, "/")));
    settle(&mut t);
    assert!(!handle.is_mounted(), "the shell's navigator left the tree");
    assert_eq!(
        probe.handle().location().expect("an entry").as_str(),
        "/",
        "the Router mounted"
    );
    let nearest = probe.nearest.borrow().clone().expect("a navigator");
    assert!(!nearest.is_same(&handle));

    let next = OnNavigator(Rc::default());
    t.replace_root(WidgetsApp::new(next.clone()));
    settle(&mut t);
    let again = next.handle();
    assert!(
        again.is_mounted(),
        "the home form's navigator is in the tree"
    );
    assert!(
        !again.is_same(&handle),
        "the home form made a fresh navigator"
    );
    assert!(!nearest.is_mounted(), "the Router's navigator left with it");
    t.finish();
}
