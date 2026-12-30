//! A presentation's one Back root and the descent from it (ADR-0443 §3).
//!
//! Every Back (the platform's, the Back key's `BackIntent`, a
//! `NavigationOp::Pop`) reaches the presentation's Back root: the navigator
//! built under no page, which is the navigator of the `Router` that owns the
//! URL, the home navigator of a `WidgetsApp`, or that of a `MenuBar` around
//! either. The root asks the stacks
//! built in its top page first: the one whose subtree holds the focus, then
//! the others by activation, latest first. A stack below a hidden scope is
//! not among them. The first stack that has a page to pop, or a scope that
//! refuses the pop, takes the Back; with none, the root pops its own top
//! page.
//!
//! Android's `OnBackPressedDispatcher` asks its callbacks latest first and
//! only while their owner is started; Flutter's root `BackButtonDispatcher`
//! asks its children by `takePriority`. Here the order needs no call from
//! the application: focus, a pointer down and being shown again activate a
//! stack, and hiding takes it out of the order.

use flui_foundation::ShortSort as _;
use std::cell::{Cell, RefCell};
use std::cmp::Reverse;
use std::num::NonZeroU64;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{Animation as _, AnimationController};
use flui_foundation::IdMint;
use flui_interaction::focus::FocusNode;
use flui_interaction::pointer::HitTestBehavior;
use flui_view::__runtime::{
    BackParticipant, BackRootRegistration, PredictiveBackEvent, UrlOwnerSlot,
};
use flui_view::{BoxedView, ViewExt};

use crate::interaction::{Focus, Listener};

use super::binding::PopPacing;
use super::maybe_pop::{PopAnswer, PopRequest};
use super::navigator::{NavigatorHandle, WeakNavigatorHandle};
use super::route::RouteId;

/// What a navigator holds for the descent: its place in it, the stacks
/// built in its pages, and what orders it among its siblings.
pub(super) struct BackStacks {
    /// The URL owner slot of the presentation this navigator is mounted in,
    /// whose Back root answers a Back that starts at this navigator.
    slot: RefCell<Option<UrlOwnerSlot>>,
    /// Where this navigator is registered.
    place: RefCell<BackPlace>,
    /// The stacks built in this navigator's pages, in mount order.
    inner: RefCell<Vec<InnerStack>>,
    /// When this navigator was last activated; `None` before its first
    /// registration.
    activated: Cell<Option<NonZeroU64>>,
    /// The root's mint of activation stamps, which every stack below it
    /// draws from, so two stacks never share one.
    activations: IdMint<NonZeroU64>,
    /// Whether a hidden scope covers this navigator.
    hidden: Rc<Cell<bool>>,
    /// A node around the navigator's overlay that neither takes focus nor
    /// joins traversal: it tells whether the focus is in this subtree.
    focus: Rc<FocusNode>,
    /// Active live predictive-back gesture hosted by this Back root (ADR-0547).
    predictive_back: RefCell<PredictiveBackSession>,
}

#[derive(Default)]
enum PredictiveBackSession {
    #[default]
    Idle,
    Active(ActivePredictiveBack),
    /// The finger lifted (or the gesture was superseded mid-drag) while the
    /// route's release animation is still settling to `0.0` or `1.0`. Keeps
    /// `user_gesture_in_progress` active until the controller settles so
    /// curved transitions do not snap mid-flight.
    Settling(SettlingPredictiveBack),
    /// The route that started the gesture ceased to be current mid-gesture
    /// (for example, another route was pushed over it) and its release
    /// animation has already settled; absorb remaining events so `Committed`
    /// does not fall back to popping the newly pushed route.
    Superseded,
}

struct ActivePredictiveBack {
    navigator: NavigatorHandle,
    route: RouteId,
    controller: AnimationController,
}

struct SettlingPredictiveBack {
    navigator: NavigatorHandle,
    done: Rc<Cell<bool>>,
    superseded: bool,
    _subscription: flui_foundation::Subscription,
}

