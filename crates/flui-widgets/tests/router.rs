//! `Router` through the public surface (ADR-0330): a typed stack of route
//! values on a navigator whose facade refuses unaddressable pages.
//!
//! Every page is mounted under a real `Vsync` and the transitions are driven by
//! pumping it, so "on the stack" is checked together with "laid out".
//!
//! # Scenarios
//!
//! An initial route may have gaps in its back stack, and the full initial
//! route has to be matched (`Routable::back_stack`); `go` diffs the page list.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use crate::common::{LaidOut, child_process, lay_out_animated, tight};
use flui_animation::Vsync;
use flui_foundation::Listenable;
use flui_painting::styling::Color;
use flui_view::environment::VsyncScope;
use flui_view::navigation::RouteParseError;
use flui_widgets::__test_access::{Navigator, NavigatorHandle, NavigatorObserver, SimpleRoute};
use flui_widgets::prelude::*;
use flui_widgets::{
    ColoredBox, GestureDetector, PageError, PageHandle, PopupRoute, Restore, ResultType,
    RouteAnimation, RouteId, RouterError, Text,
};

const FRAME: Duration = Duration::from_millis(50);

// ============================================================================
// The route type and the pages
// ============================================================================

#[derive(Debug, Clone, PartialEq)]
enum AppRoute {
    Home,
    Note { id: u32 },
    NoteEdit { id: u32 },
    Tag { name: String },
}

impl Routable for AppRoute {
    fn to_path(&self) -> RoutePath {
        match self {
            Self::Home => RoutePath::root(),
            Self::Note { id } => RoutePath::root().join("note").join(id),
            Self::NoteEdit { id } => RoutePath::root().join("note").join(id).join("edit"),
            Self::Tag { name } => RoutePath::root().join("tag").join(name),
        }
    }

    fn from_path(path: &RoutePath) -> Result<Self, RouteParseError> {
        let segments: Vec<_> = path.segments().collect();
        let id = |segment: &str| {
            segment.parse().map_err(|_| RouteParseError::Param {
                path: path.clone(),
                field: "id",
                segment: segment.to_owned(),
            })
        };
        match segments.as_slice() {
            [] => Ok(Self::Home),
            [note, n] if note == "note" => Ok(Self::Note { id: id(n)? }),
            [note, n, edit] if note == "note" && edit == "edit" => {
                Ok(Self::NoteEdit { id: id(n)? })
            }
            [tag, name] if tag == "tag" => Ok(Self::Tag {
                name: name.to_string(),
            }),
            _ => Err(RouteParseError::NoMatch { path: path.clone() }),
        }
    }

    fn result_type(&self) -> ResultType {
        match self {
            Self::Note { .. } => ResultType::of::<u32>(),
            Self::NoteEdit { .. } => ResultType::of::<Rc<str>>(),
            Self::Home | Self::Tag { .. } => ResultType::of::<()>(),
        }
    }

    fn semantics_label(&self) -> Option<String> {
        match self {
            Self::Note { id } => Some(format!("Note page {id}")),
            _ => None,
        }
    }
}

/// What `Router::of` answered.
type Acquired = Result<RouterHandle<AppRoute>, RouterError>;

/// What a page's state captured in `init_state`.
#[derive(Clone, Default)]
struct Probe {
    handle: Rc<RefCell<Option<Acquired>>>,
    navigator: Rc<RefCell<Option<NavigatorHandle>>>,
    page: Rc<RefCell<Option<PageHandle>>>,
    inits: Rc<Cell<usize>>,
    driver: Rc<RefCell<Option<flui_scheduler::AsyncDriver>>>,
}

impl Probe {
    fn page(&self) -> PageHandle {
        self.page.borrow().clone().expect("the page is on a route")
    }

    fn handle(&self) -> RouterHandle<AppRoute> {
        self.handle
            .borrow()
            .clone()
            .expect("the page was mounted")
            .expect("a Router<AppRoute> is above the page")
    }

    fn driver(&self) -> flui_scheduler::AsyncDriver {
        self.driver
            .borrow()
            .clone()
            .expect("the page's UI runtime runs tasks")
    }

    fn navigator(&self) -> NavigatorHandle {
        self.navigator
            .borrow()
            .clone()
            .expect("a Navigator is above the page")
    }
}

/// A page that records, in `init_state`, its router handle, its navigator and
/// how often it was initialized, then builds `child`.
#[derive(Clone)]
struct Page {
    probe: Probe,
    child: Rc<dyn Fn() -> BoxedView>,
}

impl View for Page {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

impl StatefulView for Page {
    type State = PageState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> PageState {
        PageState {
            probe: self.probe.clone(),
        }
    }
}

struct PageState {
    probe: Probe,
}

impl ViewState<Page> for PageState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.probe.inits.set(self.probe.inits.get() + 1);
        *self.probe.handle.borrow_mut() = Some(Router::<AppRoute>::of(ctx));
        *self.probe.navigator.borrow_mut() = NavigatorHandle::maybe_of(ctx);
        *self.probe.page.borrow_mut() = PageHandle::of(ctx);
        *self.probe.driver.borrow_mut() = ctx.async_driver();
    }

    fn build(&self, view: &Page, _ctx: &dyn BuildContext) -> impl IntoView {
        (view.child)()
    }
}

fn page(probe: &Probe, child: impl Fn() -> BoxedView + 'static) -> BoxedView {
    Page {
        probe: probe.clone(),
        child: Rc::new(child),
    }
    .boxed()
}

fn text(label: String) -> BoxedView {
    Text::new(label).into_view().boxed()
}

/// The two-screen app: `Home` is a tappable page that pushes `Note 1`.
fn pages(home: &Probe) -> impl Fn(&AppRoute, &dyn BuildContext) -> BoxedView + 'static {
    let home = home.clone();
    move |route, _ctx| match route {
        AppRoute::Home => {
            let probe = home.clone();
            page(&home, move || {
                let probe = probe.clone();
                flui_widgets::Semantics::new()
                    .label("Home page")
                    .child(
                        GestureDetector::new()
                            .on_tap(move |_ctx| {
                                probe
                                    .handle()
                                    .push(AppRoute::Note { id: 1 })
                                    .expect("the router is mounted");
                            })
                            .child(ColoredBox::new(Color::rgb(10, 20, 30))),
                    )
                    .into_view()
                    .boxed()
            })
        }
        AppRoute::Note { id } => text(format!("Note {id}")),
        AppRoute::NoteEdit { id } => text(format!("Edit {id}")),
        AppRoute::Tag { name } => text(format!("Tag {name}")),
    }
}

fn mount<R: Routable>(router: Router<R>) -> LaidOut {
    let vsync = Vsync::new();
    let mut laid = lay_out_animated(
        VsyncScope::new(vsync.clone(), router),
        tight(400.0, 400.0),
        vsync,
    );
    laid.enable_semantics();
    laid.pump_for(FRAME);
    laid
}

/// Pump well past the 300 ms default transition.
fn settle(laid: &mut LaidOut) {
    for _ in 0..10 {
        laid.pump_for(FRAME);
    }
}

fn two_screen_app() -> (LaidOut, Probe) {
    let home = Probe::default();
    let laid = mount(Router::new(AppRoute::Home, pages(&home)));
    (laid, home)
}

fn laid_out_text(laid: &LaidOut, label: &str) -> bool {
    laid.find_text(label)
        .is_some_and(|id| laid.try_size(id).is_some_and(|size| size.width > 0.0))
}

fn assert_active_scene(laid: &LaidOut, label: &str) {
    let tree = laid
        .a11y_tree()
        .expect("semantics enabled before the frame");
    tree.find_by_label(label)
        .expect("the active page contributes assembled semantics");
    if label != "Home page" {
        assert!(
            tree.find_by_label("Home page").is_err(),
            "covered Home is offstage"
        );
    }
}

// ============================================================================
// Navigation
// ============================================================================

struct OneShotObserver {
    action: RefCell<Option<Rc<dyn Fn()>>>,
}

impl OneShotObserver {
    fn fire(&self) {
        let action = self.action.borrow_mut().take();
        if let Some(action) = action {
            action();
        }
    }
}

impl NavigatorObserver for OneShotObserver {
    fn did_push(&self, _route: RouteId, _previous: Option<RouteId>) {
        self.fire();
    }

    fn did_replace(&self, _new_route: Option<RouteId>, _old_route: Option<RouteId>) {
        self.fire();
    }
}

fn observe_once(navigator: &NavigatorHandle, action: impl Fn() + 'static) {
    // Observers are Rc-owned, like the UI capability they observe.
    let observer = Rc::new(OneShotObserver {
        action: RefCell::new(Some(Rc::new(action))),
    });
    navigator.add_observer(observer);
}

pub(crate) fn router_push_commits_before_a_reentrant_observer_pop() {
    let (mut laid, home) = two_screen_app();
    let router = home.handle();
    let navigator = home.navigator();
    let home_id = navigator.current().expect("initial page");
    let during = router.clone();
    let pop = navigator.clone();
    observe_once(&navigator, move || {
        assert_eq!(during.current(), Some(AppRoute::Note { id: 1 }));
        assert!(pop.pop());
    });
    assert_eq!(router.push(AppRoute::Note { id: 1 }), Ok(()));
    settle(&mut laid);
    assert_eq!(router.current(), Some(AppRoute::Home));
    assert_eq!(router.location(), Some(RoutePath::root()));
    assert!(!router.can_pop());
    assert_eq!(navigator.route_ids().len(), 1);
    assert_eq!(navigator.current(), Some(home_id));
    assert_eq!(home.inits.get(), 1, "the common page retains its state");
    assert!(laid.find_text("Note 1").is_none());
    assert_active_scene(&laid, "Home page");
    assert_eq!(router.push(AppRoute::Note { id: 2 }), Ok(()));
    settle(&mut laid);
    assert!(laid_out_text(&laid, "Note 2"));
    assert_active_scene(&laid, "Note 2");
}

pub(crate) fn router_replace_commits_before_a_reentrant_observer_pop() {
    let (mut laid, home) = two_screen_app();
    let router = home.handle();
    let navigator = home.navigator();
    let home_id = navigator.current().expect("initial page");
    router.push(AppRoute::Note { id: 1 }).expect("mounted");
    settle(&mut laid);
    let during = router.clone();
    let pop = navigator.clone();
    observe_once(&navigator, move || {
        assert_eq!(during.current(), Some(AppRoute::Note { id: 2 }));
        assert!(pop.pop());
    });
    assert_eq!(router.replace(AppRoute::Note { id: 2 }), Ok(()));
    settle(&mut laid);
    assert_eq!(router.current(), Some(AppRoute::Home));
    assert_eq!(router.location(), Some(RoutePath::root()));
    assert!(!router.can_pop());
    assert_eq!(navigator.route_ids().len(), 1);
    assert_eq!(navigator.current(), Some(home_id));
    assert!(laid.find_text("Note 2").is_none());
    assert_eq!(home.inits.get(), 1);
    assert_active_scene(&laid, "Home page");
}

pub(crate) fn router_go_commits_before_a_reentrant_observer_pop() {
    let (mut laid, home) = two_screen_app();
    let router = home.handle();
    let navigator = home.navigator();
    let home_id = navigator.current().expect("initial page");
    let during = router.clone();
    let pop = navigator.clone();
    observe_once(&navigator, move || {
        assert_eq!(during.current(), Some(AppRoute::NoteEdit { id: 1 }));
        assert!(pop.pop());
    });
    assert_eq!(router.go("/note/1/edit"), Ok(()));
    settle(&mut laid);
    assert_eq!(router.current(), Some(AppRoute::Note { id: 1 }));
    assert_eq!(router.location().expect("an entry").as_str(), "/note/1");
    assert!(laid_out_text(&laid, "Note 1"));
    assert_active_scene(&laid, "Note 1");
    assert_eq!(navigator.route_ids().len(), 2);
    assert_eq!(router.pop(), Ok(true));
    settle(&mut laid);
    assert_eq!(router.current(), Some(AppRoute::Home));
    assert_eq!(navigator.current(), Some(home_id));
    assert_eq!(home.inits.get(), 1);
    assert_active_scene(&laid, "Home page");
}

struct PopupRemovalObserver {
    popup: RouteId,
    action: RefCell<Option<Rc<dyn Fn()>>>,
}

