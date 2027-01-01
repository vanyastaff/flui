//! The executable half of the support seams.
//!
//! These tests predate the public Hero baseline and still pin the four support seams
//! `HeroController` reaches for:
//!
//! | Seam | What it exposes | Test group |
//! |---|---|---|
//! | 2. Observer attachment | the observer's navigator handle | `observer_*` |
//! | 3. Route introspection | the route's animation and `is_current` | `route_peer_*`, `is_current_*` |
//! | 4. Route subtree | the route's subtree context | `route_subtree_*` |
//! | 5. Overlay access | the navigator's overlay | `overlay_*` |

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use flui_view::prelude::*;
use flui_view::{BoxedView, ViewExt};
use std::cell::RefCell;

use flui_widgets::__test_access::{Navigator, NavigatorHandle, NavigatorObserver, SimpleRoute};
use flui_widgets::{PageRoute, RouteAnimation, RouteId};
use flui_widgets::{SizedBox, Text};

use flui_testing::scenario::Tester;

fn seeded_navigator() -> NavigatorHandle {
    let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    navigator.seed_initial(SimpleRoute::<i32>::new(|_ctx| {
        SizedBox::new(10.0, 10.0).into_view().boxed()
    }));
    navigator
}

fn page(_ctx: &dyn BuildContext, _a: &RouteAnimation, _s: &RouteAnimation) -> BoxedView {
    SizedBox::new(30.0, 18.0).into_view().boxed()
}

/// A root that can drop its `Navigator` between frames. `Tester::replace_root` goes
/// through `ElementTree::update`, whose dispatch is keyed by `TypeId`, so the root
/// type must not change — only this flag.
#[derive(Clone)]
struct Root {
    navigator: NavigatorHandle,
    show: bool,
}

impl View for Root {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

impl StatelessView for Root {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        if self.show {
            Navigator::new(self.navigator.clone()).boxed()
        } else {
            Text::new("gone").boxed()
        }
    }
}

fn mount_navigator(navigator: &NavigatorHandle) -> Tester {
    Tester::mount(Root {
        navigator: navigator.clone(),
        show: true,
    })
}

// ============================================================================
// Seam 2 — observer attachment
// ============================================================================

// ============================================================================
// Seam 3 — route introspection
// ============================================================================

// ============================================================================
// Seam 4 — route subtree publication
// ============================================================================

// ============================================================================
// Seam 5 — overlay access
// ============================================================================

// ============================================================================
// Seam 2, continued — the handle is usable from inside a callback
// ============================================================================

/// Mutating the stack from `did_push` is **defined** in FLUI rather than
/// rejected as re-entrancy: notifications are delivered
/// after the flush that produced them has fully settled and released the mutex, so
/// a push raised from a callback simply runs a fresh flush, and *its* notifications
/// are delivered after the outer drain finishes.
///
/// This test pins that it terminates and that the extra route lands — not that
/// anyone should do it. The re-entrant push fires from the **seeded** route's
/// `did_push`, i.e. from inside `NavigatorState::init_state`'s own flush, which is
/// the earliest and tightest moment a callback can reach back into the navigator.
///
/// Red-check: deliver notifications under the history borrow; the push from `did_push` panics on the
/// second borrow.
/// ```diff
/// src/navigator/navigator.rs
/// -            (value, history.take_outcome(), history.take_undelivered())
/// +            if let Some(outcome) = history.take_outcome() {
/// +                self.apply(operation, outcome);
/// +            }
/// +            (value, None, history.take_undelivered())
/// ```
#[test]
pub(crate) fn an_observer_may_push_from_did_push_without_deadlocking() {
    /// Pushes exactly one extra route, the first time it hears about a push.
    #[derive(Default)]
    struct Reentrant {
        handle: RefCell<Option<NavigatorHandle>>,
        pushed_once: Cell<bool>,
        depths: RefCell<Vec<usize>>,
    }
    impl NavigatorObserver for Reentrant {
        fn did_attach(&self, navigator: NavigatorHandle) {
            let _prev = self.handle.borrow_mut().replace(navigator);
        }
        fn did_push(&self, _route: RouteId, _previous: Option<RouteId>) {
            let Some(navigator) = self.handle.borrow_mut().clone() else {
                return;
            };
            self.depths.borrow_mut().push(navigator.route_ids().len());
            if self.pushed_once.replace(true) {
                return; // Guard the recursion this test is exercising.
            }
            let _result = navigator.push(PageRoute::<i32>::new(page));
        }
    }

    let navigator = seeded_navigator();
    let observer = Rc::new(Reentrant::default());
    navigator.add_observer(Rc::clone(&observer) as Rc<dyn NavigatorObserver>);

    let mut t = mount_navigator(&navigator);
    let _result = navigator.push(PageRoute::<i32>::new(page));
    t.pump_for(Duration::ZERO);

    assert_eq!(
        navigator.route_ids().len(),
        3,
        "the seeded route, the one the observer pushed, and the one the test pushed"
    );

    let depths = observer.depths.borrow_mut().clone();
    assert_eq!(
        depths,
        vec![1, 2, 3],
        "one did_push per route, each reading a settled stack: the seeded route \
         (depth 1), the observer's own re-entrant push (2), then the test's (3)"
    );
    t.finish();
}