/// A stack built in one of a navigator's pages.
struct InnerStack {
    page: RouteId,
    stack: WeakNavigatorHandle,
}

#[derive(Default)]
enum BackPlace {
    #[default]
    Unplaced,

    Root(BackRootRegistration),
    Inner(InnerRegistration),
}

/// A stack's entry in the navigator whose page holds it; dropping it removes
/// that entry only.
struct InnerRegistration {
    host: WeakNavigatorHandle,
    page: RouteId,
    stack: WeakNavigatorHandle,
}

impl Drop for InnerRegistration {
    fn drop(&mut self) {
        let Some(host) = self.host.upgrade() else {
            return;
        };
        // Dropping a `WeakNavigatorHandle` runs no user code, so the borrow
        // covers none.
        let removed = {
            let mut inner = host.back().inner.borrow_mut();
            let at = inner
                .iter()
                .position(|entry| entry.stack.same_navigator(&self.stack));
            at.map(|at| inner.remove(at))
        };
        drop(removed);
    }
}

impl BackStacks {
    pub(super) fn new() -> Self {
        let focus = FocusNode::with_debug_label("Navigator");
        focus.set_can_request_focus(false);
        focus.set_skip_traversal(true);
        Self {
            slot: RefCell::new(None),
            place: RefCell::new(BackPlace::Unplaced),
            inner: RefCell::new(Vec::new()),
            activated: Cell::new(None),
            activations: IdMint::new(),
            hidden: Rc::new(Cell::new(false)),
            focus,
            predictive_back: RefCell::new(PredictiveBackSession::Idle),
        }
    }

    /// Whether a hidden scope covers this navigator, as it stands when read.
    pub(super) fn hidden(&self) -> Rc<Cell<bool>> {
        Rc::clone(&self.hidden)
    }

    /// The node the navigator's build places around its overlay.
    pub(super) fn focus_node(&self) -> Rc<FocusNode> {
        Rc::clone(&self.focus)
    }

    /// Leave the descent: the navigator is disposed.
    pub(super) fn unplace(&self) {
        let session = std::mem::take(&mut *self.predictive_back.borrow_mut());
        let mut first = flui_foundation::panic::FirstPanic::new();
        match session {
            PredictiveBackSession::Active(active) => {
                first.contain(|| active.navigator.did_stop_user_gesture());
            }
            PredictiveBackSession::Settling(settling) => {
                close_settling_predictive_back(settling, &mut first);
            }
            PredictiveBackSession::Idle | PredictiveBackSession::Superseded => {}
        }
        let place = self.place.replace(BackPlace::Unplaced);
        drop(place);
        first.resume();
    }
}

/// Register `navigator` where it belongs: in the page of `enclosing` that
/// holds it, or, built under no page, as the Back root of `slot`. A
/// registration already in that place is kept, so this runs on every change
/// of dependencies.
pub(super) fn place(
    navigator: &NavigatorHandle,
    slot: Option<&UrlOwnerSlot>,
    enclosing: Option<(NavigatorHandle, RouteId)>,
) {
    let back = navigator.back();
    back.slot.replace(slot.cloned());
    let unchanged = match (&*back.place.borrow(), slot, &enclosing) {
        (BackPlace::Inner(registration), _, Some((host, page))) => {
            registration.page == *page && registration.host.same_navigator(&host.downgrade())
        }
        (BackPlace::Root(registration), Some(slot), None) => registration.is_in(slot),
        (BackPlace::Unplaced, None, None) => true,
        _ => false,
    };
    if unchanged {
        return;
    }
    // The old registration leaves before the new one is made, so a host
    // never lists this navigator twice.
    let old = back.place.replace(BackPlace::Unplaced);
    drop(old);
    let placed = match (enclosing, slot) {
        (Some((host, page)), _) => {
            host.back().inner.borrow_mut().push(InnerStack {
                page,
                stack: navigator.downgrade(),
            });
            BackPlace::Inner(InnerRegistration {
                host: host.downgrade(),
                page,
                stack: navigator.downgrade(),
            })
        }
        (None, Some(slot)) => {
            let root: Rc<dyn BackParticipant> = Rc::new(BackRoot(navigator.downgrade()));
            let registration = slot.register_back_root(root);
            BackPlace::Root(registration)
        }
        (None, None) => BackPlace::Unplaced,
    };
    *back.place.borrow_mut() = placed;
    // A new place is a mount for the descent: the stamps of this navigator
    // and of every stack it hosts are drawn again from the mint of the root
    // it now sits under, so none compares against stamps of another root.
    restamp(navigator);
}