impl NavigatorObserver for PopupRemovalObserver {
    fn did_pop(&self, route: RouteId, _previous: Option<RouteId>) {
        if route == self.popup {
            let action = self.action.borrow_mut().take();
            if let Some(action) = action {
                action();
            }
        }
    }
}

pub(crate) fn router_go_recomputes_its_prefix_after_popup_observer_navigation() {
    let (mut laid, home) = two_screen_app();
    let router = home.handle();
    let navigator = home.navigator();
    let home_id = navigator.current().expect("initial page");
    router.push(AppRoute::Note { id: 1 }).expect("mounted");
    settle(&mut laid);
    let _popup = navigator.push(PopupRoute::<()>::new(|_ctx, _a, _s| {
        Text::new("Temporary popup").boxed()
    }));
    settle(&mut laid);
    let pop = navigator.clone();
    let observer = Rc::new(PopupRemovalObserver {
        popup: navigator.current().expect("popup"),
        action: RefCell::new(Some(Rc::new(move || assert!(pop.pop())))),
    });
    navigator.add_observer(observer);
    assert_eq!(router.go("/note/1/edit"), Ok(()));
    settle(&mut laid);
    assert_eq!(router.current(), Some(AppRoute::NoteEdit { id: 1 }));
    assert_eq!(
        router.location().expect("an entry").as_str(),
        "/note/1/edit"
    );
    assert_eq!(navigator.route_ids().len(), 3);
    assert_active_scene(&laid, "Edit 1");
    assert_eq!(router.pop(), Ok(true));
    settle(&mut laid);
    assert_eq!(router.current(), Some(AppRoute::Note { id: 1 }));
    assert_active_scene(&laid, "Note 1");
    assert_eq!(router.pop(), Ok(true));
    settle(&mut laid);
    assert_eq!(router.current(), Some(AppRoute::Home));
    assert_eq!(navigator.current(), Some(home_id));
    assert_eq!(home.inits.get(), 1);
    assert_active_scene(&laid, "Home page");
}

fn observer_panic_recovery(edit: fn(&RouterHandle<AppRoute>), expected: AppRoute) {
    let (mut laid, home) = two_screen_app();
    let router = home.handle();
    let (heard, _listening) = listen(&router);
    let navigator = home.navigator();
    let home_id = navigator.current().expect("initial page");
    let during = router.clone();
    let observed = expected.clone();
    observe_once(&navigator, move || {
        assert_eq!(during.current().as_ref(), Some(&observed));
        panic!("observer failure");
    });
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| edit(&router)))
        .expect_err("the user observer panicked");
    assert_eq!(
        flui_foundation::panic::payload_text(panic.as_ref()),
        Some("observer failure")
    );
    assert_eq!(router.current().as_ref(), Some(&expected));
    laid.pump();
    assert_eq!(
        *heard.borrow(),
        [vec![AppRoute::Home, expected]],
        "the committed edit is told although an observer panicked"
    );
    assert!(router.can_pop());
    assert_eq!(router.pop(), Ok(true), "the next operation remains usable");
    settle(&mut laid);
    assert_eq!(router.current(), Some(AppRoute::Home));
    assert_eq!(router.location(), Some(RoutePath::root()));
    assert_eq!(navigator.route_ids().len(), 1);
    assert_eq!(navigator.current(), Some(home_id));
    assert_active_scene(&laid, "Home page");
    assert_eq!(router.push(AppRoute::Note { id: 3 }), Ok(()));
    settle(&mut laid);
    assert!(laid_out_text(&laid, "Note 3"));
    assert_active_scene(&laid, "Note 3");
}

pub(crate) fn router_push_preserves_its_commit_after_an_observer_panic() {
    observer_panic_recovery(
        |router| router.push(AppRoute::Note { id: 1 }).expect("mounted"),
        AppRoute::Note { id: 1 },
    );
}

pub(crate) fn router_go_preserves_its_commit_after_an_observer_panic() {
    observer_panic_recovery(
        |router| router.go("/note/1").expect("known location"),
        AppRoute::Note { id: 1 },
    );
}

/// Only the admitted value owns retirement; page-builder clones are views of
/// it. This lets the test distinguish the Router's outgoing ownership from
/// the navigator's independent page-builder lifetime.
type RouteDropHook = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

struct DropRoute {
    value: u32,
    on_drop: RouteDropHook,
    owns_retirement: bool,
}

/// The go-retirement child's switch and the parsed values it saw destroyed
/// while armed.
#[derive(Clone)]
struct GoTargetDrops {
    armed: Rc<Cell<bool>>,
    destroyed: Rc<Cell<usize>>,
}

thread_local! {
    // Set only in the isolated go-retirement child. The parser constructs
    // opaque original values; their page-builder clones do not own retirement.
    #[cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local, reason = "Const initializer; Android std macro false positive: https://github.com/rust-lang/rust-clippy/issues/13422"))]
    static GO_TARGET_DROP: RefCell<Option<GoTargetDrops>> = const { RefCell::new(None) };
}

impl DropRoute {
    fn new(value: u32) -> Self {
        Self {
            value,
            on_drop: Rc::default(),
            owns_retirement: true,
        }
    }
}

impl Clone for DropRoute {
    fn clone(&self) -> Self {
        Self {
            value: self.value,
            on_drop: Rc::clone(&self.on_drop),
            owns_retirement: false,
        }
    }
}

impl PartialEq for DropRoute {
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value
    }
}

impl Drop for DropRoute {
    fn drop(&mut self) {
        if self.owns_retirement {
            let action = self.on_drop.borrow_mut().take();
            if let Some(action) = action {
                action();
            }
        }
    }
}

impl Routable for DropRoute {
    fn to_path(&self) -> RoutePath {
        RoutePath::root().join(self.value)
    }

    fn from_path(path: &RoutePath) -> Result<Self, RouteParseError> {
        let value = path
            .segments()
            .last()
            .and_then(|segment| segment.parse().ok())
            .ok_or_else(|| RouteParseError::NoMatch { path: path.clone() })?;
        let route = Self::new(value);
        GO_TARGET_DROP.with(|slot| {
            if let Some(GoTargetDrops { armed, destroyed }) = slot.borrow().clone() {
                *route.on_drop.borrow_mut() = Some(Rc::new(move || {
                    if armed.get() {
                        destroyed.set(destroyed.get() + 1);
                    }
                }));
            }
        });
        Ok(route)
    }
}

#[derive(Clone, Default)]
struct DropProbe {
    router: Rc<RefCell<Option<RouterHandle<DropRoute>>>>,
    navigator: Rc<RefCell<Option<NavigatorHandle>>>,
}

#[derive(Clone)]
struct DropPage {
    probe: DropProbe,
    value: u32,
}

impl View for DropPage {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

impl StatefulView for DropPage {
    type State = DropPageState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        DropPageState(self.probe.clone())
    }
}

struct DropPageState(DropProbe);

impl ViewState<DropPage> for DropPageState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        *self.0.router.borrow_mut() = Some(Router::<DropRoute>::of(ctx).expect("router ancestor"));
        *self.0.navigator.borrow_mut() = NavigatorHandle::maybe_of(ctx);
    }

    fn build(&self, view: &DropPage, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new(format!("Drop page {}", view.value))
    }
}

fn drop_route_app() -> (LaidOut, RouterHandle<DropRoute>, NavigatorHandle) {
    let probe = DropProbe::default();
    let page_probe = probe.clone();
    let vsync = Vsync::new();
    let mut laid = lay_out_animated(
        VsyncScope::new(
            vsync.clone(),
            Router::new(DropRoute::new(0), move |route: &DropRoute, _ctx| {
                DropPage {
                    probe: page_probe.clone(),
                    value: route.value,
                }
                .boxed()
            }),
        ),
        tight(400.0, 400.0),
        vsync,
    );
    laid.enable_semantics();
    laid.pump_for(FRAME);
    let router = probe.router.borrow().clone().expect("mounted page");
    let navigator = probe
        .navigator
        .borrow()
        .clone()
        .expect("navigator ancestor");
    (laid, router, navigator)
}

pub(crate) fn removing_a_router_value_retires_it_after_releasing_the_stack_borrow() {
    let (mut laid, router, navigator) = drop_route_app();
    let home_id = navigator.current().expect("initial page");
    let removed = DropRoute::new(1);
    let hook = removed.on_drop.clone();
    router.push(removed).expect("mounted");
    settle(&mut laid);
    let again = router.clone();
    *hook.borrow_mut() = Some(Rc::new(move || {
        assert_eq!(again.current().expect("an entry").value, 0);
        again.push(DropRoute::new(2)).expect("reentrant navigation");
    }));
    assert!(navigator.pop());
    settle(&mut laid);
    assert_eq!(router.current().expect("an entry").value, 2);
    assert_eq!(router.location().expect("an entry").as_str(), "/2");
    assert!(laid_out_text(&laid, "Drop page 2"));
    assert_active_scene(&laid, "Drop page 2");
    assert_eq!(router.pop(), Ok(true));
    settle(&mut laid);
    assert_eq!(router.current().expect("an entry").value, 0);
    assert_eq!(navigator.current(), Some(home_id));
}

fn an_observer_failure_destroys_the_replaced_router_value() {
    let (mut laid, router, navigator) = drop_route_app();
    let home_id = navigator.current().expect("initial page");
    let removed = DropRoute::new(1);
    let hook = removed.on_drop.clone();
    router.push(removed).expect("mounted");
    settle(&mut laid);
    let retired = Rc::new(Cell::new(false));
    let retired_in_drop = retired.clone();
    *hook.borrow_mut() = Some(Rc::new(move || {
        retired_in_drop.set(true);
    }));
    observe_once(&navigator, || panic!("first observer failure"));
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        router.replace(DropRoute::new(2)).expect("mounted");
    }))
    .expect_err("observer failure propagates");
    assert_eq!(
        flui_foundation::panic::payload_text(panic.as_ref()),
        Some("first observer failure")
    );
    assert!(
        retired.get(),
        "the replaced value is destroyed after the first failure (ADR-0281)"
    );
    assert_eq!(router.current().expect("an entry").value, 2);
    assert_eq!(router.pop(), Ok(true));
    settle(&mut laid);
    assert_eq!(router.current().expect("an entry").value, 0);
    assert_eq!(navigator.route_ids().len(), 1);
    assert_eq!(navigator.current(), Some(home_id));
    router.push(DropRoute::new(3)).expect("recovery");
    settle(&mut laid);
    assert!(laid_out_text(&laid, "Drop page 3"));
    assert_active_scene(&laid, "Drop page 3");
}

