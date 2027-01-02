//! What the pages of an `Outlet` take from it: its transitions, its
//! transition duration and the label of the value each shows (ADR-0443 §2).
//!
//! # Scenarios
//!
//! A page enters under the transitions of its `Outlet` over the duration the
//! `Outlet` had when the page was placed, and a rebuilt `Outlet` gives its
//! new transitions to the pages it holds and its new duration to the pages
//! placed later. A page of an `Outlet` with no transitions of its own adopts
//! the ambient ones. A page announces the label of its child value.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::{ValueListenable, ValueNotifier};
use flui_protocol::locator::Locator;
use flui_testing::scenario::{Tester, find::Find};
use flui_view::navigation::RouteParseError;
use flui_widgets::prelude::*;
use flui_widgets::{
    Nested, Outlet, PageTransitionBuilder, PageTransitions, RouteAnimation, SizedBox,
    ValueListenableBuilder,
};

#[derive(Routable, Debug, Clone, PartialEq)]
enum AppRoute {
    #[nest("/chapters")]
    Chapters(Nested<Chapter>),
}

/// A route written by hand, to give its values a label.
#[derive(Debug, Clone, PartialEq)]
struct Chapter(u32);

impl Routable for Chapter {
    fn to_path(&self) -> RoutePath {
        RoutePath::root().join(self.0)
    }

    fn from_path(path: &RoutePath) -> Result<Self, RouteParseError> {
        path.segments()
            .next()
            .and_then(|segment| segment.parse().ok())
            .map(Self)
            .ok_or_else(|| RouteParseError::NoMatch { path: path.clone() })
    }

    fn semantics_label(&self) -> Option<String> {
        Some(format!("Chapter {}", self.0))
    }
}

fn chapter(number: u32) -> AppRoute {
    AppRoute::Chapters(Nested::new(Chapter(number)))
}

/// What the `Outlet` of the next shell build is given, and what its
/// transitions were called with.
#[derive(Default)]
struct OutletLog {
    router: RefCell<Option<RouterHandle<AppRoute>>>,
    /// The transitions' generation, when the `Outlet` has any.
    generation: Cell<Option<u32>>,
    duration: Cell<Option<Duration>>,
    /// The generation of each call of the transitions, with the entrance it
    /// was given.
    calls: RefCell<Vec<(u32, RouteAnimation)>>,
}

impl OutletLog {
    fn router(&self) -> RouterHandle<AppRoute> {
        self.router.borrow().clone().expect("the shell was built")
    }

    /// The entrance of the page that entered last: the others have ended
    /// theirs.
    fn entrance(&self) -> f64 {
        let calls = self.calls.borrow();
        assert!(!calls.is_empty(), "transitions were built");
        calls
            .iter()
            .map(|(_, entrance)| entrance.value())
            .fold(1.0, f64::min)
    }
}

/// The app under test, opened on the first chapter, and what rebuilds it.
fn app(outlet_log: &Rc<OutletLog>) -> (BoxedView, Rc<ValueNotifier<u32>>) {
    let rebuild = Rc::new(ValueNotifier::new(0_u32));
    let outlet_log = Rc::clone(outlet_log);
    let view = ValueListenableBuilder::new(
        Rc::clone(&rebuild) as Rc<dyn ValueListenable<u32>>,
        move |_ctx, _, _child| {
            let outlet_log = Rc::clone(&outlet_log);
            Router::new(
                chapter(1),
                move |_route: &AppRoute, ctx: &dyn BuildContext| {
                    *outlet_log.router.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
                    let mut outlet = Outlet::new(|_chapter: &Chapter, _ctx: &dyn BuildContext| {
                        SizedBox::new(10.0, 10.0).boxed()
                    });
                    if let Some(generation) = outlet_log.generation.get() {
                        let outlet_log = Rc::clone(&outlet_log);
                        outlet = outlet.transitions(move |_ctx, primary, _secondary, page| {
                            outlet_log
                                .calls
                                .borrow_mut()
                                .push((generation, Rc::clone(primary)));
                            page
                        });
                    }
                    if let Some(duration) = outlet_log.duration.get() {
                        outlet = outlet.transition_duration(duration);
                    }
                    outlet.boxed()
                },
            )
            .boxed()
        },
    );
    (view.boxed(), rebuild)
}