/// Stamp `navigator`, then the stacks built in its pages, each level in the
/// order its old stamps gave, so a move keeps their order among themselves.
fn restamp(navigator: &NavigatorHandle) {
    activate(navigator);
    let mut hosted: Vec<NavigatorHandle> = navigator
        .back()
        .inner
        .borrow()
        .iter()
        .filter_map(|entry| entry.stack.upgrade())
        .collect();
    hosted.sort_short_by_key(|stack| stack.back().activated.get());
    for stack in hosted {
        restamp(&stack);
    }
}

/// Record whether a hidden scope covers `navigator`; being shown again
/// activates it.
pub(super) fn set_hidden(navigator: &NavigatorHandle, hidden: bool) {
    let was = navigator.back().hidden.replace(hidden);
    if was && !hidden {
        activate(navigator);
    }
}

/// Stamp `navigator` as the latest activated stack of its presentation.
pub(super) fn activate(navigator: &NavigatorHandle) {
    let root = root_of(navigator);
    // An exhausted mint keeps the stack's last stamp: 2^64 activations are
    // not reached, and a stale order is the only cost.
    if let Ok(stamp) = root.back().activations.next() {
        navigator.back().activated.set(Some(stamp));
    }
}

/// Whether who is asked takes the Back. One whose scopes are hearing of a pop
/// does, and pops nothing: what encloses it is not asked in its place.
fn takes(ask: impl FnOnce(&mut PopRequest) -> PopAnswer) -> bool {
    PopRequest::ask(ask) != PopAnswer::Unhandled
}

/// The descent from `navigator`: the stacks built in its top page first,
/// then its own top page. With `act`, the first that can take the Back pops
/// (or hears its scope refuse); without, it answers whether one could.
pub(super) fn descend(navigator: &NavigatorHandle, act: bool) -> bool {
    if !navigator.is_mounted() {
        return false;
    }
    if let Some(top) = navigator.current() {
        for stack in candidates(navigator, top) {
            if descend(&stack, act) {
                return true;
            }
        }
        // A pop of a Router's page that is not the top entry's own, such as a
        // shell whose `Outlet` is hidden, would take the entries it holds
        // unasked, so the Router pops.
        if let Some(stack) = super::page_stack::stack_of(navigator, top)
            && !stack.is_top_page(top)
        {
            return if act {
                takes(|request| stack.ask_top_to_pop(request))
            } else {
                stack.handles_back()
            };
        }
    }
    if act {
        takes(|request| navigator.ask_to_pop(request))
    } else {
        navigator.handles_back()
    }
}

/// The shown stacks built in `page`, but those whose pages their stack let go,
/// in the order the descent asks them:
/// the one whose subtree holds the focus, then by activation, latest first.
fn candidates(navigator: &NavigatorHandle, page: RouteId) -> Vec<NavigatorHandle> {
    let mut shown: Vec<NavigatorHandle> = navigator
        .back()
        .inner
        .borrow()
        .iter()
        .filter(|entry| entry.page == page)
        .filter_map(|entry| entry.stack.upgrade())
        .filter(|stack| !stack.back().hidden.get() && !stack.is_released())
        .collect();
    // Mount order is registration order and the sort is stable, so two
    // stacks no one activated since they mounted keep tree order.
    shown.sort_short_by_key(|stack| {
        let back = stack.back();
        (
            Reverse(back.focus.has_focus()),
            Reverse(back.activated.get()),
        )
    });
    shown
}