fn a_go_observer_failure_destroys_temporary_route_values() {
    let (mut laid, router, navigator) = drop_route_app();
    let home_id = navigator.current().expect("initial page");
    let armed = Rc::new(Cell::new(false));
    let destroyed = Rc::new(Cell::new(0));
    GO_TARGET_DROP.with(|slot| {
        *slot.borrow_mut() = Some(GoTargetDrops {
            armed: armed.clone(),
            destroyed: destroyed.clone(),
        });
    });
    let arm_in_observer = armed.clone();
    observe_once(&navigator, move || {
        arm_in_observer.set(true);
        panic!("first go observer failure");
    });
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        router.go("/0/1").expect("known path");
    }))
    .expect_err("observer failure propagates");
    assert_eq!(
        flui_foundation::panic::payload_text(panic.as_ref()),
        Some("first go observer failure")
    );
    armed.set(false);
    assert_eq!(
        destroyed.get(),
        1,
        "the temporary prefix value is destroyed during the observer unwind (ADR-0281)"
    );
    GO_TARGET_DROP.with(|slot| *slot.borrow_mut() = None);
    assert_eq!(router.current().expect("an entry").value, 1);
    assert_eq!(router.pop(), Ok(true));
    settle(&mut laid);
    assert_eq!(router.current().expect("an entry").value, 0);
    assert_eq!(navigator.current(), Some(home_id));
    assert_eq!(navigator.route_ids().len(), 1);
    assert_active_scene(&laid, "Drop page 0");
    router.push(DropRoute::new(3)).expect("recovery");
    settle(&mut laid);
    assert_active_scene(&laid, "Drop page 3");
}
/// A regression in terminal retirement can abort or deadlock, so these rows
/// run in their own bounded processes rather than the ordinary contract table.
#[test]
fn router_observer_failure_and_terminal_retirement() {
    if let Some(case) = child_process::selected_case() {
        match case.as_str() {
            "replace" => an_observer_failure_destroys_the_replaced_router_value(),
            "go" => a_go_observer_failure_destroys_temporary_route_values(),
            "terminal-observers" => terminal_observer_competition(),
            "terminal-incoming" => terminal_navigator_during_incoming_unwind(),
            "terminal-aliases" => terminal_aliases_preserve_healthy_observers(),
            "terminal-router" => terminal_router_config_destroys_factories_after_route_failure(),
            "terminal-route" => terminal_route_result_failure_destroys_later_observer(),
            "terminal-record-waker" => terminal_route_record_destroys_pending_waker(),
            "terminal-result-waker" => {
                a_panicking_waker_leaves_the_other_unmount_results_delivered();
            }
            "terminal-overlay" => terminal_overlay_entries_compete(),
            "terminal-modal-cycle" => terminal_seeded_modal_releases_its_factories(),
            "terminal-modal-alias" => terminal_modal_aliases_remain_usable_until_last_release(),
            "terminal-mounted-router" => terminal_mounted_router_retires_accepted_values(),
            "router-parser" | "router-clone" => {
                terminal_router_construction_matrix(&case);
            }
            "page-healthy" | "page-result" | "page-factory" | "page-incoming" => {
                terminal_page_route_matrix(&case);
            }
            _ => panic!("unknown child case"),
        }
        child_process::pass();
    }
    child_process::run_rows(
        "router::router_observer_failure_and_terminal_retirement",
        &[
            "replace",
            "go",
            "terminal-observers",
            "terminal-incoming",
            "terminal-aliases",
            "terminal-router",
            "terminal-route",
            "terminal-record-waker",
            "terminal-result-waker",
            "terminal-overlay",
            "terminal-modal-cycle",
            "terminal-modal-alias",
            "terminal-mounted-router",
            "router-parser",
            "router-clone",
            "page-healthy",
            "page-result",
            "page-factory",
            "page-incoming",
        ],
    );
}

// Each row arms at most one destructor; every other capture only counts its
// destruction, which happens after the first failure or during its unwind
// (ADR-0281).
#[derive(Clone)]
struct TerminalBomb {
    name: &'static str,
    calls: Rc<Cell<usize>>,
    armed: Rc<Cell<bool>>,
}

impl TerminalBomb {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            calls: Rc::default(),
            armed: Rc::new(Cell::new(true)),
        }
    }

    /// A capture that only counts its destruction: the value a container
    /// destroys after, or during the unwind of, another one's failure.
    fn counting(name: &'static str) -> Self {
        let bomb = Self::new(name);
        bomb.armed.set(false);
        bomb
    }
}

impl Drop for TerminalBomb {
    fn drop(&mut self) {
        self.calls.set(self.calls.get() + 1);
        assert!(!self.armed.get(), "{}", self.name);
    }
}

fn assert_terminal_failure(failure: Box<dyn std::any::Any + Send>, expected: &str) {
    assert_eq!(
        flui_foundation::panic::payload_text(failure.as_ref()),
        Some(expected)
    );
    // A fresh owner must remain operational after terminal containment.
    let next = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    next.push(SimpleRoute::<()>::new(|_| Text::new("first").boxed()));
    next.push(SimpleRoute::<()>::new(|_| Text::new("second").boxed()));
    assert_eq!(next.route_ids().len(), 2);
    assert!(next.pop());
    assert_eq!(next.route_ids().len(), 1);
}

struct TerminalObserver(
    #[expect(
        dead_code,
        reason = "the observer owns this destructor probe without reading it"
    )]
    TerminalBomb,
);
impl NavigatorObserver for TerminalObserver {}

/// An observer that counts the pushes it is told about, so a test can see
/// that a surviving owner still delivers to it.
struct CountingObserver {
    #[expect(
        dead_code,
        reason = "the observer owns this destructor probe without reading it"
    )]
    probe: TerminalBomb,
    pushes: Rc<Cell<usize>>,
}
impl NavigatorObserver for CountingObserver {
    fn did_push(&self, _route: RouteId, _previous: Option<RouteId>) {
        self.pushes.set(self.pushes.get() + 1);
    }
}

fn terminal_observer_competition() {
    let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    let first = TerminalBomb::new("first observer");
    let first_calls = Rc::clone(&first.calls);
    let second = TerminalBomb::counting("second observer");
    let second_calls = Rc::clone(&second.calls);
    navigator.add_observer(Rc::new(TerminalObserver(first)));
    navigator.add_observer(Rc::new(TerminalObserver(second)));
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(navigator)))
        .expect_err("the first terminal observer must fail");
    assert_terminal_failure(failure, "first observer");
    assert_eq!(first_calls.get(), 1);
    assert_eq!(second_calls.get(), 1);
}

fn terminal_navigator_during_incoming_unwind() {
    let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    let first = TerminalBomb::counting("first observer");
    let first_calls = Rc::clone(&first.calls);
    let second = TerminalBomb::counting("second observer");
    let second_calls = Rc::clone(&second.calls);
    navigator.add_observer(Rc::new(TerminalObserver(first)));
    navigator.add_observer(Rc::new(TerminalObserver(second)));
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _owner = navigator;
        panic!("incoming failure");
    }))
    .expect_err("the incoming failure reaches the caller");
    assert_terminal_failure(failure, "incoming failure");
    assert_eq!(first_calls.get(), 1);
    assert_eq!(second_calls.get(), 1);
}

fn terminal_aliases_preserve_healthy_observers() {
    let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    let alias = navigator.clone();
    let probe = TerminalBomb::counting("healthy observer");
    let probe_calls = Rc::clone(&probe.calls);
    let pushes = Rc::new(Cell::new(0));
    navigator.add_observer(Rc::new(CountingObserver {
        probe,
        pushes: Rc::clone(&pushes),
    }));
    drop(navigator);
    assert_eq!(probe_calls.get(), 0, "an alias keeps the observer alive");
    alias.push(SimpleRoute::<()>::new(|_| Text::new("retained").boxed()));
    assert_eq!(pushes.get(), 1, "a surviving owner still delivers to it");
    drop(alias);
    assert_eq!(
        probe_calls.get(),
        1,
        "healthy final retirement runs normally"
    );
}

fn terminal_router_config_destroys_factories_after_route_failure() {
    let route = DropRoute::new(0);
    *route.on_drop.borrow_mut() = Some(Rc::new(|| panic!("initial route")));
    let page = TerminalBomb::counting("page factory");
    let page_calls = Rc::clone(&page.calls);
    let transitions = TerminalBomb::counting("transition factory");
    let transition_calls = Rc::clone(&transitions.calls);
    let router = Router::new(route, move |_, _| {
        let _ = &page;
        Text::new("page").boxed()
    })
    .transitions(move |_, _, _, child| {
        let _ = &transitions;
        child
    });
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(router)))
        .expect_err("the initial route must fail retirement");
    assert_terminal_failure(failure, "initial route");
    assert_eq!(page_calls.get(), 1);
    assert_eq!(transition_calls.get(), 1);
}

fn terminal_route_result_failure_destroys_later_observer() {
    let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    let result = TerminalResult::new("route result", true);
    let result_calls = std::sync::Arc::clone(&result.calls);
    navigator
        .seed_initial(SimpleRoute::new(|_| Text::new("route").boxed()).with_current_result(result));
    let observer = TerminalBomb::counting("later observer");
    let observer_calls = Rc::clone(&observer.calls);
    navigator.add_observer(Rc::new(TerminalObserver(observer)));
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(navigator)))
        .expect_err("the route's retained result must fail retirement");
    assert_terminal_failure(failure, "route result");
    assert_eq!(result_calls.load(std::sync::atomic::Ordering::Relaxed), 1);
    assert_eq!(observer_calls.get(), 1);
}

#[derive(Clone)]
struct TerminalResult {
    name: &'static str,
    calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    fail: bool,
}

impl TerminalResult {
    fn new(name: &'static str, fail: bool) -> Self {
        Self {
            name,
            calls: std::sync::Arc::default(),
            fail,
        }
    }
}

impl Drop for TerminalResult {
    fn drop(&mut self) {
        self.calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        assert!(!self.fail, "{}", self.name);
    }
}

struct TerminalRoute {
    settings: flui_widgets::RouteSettings,
    _retirement: TerminalBomb,
}
impl flui_widgets::Route for TerminalRoute {
    type Output = ();
    fn settings(&self) -> &flui_widgets::RouteSettings {
        &self.settings
    }
}
impl flui_widgets::__test_access::NavigatorRoute for TerminalRoute {
    fn content_builder(&self) -> flui_widgets::RouteContentBuilder {
        Rc::new(|_| Text::new("terminal route").boxed())
    }
}

fn terminal_route_record_destroys_pending_waker() {
    use std::future::Future as _;
    use std::pin::Pin;
    use std::task::{Context, Poll};
    let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    let route = TerminalBomb::new("route owner");
    let route_calls = Rc::clone(&route.calls);
    let mut result = navigator.seed_initial(TerminalRoute {
        settings: flui_widgets::RouteSettings::default(),
        _retirement: route,
    });
    let wake = TerminalResult::new("pending waker", false);
    let wake_calls = std::sync::Arc::clone(&wake.calls);
    let waker = flui_foundation::testing::CountingWaker::new()
        .shared()
        .retiring_waker(|| {}, wake);
    assert_eq!(
        Pin::new(&mut result).poll(&mut Context::from_waker(&waker)),
        Poll::Pending
    );
    drop(waker);
    drop(result);
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(navigator)))
        .expect_err("the route owner must fail before its pending waiter");
    assert_terminal_failure(failure, "route owner");
    assert_eq!(route_calls.get(), 1);
    assert_eq!(wake_calls.load(std::sync::atomic::Ordering::Relaxed), 1);
}

fn terminal_overlay_entries_compete() {
    use flui_widgets::{InsertPosition, OverlayEntry, OverlayHandle};
    let overlay = OverlayHandle::new();
    let first = TerminalBomb::new("first overlay builder");
    let first_calls = Rc::clone(&first.calls);
    let second = TerminalBomb::counting("second overlay builder");
    let second_calls = Rc::clone(&second.calls);
    let first_entry = OverlayEntry::new(move |_| {
        let _ = &first;
        Text::new("first").boxed()
    });
    let second_entry = OverlayEntry::new(move |_| {
        let _ = &second;
        Text::new("second").boxed()
    });
    overlay.insert(&first_entry, &InsertPosition::Top);
    overlay.insert(&second_entry, &InsertPosition::Top);
    drop(first_entry);
    drop(second_entry);
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(overlay)))
        .expect_err("first overlay builder must fail terminal retirement");
    assert_terminal_failure(failure, "first overlay builder");
    assert_eq!(first_calls.get(), 1);
    assert_eq!(second_calls.get(), 1);
}

fn terminal_page_route_matrix(case: &str) {
    let page = TerminalBomb::new("page builder");
    page.armed.set(case == "page-factory");
    let page_calls = Rc::clone(&page.calls);
    let result = TerminalResult::new("page result", case == "page-result");
    let result_calls = std::sync::Arc::clone(&result.calls);
    let route = PageRoute::new(move |_, _, _| {
        let _ = &page;
        Text::new("page").boxed()
    })
    .with_current_result(result);
    let incoming = case == "page-incoming";
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let owner = route;
        assert!(!incoming, "incoming route");
        drop(owner);
    }));
    match case {
        "page-healthy" => assert!(outcome.is_ok()),
        "page-factory" => {
            assert_terminal_failure(outcome.expect_err("page builder failure"), "page builder");
        }
        "page-incoming" => assert_terminal_failure(
            outcome.expect_err("incoming route failure"),
            "incoming route",
        ),
        _ => assert_terminal_failure(outcome.expect_err("page result failure"), "page result"),
    }
    // The route's result and page builder are each destroyed once, on an
    // incoming unwind and after the other's failure too (ADR-0281).
    assert_eq!(result_calls.load(std::sync::atomic::Ordering::Relaxed), 1);
    assert_eq!(page_calls.get(), 1);
}

