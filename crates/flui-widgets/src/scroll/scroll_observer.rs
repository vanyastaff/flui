//! [`ScrollObserverScope`]: where an ancestor watches the scroll views
//! below it.
//!
//! Flutter tells an ancestor about a scroll view by bubbling
//! `ScrollNotification`s and `ScrollMetricsNotification`s through the
//! element tree. Here the ancestor installs a scope instead, and each
//! [`Scrollable`](super::Scrollable) at depth zero under it attaches its
//! position and the direction it scrolls in. The ancestor then reads the
//! position directly and subscribes to it, so a scroll frame costs one
//! listener call and nothing bubbles.
//!
//! Only a scroll view at depth zero attaches: one no other scroll view sits
//! between it and the scope. Each side compares the nearest
//! [`ScrollPositionScope`] it sees, so a list nested inside an observed one
//! sees the outer list's position, not the one the scope saw, and stays out.
//!
//! Scopes stack. A scope carries the observers of the scopes above it that
//! sit in the same scroll view, so a scroll view attaches to every one of
//! them, up to the first that [absorbs](Observation::absorbs).
//!
//! [`Scrollbar`](super::Scrollbar) follows the latest scroll view attached
//! to it ([`ScrollObserver::observed`]); [`ScrollListener`](super::ScrollListener)
//! follows every one ([`ScrollObserver::all_observed`]).

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use flui_foundation::panic::FirstPanic;
use flui_foundation::{ChangeNotifier, Subscription};
use flui_rendering::constraints::AxisDirection;
use flui_rendering::view::ScrollPosition;
use flui_view::prelude::*;
use flui_view::{BoxedView, InheritedView, impl_inherited_view};

use super::{ScrollController, ScrollPositionScope};

/// What a scroll view attached to an observer: the controller that moves it
/// and the direction its offset grows in.
#[derive(Clone, Debug)]
pub(crate) struct ObservedScroll {
    pub(crate) controller: ScrollController,
    pub(crate) axis_direction: AxisDirection,
}

impl ObservedScroll {
    /// Whether both name one position scrolling in one direction.
    pub(crate) fn same_as(&self, other: &Self) -> bool {
        self.axis_direction == other.axis_direction
            && self
                .controller
                .position()
                .ptr_eq(&other.controller.position())
    }
}

/// The observer's side: the scroll views attached to it, the most recent
/// first in line, and who hears that the observed one changed.
#[derive(Default)]
pub(crate) struct ScrollObserver {
    /// Each attachment is owned by its scroll view's [`ObserverSeat`]; a
    /// dropped seat leaves a dead entry the next change prunes.
    attached: RefCell<Vec<Weak<RefCell<ObservedScroll>>>>,
    changed: ChangeNotifier,
}

impl std::fmt::Debug for ScrollObserver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScrollObserver")
            .field("observed", &self.observed())
            .finish_non_exhaustive()
    }
}

impl ScrollObserver {
    /// The scroll view this observer follows: the latest attached one still
    /// mounted.
    pub(crate) fn observed(&self) -> Option<ObservedScroll> {
        self.attached
            .borrow()
            .iter()
            .rev()
            .find_map(Weak::upgrade)
            .map(|scroll| scroll.borrow().clone())
    }

    /// Every scroll view attached and still mounted, the earliest first.
    pub(crate) fn all_observed(&self) -> Vec<ObservedScroll> {
        self.attached
            .borrow()
            .iter()
            .filter_map(Weak::upgrade)
            .map(|scroll| scroll.borrow().clone())
            .collect()
    }

    /// Hear when the observed scroll view changes: attached, detached or
    /// re-attached with another position or direction.
    pub(crate) fn listen(&self, listener: Rc<dyn Fn()>) -> Subscription {
        self.changed.listen(listener)
    }

    /// Whether `entry` is the latest live scroll view attached to this observer.
    fn is_observed(&self, entry: &Rc<RefCell<ObservedScroll>>) -> bool {
        self.attached
            .borrow()
            .iter()
            .rev()
            .find_map(Weak::upgrade)
            .is_some_and(|active| Rc::ptr_eq(&active, entry))
    }