/// The slot's view of a Back root.
struct BackRoot(WeakNavigatorHandle);

impl BackParticipant for BackRoot {
    fn handles_back(&self) -> bool {
        self.0
            .upgrade()
            .is_some_and(|navigator| descend(&navigator, false))
    }

    fn pop_back(&self) -> bool {
        let Some(navigator) = self.0.upgrade() else {
            return false;
        };
        // A Back that arrives while the tree builds would edit a history
        // the build is reading.
        if navigator.is_building() {
            return false;
        }
        descend(&navigator, true)
    }

    fn predictive_back(&self, event: PredictiveBackEvent) -> bool {
        let Some(root) = self.0.upgrade() else {
            return false;
        };
        if root.is_building() {
            return false;
        }
        match event {
            PredictiveBackEvent::Started => {
                let stale = std::mem::take(&mut *root.back().predictive_back.borrow_mut());
                match stale {
                    PredictiveBackSession::Active(stale) => finish_stale_predictive_back(stale),
                    PredictiveBackSession::Settling(settling) => {
                        let mut first = flui_foundation::panic::FirstPanic::new();
                        close_settling_predictive_back(settling, &mut first);
                        first.resume();
                    }
                    PredictiveBackSession::Idle | PredictiveBackSession::Superseded => {}
                }
                let Some((navigator, route, controller)) = find_predictive_target(&root) else {
                    return false;
                };
                let mut first = flui_foundation::panic::FirstPanic::new();
                replace_predictive_back_session(
                    &root,
                    PredictiveBackSession::Active(ActivePredictiveBack {
                        navigator: navigator.clone(),
                        route,
                        controller,
                    }),
                    &mut first,
                );
                first.contain(|| navigator.did_start_user_gesture());
                if first.is_held() {
                    replace_predictive_back_session(&root, PredictiveBackSession::Idle, &mut first);
                    first.resume();
                    return false;
                }
                true
            }
            PredictiveBackEvent::Progressed(progress) => {
                let target = {
                    let guard = root.back().predictive_back.borrow();
                    match &*guard {
                        PredictiveBackSession::Idle => return false,
                        PredictiveBackSession::Superseded => return true,
                        PredictiveBackSession::Settling(s) => return s.superseded,
                        PredictiveBackSession::Active(a) => {
                            (a.navigator.clone(), a.route, a.controller.clone())
                        }
                    }
                };
                let (navigator, route, controller) = target;
                if !navigator.is_mounted()
                    || !navigator.is_route_current(route)
                    || !navigator.stands_for_single_top_entry(route)
                {
                    let stale = std::mem::take(&mut *root.back().predictive_back.borrow_mut());
                    if let PredictiveBackSession::Active(stale) = stale {
                        let mut first = flui_foundation::panic::FirstPanic::new();
                        if stale.navigator.route_is_active(stale.route)
                            && stale.controller.value() < 1.0
                        {
                            first.contain(|| {
                                let _ = stale.controller.forward();
                            });
                        }
                        release_predictive_back_gesture(&root, stale, true, &mut first);
                        first.resume();
                    }
                    return true;
                }
                let value = (1.0 - f64::from(progress.clamp(0.0, 1.0))).clamp(0.0, 1.0);
                let _ = controller.set_value(value);
                true
            }
            PredictiveBackEvent::Cancelled => {
                let active = {
                    let mut guard = root.back().predictive_back.borrow_mut();
                    match &mut *guard {
                        PredictiveBackSession::Idle => return false,
                        PredictiveBackSession::Superseded => {
                            *guard = PredictiveBackSession::Idle;
                            return true;
                        }
                        PredictiveBackSession::Settling(s) => {
                            let was_superseded = s.superseded;
                            s.superseded = false;
                            return was_superseded;
                        }
                        PredictiveBackSession::Active(_) => match std::mem::take(&mut *guard) {
                            PredictiveBackSession::Active(active) => active,
                            _ => unreachable!(),
                        },
                    }
                };
                let mut first = flui_foundation::panic::FirstPanic::new();
                if active.navigator.route_is_active(active.route) {
                    first.contain(|| {
                        let _ = active.controller.forward();
                    });
                }
                release_predictive_back_gesture(&root, active, false, &mut first);
                first.resume();
                true
            }
            PredictiveBackEvent::Committed => {
                let active = {
                    let mut guard = root.back().predictive_back.borrow_mut();
                    match &mut *guard {
                        PredictiveBackSession::Idle => return false,
                        PredictiveBackSession::Superseded => {
                            *guard = PredictiveBackSession::Idle;
                            return true;
                        }
                        PredictiveBackSession::Settling(s) => {
                            let was_superseded = s.superseded;
                            s.superseded = false;
                            return was_superseded;
                        }
                        PredictiveBackSession::Active(_) => match std::mem::take(&mut *guard) {
                            PredictiveBackSession::Active(active) => active,
                            _ => unreachable!(),
                        },
                    }
                };
                let mut first = flui_foundation::panic::FirstPanic::new();
                if !active.navigator.is_mounted()
                    || !active.navigator.is_route_current(active.route)
                    || !active.navigator.stands_for_single_top_entry(active.route)
                {
                    // Another route was pushed over `active.route` (or into its
                    // `Outlet` shell, or its shell was covered) mid-gesture:
                    // restore `active.route` to full coverage without popping
                    // the newly pushed route.
                    if active.navigator.route_is_active(active.route)
                        && active.controller.value() < 1.0
                    {
                        first.contain(|| {
                            let _ = active.controller.forward();
                        });
                    }
                    release_predictive_back_gesture(&root, active, false, &mut first);
                    first.resume();
                    return true;
                }
                if active.navigator.route_vetoes_pop(active.route)
                    || active.navigator.pops_internally(active.route)
                    || !active.navigator.swipe_takes_one_entry(active.route)
                {
                    // A `PopScope(can_pop: false)` or `LocalHistoryEntry` (on
                    // `active.route` or on an inner `Outlet` page of a 1-entry
                    // shell) became active mid-gesture: descend normally to
                    // deliver the pop/veto to that scope or local history
                    // without force-popping the shell, then restore `1.0`.
                    first.contain(|| {
                        let _ = descend(&active.navigator, true);
                    });
                    if active.navigator.route_is_active(active.route)
                        && active.controller.value() < 1.0
                    {
                        first.contain(|| {
                            let _ = active.controller.forward();
                        });
                    }
                    release_predictive_back_gesture(&root, active, false, &mut first);
                    first.resume();
                    return true;
                }
                let popped = first
                    .contain(|| {
                        active.navigator.pop_paced(
                            active.route,
                            PopPacing::Curved {
                                duration: Duration::from_millis(200),
                                curve: Rc::new(flui_animation::curves::EASE_OUT),
                            },
                        )
                    })
                    .unwrap_or(false);
                if !popped
                    && active.navigator.route_is_active(active.route)
                    && active.controller.value() < 1.0
                {
                    // Blocked (for example by `NavigationBlocker` armed mid-gesture):
                    // restore the route to 1.0 instead of leaving it stuck mid-scrub.
                    first.contain(|| {
                        let _ = active.controller.forward();
                    });
                }
                release_predictive_back_gesture(&root, active, false, &mut first);
                first.resume();
                true
            }
            _ => false,
        }
    }
}