fn terminal_router_construction_matrix(case: &str) {
    struct CloneRoute {
        second: bool,
        copied: bool,
    }
    impl Clone for CloneRoute {
        fn clone(&self) -> Self {
            assert!(!self.second, "first route clone failure");
            COPIES_MADE.set(COPIES_MADE.get() + 1);
            Self {
                second: false,
                copied: true,
            }
        }
    }
    impl PartialEq for CloneRoute {
        fn eq(&self, other: &Self) -> bool {
            self.second == other.second
        }
    }
    thread_local! {
        static COPIES_MADE: Cell<usize> = const { Cell::new(0) };
        static COPIES_DROPPED: Cell<usize> = const { Cell::new(0) };
    }
    impl Drop for CloneRoute {
        fn drop(&mut self) {
            if self.copied {
                COPIES_DROPPED.set(COPIES_DROPPED.get() + 1);
            }
        }
    }
    impl Routable for CloneRoute {
        fn to_path(&self) -> RoutePath {
            RoutePath::root()
        }
        fn from_path(_: &RoutePath) -> Result<Self, RouteParseError> {
            Ok(Self {
                second: false,
                copied: false,
            })
        }
        fn back_stack(path: &RoutePath) -> Result<Vec<Self>, RouteParseError> {
            assert!(path.as_str() != "/panic", "first route parser failure");
            Ok(vec![
                Self {
                    second: false,
                    copied: false,
                },
                Self {
                    second: true,
                    copied: false,
                },
            ])
        }
    }
    if case == "router-parser" {
        let page = TerminalBomb::counting("parser page");
        let calls = Rc::clone(&page.calls);
        let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = Router::<CloneRoute>::from_location("/panic", move |_, _| {
                let _ = &page;
                Text::new("page").boxed()
            });
        }))
        .expect_err("custom back-stack panic propagates");
        assert_eq!(
            flui_foundation::panic::payload_text(failure.as_ref()),
            Some("first route parser failure")
        );
        assert_eq!(
            calls.get(),
            1,
            "the page builder is destroyed by the parser unwind"
        );
    } else {
        let router =
            Router::<CloneRoute>::from_location("/clone", |_, _| Text::new("page").boxed())
                .expect("known path");
        // The state's copy of the initial stack is pinned by the router's
        // `state_construction_destroys_the_copies_before_a_failing_clone`.
        let failure =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(router.clone())))
                .expect_err("second route clone fails");
        drop(router);
        assert_eq!(
            flui_foundation::panic::payload_text(failure.as_ref()),
            Some("first route clone failure")
        );
        // The floor the location gave, and the copy made before the failing
        // one: the restored stack is copied before the floor, which no copy of
        // the router then holds.
        assert_eq!(COPIES_MADE.get(), 2);
        assert_eq!(
            COPIES_DROPPED.get(),
            2,
            "the floor is destroyed with its router, the copy by the unwind"
        );
    }
    let healthy = Router::new(AppRoute::Home, |_, _| Text::new("recovery").boxed());
    drop(healthy.clone());
    drop(mount(healthy));
}

fn terminal_seeded_modal_releases_its_factories() {
    let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    let page = TerminalBomb::new("healthy seeded page");
    page.armed.set(false);
    let page_calls = Rc::clone(&page.calls);
    navigator.seed_initial(PageRoute::<()>::new(move |_, _, _| {
        let _ = &page;
        Text::new("seeded page").boxed()
    }));
    drop(navigator);
    assert_eq!(
        page_calls.get(),
        1,
        "a binding cannot keep its own route in the registry alive"
    );
}

fn terminal_modal_aliases_remain_usable_until_last_release() {
    use flui_animation::Animation;
    use flui_widgets::__test_access::{PageRouteProbe, RouteProbe};
    for mounted in [false, true] {
        let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
        let page = TerminalBomb::new("healthy aliased page");
        page.armed.set(false);
        let page_calls = Rc::clone(&page.calls);
        let page_builds = Rc::new(Cell::new(0));
        let builds = Rc::clone(&page_builds);
        let route = PageRoute::<()>::new(move |_, _, _| {
            let _ = &page;
            builds.set(builds.get() + 1);
            Text::new("alias page").boxed()
        });
        let modal = route.modal_handle();
        let transition = route.transition_handle();
        assert!(
            transition.controller().is_none(),
            "construction does not install a route"
        );
        navigator.seed_initial(route);
        assert!(
            transition.controller().is_none(),
            "seeding defers install until the mount flush"
        );
        let mut laid = if mounted {
            let vsync = Vsync::new();
            Some(lay_out_animated(
                VsyncScope::new(vsync.clone(), Navigator::new(navigator.clone())),
                tight(400.0, 400.0),
                vsync,
            ))
        } else {
            None
        };
        if let Some(laid) = &mut laid {
            laid.pump_for(FRAME);
            assert!(
                page_builds.get() > 0,
                "the installed route built its actual page"
            );
            assert!(
                laid_out_text(laid, "alias page"),
                "the installed page was laid out"
            );
            let controller = transition
                .controller()
                .expect("mount installs the controller before owner retirement");
            controller.set_value(0.25).expect("no build is running");
            assert_eq!(controller.value(), 0.25);
        } else {
            assert_eq!(
                page_builds.get(),
                0,
                "the seeded-only page was never mounted"
            );
        }
        drop(navigator);
        if let Some(laid) = &mut laid {
            // Removing the Navigator releases its last shared owner. This is
            // physical terminal retirement, not a route pop/dispose command.
            laid.pump_widget(SizedBox::shrink());
        }
        drop(laid);
        assert_eq!(
            page_calls.get(),
            0,
            "a genuine modal alias still owns its page (mounted={mounted})"
        );
        modal.set_offstage(true);
        assert!(modal.offstage());
        modal.set_offstage(false);
        assert!(!modal.offstage());
        transition.drain_pending_statuses();
        if mounted {
            let controller = transition.controller().expect("the installed transition alias retains its controller after last navigator release");
            controller.set_value(0.5).expect("no build is running");
            assert_eq!(controller.value(), 0.5);
        } else {
            assert!(
                transition.controller().is_none(),
                "terminal retirement does not install a seeded-only route"
            );
        }
        drop(modal);
        assert_eq!(
            page_calls.get(),
            1,
            "last modal release retires its own factory (mounted={mounted})"
        );
        if mounted {
            let controller = transition.controller().expect(
                "the transition alias still owns its installed animation state after modal release",
            );
            controller.set_value(0.75).expect("no build is running");
            assert_eq!(controller.value(), 0.75);
        } else {
            assert!(transition.controller().is_none());
        }
        drop(transition);
        assert_eq!(page_calls.get(), 1);
    }
}

fn terminal_mounted_router_retires_accepted_values() {
    let probe = DropProbe::default();
    let page_probe = probe.clone();
    let page = TerminalBomb::new("router page");
    page.armed.set(false);
    let page_calls = Rc::clone(&page.calls);
    let vsync = Vsync::new();
    let mut laid = lay_out_animated(
        VsyncScope::new(
            vsync.clone(),
            Router::new(DropRoute::new(0), move |route: &DropRoute, _| {
                let _ = &page;
                DropPage {
                    probe: page_probe.clone(),
                    value: route.value,
                }
                .boxed()
            }),
        ),
        tight(400.0, 400.0),
        vsync,
    );
    laid.pump_for(FRAME);
    let router = probe.router.borrow_mut().take().expect("mounted router");
    let navigator = probe
        .navigator
        .borrow_mut()
        .take()
        .expect("mounted navigator");
    let route = DropRoute::new(1);
    let retired = Rc::new(Cell::new(0));
    let route_armed = Rc::new(Cell::new(false));
    let during_retired = Rc::clone(&retired);
    let during_armed = Rc::clone(&route_armed);
    *route.on_drop.borrow_mut() = Some(Rc::new(move || {
        during_retired.set(during_retired.get() + 1);
        assert!(!during_armed.get(), "accepted router value");
    }));
    router.push(route).expect("mounted router");
    laid.pump_for(FRAME);
    // Pages may have refreshed the capture slots while mounting. Empty them
    // before unmount so the test does not keep a cycle through its own probes.
    probe.router.borrow_mut().take();
    probe.navigator.borrow_mut().take();
    laid.pump_widget(Text::new("replacement"));
    drop(navigator);
    assert_eq!(
        retired.get(),
        0,
        "the retained router still owns its accepted stack"
    );
    route_armed.set(true);
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(router)))
        .expect_err("the accepted typed value must fail first");
    assert_terminal_failure(failure, "accepted router value");
    assert_eq!(retired.get(), 1);
    assert_eq!(
        page_calls.get(),
        1,
        "the page factory is destroyed after the first failure"
    );
}

/// Divergence (`ARCHITECTURE.md`, "A Router never pops or removes its last
/// page"): a Router never pops its last page, through its own handle or through
/// the navigator facade.
pub(crate) fn router_never_pops_its_last_page() {
    let (mut laid, home) = two_screen_app();
    let router = home.handle();

    assert_eq!(router.pop(), Ok(false));
    assert!(!home.navigator().pop(), "the facade refuses too");
    assert!(!home.navigator().pop_with(3_u8));
    settle(&mut laid);

    assert_eq!(router.location(), Some(RoutePath::root()));
    assert_eq!(home.navigator().route_ids().len(), 1);
    assert!(!router.can_pop());
}

pub(crate) fn router_opens_at_a_location_with_its_back_stack() {
    let home = Probe::default();
    let router = Router::from_location("/note/5", pages(&home)).expect("a known location");
    let mut laid = mount(router);
    settle(&mut laid);

    let router = home.handle();
    assert_eq!(router.location().expect("an entry").as_str(), "/note/5");
    assert!(laid_out_text(&laid, "Note 5"));
    assert_eq!(router.pop(), Ok(true));
    settle(&mut laid);
    assert_eq!(router.location(), Some(RoutePath::root()));

    assert!(matches!(
        Router::<AppRoute>::from_location("/settings/x", pages(&home)),
        Err(RouteParseError::NoMatch { .. })
    ));
}

// ============================================================================
// Restoring a saved stack
// ============================================================================

/// Pages that each record their router handle in `probe`, so whichever page
/// a restored router opens on hands the test a handle.
fn recording_pages(probe: &Probe) -> impl Fn(&AppRoute, &dyn BuildContext) -> BoxedView + 'static {
    let probe = probe.clone();
    move |route, _ctx| {
        let label = match route {
            AppRoute::Home => "Home".to_owned(),
            AppRoute::Note { id } => format!("Note {id}"),
            AppRoute::NoteEdit { id } => format!("Edit {id}"),
            AppRoute::Tag { name } => format!("Tag {name}"),
        };
        page(&probe, move || text(label.clone()))
    }
}

/// A stack saved as `Home → Note 5 → Tag x` reopens on `Tag x`, and two
/// Backs lead to `Note 5` and then `Home`.
pub(crate) fn a_restored_stack_keeps_its_back_order() {
    let probe = Probe::default();
    let stack = vec![
        AppRoute::Home,
        AppRoute::Note { id: 5 },
        AppRoute::Tag { name: "x".into() },
    ];
    let router = Router::new(AppRoute::Home, recording_pages(&probe)).restore(Restore::new(stack));
    let mut laid = mount(router);
    settle(&mut laid);

    let router = probe.handle();
    assert!(laid_out_text(&laid, "Tag x"), "the restored top is shown");
    assert_eq!(router.pop(), Ok(true), "Back from the restored top");
    settle(&mut laid);
    assert_eq!(router.current(), Some(AppRoute::Note { id: 5 }));
    assert!(laid_out_text(&laid, "Note 5"));
    assert_eq!(router.pop(), Ok(true), "Back from the middle page");
    settle(&mut laid);
    assert_eq!(router.current(), Some(AppRoute::Home));
    assert!(!router.can_pop());
}

/// `stack()` reads the whole stack after each push, replace and pop.
pub(crate) fn stack_reads_every_committed_edit() {
    let (mut laid, home) = two_screen_app();
    let router = home.handle();
    assert_eq!(router.stack(), vec![AppRoute::Home]);

    router
        .push(AppRoute::Note { id: 1 })
        .expect("mounted router");
    assert_eq!(
        router.stack(),
        vec![AppRoute::Home, AppRoute::Note { id: 1 }]
    );
    router
        .push(AppRoute::Tag { name: "x".into() })
        .expect("mounted router");
    router
        .replace(AppRoute::NoteEdit { id: 1 })
        .expect("mounted router");
    assert_eq!(
        router.stack(),
        vec![
            AppRoute::Home,
            AppRoute::Note { id: 1 },
            AppRoute::NoteEdit { id: 1 }
        ]
    );
    settle(&mut laid);
    assert_eq!(router.pop(), Ok(true));
    assert_eq!(
        router.stack(),
        vec![AppRoute::Home, AppRoute::Note { id: 1 }]
    );
}

