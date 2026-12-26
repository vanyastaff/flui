//! A popup opened from a page inside an `Outlet` (ADR-0443 §2): it is held by
//! the Router's outer navigator, above the shell.
//!
//! # Scenarios
//!
//! Its barrier covers the bar the shell draws beside its `Outlet`: a tap on the
//! bar closes the popup and does not reach the bar. A popup opened from a popup
//! on the `Outlet`'s navigator goes to the outer one too. The page under it is
//! not current and pops nothing; every way back takes the popup and leaves the
//! stack; an edit of the Router or of the run that moves an entry takes the
//! popup with it. Its result reaches the page that opened it, and the focus
//! returns to the field that had it. A page that has left, or whose run has,
//! opens nothing, and a swipe released under a popup leaves its page.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_interaction::focus::FocusNode;
use flui_protocol::geometry::LogicalPoint;
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_testing::scenario::gesture::tap_at;
use flui_testing::scenario::{HeldPointer, Tester};
use flui_widgets::__test_access::NavigatorHandle;
use flui_widgets::prelude::*;
use flui_widgets::{
    Column, Expanded, Focus, GestureDetector, Nested, Outlet, PageError, PageHandle,
    PageTransitions, ParallaxPageTransition, PopupRoute, Restore, SizedBox,
};

const FRAME: Duration = Duration::from_millis(50);

/// On the bar the shell draws above its `Outlet`.
const BAR: LogicalPoint = LogicalPoint::new(5.0, 5.0);

#[derive(Routable, Debug, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    #[route("/login")]
    Login,
    #[nest("/settings")]
    Settings(Nested<PaneRoute>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum PaneRoute {
    #[route("/")]
    Index,
    #[route("/privacy")]
    Privacy,
}

fn index() -> AppRoute {
    AppRoute::Settings(Nested::new(PaneRoute::Index))
}

fn privacy() -> AppRoute {
    AppRoute::Settings(Nested::new(PaneRoute::Privacy))
}

/// What the pages saw when each last built.
struct Seen {
    router: RefCell<Option<RouterHandle<AppRoute>>>,
    run: RefCell<Option<RouterHandle<PaneRoute>>>,
    outer: RefCell<Option<NavigatorHandle>>,
    inner: RefCell<Option<NavigatorHandle>>,
    privacy: RefCell<Option<PageHandle>>,
    /// Taps the shell's bar received.
    bar_taps: Cell<u32>,
    /// The field of the `Privacy` page.
    field: Rc<FocusNode>,
}

impl Seen {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            router: RefCell::default(),
            run: RefCell::default(),
            outer: RefCell::default(),
            inner: RefCell::default(),
            privacy: RefCell::default(),
            bar_taps: Cell::new(0),
            field: FocusNode::with_debug_label("the page's field"),
        })
    }

    fn router(&self) -> RouterHandle<AppRoute> {
        self.router.borrow().clone().expect("a page was built")
    }

    fn run(&self) -> RouterHandle<PaneRoute> {
        self.run.borrow().clone().expect("a page was built")
    }

    fn privacy(&self) -> PageHandle {
        self.privacy.borrow().clone().expect("the page was built")
    }

    /// How many routes the outer navigator and the `Outlet`'s hold.
    fn routes(&self) -> (usize, usize) {
        let count = |navigator: &RefCell<Option<NavigatorHandle>>| {
            let navigator = navigator.borrow();
            navigator
                .as_ref()
                .expect("a page was built")
                .route_ids()
                .len()
        };
        (count(&self.outer), count(&self.inner))
    }
}

fn app(stack: Vec<AppRoute>, seen: &Rc<Seen>) -> Router<AppRoute> {
    let seen = Rc::clone(seen);
    Router::new(
        AppRoute::Home,
        move |route: &AppRoute, ctx: &dyn BuildContext| {
            *seen.router.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
            *seen.outer.borrow_mut() = NavigatorHandle::maybe_of(ctx);
            if !matches!(route, AppRoute::Settings(_)) {
                return SizedBox::new(10.0, 10.0).boxed();
            }
            let tapped = Rc::clone(&seen);
            let bar = GestureDetector::new()
                .on_tap(move |_ctx| tapped.bar_taps.set(tapped.bar_taps.get() + 1))
                .child(ColoredBox::new(Color::rgb(10, 20, 30)));
            let seen = Rc::clone(&seen);
            let outlet = Outlet::new(move |pane: &PaneRoute, ctx: &dyn BuildContext| {
                *seen.run.borrow_mut() = Router::<PaneRoute>::of(ctx).ok();
                *seen.inner.borrow_mut() = NavigatorHandle::maybe_of(ctx);
                if *pane == PaneRoute::Index {
                    return SizedBox::new(10.0, 10.0).boxed();
                }
                *seen.privacy.borrow_mut() = PageHandle::of(ctx);
                Focus::new(SizedBox::new(10.0, 10.0))
                    .focus_node(Rc::clone(&seen.field))
                    .boxed()
            });
            Column::new(vec![
                SizedBox::new(800.0, 40.0).child(bar).boxed(),
                Expanded::new(outlet).boxed(),
            ])
            .boxed()
        },
    )
    .restore(Restore::new(stack))
}