    /// Seat `scroll` and tell the listeners. One that panics is told the
    /// scroll view left again, under `first`, and no seat is made.
    fn attach(
        self: &Rc<Self>,
        scroll: ObservedScroll,
        paints_scrollbar: bool,
        rebuild: Option<&RebuildHandle>,
        first: &mut FirstPanic,
    ) -> Option<ObserverSeat> {
        let entry = Rc::new(RefCell::new(scroll));
        let weak_entry = Rc::downgrade(&entry);
        {
            let mut attached = self.attached.borrow_mut();
            attached.retain(|weak| weak.strong_count() > 0);
            attached.push(weak_entry.clone());
        }
        // `seat` must be the sole strong owner of `entry` so that retiring it
        // on a listener panic drops `entry` before `detached()` prunes
        // `self.attached`.
        let mut seat = ObserverSeat {
            observer: Rc::downgrade(self),
            entry: Some(entry),
            paints_scrollbar,
            shown_subscription: None,
        };
        // Listeners run with nothing borrowed.
        if first.contain(|| self.changed.notify_listeners()).is_some() {
            if paints_scrollbar && let Some(rebuild) = rebuild {
                let weak_observer = Rc::downgrade(self);
                let rebuild = rebuild.clone();
                let was_shown = Cell::new(seat.is_shown_by_scrollbar());
                seat.shown_subscription = Some(self.changed.listen(Rc::new(move || {
                    let Some((observer, entry)) = weak_observer.upgrade().zip(weak_entry.upgrade())
                    else {
                        return;
                    };
                    let now_shown = observer.is_observed(&entry);
                    if was_shown.replace(now_shown) != now_shown {
                        rebuild.schedule(RebuildReason::StateChange);
                    }
                })));
            }
            Some(seat)
        } else {
            first.retire(seat);
            None
        }
    }

    fn detached(&self) {
        self.attached
            .borrow_mut()
            .retain(|weak| weak.strong_count() > 0);
        self.changed.notify_listeners();
    }
}

/// A scroll view's attachment to an observer; dropping it detaches.
pub(crate) struct ObserverSeat {
    observer: Weak<ScrollObserver>,
    /// Always `Some` until the seat drops.
    entry: Option<Rc<RefCell<ObservedScroll>>>,
    /// Whether this observer paints the bar of the scroll view it observes.
    paints_scrollbar: bool,
    /// Subscribes to `observer.changed` when `paints_scrollbar` is true so the
    /// scroll view rebuilds when it gains or loses active scrollbar ownership.
    shown_subscription: Option<Subscription>,
}

impl std::fmt::Debug for ObserverSeat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ObserverSeat")
            .field(
                "scroll",
                &self.entry.as_ref().map(|entry| entry.borrow().clone()),
            )
            .field("paints_scrollbar", &self.paints_scrollbar)
            .finish_non_exhaustive()
    }
}

impl ObserverSeat {
    fn is_for(&self, observer: &Rc<ScrollObserver>, paints_scrollbar: bool) -> bool {
        self.observer.as_ptr() == Rc::as_ptr(observer) && self.paints_scrollbar == paints_scrollbar
    }

    /// Whether this observer paints a scrollbar and currently observes this seat.
    fn is_shown_by_scrollbar(&self) -> bool {
        self.paints_scrollbar
            && self
                .observer
                .upgrade()
                .zip(self.entry.as_ref())
                .is_some_and(|(observer, entry)| observer.is_observed(entry))
    }

    /// Point the seat at `scroll`; the observer hears it only when the
    /// position or the direction changed.
    fn update(&self, scroll: ObservedScroll) {
        let entry = self
            .entry
            .as_ref()
            .expect("BUG: a seat holds its entry until it drops");
        if entry.borrow().same_as(&scroll) {
            return;
        }
        let replaced = std::mem::replace(&mut *entry.borrow_mut(), scroll);
        // The replaced controller drops with nothing borrowed.
        drop(replaced);
        if let Some(observer) = self.observer.upgrade() {
            observer.changed.notify_listeners();
        }
    }
}