/// An empty saved stack restores nothing: the router opens on its floor, with
/// the pages below it that its path derives.
pub(crate) fn an_empty_restore_changes_nothing() {
    let probe = Probe::default();
    let router = Router::new(AppRoute::Note { id: 5 }, recording_pages(&probe))
        .restore(Restore::new(Vec::new()));
    let mut laid = mount(router);
    settle(&mut laid);
    assert!(laid_out_text(&laid, "Note 5"), "the floor is shown");
    assert_eq!(
        probe.handle().stack(),
        [AppRoute::Home, AppRoute::Note { id: 5 }]
    );

    // It leaves the location a router was opened at, too.
    let probe = Probe::default();
    let router = Router::from_location("/tag/x", recording_pages(&probe))
        .expect("a known location")
        .restore(Restore::new(Vec::new()));
    let mut laid = mount(router);
    settle(&mut laid);
    assert_eq!(
        probe.handle().location().expect("an entry").as_str(),
        "/tag/x"
    );
}

/// A restored stack opens on its top with no entrance transition, and the
/// first frame builds every page on it.
pub(crate) fn a_restored_stack_opens_without_a_transition() {
    let stack = vec![
        AppRoute::Home,
        AppRoute::Note { id: 5 },
        AppRoute::Tag { name: "x".into() },
    ];
    let probe = Probe::default();
    let built = Rc::new(RefCell::new(Vec::<AppRoute>::new()));
    let entrances = Rc::new(RefCell::new(Vec::<f64>::new()));
    let pages = {
        let built = Rc::clone(&built);
        let probe = probe.clone();
        move |route: &AppRoute, _ctx: &dyn BuildContext| {
            built.borrow_mut().push(route.clone());
            let label = route.to_path().to_string();
            page(&probe, move || text(label.clone()))
        }
    };
    let transitions = {
        let entrances = Rc::clone(&entrances);
        move |_ctx: &dyn BuildContext,
              animation: &RouteAnimation,
              _secondary: &RouteAnimation,
              child: BoxedView| {
            entrances.borrow_mut().push(animation.value());
            child
        }
    };
    let router = Router::new(AppRoute::Home, pages)
        .restore(Restore::new(stack.clone()))
        .transitions(transitions);
    let vsync = Vsync::new();
    let mut laid = lay_out_animated(
        VsyncScope::new(vsync.clone(), router),
        tight(400.0, 400.0),
        vsync,
    );

    assert!(
        laid_out_text(&laid, "/tag/x"),
        "the top is laid out on the first frame"
    );
    {
        let entrances = entrances.borrow();
        assert!(!entrances.is_empty(), "the pages were built");
        assert!(
            entrances.iter().all(|value| *value == 1.0),
            "no restored page runs an entrance: {entrances:?}"
        );
    }
    for route in &stack {
        assert!(
            built.borrow().contains(route),
            "the first frame builds {route:?}"
        );
    }

    // The same recording sees the entrance of a page pushed afterwards, two
    // frames into its 300 ms transition.
    entrances.borrow_mut().clear();
    probe
        .handle()
        .push(AppRoute::Note { id: 9 })
        .expect("mounted router");
    laid.pump_for(FRAME);
    laid.pump_for(FRAME);
    assert!(
        entrances.borrow().iter().any(|value| *value < 1.0),
        "a pushed page runs its entrance: {:?}",
        entrances.borrow()
    );
}

/// `stack()` lists pages only: a popup above the top page is not a route.
pub(crate) fn stack_leaves_out_popups() {
    let (mut laid, home) = two_screen_app();
    let router = home.handle();
    router
        .push(AppRoute::Note { id: 1 })
        .expect("mounted router");
    settle(&mut laid);
    let _result = home
        .navigator()
        .push(PopupRoute::<()>::new(|_ctx, _a, _s| text("Dialog".into())));
    settle(&mut laid);

    assert!(laid_out_text(&laid, "Dialog"));
    assert_eq!(
        router.stack(),
        vec![AppRoute::Home, AppRoute::Note { id: 1 }]
    );
}

/// `Debug` on a router and on its handle prints every route on the stack.
pub(crate) fn debug_prints_the_whole_stack() {
    let probe = Probe::default();
    let stack = vec![
        AppRoute::Home,
        AppRoute::Note { id: 5 },
        AppRoute::Tag { name: "x".into() },
    ];
    let printed = r#"["/", "/note/5", "/tag/x"]"#;
    let router = Router::new(AppRoute::Home, recording_pages(&probe)).restore(Restore::new(stack));
    let view = format!("{router:?}");
    assert!(view.contains(printed), "{view}");

    let _laid = mount(router);
    let handle = format!("{:?}", probe.handle());
    assert!(handle.contains(printed), "{handle}");
}

/// A route whose `Clone` or `==`, once armed, pops the router it is on.
struct PoppingRoute {
    index: u32,
    router: Rc<RefCell<Option<RouterHandle<PoppingRoute>>>>,
    pop_on_clone: Rc<Cell<bool>>,
    pop_on_eq: Rc<Cell<bool>>,
}

impl PoppingRoute {
    /// A route with its own unarmed hooks: what parsing a location yields.
    fn parsed(index: u32) -> Self {
        Self {
            index,
            router: Rc::default(),
            pop_on_clone: Rc::default(),
            pop_on_eq: Rc::default(),
        }
    }

    fn pop_router_if(&self, armed: &Cell<bool>) {
        if armed.replace(false) {
            let router = self.router.borrow().clone().expect("the page was mounted");
            assert_eq!(router.pop(), Ok(true), "the route pops the top page");
        }
    }
}

impl Clone for PoppingRoute {
    fn clone(&self) -> Self {
        self.pop_router_if(&self.pop_on_clone);
        Self {
            index: self.index,
            router: Rc::clone(&self.router),
            pop_on_clone: Rc::clone(&self.pop_on_clone),
            pop_on_eq: Rc::clone(&self.pop_on_eq),
        }
    }
}

impl PartialEq for PoppingRoute {
    fn eq(&self, other: &Self) -> bool {
        self.pop_router_if(&self.pop_on_eq);
        other.pop_router_if(&other.pop_on_eq);
        self.index == other.index
    }
}

impl Routable for PoppingRoute {
    fn to_path(&self) -> RoutePath {
        RoutePath::root().join(self.index)
    }

    fn from_path(path: &RoutePath) -> Result<Self, RouteParseError> {
        let segments: Vec<_> = path.segments().collect();
        match segments.as_slice() {
            [index] => index
                .parse()
                .map(Self::parsed)
                .map_err(|_| RouteParseError::NoMatch { path: path.clone() }),
            _ => Err(RouteParseError::NoMatch { path: path.clone() }),
        }
    }

    /// `/0/1/5` opens on `0`, `1` and `5`.
    fn back_stack(path: &RoutePath) -> Result<Vec<Self>, RouteParseError> {
        path.segments()
            .map(|index| {
                index
                    .parse()
                    .map(Self::parsed)
                    .map_err(|_| RouteParseError::NoMatch { path: path.clone() })
            })
            .collect()
    }
}

/// A page that keeps its `Router<PoppingRoute>` handle in `router`.
#[derive(Clone)]
struct HandleKeeper {
    router: Rc<RefCell<Option<RouterHandle<PoppingRoute>>>>,
}

impl View for HandleKeeper {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

impl StatefulView for HandleKeeper {
    type State = HandleKeeperState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> HandleKeeperState {
        HandleKeeperState {
            router: Rc::clone(&self.router),
        }
    }
}

struct HandleKeeperState {
    router: Rc<RefCell<Option<RouterHandle<PoppingRoute>>>>,
}

impl ViewState<HandleKeeper> for HandleKeeperState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        *self.router.borrow_mut() =
            Some(Router::<PoppingRoute>::of(ctx).expect("a Router<PoppingRoute> above"));
    }

    fn build(&self, _view: &HandleKeeper, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new("page")
    }
}

/// A mounted router on `0`, `1`, `2` whose routes pop it.
struct PoppingRouter {
    laid: LaidOut,
    handle: RouterHandle<PoppingRoute>,
    /// Arms a pop from the next route `Clone`.
    pop_on_clone: Rc<Cell<bool>>,
    /// Arms a pop from the next route `==`.
    pop_on_eq: Rc<Cell<bool>>,
}

fn popping_router() -> PoppingRouter {
    let router = Rc::new(RefCell::new(None));
    let pop_on_clone = Rc::new(Cell::new(false));
    let pop_on_eq = Rc::new(Cell::new(false));
    let route = |index| PoppingRoute {
        index,
        router: Rc::clone(&router),
        pop_on_clone: Rc::clone(&pop_on_clone),
        pop_on_eq: Rc::clone(&pop_on_eq),
    };
    let keeper = HandleKeeper {
        router: Rc::clone(&router),
    };
    let restored = Router::new(route(0), move |_route, _ctx| keeper.clone().boxed())
        .restore(Restore::new(vec![route(0), route(1), route(2)]));
    let mut laid = mount(restored);
    settle(&mut laid);
    let handle = router.borrow().clone().expect("the page was mounted");
    PoppingRouter {
        laid,
        handle,
        pop_on_clone,
        pop_on_eq,
    }
}

/// `go` compares routes after releasing the router's stack, so a route's
/// `==` may drive the router; `go` then reconciles against the pages still
/// in place.
pub(crate) fn a_route_eq_may_drive_its_router_during_go() {
    let PoppingRouter {
        mut laid,
        handle,
        pop_on_eq,
        ..
    } = popping_router();

    pop_on_eq.set(true);
    assert_eq!(handle.go("/0/1/5"), Ok(()));
    assert!(!pop_on_eq.get(), "a comparison popped the top page");
    settle(&mut laid);
    let indices: Vec<_> = handle.stack().iter().map(|route| route.index).collect();
    assert_eq!(indices, [0, 1, 5]);
}

/// `stack()` and `current()` clone routes after releasing the router's
/// stack, so a route's `Clone` may drive the router; each reads the stack as
/// it was when called.
pub(crate) fn a_route_clone_may_drive_its_router() {
    let PoppingRouter {
        mut laid,
        handle,
        pop_on_clone: armed,
        ..
    } = popping_router();
    let indices = |routes: Vec<PoppingRoute>| routes.iter().map(|r| r.index).collect::<Vec<_>>();

    armed.set(true);
    assert_eq!(indices(handle.stack()), [0, 1, 2], "the stack as read");
    assert!(!armed.get(), "a clone popped the top page");
    assert_eq!(indices(handle.stack()), [0, 1]);

    armed.set(true);
    assert_eq!(
        handle.current().expect("an entry").index,
        1,
        "the top as read"
    );
    assert!(!armed.get(), "the clone popped the top page");
    assert_eq!(indices(handle.stack()), [0]);
    settle(&mut laid);
}

// ============================================================================
// The facade under a Router
// ============================================================================

pub(crate) fn popup_routes_are_admitted_and_leave_the_location_alone() {
    let (mut laid, home) = two_screen_app();
    let router = home.handle();
    let navigator = home.navigator();

    let _result = navigator.push(PopupRoute::<()>::new(|_ctx, _a, _s| {
        Text::new("Dialog").into_view().boxed()
    }));
    settle(&mut laid);
    assert_eq!(
        navigator.route_ids().len(),
        2,
        "the popup is on the navigator"
    );
    assert!(laid_out_text(&laid, "Dialog"));
    assert_eq!(router.location(), Some(RoutePath::root()));
    assert!(!router.can_pop(), "a popup is not a page");

    assert_eq!(router.pop(), Ok(true), "pop dismisses the popup first");
    settle(&mut laid);
    assert_eq!(navigator.route_ids().len(), 1);
    assert_eq!(router.location(), Some(RoutePath::root()));
    assert!(laid.find_text("Dialog").is_none());
}

// ============================================================================
// Lookup
// ============================================================================