/// Guard owned by the release animation's status listener so disposing the
/// route's `AnimationController` before settling still clears `Settling` and
/// balances `did_start_user_gesture()`.
struct SettleGestureHold {
    weak_root: WeakNavigatorHandle,
    navigator: NavigatorHandle,
    done: Rc<Cell<bool>>,
}

impl SettleGestureHold {
    fn finish(&self) {
        if self.done.replace(true) {
            return;
        }
        let retired_session = self.weak_root.upgrade().and_then(|r| {
            let mut slot = r.back().predictive_back.try_borrow_mut().ok()?;
            match &*slot {
                PredictiveBackSession::Settling(s) if Rc::ptr_eq(&s.done, &self.done) => {
                    let next = if s.superseded {
                        PredictiveBackSession::Superseded
                    } else {
                        PredictiveBackSession::Idle
                    };
                    Some(std::mem::replace(&mut *slot, next))
                }
                _ => None,
            }
        });
        drop(retired_session);
        if self.navigator.is_mounted() {
            self.navigator.did_stop_user_gesture();
        }
    }
}

impl Drop for SettleGestureHold {
    fn drop(&mut self) {
        self.finish();
    }
}

/// Release `did_stop_user_gesture()` immediately if `active.controller` already
/// settled, or defer it via a status listener (with a `Drop` guard) until the
/// release animation stops or its controller is disposed so curved transitions
/// (`ParallaxPageTransition`) do not snap mid-flight and gesture counts never
/// leak.
fn release_predictive_back_gesture(
    root: &NavigatorHandle,
    active: ActivePredictiveBack,
    superseded: bool,
    first: &mut flui_foundation::panic::FirstPanic,
) {
    if active.controller.is_animating() && active.navigator.is_mounted() && root.is_mounted() {
        let done = Rc::new(Cell::new(false));
        let hold = SettleGestureHold {
            weak_root: root.downgrade(),
            navigator: active.navigator.clone(),
            done: Rc::clone(&done),
        };
        let ctrl_cb = active.controller.clone();
        let sub = active.controller.listen_status(Rc::new(move |_status| {
            if ctrl_cb.is_animating() {
                return;
            }
            hold.finish();
        }));
        // Re-check in case the controller settled synchronously during registration.
        if !active.controller.is_animating() {
            done.set(true);
            drop(sub);
            if superseded {
                replace_predictive_back_session(root, PredictiveBackSession::Superseded, first);
            }
            first.contain(|| active.navigator.did_stop_user_gesture());
            return;
        }
        replace_predictive_back_session(
            root,
            PredictiveBackSession::Settling(SettlingPredictiveBack {
                navigator: active.navigator,
                done,
                superseded,
                _subscription: sub,
            }),
            first,
        );
    } else {
        if superseded {
            replace_predictive_back_session(root, PredictiveBackSession::Superseded, first);
        }
        first.contain(|| active.navigator.did_stop_user_gesture());
    }
}