impl Drop for ObserverSeat {
    fn drop(&mut self) {
        // Unsubscribe first so this seat never hears its own detach.
        drop(self.shown_subscription.take());
        // The entry dies first, so the observer prunes it.
        drop(self.entry.take());
        if let Some(observer) = self.observer.upgrade() {
            observer.detached();
        }
    }
}
/// A scroll view's side of observation: the seats it holds, one for each
/// observer over it, kept across rebuilds while the same observers stay
/// above it.
#[derive(Debug, Default)]
pub(crate) struct ObservedBy {
    /// A boxed slice: the list is as wide as a pointer and a length in every
    /// scroll view, and most hold no seat.
    seats: Box<[ObserverSeat]>,
    /// Rebuilds the owning scroll view when an enclosing scrollbar starts or
    /// stops following it.
    rebuild: Option<RebuildHandle>,
}

impl ObservedBy {
    /// Observation state bound to the scroll view's rebuild handle.
    pub(crate) fn new(rebuild: RebuildHandle) -> Self {
        Self {
            seats: Box::default(),
            rebuild: Some(rebuild),
        }
    }

    /// Attach `scroll` to every observer over `ctx`, if this scroll view is
    /// the one at depth zero under them; leave any other observer.
    pub(crate) fn sync(&mut self, ctx: &dyn BuildContext, scroll: &ObservedScroll) {
        let nearest = ScrollPositionScope::position_of(ctx);
        let Some(chain) = ScrollObserverScope::chain_over(ctx, nearest.as_ref()) else {
            self.clear();
            return;
        };
        let kept = self.seats.len() == chain.len()
            && self
                .seats
                .iter()
                .zip(chain.iter())
                .all(|(seat, link)| seat.is_for(&link.observer, link.paints_scrollbar));
        if kept {
            // Every seat is pointed at `scroll`, though an observer of an
            // earlier one panics.
            let mut first = FirstPanic::new();
            for seat in &self.seats {
                first.contain(|| seat.update(scroll.clone()));
            }
            first.resume();
            return;
        }
        // Observers hear an attachment while it is made, and one may panic.
        // The scroll view then holds no seat at all: those made so far are
        // given back, each under the same containment, and the first panic
        // leaves once they are.
        let mut outgoing: Vec<ObserverSeat> = std::mem::take(&mut self.seats).into_vec();
        let mut seats = Vec::with_capacity(chain.len());
        let mut first = FirstPanic::new();
        for link in chain.iter() {
            let held = outgoing
                .iter()
                .position(|seat| seat.is_for(&link.observer, link.paints_scrollbar));
            let seat = match held {
                Some(index) => {
                    let seat = outgoing.swap_remove(index);
                    first.contain(|| seat.update(scroll.clone()));
                    Some(seat)
                }
                None => link.observer.attach(
                    scroll.clone(),
                    link.paints_scrollbar,
                    self.rebuild.as_ref(),
                    &mut first,
                ),
            };
            seats.extend(seat);
            if first.is_held() {
                break;
            }
        }
        if first.is_held() {
            outgoing.append(&mut seats);
        } else {
            self.seats = seats.into_boxed_slice();
        }
        // The observers this scroll view left hear it after the new ones
        // took it.
        detach(outgoing, &mut first);
        first.resume();
    }

    /// Whether an observer this scroll view is attached to paints the bar of
    /// this very scroll view, so its behavior adds none.
    pub(crate) fn under_scrollbar(&self) -> bool {
        self.seats.iter().any(ObserverSeat::is_shown_by_scrollbar)
    }

    /// Detach from every observer.
    pub(crate) fn clear(&mut self) {
        let mut first = FirstPanic::new();
        detach(std::mem::take(&mut self.seats).into_vec(), &mut first);
        first.resume();
    }
}