/// What a [`BuildProbe`] saw in its last `build`.
#[derive(Clone, Default)]
struct Seen {
    router: Rc<RefCell<Option<Acquired>>>,
    page: Rc<RefCell<Option<PageHandle>>>,
    /// Whether the probe has built at all.
    built: Rc<Cell<bool>>,
    /// What an edit attempted from `build` answered.
    edits: Rc<RefCell<Vec<String>>>,
}

/// Resolves `Router::of` and `PageHandle::of` in `build`, optionally tries to
/// navigate there, then builds `child`.
#[derive(Clone, StatelessView)]
struct BuildProbe {
    seen: Seen,
    edit_in_build: bool,
    child: Rc<dyn Fn() -> BoxedView>,
}

impl StatelessView for BuildProbe {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let router = Router::<AppRoute>::of(ctx);
        let page = PageHandle::of(ctx);
        if self.edit_in_build {
            let mut edits = self.seen.edits.borrow_mut();
            if let Ok(router) = &router {
                edits.push(format!("push {:?}", router.push(AppRoute::Note { id: 9 })));
            }
            if let Some(page) = &page {
                let popup = PopupRoute::<()>::new(|_ctx, _a, _s| text("Built".to_owned()));
                edits.push(format!("push_popup {:?}", page.push_popup(popup).err()));
                edits.push(format!("pop {:?}", page.pop()));
                edits.push(format!("maybe_pop {}", page.maybe_pop()));
            }
        }
        *self.seen.router.borrow_mut() = Some(router);
        *self.seen.page.borrow_mut() = page;
        self.seen.built.set(true);
        (self.child)()
    }
}

fn build_probe(seen: &Seen, child: impl Fn() -> BoxedView + 'static) -> BoxedView {
    BuildProbe {
        seen: seen.clone(),
        edit_in_build: false,
        child: Rc::new(child),
    }
    .boxed()
}

/// `Router::of` and `PageHandle::of` resolve from a plain `build`: the
/// nearest `Router<R>` wins over an outer one, each page sees its own route,
/// and outside every Router the answer is `NoRouter` and no page.
pub(crate) fn router_of_resolves_the_nearest_router_from_build() {
    let (outer, inner, outside) = (Seen::default(), Seen::default(), Seen::default());
    let inner_pages = {
        let inner = inner.clone();
        move |route: &AppRoute, _ctx: &dyn BuildContext| {
            let label = format!("{route:?}");
            build_probe(&inner, move || text(label.clone()))
        }
    };
    let outer_pages = {
        let outer = outer.clone();
        move |_route: &AppRoute, _ctx: &dyn BuildContext| {
            let inner_pages = inner_pages.clone();
            build_probe(&outer, move || {
                Router::new(AppRoute::Note { id: 7 }, inner_pages.clone()).boxed()
            })
        }
    };
    let mut laid = mount(Router::new(AppRoute::Home, outer_pages));
    settle(&mut laid);

    let resolved = |seen: &Seen| {
        seen.router
            .borrow()
            .clone()
            .expect("built")
            .expect("a Router<AppRoute> is above")
    };
    let page = |seen: &Seen| {
        assert!(seen.built.get(), "built");
        seen.page.borrow().clone()
    };
    assert_eq!(resolved(&outer).current(), Some(AppRoute::Home));
    assert_eq!(
        resolved(&inner).current(),
        Some(AppRoute::Note { id: 7 }),
        "the nearest Router<AppRoute> answers, not the outer one"
    );
    let (outer_page, inner_page) = (
        page(&outer).expect("the outer probe is on a page"),
        page(&inner).expect("the inner probe is on a page"),
    );
    assert_ne!(outer_page, inner_page, "each probe names its own route");
    assert!(outer_page.is_current() && inner_page.is_current());

    let _plain = lay_out_animated(
        build_probe(&outside, || text("Alone".to_owned())),
        tight(100.0, 100.0),
        Vsync::new(),
    );
    assert_eq!(
        outside.router.borrow().clone().expect("built").err(),
        Some(RouterError::NoRouter {
            route_type: std::any::type_name::<AppRoute>(),
        })
    );
    assert_eq!(page(&outside), None, "no route above, no page");
}

/// An edit made while the UI runtime builds is refused, typed, and changes
/// nothing: `build` describes the tree (ADR-0330 §3).
pub(crate) fn a_mutation_from_build_is_refused() {
    let seen = Seen::default();
    let pages = {
        let seen = seen.clone();
        move |route: &AppRoute, _ctx: &dyn BuildContext| {
            let label = format!("{route:?}");
            BuildProbe {
                seen: seen.clone(),
                edit_in_build: true,
                child: Rc::new(move || text(label.clone())),
            }
            .boxed()
        }
    };
    let mut laid = mount(Router::new(AppRoute::Home, pages));
    settle(&mut laid);

    let edits = seen.edits.borrow().clone();
    assert!(!edits.is_empty(), "the page built");
    for edit in &edits {
        assert!(
            [
                "push Err(DuringBuild)",
                "maybe_pop false",
                "push_popup Some(DuringBuild)",
                "pop Err(DuringBuild)",
            ]
            .contains(&edit.as_str()),
            "refused from build: {edit}"
        );
    }
    let router = seen
        .router
        .borrow()
        .clone()
        .expect("built")
        .expect("under the Router");
    assert_eq!(
        router.stack(),
        vec![AppRoute::Home],
        "the stack is unchanged"
    );
    assert!(laid.find_text("Built").is_none(), "no popup was pushed");
    assert_eq!(
        router.push(AppRoute::Note { id: 1 }),
        Ok(()),
        "outside build it acts"
    );
}

// ============================================================================
// Pages
// ============================================================================

/// A popup's builder reaches the popup's own route.
fn recording_popup<T: 'static>(
    label: &'static str,
    page: &Rc<RefCell<Option<PageHandle>>>,
) -> PopupRoute<T> {
    let page = Rc::clone(page);
    PopupRoute::<T>::new(move |ctx, _a, _s| {
        *page.borrow_mut() = PageHandle::of(ctx);
        text(label.to_owned())
    })
}

/// A page's handle pops only its own route: once a popup covers the page, the
/// page's `pop`, `pop_with` and `maybe_pop` leave the popup alone, and the
/// popup's own handle pops it. A handle whose route has gone answers `Gone`.
pub(crate) fn page_handle_pops_only_its_own_route() {
    let (mut laid, home) = two_screen_app();
    let home_page = home.page();
    let popup_page = Rc::new(RefCell::new(None));
    let _result = home_page
        .push_popup(recording_popup::<()>("Covering popup", &popup_page))
        .expect("the page is on its navigator");
    settle(&mut laid);
    assert!(laid_out_text(&laid, "Covering popup"));
    assert!(!home_page.is_current());

    assert_eq!(home_page.pop(), Ok(false));
    assert_eq!(home_page.pop_with(3_u32), Ok(false));
    assert!(!home_page.maybe_pop());
    settle(&mut laid);
    assert!(
        laid_out_text(&laid, "Covering popup"),
        "the page's handle left the popup"
    );

    let popup = popup_page.borrow().clone().expect("the popup built");
    assert!(popup.is_current());
    assert!(
        popup.maybe_pop(),
        "a dismissible pop of the popup is handled"
    );
    settle(&mut laid);
    assert!(laid.find_text("Covering popup").is_none());
    assert!(home_page.is_current());
    assert_eq!(popup.pop(), Err(PageError::Gone));
    assert_eq!(home.handle().stack(), vec![AppRoute::Home]);
}

/// `can_pop` follows the route below: the Router's only page has nothing to
/// return to, a popup over it does, and a second page does.
pub(crate) fn page_handle_can_pop_follows_the_route_below() {
    let (mut laid, home) = two_screen_app();
    let home_page = home.page();
    assert!(!home_page.can_pop(), "the Router's last page cannot pop");
    assert!(!home_page.maybe_pop(), "and its back request bubbles");

    let popup_page = Rc::new(RefCell::new(None));
    let _result = home_page
        .push_popup(recording_popup::<()>("Popup", &popup_page))
        .expect("mounted");
    settle(&mut laid);
    let popup = popup_page.borrow().clone().expect("the popup built");
    assert!(popup.can_pop(), "a popup returns to its page");
    assert_eq!(popup.pop(), Ok(true));
    settle(&mut laid);
    assert!(!popup.can_pop(), "a gone route cannot pop");

    home.handle()
        .push(AppRoute::Note { id: 1 })
        .expect("mounted");
    settle(&mut laid);
    assert!(!home_page.can_pop(), "nothing is below the bottom page");
    assert!(!home_page.is_current());
}

/// A popup a page pushes resolves to the value its own handle pops it with,
/// and stays out of the Router's stack and location.
pub(crate) fn a_popup_pushed_from_a_page_resolves_to_its_value() {
    let (mut laid, home) = two_screen_app();
    let router = home.handle();
    let popup_page = Rc::new(RefCell::new(None));
    let result = home
        .page()
        .push_popup(recording_popup::<Rc<str>>("Question", &popup_page))
        .expect("mounted");
    settle(&mut laid);
    assert_eq!(router.stack(), vec![AppRoute::Home]);
    assert_eq!(router.location(), Some(RoutePath::root()));
    assert!(!result.is_completed());

    let popup = popup_page.borrow().clone().expect("the popup built");
    assert_eq!(popup.pop_with(Rc::<str>::from("yes")), Ok(true));
    settle(&mut laid);
    assert_eq!(result.try_take(), Some(Some(Rc::<str>::from("yes"))));
    assert!(laid.find_text("Question").is_none());
    assert_eq!(router.stack(), vec![AppRoute::Home]);
}

// ============================================================================
// A parent rebuild
// ============================================================================

/// A deep link pushes its top with an entrance and adds the page under it
/// without one, once that entrance settles; the added page then covers Home.
/// The add lands in the very frame the entrance settles in: the navigator
/// settles the push in that frame's animation tick, not in a later `build`,
/// where ADR-0074 §5.2 refuses controller mutation.
pub(crate) fn a_deep_link_adds_its_lower_page_in_the_frame_its_top_settles() {
    const TICK: Duration = Duration::from_millis(16);
    let frame = Rc::new(Cell::new(0_usize));
    let entering = Rc::new(Cell::new(None::<usize>));
    let home = Probe::default();
    let transitions = {
        let (frame, entering) = (Rc::clone(&frame), Rc::clone(&entering));
        move |_ctx: &dyn BuildContext,
              animation: &RouteAnimation,
              _secondary: &RouteAnimation,
              child: BoxedView| {
            if animation.value() > 0.0 && animation.value() < 1.0 {
                entering.set(Some(frame.get()));
            }
            child
        }
    };
    let vsync = Vsync::new();
    let mut laid = lay_out_animated(
        VsyncScope::new(
            vsync.clone(),
            Router::new(AppRoute::Home, pages(&home)).transitions(transitions),
        ),
        tight(400.0, 400.0),
        vsync,
    );
    laid.enable_semantics();
    laid.pump_for(TICK);

    home.handle().go("/note/1/edit").expect("a known location");
    let mut covered = None;
    for _ in 0..40 {
        frame.set(frame.get() + 1);
        laid.pump_for(TICK);
        let home_shown = laid
            .a11y_tree()
            .expect("semantics enabled")
            .find_by_label("Home page")
            .is_ok();
        if !home_shown && covered.is_none() {
            covered = Some(frame.get());
        }
    }

    let last_entering = entering.get().expect("the top ran an entrance");
    assert_eq!(
        covered,
        Some(last_entering + 1),
        "the lower page is added, covering Home, in the frame the top's entrance settles"
    );
}

/// A pushed page the router names is announced when it covers the one
/// before, and the page it uncovers when it pops (ADR-0204 §5): the
/// presentation's announcer speaks the route's name where the platform has
/// no notice of a new screen.
pub(crate) fn a_named_page_is_announced_when_pushed_and_when_uncovered() {
    let (mut laid, home) = two_screen_app();
    laid.pipeline_owner()
        .with_mut(flui_rendering::pipeline::PipelineOwner::announcements)
        .expect("the presentation has an announcement queue");
    settle(&mut laid);
    let router = home.handle();
    let polite = |laid: &LaidOut| {
        laid.a11y_tree()
            .expect("semantics enabled")
            .announcement(flui_semantics::Urgency::Polite)
            .map(str::to_owned)
    };
    assert_eq!(polite(&laid), None, "the first page is not announced");

    router.push(AppRoute::Note { id: 7 }).expect("mounted");
    settle(&mut laid);
    assert_eq!(polite(&laid).as_deref(), Some("Note page 7"));

    router.push(AppRoute::Note { id: 8 }).expect("mounted");
    settle(&mut laid);
    assert_eq!(polite(&laid).as_deref(), Some("Note page 8"));

    assert_eq!(router.pop(), Ok(true), "a page to pop");
    settle(&mut laid);
    assert_eq!(polite(&laid).as_deref(), Some("Note page 7"));
}