fn replace_predictive_back_session(
    root: &NavigatorHandle,
    next: PredictiveBackSession,
    first: &mut flui_foundation::panic::FirstPanic,
) {
    let displaced = std::mem::replace(&mut *root.back().predictive_back.borrow_mut(), next);
    match displaced {
        PredictiveBackSession::Active(active) => {
            first.contain(|| active.navigator.did_stop_user_gesture());
        }
        PredictiveBackSession::Settling(settling) => {
            close_settling_predictive_back(settling, first);
        }
        PredictiveBackSession::Idle | PredictiveBackSession::Superseded => {}
    }
}

fn close_settling_predictive_back(
    settling: SettlingPredictiveBack,
    first: &mut flui_foundation::panic::FirstPanic,
) {
    let SettlingPredictiveBack {
        navigator,
        done,
        superseded: _,
        _subscription: subscription,
    } = settling;
    let was_done = done.replace(true);
    drop(subscription);
    if !was_done && navigator.is_mounted() {
        first.contain(|| navigator.did_stop_user_gesture());
    }
}

/// Restore a superseded or stale predictive-back gesture safely outside any
/// `RefCell` borrow and under `FirstPanic`.
fn finish_stale_predictive_back(stale: ActivePredictiveBack) {
    let mut first = flui_foundation::panic::FirstPanic::new();
    if stale.navigator.route_is_active(stale.route) && stale.controller.value() < 1.0 {
        first.contain(|| {
            let _ = stale.controller.forward();
        });
    }
    first.contain(|| stale.navigator.did_stop_user_gesture());
    first.resume();
}