/// Let `by` pass in frames of 50 ms.
fn pass(t: &mut Tester, by: Duration) {
    let frame = Duration::from_millis(50);
    for _ in 0..by.as_millis() / frame.as_millis() {
        t.pump_for(frame);
    }
}

#[test]
fn a_page_enters_under_its_outlets_transitions_and_duration() {
    let outlet_log = Rc::new(OutletLog::default());
    outlet_log.generation.set(Some(1));
    outlet_log.duration.set(Some(Duration::from_secs(4)));
    let (app, rebuild) = app(&outlet_log);
    let mut t = Tester::mount(app);
    pass(&mut t, Duration::from_secs(1));

    assert_eq!(outlet_log.router().push(chapter(2)), Ok(()));
    pass(&mut t, Duration::from_secs(2));
    let half = outlet_log.entrance();
    assert!((0.3..0.7).contains(&half), "half of four seconds: {half}");
    pass(&mut t, Duration::from_secs(3));
    assert!((outlet_log.entrance() - 1.0).abs() < f64::EPSILON);

    // The rebuilt `Outlet` gives both to what it shows from now on.
    outlet_log.calls.borrow_mut().clear();
    outlet_log.generation.set(Some(2));
    outlet_log.duration.set(Some(Duration::from_secs(8)));
    rebuild.notify();
    pass(&mut t, Duration::from_millis(100));
    let generations: Vec<u32> = outlet_log
        .calls
        .borrow()
        .iter()
        .map(|call| call.0)
        .collect();
    assert!(!generations.is_empty(), "the pages it holds build again");
    assert!(generations.iter().all(|&generation| generation == 2));
    assert_eq!(outlet_log.router().push(chapter(3)), Ok(()));
    pass(&mut t, Duration::from_secs(4));
    let half = outlet_log.entrance();
    assert!((0.3..0.7).contains(&half), "half of eight seconds: {half}");
}

/// Ambient transitions that count the pages they wrap.
struct Counted(Rc<Cell<usize>>);

impl PageTransitionBuilder for Counted {
    fn duration(&self) -> Duration {
        Duration::from_millis(300)
    }

    fn build(
        &self,
        _ctx: &dyn BuildContext,
        _primary: &RouteAnimation,
        _secondary: &RouteAnimation,
        child: BoxedView,
    ) -> BoxedView {
        self.0.set(self.0.get() + 1);
        child
    }
}

#[test]
fn a_page_of_an_outlet_with_no_transitions_adopts_the_ambient_ones() {
    let outlet_log = Rc::new(OutletLog::default());
    let (app, _rebuild) = app(&outlet_log);
    let wrapped = Rc::new(Cell::new(0));
    let mut t =
        Tester::mount(PageTransitions::new(app).page(Rc::new(Counted(Rc::clone(&wrapped)))));
    pass(&mut t, Duration::from_secs(1));
    wrapped.set(0);
    assert_eq!(outlet_log.router().push(chapter(2)), Ok(()));
    pass(&mut t, Duration::from_secs(1));
    assert!(
        wrapped.get() > 0,
        "the pushed page runs the ambient entrance"
    );
}

#[test]
fn a_page_announces_the_label_of_its_child_value() {
    let outlet_log = Rc::new(OutletLog::default());
    let (app, _rebuild) = app(&outlet_log);
    let mut t = Tester::mount(app);
    assert_eq!(outlet_log.router().push(chapter(2)), Ok(()));
    pass(&mut t, Duration::from_secs(1));
    let label = Find::from_locator(Locator::named("Chapter 2"));
    assert_eq!(t.find_all(&label.all()).len(), 1);
}