/// A listener that holds its router's handle keeps nothing alive once the
/// router unmounts: the router lets go of its listeners then, and refuses a
/// listener added afterwards, even by a capture's `Drop` while it lets go.
pub(crate) fn an_unmounted_router_lets_go_of_its_listeners() {
    /// Adds a listener holding the handle when it is dropped.
    struct AddsOnDrop(RouterHandle<AppRoute>, Rc<()>);
    impl Drop for AddsOnDrop {
        fn drop(&mut self) {
            let reader = self.0.clone();
            let alive = Rc::clone(&self.1);
            // The router is unmounting: the listen hands back the inert
            // form and the refused closure dies inside the call.
            let _ = self.0.listen(Rc::new(move || {
                let _held = (&alive, reader.stack());
            }));
        }
    }

    let (laid, home) = two_screen_app();
    let router = home.handle();
    let alive = Rc::new(());
    let kept = Rc::downgrade(&alive);
    let reader = router.clone();
    let held = Rc::clone(&alive);
    let _listening = router.listen(Rc::new(move || {
        let _held = (&held, reader.stack());
    }));
    let adds = AddsOnDrop(router.clone(), Rc::clone(&alive));
    let _listening_too = router.listen(Rc::new(move || {
        let _held = &adds;
    }));
    drop(alive);
    drop((router, home, laid));
    assert!(
        kept.upgrade().is_none(),
        "the listener and the router state it holds are dropped"
    );
}

/// A frame hook that panics while a stack change is being queued leaves
/// nothing stuck: the committed edit stands and is told with the next one.
pub(crate) fn a_frame_hook_panic_while_queueing_leaves_later_changes_told() {
    let (mut laid, home) = two_screen_app();
    let router = home.handle();
    let (heard, _listening) = listen(&router);
    let driver = home.driver();
    driver.set_request_frame(|| panic!("frame hook failure"));
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        router.push(AppRoute::Note { id: 1 })
    }))
    .expect_err("the frame hook's panic reaches the caller");
    assert_eq!(
        flui_foundation::panic::payload_text(failure.as_ref()),
        Some("frame hook failure")
    );
    driver.set_request_frame(|| {});

    router
        .push(AppRoute::Note { id: 2 })
        .expect("mounted router");
    settle(&mut laid);
    assert_eq!(
        *heard.borrow(),
        [vec![
            AppRoute::Home,
            AppRoute::Note { id: 1 },
            AppRoute::Note { id: 2 }
        ]],
        "the next change is told, with the one the panic interrupted"
    );
}

/// Record the stack each time `router` tells its listeners. The subscription
/// detaches at the caller's scope end, beside the log.
fn listen(
    router: &RouterHandle<AppRoute>,
) -> (
    Rc<RefCell<Vec<Vec<AppRoute>>>>,
    flui_foundation::Subscription,
) {
    let heard = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&heard);
    let reader = router.clone();
    let listening = router.listen(Rc::new(move || log.borrow_mut().push(reader.stack())));
    (heard, listening)
}

/// A router's listeners hear each committed stack change once, on the next
/// turn and before any transition ends: never from inside the navigation,
/// once for the edits of one turn, and not at all for a stack that stands.
pub(crate) fn stack_listeners_hear_each_committed_change_once() {
    let (mut laid, home) = two_screen_app();
    let router = home.handle();
    let (heard, _listening) = listen(&router);
    settle(&mut laid);
    assert!(
        heard.borrow().is_empty(),
        "the opening stack is not a change"
    );

    router
        .push(AppRoute::Note { id: 1 })
        .expect("mounted router");
    assert!(heard.borrow().is_empty(), "never told from inside a push");
    laid.pump();
    assert_eq!(
        *heard.borrow(),
        [vec![AppRoute::Home, AppRoute::Note { id: 1 }]],
        "told on the next turn, while the page is still entering"
    );

    router
        .push(AppRoute::Tag { name: "x".into() })
        .expect("mounted router");
    router
        .replace(AppRoute::NoteEdit { id: 1 })
        .expect("mounted router");
    settle(&mut laid);
    assert_eq!(
        heard.borrow()[1..],
        [vec![
            AppRoute::Home,
            AppRoute::Note { id: 1 },
            AppRoute::NoteEdit { id: 1 }
        ]],
        "two edits in one turn are told once"
    );

    router.go("/note/2/edit").expect("a known location");
    laid.pump();
    assert_eq!(
        heard.borrow()[2..],
        [vec![
            AppRoute::Home,
            AppRoute::Note { id: 2 },
            AppRoute::NoteEdit { id: 2 }
        ]],
        "a navigation that removes and adds pages is one change"
    );
    settle(&mut laid);

    assert_eq!(router.pop(), Ok(true));
    laid.pump();
    assert_eq!(
        heard.borrow()[3..],
        [vec![AppRoute::Home, AppRoute::Note { id: 2 }]],
        "a pop is told once it commits, before its exit transition ends"
    );

    settle(&mut laid);
    router.go("/note/2").expect("a known location");
    assert_eq!(router.pop(), Ok(true));
    router
        .push(AppRoute::Note { id: 2 })
        .expect("mounted router");
    settle(&mut laid);
    assert_eq!(
        heard.borrow()[4..],
        [vec![AppRoute::Home, AppRoute::Note { id: 2 }]],
        "a page replaced by an equal one is a new page"
    );
    let told = heard.borrow().len();
    router.go("/note/2").expect("a known location");
    settle(&mut laid);
    assert_eq!(
        heard.borrow().len(),
        told,
        "a stack that stands is not told"
    );
}

/// A listener may navigate: what it does is told in the next delivery, and
/// nothing recurses.
pub(crate) fn a_stack_listener_may_navigate() {
    let (mut laid, home) = two_screen_app();
    let router = home.handle();
    let (heard, _listening) = listen(&router);
    let driver = router.clone();
    let _listening = router.listen(Rc::new(move || {
        if driver.current() == Some(AppRoute::Note { id: 1 }) {
            driver
                .push(AppRoute::NoteEdit { id: 1 })
                .expect("mounted router");
        }
    }));
    router
        .push(AppRoute::Note { id: 1 })
        .expect("mounted router");
    settle(&mut laid);
    assert_eq!(
        *heard.borrow(),
        [
            vec![AppRoute::Home, AppRoute::Note { id: 1 }],
            vec![
                AppRoute::Home,
                AppRoute::Note { id: 1 },
                AppRoute::NoteEdit { id: 1 }
            ],
        ],
        "the listener's push is the next delivery"
    );
}

// ============================================================================
// Typed page results
// ============================================================================

/// A page pushed for a result resolves to the value it is popped with. The
/// value is owner-local (`Rc` is not `Send`), and a `pop_with` that would take
/// the last page changes nothing.
pub(crate) fn push_for_result_resolves_to_the_value_the_page_is_popped_with() {
    let (mut laid, home) = two_screen_app();
    let router = home.handle();
    let result = router
        .push_for_result::<Rc<str>>(AppRoute::NoteEdit { id: 1 })
        .expect("mounted router");
    settle(&mut laid);
    assert!(laid_out_text(&laid, "Edit 1"));
    assert!(!result.is_completed(), "the page is still on the stack");

    assert_eq!(router.pop_with(Rc::<str>::from("saved")), Ok(true));
    settle(&mut laid);
    assert_eq!(router.current(), Some(AppRoute::Home));
    assert_eq!(result.try_take(), Some(Some(Rc::<str>::from("saved"))));
    assert_eq!(result.try_take(), None, "a value is delivered once");

    assert_eq!(router.pop_with(()), Ok(false));
    settle(&mut laid);
    assert_eq!(router.stack(), vec![AppRoute::Home]);
}

/// A push that asks for another type than its route declares is refused, and
/// nothing is pushed.
pub(crate) fn push_for_result_of_another_type_is_refused_before_the_push() {
    let (mut laid, home) = two_screen_app();
    let router = home.handle();
    let refused = |declared, asked| RouterError::ResultType { declared, asked };
    let number = ResultType::of::<u32>();
    let unit = ResultType::of::<()>();

    let asked = router.push_for_result::<bool>(AppRoute::Note { id: 1 });
    assert_eq!(
        asked.map(drop),
        Err(refused(number, ResultType::of::<bool>()))
    );
    let asked = router.push_for_result::<u32>(AppRoute::Tag { name: "a".into() });
    assert_eq!(asked.map(drop), Err(refused(unit, number)));
    settle(&mut laid);
    assert_eq!(router.stack(), vec![AppRoute::Home]);
    assert_eq!(
        refused(number, unit).to_string(),
        "the page returns `u32`, not `()`"
    );
}

/// A pop with a value of another type than the top page or popup returns is
/// refused through either handle: the page stays, its result still waits, and
/// a value of the type then reaches it.
pub(crate) fn pop_with_a_value_of_another_type_keeps_the_page() {
    let (mut laid, home) = two_screen_app();
    let router = home.handle();
    let result = router
        .push_for_result::<u32>(AppRoute::Note { id: 1 })
        .expect("mounted router");
    settle(&mut laid);
    let top = vec![AppRoute::Home, AppRoute::Note { id: 1 }];
    let (declared, asked) = (ResultType::of::<u32>(), ResultType::of::<&str>());

    assert_eq!(
        router.pop_with("not a number"),
        Err(RouterError::ResultType { declared, asked })
    );
    assert_eq!(router.stack(), top);
    assert!(!result.is_completed());

    let popup_page = Rc::new(RefCell::new(None));
    let answer = home
        .page()
        .push_popup(recording_popup::<bool>("Sure?", &popup_page));
    assert_eq!(answer.map(drop), Ok(()));
    settle(&mut laid);
    let popup = popup_page.borrow().clone().expect("the popup built");
    let declared = ResultType::of::<bool>();
    let number = ResultType::of::<u32>();
    assert_eq!(
        popup.pop_with(7_u32),
        Err(PageError::ResultType {
            declared,
            asked: number
        })
    );
    assert_eq!(
        router.pop_with(7_u32),
        Err(RouterError::ResultType {
            declared,
            asked: number
        }),
        "the popup is on top"
    );
    assert!(popup.is_current());
    assert_eq!(router.pop_with(true), Ok(true));
    settle(&mut laid);
    assert_eq!(router.stack(), top);

    assert_eq!(router.pop_with(7_u32), Ok(true));
    settle(&mut laid);
    assert_eq!(result.try_take(), Some(Some(7)));
}

/// A page nobody pushed for a result pops with a value of its type, and with
/// no other.
pub(crate) fn a_page_nobody_awaits_pops_with_its_own_type() {
    let (mut laid, home) = two_screen_app();
    let router = home.handle();
    assert_eq!(router.push(AppRoute::Note { id: 1 }), Ok(()));
    settle(&mut laid);
    assert!(matches!(
        router.pop_with("not a number"),
        Err(RouterError::ResultType { .. })
    ));
    assert_eq!(router.pop_with(7_u32), Ok(true));
    settle(&mut laid);
    assert_eq!(router.stack(), vec![AppRoute::Home]);
}

/// A page that leaves without a value resolves to `None`, whichever way
/// it leaves: a plain pop, a replace, a `go` that drops it.
pub(crate) fn a_page_left_without_a_value_resolves_to_none() {
    type Leave = fn(&RouterHandle<AppRoute>);
    let leaves: [(&str, Leave); 3] = [
        ("pop", |router| {
            assert_eq!(router.pop(), Ok(true));
        }),
        ("replace", |router| {
            assert_eq!(router.replace(AppRoute::Note { id: 2 }), Ok(()));
        }),
        ("go", |router| {
            assert_eq!(router.go("/tag/x"), Ok(()));
        }),
    ];
    for (leave_by, leave) in leaves {
        let (mut laid, home) = two_screen_app();
        let router = home.handle();
        let result = router
            .push_for_result::<u32>(AppRoute::Note { id: 1 })
            .expect("mounted router");
        settle(&mut laid);
        leave(&router);
        settle(&mut laid);
        assert_eq!(result.try_take(), Some(None), "left by {leave_by}");
    }
}