/// The app on `[Home, Index, Privacy]`.
fn open() -> (Tester, Rc<Seen>) {
    let seen = Seen::new();
    let mut t = Tester::mount(app(vec![AppRoute::Home, index(), privacy()], &seen));
    settle(&mut t);
    (t, seen)
}

fn settle(t: &mut Tester) {
    t.pump_for(FRAME * 10);
}

fn dialog() -> PopupRoute<i32> {
    PopupRoute::new(|_ctx, _animation, _secondary| {
        Center::new().child(SizedBox::new(10.0, 10.0)).boxed()
    })
    .barrier_dismissible(true)
}

#[test]
fn a_popup_of_a_page_in_an_outlet_covers_the_bar_of_the_shell() {
    let (mut t, seen) = open();
    t.perform(&tap_at(BAR));
    settle(&mut t);
    assert_eq!(seen.bar_taps.get(), 1, "the bar takes a tap");

    let result = seen.privacy().push_popup(dialog()).expect("a popup");
    settle(&mut t);
    assert_eq!(seen.routes(), (3, 2), "above the shell, not in the Outlet");
    t.perform(&tap_at(BAR));
    settle(&mut t);
    assert_eq!(seen.bar_taps.get(), 1, "the barrier takes the tap");
    assert_eq!(seen.routes(), (2, 2), "which closes the popup");
    assert_eq!(result.try_take(), Some(Ok(None)));
}

#[test]
fn a_popup_of_a_popup_on_the_outlets_navigator_goes_above_the_shell() {
    let (mut t, seen) = open();
    let menu = Rc::new(RefCell::new(None));
    let opened = Rc::clone(&menu);
    let inner = seen.inner.borrow().clone().expect("a page was built");
    drop(
        inner.push(PopupRoute::<()>::new(move |ctx, _animation, _secondary| {
            *opened.borrow_mut() = PageHandle::of(ctx);
            SizedBox::new(10.0, 10.0).boxed()
        })),
    );
    settle(&mut t);
    assert_eq!(seen.routes(), (2, 3), "the menu");
    let menu = menu.borrow().clone().expect("the menu was built");
    drop(menu.push_popup(dialog()).expect("a popup"));
    settle(&mut t);
    assert_eq!(seen.routes(), (3, 3));
}

/// A way back while a popup is up: whether it was handled.
type Back = fn(&Seen, &mut HeadlessHost) -> bool;

#[test]
fn each_way_back_takes_the_popup_and_leaves_the_stack() {
    let ways: [(&str, Back); 3] = [
        ("a system Back", |_, host| {
            let window = host.primary_window();
            host.simulate_system_back(window)
        }),
        ("the Router pops", |seen, _| seen.router().pop() == Ok(true)),
        ("the run pops", |seen, _| seen.run().pop() == Ok(true)),
    ];
    for (name, back) in ways {
        let seen = Seen::new();
        let stack = vec![AppRoute::Home, index(), privacy()];
        let mut host = HeadlessHost::new(HeadlessWindow::new(800, 600));
        host.attach(&app(stack.clone(), &seen))
            .expect("a fresh window");
        let settle = |host: &mut HeadlessHost| {
            for _ in 0..10 {
                let _ = host.pump(FRAME);
            }
        };
        settle(&mut host);
        let page = seen.privacy();
        let result = page.push_popup(dialog()).expect("a popup");
        settle(&mut host);
        assert!(!page.is_current(), "{name}: the popup covers the page");
        assert!(!page.maybe_pop(), "{name}");
        assert_eq!(page.pop(), Ok(false), "{name}: the page stays under it");
        assert_eq!(seen.routes(), (3, 2), "{name}");

        assert!(back(&seen, &mut host), "{name}");
        settle(&mut host);
        assert_eq!(seen.routes(), (2, 2), "{name}: the popup went");
        assert_eq!(result.try_take(), Some(Ok(None)), "{name}");
        assert_eq!(seen.router().stack(), stack, "{name}");
        assert!(page.is_current(), "{name}");
        assert_eq!(page.pop(), Ok(true), "{name}: then the page pops");
    }
}

