//! What the back and dismiss keys do inside a route.
//!
//! [`BackIntent`] takes the Back through the presentation's Back descent
//! (ADR-0443 §3), which reaches the focused route's navigator first and
//! pops there or outward. [`DismissIntent`] pops the route only when it is a
//! dismissible modal, so Escape closes a dialog and never a page. Both are
//! answered by the focused route's own scope, which only the current route
//! keeps focusable, so a key never reaches a route that is entering below or
//! leaving above the top one.
//!
//! The nearest route's scope declares `BackIntent`, so it shadows every
//! enclosing route's binding (ADR-0023): the action itself runs the
//! descent the system Back runs, and a request no
//! navigator handles is reported unperformed, so the key reaches the host.

use std::cell::RefCell;
use std::rc::Rc;

use flui_view::prelude::*;
use flui_view::{BoxedView, EventContext};

use super::navigator::NavigatorHandle;
use crate::interaction::actions::{Bindings, erased_action};
use crate::interaction::{Action, ActionOutcome, Actions, BackIntent, DismissIntent};

/// Takes the Back through the presentation's Back root (ADR-0443 §3), as a
/// system Back does: the focus is in this route, so the descent reaches
/// this navigator first. Declines when nothing along it can pop, so the key
/// reaches the host.
struct PopOnBack(NavigatorHandle);

impl Action<BackIntent> for PopOnBack {
    fn is_enabled(&self, _intent: &BackIntent) -> bool {
        super::back_root::take_back(&self.0, false)
    }

    fn invoke(&self, _ctx: &mut EventContext<'_>, _intent: &BackIntent) -> ActionOutcome {
        ActionOutcome::performed_if(super::back_root::take_back(&self.0, true))
    }
}

/// Pops the current route when it is a dismissible modal.
struct PopOnDismiss(NavigatorHandle);

impl Action<DismissIntent> for PopOnDismiss {
    fn invoke(&self, _ctx: &mut EventContext<'_>, _intent: &DismissIntent) -> ActionOutcome {
        ActionOutcome::performed_if(self.0.maybe_pop())
    }
}

/// The route's key actions around its focus scope.
///
/// They sit above the scope, not inside it: a page with nothing focusable
/// (an `ErrorView` in place of a page whose build failed, a page of plain
/// text) leaves the focus on the route's scope itself, and the key's actions
/// are looked up from the focused node outward.
#[derive(Clone, StatefulView)]
pub(super) struct RouteKeys {
    /// The route is a dismissible modal, so `DismissIntent` pops it.
    pub(super) dismissible: bool,
    /// The route's focus scope.
    pub(super) scope: BoxedView,
}

/// The bindings of a route on `navigator`.
struct RouteBindings {
    navigator: NavigatorHandle,
    dismissible: bool,
    bindings: Bindings,
}

/// Keeps the route's bindings while what they do is the same: the route is built again as another
/// comes above it, and new bindings would close the menu that did, which offers the old ones.
#[derive(Default)]
pub(super) struct RouteKeysState {
    bound: RefCell<Option<RouteBindings>>,
}

impl StatefulView for RouteKeys {
    type State = RouteKeysState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> RouteKeysState {
        RouteKeysState::default()
    }
}

impl RouteKeysState {
    fn bindings(&self, navigator: NavigatorHandle, dismissible: bool) -> Bindings {
        let held = self.bound.borrow().as_ref().and_then(|bound| {
            let same =
                bound.dismissible == dismissible && bound.navigator.same_navigator(&navigator);
            same.then(|| Rc::clone(&bound.bindings))
        });
        if let Some(held) = held {
            return held;
        }
        let mut own = vec![erased_action::<BackIntent>(PopOnBack(navigator.clone()))];
        if dismissible {
            own.push(erased_action::<DismissIntent>(PopOnDismiss(
                navigator.clone(),
            )));
        }
        let bindings: Bindings = Rc::new(own);
        let outgoing = self.bound.replace(Some(RouteBindings {
            navigator,
            dismissible,
            bindings: Rc::clone(&bindings),
        }));
        drop(outgoing);
        bindings
    }
}

impl ViewState<RouteKeys> for RouteKeysState {
    fn build(&self, view: &RouteKeys, ctx: &dyn BuildContext) -> impl IntoView {
        // Without a navigator in context there is nothing to pop.
        let Some(navigator) = NavigatorHandle::maybe_of(ctx) else {
            return view.scope.clone();
        };
        let bindings = self.bindings(navigator, view.dismissible);
        Actions::sharing(bindings, view.scope.clone())
            .into_view()
            .boxed()
    }
}