/// Descend from `navigator` in Back-descent order to find the innermost
/// visible navigator whose top route can be scrubbed by predictive Back.
///
/// If an inner stack handles Back (including via a `PopScope(can_pop: false)`
/// or `LocalHistoryEntry`), stop at that inner stack rather than falling
/// through to scrub an enclosing outer page (ADR-0443 §3).
fn find_predictive_target(
    navigator: &NavigatorHandle,
) -> Option<(NavigatorHandle, RouteId, AnimationController)> {
    if !navigator.is_mounted() {
        return None;
    }
    if let Some(top) = navigator.current() {
        for stack in candidates(navigator, top) {
            if descend(&stack, false) {
                return find_predictive_target(&stack);
            }
        }
    }
    let (route, controller) = navigator.top_predictive_back_target()?;
    Some((navigator.clone(), route, controller))
}

/// A Back that starts at `navigator`, such as the Back key in one of its
/// pages: it goes to the presentation's Back root, so it takes the same
/// descent as a system Back whichever navigator holds the focus. Where the
/// presentation has no root (no URL-owning Router, no home navigator) the
/// descent starts at the outermost navigator above this one.
pub(crate) fn take_back(navigator: &NavigatorHandle, act: bool) -> bool {
    // The slot is cloned out of its cell: the root may place or unplace
    // this navigator while it pops.
    let slot = navigator.back().slot.borrow().clone();
    match slot {
        Some(slot) if slot.has_back_root() => {
            if act {
                slot.pop_back()
            } else {
                slot.handles_back()
            }
        }
        _ => descend(&root_of(navigator), act),
    }
}

/// The page `navigator` is built in, with the navigator that page is on,
/// as its Back placement recorded it; `None` for a navigator built under no
/// page.
pub(super) fn host_page(navigator: &NavigatorHandle) -> Option<(NavigatorHandle, RouteId)> {
    match &*navigator.back().place.borrow() {
        BackPlace::Inner(registration) => registration
            .host
            .upgrade()
            .map(|host| (host, registration.page)),
        BackPlace::Unplaced | BackPlace::Root(_) => None,
    }
}

/// Whether `route` is on top of `navigator`, and, for a navigator built in
/// a page, that page is on top of its own navigator, up to the outermost:
/// a page under a covered host page, or in a branch `Branches` does not show,
/// is not the one the user sees
/// (ADR-0330 §3).
pub(super) fn is_shown_on_top(navigator: &NavigatorHandle, route: RouteId) -> bool {
    is_on_top(navigator, route, |navigator, route| {
        navigator.current() == Some(route)
    })
}

/// [`is_shown_on_top`], where `tops` says whether a route is on top of a navigator.
fn is_on_top(
    navigator: &NavigatorHandle,
    route: RouteId,
    tops: impl Fn(&NavigatorHandle, RouteId) -> bool,
) -> bool {
    let mut navigator = navigator.clone();
    let mut route = route;
    loop {
        if !tops(&navigator, route) {
            return false;
        }
        let stack = super::page_stack::stack_of(&navigator, route);
        if stack.is_some_and(|stack| stack.is_kept_hidden(route)) {
            return false;
        }
        match host_page(&navigator) {
            Some((host, page)) => {
                navigator = host;
                route = page;
            }
            None => return true,
        }
    }
}

/// Whether `route` is the topmost present page on `navigator` (ignoring
/// pageless `PopupRoute`s pushed above it), is not in a hidden `Branches` slot,
/// and every enclosing host page up to the outermost navigator is likewise the
/// topmost present page of its own navigator. If `route` itself is a
/// `PopupRoute`, requires it to be the top route of its navigator.
pub(super) fn is_shown_as_active_page(navigator: &NavigatorHandle, route: RouteId) -> bool {
    is_on_top(navigator, route, |navigator, route| {
        if navigator.is_present_popup(route) {
            navigator.current() == Some(route)
        } else {
            navigator.top_page() == Some(route)
        }
    })
}