/// A page holding a local history entry still leaves when a `go` drops it:
/// the sweep pops the entry, then the page, and the page's result arrives as
/// `None`. Flutter 3.50.1's `popUntilWithResult` handles the same case by
/// keeping its result from a route that handles a pop internally.
pub(crate) fn a_go_drops_a_page_holding_local_history_and_resolves_its_result() {
    use crate::navigator::local_history::HandleProbe;
    use flui_widgets::__test_access::LocalHistoryEntry;

    let home = Probe::default();
    let sink = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&sink);
    let other_pages = pages(&home);
    let mut laid = mount(Router::new(AppRoute::Home, move |route, ctx| match route {
        AppRoute::Note { .. } => HandleProbe {
            sink: Rc::clone(&capture),
        }
        .into_view()
        .boxed(),
        other => other_pages(other, ctx),
    }));
    let router = home.handle();
    let result = router
        .push_for_result::<u32>(AppRoute::Note { id: 1 })
        .expect("mounted router");
    settle(&mut laid);
    let local = sink
        .borrow()
        .clone()
        .expect("the page provides its local history");
    let removed = Rc::new(Cell::new(0));
    let count = Rc::clone(&removed);
    let _entry = local.add(LocalHistoryEntry::new().on_remove(move || {
        count.set(count.get() + 1);
    }));

    assert_eq!(router.go("/"), Ok(()));
    settle(&mut laid);
    assert_eq!(removed.get(), 1, "the entry is popped once");
    assert_eq!(router.stack(), vec![AppRoute::Home], "the page left too");
    assert_eq!(result.try_take(), Some(None));
}

/// A result still awaited when its router unmounts resolves to `None` and
/// wakes its task, so no caller waits for a page that can no longer leave.
pub(crate) fn an_unmounted_router_resolves_its_pending_results_to_none() {
    use flui_foundation::testing::CountingWaker;
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    let (mut laid, home) = two_screen_app();
    let router = home.handle();
    let mut result = router
        .push_for_result::<u32>(AppRoute::Note { id: 1 })
        .expect("mounted router");
    settle(&mut laid);
    let wakes = CountingWaker::new().shared();
    let waker = wakes.waker();
    let mut context = Context::from_waker(&waker);
    assert_eq!(Pin::new(&mut result).poll(&mut context), Poll::Pending);

    drop((router, home, laid));
    assert_eq!(wakes.count(), 1, "the awaiting task is woken");
    assert_eq!(Pin::new(&mut result).poll(&mut context), Poll::Ready(None));
}

/// A waker that panics while its router unmounts leaves the other pending
/// results delivered, and its panic is the one the unmount raises.
fn a_panicking_waker_leaves_the_other_unmount_results_delivered() {
    use flui_foundation::testing::CountingWaker;
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    let (mut laid, home) = two_screen_app();
    let router = home.handle();
    let mut first = router
        .push_for_result::<u32>(AppRoute::Note { id: 1 })
        .expect("mounted router");
    let mut second = router
        .push_for_result::<u32>(AppRoute::Note { id: 2 })
        .expect("mounted router");
    settle(&mut laid);
    let failing = CountingWaker::calling(|| panic!("waker failure")).shared();
    let healthy = CountingWaker::new().shared();
    let failing_waker = failing.waker();
    let healthy_waker = healthy.waker();
    assert_eq!(
        Pin::new(&mut first).poll(&mut Context::from_waker(&failing_waker)),
        Poll::Pending
    );
    assert_eq!(
        Pin::new(&mut second).poll(&mut Context::from_waker(&healthy_waker)),
        Poll::Pending
    );

    let failure =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop((router, home, laid))))
            .expect_err("the waker's panic reaches the unmount");
    assert_eq!(
        flui_foundation::panic::payload_text(failure.as_ref()),
        Some("waker failure")
    );
    assert_eq!(failing.count(), 1);
    assert_eq!(healthy.count(), 1, "the other task is woken");
    assert_eq!(first.try_take(), Some(None));
    assert_eq!(second.try_take(), Some(None));
}

/// The handles a page hands out: its own and its router's.
type PageAndRouter = (PageHandle, RouterHandle<AppRoute>);

/// An app dropped with a popup open frees what the popup's builder holds,
/// whichever handle it captured: a handle names its navigator or router
/// without keeping it, so the builder, held by the route the navigator's
/// history holds, closes no cycle through it.
pub(crate) fn an_app_dropped_with_a_popup_open_frees_its_builder() {
    let mut leaked = Vec::new();
    for captures_router in [false, true] {
        // The page hands its handles out on its first build only, and the test
        // keeps none of them.
        let given = Rc::new(Cell::new(false));
        let handles: Rc<RefCell<Option<PageAndRouter>>> = Rc::default();
        let laid = {
            let (handles, given) = (Rc::clone(&handles), Rc::clone(&given));
            mount(Router::new(
                AppRoute::Home,
                move |_route: &AppRoute, ctx: &dyn BuildContext| {
                    let page = PageHandle::of(ctx).expect("a page is on a route");
                    let router = Router::<AppRoute>::of(ctx).expect("the Router is above");
                    if !given.replace(true) {
                        *handles.borrow_mut() = Some((page, router));
                    }
                    text("Home".to_owned())
                },
            ))
        };
        let (page, router) = handles.borrow_mut().take().expect("the page built");
        let token = Rc::new(());
        let kept = Rc::downgrade(&token);
        let held: Box<dyn std::any::Any> = if captures_router {
            Box::new(router)
        } else {
            drop(router);
            Box::new(page.clone())
        };
        let popup = PopupRoute::<()>::new(move |_ctx, _a, _s| {
            let _held = (&token, &held);
            text("Popup".to_owned())
        });
        let result = page.push_popup(popup).expect("mounted");
        let mut laid = laid;
        settle(&mut laid);
        assert!(laid_out_text(&laid, "Popup"));

        drop((laid, page, result));
        if kept.upgrade().is_some() {
            leaked.push(if captures_router {
                "RouterHandle"
            } else {
                "PageHandle"
            });
        }
    }
    assert!(
        leaked.is_empty(),
        "a popup builder that holds a {leaked:?} outlives its app"
    );
}

// ============================================================================
// A transition rebuilds the transitions, not the pages
// ============================================================================
/// A push and a pop run their transition on the frames that follow, and each
/// tick rebuilds the transitions around the two pages, not the pages: the
/// page builder of the route going out and of the route coming in runs a
/// fixed number of times however many frames the transition takes (Flutter's
/// `_ModalScopeState._page`). A new router view still rebuilds every page.
pub(crate) fn a_transition_tick_rebuilds_neither_page() {
    // Calls of the home page builder, the note page builder and the
    // transitions builder.
    let calls = Rc::new(RefCell::new([0_usize; 3]));
    let home = Probe::default();
    let router = {
        let (calls, home) = (Rc::clone(&calls), home.clone());
        move || {
            let (page_calls, transition_calls) = (Rc::clone(&calls), Rc::clone(&calls));
            let pages = pages(&home);
            Router::new(
                AppRoute::Home,
                move |route: &AppRoute, ctx: &dyn BuildContext| {
                    page_calls.borrow_mut()[usize::from(*route != AppRoute::Home)] += 1;
                    pages(route, ctx)
                },
            )
            .transitions(move |_ctx, _primary, _secondary, page| {
                transition_calls.borrow_mut()[2] += 1;
                page
            })
        }
    };
    let vsync = Vsync::new();
    let mut laid = lay_out_animated(
        VsyncScope::new(vsync.clone(), router()),
        tight(400.0, 400.0),
        vsync.clone(),
    );
    settle(&mut laid);
    let pages_built = |calls: &Rc<RefCell<[usize; 3]>>| {
        let [home, note, _] = *calls.borrow();
        [home, note]
    };
    let transitions_built = |calls: &Rc<RefCell<[usize; 3]>>| calls.borrow()[2];
    assert_eq!(pages_built(&calls), [1, 0], "the home page is built once");

    // Ticks a sixtieth of a second apart: the 300 ms transition takes
    // eighteen of them, and each one rebuilds the transitions.
    let transition = |laid: &mut LaidOut| {
        let before = transitions_built(&calls);
        for _ in 0..30 {
            laid.pump_for(Duration::from_nanos(16_666_667));
        }
        transitions_built(&calls) - before
    };

    home.handle()
        .push(AppRoute::Note { id: 1 })
        .expect("the router is mounted");
    let ticks = transition(&mut laid);
    assert!(laid_out_text(&laid, "Note 1"), "the push finished");
    assert!(
        ticks >= 18,
        "the push rebuilt its transitions {ticks} times"
    );
    // Each route changes state in a push (the one going out is covered, the
    // one coming in settles), and its entry hands its scope a new view then:
    // the scope keeps the page it built, as Flutter's keeps `_page` across a
    // push, and only the transitions are built again.
    assert_eq!(
        pages_built(&calls),
        [1, 1],
        "the push built the new page once and the covered page not again"
    );

    assert_eq!(home.handle().pop(), Ok(true), "the note pops");
    let ticks = transition(&mut laid);
    assert!(!laid_out_text(&laid, "Note 1"), "the pop finished");
    assert!(ticks >= 18, "the pop rebuilt its transitions {ticks} times");
    assert_eq!(
        pages_built(&calls),
        [1, 1],
        "the pop built neither the page uncovered nor the page going out"
    );

    laid.pump_widget(VsyncScope::new(vsync, router()));
    assert_eq!(
        pages_built(&calls),
        [2, 1],
        "a new router view builds its page again"
    );
}

/// The floor opens with the pages below it that its path derives, and a
/// restored stack stands in place of all of them.
pub(crate) fn a_floor_opens_with_the_pages_its_path_derives() {
    let floor = || AppRoute::NoteEdit { id: 5 };
    let restored = vec![AppRoute::Tag { name: "x".into() }];
    for (restore, opened) in [
        (
            None,
            vec![AppRoute::Home, AppRoute::Note { id: 5 }, floor()],
        ),
        (Some(restored.clone()), restored),
    ] {
        let probe = Probe::default();
        let mut router = Router::new(floor(), recording_pages(&probe));
        if let Some(stack) = restore {
            router = router.restore(Restore::new(stack));
        }
        let mut laid = mount(router);
        settle(&mut laid);
        assert_eq!(probe.handle().stack(), opened);
    }
}

/// A route with a name that its path does not print and `==` ignores.
#[derive(Clone)]
struct Named {
    name: &'static str,
    path: &'static str,
}

impl PartialEq for Named {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
    }
}

impl Routable for Named {
    fn to_path(&self) -> RoutePath {
        RoutePath::parse(self.path).expect("a path")
    }

    fn from_path(path: &RoutePath) -> Result<Self, RouteParseError> {
        let path = match path.as_str() {
            "/" | "/moved" => "/",
            "/detail" => "/detail",
            _ => return Err(RouteParseError::NoMatch { path: path.clone() }),
        };
        Ok(Self {
            name: "parsed",
            path,
        })
    }
}

/// The names on the stack a Router over `Named { name: "own", path }` opens
/// with.
fn names_opened_over(path: &'static str) -> Vec<&'static str> {
    let handle = Rc::new(RefCell::new(None));
    let router = Router::new(Named { name: "own", path }, {
        let handle = Rc::clone(&handle);
        move |_route: &Named, ctx: &dyn BuildContext| {
            *handle.borrow_mut() = Router::<Named>::of(ctx).ok();
            text("page".to_owned())
        }
    });
    let mut laid = mount(router);
    settle(&mut laid);
    let handle: RouterHandle<Named> = handle.borrow().clone().expect("a page was built");
    handle.stack().iter().map(|route| route.name).collect()
}

/// A floor opens as the application's own value, and alone when its path
/// parses to another route or to none.
pub(crate) fn a_floor_its_path_does_not_parse_back_to_opens_alone() {
    assert_eq!(names_opened_over("/detail"), ["parsed", "own"]);
    assert_eq!(names_opened_over("/moved"), ["own"], "parses to another");
    assert_eq!(names_opened_over("/gone"), ["own"], "parses to none");
}