/// Give `seats` back one at a time. An observer's listener runs as its seat
/// drops and may panic: each seat drops under `first`, so one panic does not
/// meet another in the list's own drop, which would abort.
fn detach(seats: Vec<ObserverSeat>, first: &mut FirstPanic) {
    for seat in seats {
        first.retire(seat);
    }
}

/// How an observer's scope takes part in the chain of scopes over one scroll
/// view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Observation {
    /// Whether the observer paints the bar of the scroll view it observes:
    /// a bar that follows a controller of its own does not.
    pub(crate) paints_scrollbar: bool,
    /// Whether the observers above this one stay out of the scroll views it
    /// observes.
    pub(crate) absorbs: bool,
}

/// One observer of a chain, as a scroll view attaching to it reads it.
#[derive(Clone)]
struct Link {
    observer: Rc<ScrollObserver>,
    paints_scrollbar: bool,
}

/// Provides its [`ScrollObserver`], and those of the scopes above it, to the
/// scroll views at depth zero below.
#[derive(Clone)]
pub(crate) struct ScrollObserverScope {
    /// The observers a scroll view at depth zero below attaches to, nearest
    /// first: this scope's own, then those of the scopes above it that
    /// sit in the same scroll view, up to the first that absorbs. Never
    /// empty.
    chain: Rc<[Link]>,
    /// The position of the scroll view the scope itself sits in, if any.
    enclosing: Option<ScrollPosition>,
    child: BoxedView,
}

impl ScrollObserverScope {
    /// Install `observer` over `child`; `ctx` is where the scope is built,
    /// read for the scroll view it sits in and the scopes above it.
    pub(crate) fn new(
        ctx: &dyn BuildContext,
        observer: Rc<ScrollObserver>,
        observation: Observation,
        child: impl IntoView,
    ) -> Self {
        let enclosing = ScrollPositionScope::position_of(ctx);
        let above = if observation.absorbs {
            None
        } else {
            Self::chain_over(ctx, enclosing.as_ref())
        };
        let own = Link {
            observer,
            paints_scrollbar: observation.paints_scrollbar,
        };
        let chain: Rc<[Link]> = std::iter::once(own)
            .chain(above.iter().flat_map(|above| above.iter().cloned()))
            .collect();
        Self {
            chain,
            enclosing,
            child: BoxedView::new(child.into_view()),
        }
    }

    /// The observers over `ctx`, which sits in the scroll view of position
    /// `nearest`: the nearest scope's chain, when no other scroll view sits
    /// between that scope and `ctx`.
    fn chain_over(ctx: &dyn BuildContext, nearest: Option<&ScrollPosition>) -> Option<Rc<[Link]>> {
        let (chain, enclosing) =
            ctx.depend_on::<Self, _>(|scope| (Rc::clone(&scope.chain), scope.enclosing.clone()))?;
        same_position(enclosing.as_ref(), nearest).then_some(chain)
    }

    fn observer(&self) -> &Rc<ScrollObserver> {
        &self
            .chain
            .first()
            .expect("BUG: a scope's chain starts with its own observer")
            .observer
    }
}

/// Whether both name the same scroll view, or both name none.
fn same_position(a: Option<&ScrollPosition>, b: Option<&ScrollPosition>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.ptr_eq(b),
        _ => false,
    }
}

impl std::fmt::Debug for ScrollObserverScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScrollObserverScope")
            .field("observer", self.observer())
            .field("observers", &self.chain.len())
            .finish_non_exhaustive()
    }
}

impl InheritedView for ScrollObserverScope {
    type Data = Rc<ScrollObserver>;

    fn data(&self) -> &Self::Data {
        self.observer()
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        !same_position(self.enclosing.as_ref(), old.enclosing.as_ref())
            || self.chain.len() != old.chain.len()
            || self.chain.iter().zip(old.chain.iter()).any(|(new, old)| {
                !Rc::ptr_eq(&new.observer, &old.observer)
                    || new.paints_scrollbar != old.paints_scrollbar
            })
    }
}

impl_inherited_view!(ScrollObserverScope);