/// An edit made while a popup is up, and the stack it leaves.
type Edit = (&'static str, fn(&Seen), Vec<AppRoute>);

#[test]
fn an_edit_that_moves_an_entry_takes_the_popup_with_it() {
    let edits: [Edit; 4] = [
        (
            "the run goes to its index",
            |seen| seen.run().go("/").expect("a location of the run"),
            vec![AppRoute::Home, index()],
        ),
        (
            "the run replaces its top",
            |seen| seen.run().replace(PaneRoute::Index).expect("an edit"),
            vec![AppRoute::Home, index(), index()],
        ),
        (
            "the Router pushes a page of the run",
            |seen| seen.router().push(index()).expect("an edit"),
            vec![AppRoute::Home, index(), privacy(), index()],
        ),
        (
            "the Router leaves the run",
            |seen| seen.router().go("/login").expect("a location"),
            vec![AppRoute::Home, AppRoute::Login],
        ),
    ];
    for (name, edit, left) in edits {
        let (mut t, seen) = open();
        let result = seen.privacy().push_popup(dialog()).expect("a popup");
        settle(&mut t);
        assert_eq!(seen.routes(), (3, 2), "{name}: above the shell");
        edit(&seen);
        settle(&mut t);
        assert_eq!(seen.router().stack(), left, "{name}");
        assert_eq!(seen.routes().0, 2, "{name}: no popup is left");
        assert_eq!(result.try_take(), Some(Ok(None)), "{name}");
    }
}

#[test]
fn the_field_a_popup_took_the_focus_from_has_it_again_once_it_closes() {
    let (mut t, seen) = open();
    let _ = seen.field.request_focus();
    settle(&mut t);
    assert!(seen.field.has_primary_focus());
    let handle = Rc::new(RefCell::new(None));
    let opened = Rc::clone(&handle);
    let popup = PopupRoute::<i32>::new(move |ctx, _animation, _secondary| {
        *opened.borrow_mut() = PageHandle::of(ctx);
        SizedBox::new(10.0, 10.0).boxed()
    });
    let result = seen.privacy().push_popup(popup).expect("a popup");
    settle(&mut t);
    assert_eq!(seen.routes(), (3, 2));
    assert!(!seen.field.has_primary_focus(), "the popup has the focus");
    let popup = handle.borrow().clone().expect("the popup was built");
    assert_eq!(popup.pop_with(7), Ok(true));
    settle(&mut t);
    assert_eq!(result.try_take(), Some(Ok(Some(7))));
    assert!(seen.field.has_primary_focus());
}

#[test]
fn a_page_that_left_its_outlet_opens_no_popup() {
    let (mut t, seen) = open();
    let page = seen.privacy();
    assert_eq!(page.pop(), Ok(true));
    settle(&mut t);
    assert_eq!(page.push_popup(dialog()).err(), Some(PageError::Gone));
    // The `Outlet` leaves with its shell.
    assert_eq!(seen.router().go("/login"), Ok(()));
    settle(&mut t);
    assert_eq!(page.push_popup(dialog()).err(), Some(PageError::Gone));
}

/// A way the run of a page leaves the stack.
type Leave = fn(&Seen, &PageHandle);

#[test]
fn a_page_whose_run_left_opens_no_popup_while_the_shell_goes() {
    let ways: [(&str, Leave); 2] = [
        ("an edit leaves the run", |seen, _| {
            seen.router().go("/login").expect("a location");
        }),
        ("the run's last page pops", |_, page| {
            assert_eq!(page.pop(), Ok(true));
        }),
    ];
    for (name, leave) in ways {
        let seen = Seen::new();
        let mut t = Tester::mount(app(vec![AppRoute::Home, privacy()], &seen));
        settle(&mut t);
        let page = seen.privacy();
        leave(&seen, &page);
        assert_eq!(
            page.push_popup(dialog()).err(),
            Some(PageError::Gone),
            "{name}"
        );
        settle(&mut t);
    }
}

#[test]
fn a_swipe_released_under_a_popup_settles_the_page_back() {
    let at = |step: u32| LogicalPoint::new(f64::from(step) * 100.0 + 4.0, 200.0);
    for popup in [false, true] {
        let seen = Seen::new();
        let stack = vec![AppRoute::Home, index(), privacy()];
        let mut t = Tester::mount(
            PageTransitions::new(app(stack.clone(), &seen))
                .page(Rc::new(ParallaxPageTransition::new())),
        );
        settle(&mut t);
        let finger = HeldPointer::touch();
        finger.press(&mut t, at(0));
        finger.sweep(&mut t, &[at(1), at(2), at(3)]);
        if popup {
            drop(seen.privacy().push_popup(dialog()).expect("a popup"));
            t.pump_for(FRAME);
        }
        finger.move_to(&mut t, at(7));
        finger.release(&mut t);
        settle(&mut t);
        settle(&mut t);
        let left = if popup { &stack[..] } else { &stack[..2] };
        assert_eq!(seen.router().stack(), left, "popup: {popup}");
    }
}