/// Whether `route` on `navigator` is `target` itself or an active page/popup
/// inside a nested navigator hosted by `target` (excluding pages covered inside
/// `target` by another page or hidden `Branches` slot).
pub(super) fn is_active_within_route(
    navigator: &NavigatorHandle,
    route: RouteId,
    target: RouteId,
) -> bool {
    let mut navigator = navigator.clone();
    let mut route = route;
    loop {
        if route == target {
            return navigator.route_is_active(target);
        }
        let tops = match navigator.page_stack() {
            Some(pages) => {
                let mut shown = navigator.present_route_ids().into_iter().rev();
                shown.find(|&over| over == route || pages.owns(over)) == Some(route)
            }
            None => navigator.current() == Some(route),
        };
        if !tops {
            return false;
        }
        if super::page_stack::stack_of(&navigator, route)
            .is_some_and(|stack| stack.is_kept_hidden(route))
        {
            return false;
        }
        match host_page(&navigator) {
            Some((host, page)) => {
                navigator = host;
                route = page;
            }
            None => return false,
        }
    }
}

/// [`is_shown_on_top`], the popups over `route` aside where a stack owns the
/// navigator's pages: they belong to the page under them, so an edit of the
/// stack takes them off with it.
pub(super) fn is_shown_under_popups(navigator: &NavigatorHandle, route: RouteId) -> bool {
    is_on_top(navigator, route, |navigator, route| {
        let Some(pages) = navigator.page_stack() else {
            return navigator.current() == Some(route);
        };
        let mut shown = navigator.present_route_ids().into_iter().rev();
        shown.find(|&over| over == route || pages.owns(over)) == Some(route)
    })
}

/// The Back root above `navigator`: the outermost navigator its Back
/// placement leads to. It follows the hosts `place` recorded rather than
/// the enclosing navigator `build` records, so a navigator that has just
/// mounted already draws its stamp from its root's mint.
fn root_of(navigator: &NavigatorHandle) -> NavigatorHandle {
    let mut root = navigator.clone();
    loop {
        let host = match &*root.back().place.borrow() {
            BackPlace::Inner(registration) => registration.host.upgrade(),
            BackPlace::Unplaced | BackPlace::Root(_) => None,
        };
        match host {
            Some(host) => root = host,
            None => return root,
        }
    }
}

impl std::fmt::Debug for BackStacks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BackStacks")
            .field(
                "placed",
                &self
                    .place
                    .try_borrow()
                    .map(|place| !matches!(*place, BackPlace::Unplaced))
                    .ok(),
            )
            .field(
                "inner",
                &self.inner.try_borrow().map(|inner| inner.len()).ok(),
            )
            .field("hidden", &self.hidden.get())
            .finish_non_exhaustive()
    }
}

/// `child` (a `Router`'s navigator) inside what activates it for the Back
/// descent: a node that tells whether the focus is in it and activates it
/// when the focus arrives, and a listener that activates it on a pointer
/// down anywhere in its bounds. Neither takes part in the gesture arena or
/// in focus traversal.
pub(crate) fn activation_bounds(navigator: &NavigatorHandle, child: BoxedView) -> BoxedView {
    let on_down = navigator.downgrade();
    let on_focus = navigator.downgrade();
    let listened = Listener::new()
        .behavior(HitTestBehavior::Translucent)
        .on_pointer_down(move |_ctx, _event| {
            if let Some(navigator) = on_down.upgrade() {
                activate(&navigator);
            }
        })
        .child(child);
    Focus::new(listened)
        .focus_node(navigator.back().focus_node())
        .can_request_focus(false)
        .skip_traversal(true)
        .include_semantics(false)
        .on_focus_change(move |_ctx, gained| {
            if gained && let Some(navigator) = on_focus.upgrade() {
                activate(&navigator);
            }
        })
        .boxed()
}
