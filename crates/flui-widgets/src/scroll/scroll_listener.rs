//! [`ScrollListener`]: hears the scroll views below it start, move, end and
//! change extents.
//!
//! The counterpart of Flutter's `NotificationListener<ScrollNotification>`
//! and its `ScrollMetricsNotification`. Nothing bubbles: the listener
//! installs a scroll observer scope, each scroll view at depth zero under it
//! attaches its position, and the listener subscribes to that position. A
//! scroll step then costs one listener call and a [`ScrollNotification`]
//! passed by value, and allocates nothing
//! (`a_scroll_listener_adds_nothing_to_what_a_scroll_asks_of_the_heap`).
//!
//! # Depth
//!
//! A listener hears the scroll views no other scroll view separates it from.
//! A list nested inside one of them is heard by a listener placed inside
//! that outer list, not by this one, so no callback filters by a depth.
//!
//! # Stacked listeners
//!
//! Listeners over one scroll view all hear it, as does a
//! [`Scrollbar`](super::Scrollbar) among them.
//! [`absorb`](ScrollListener::absorb) keeps the scroll views a listener
//! hears from every listener and bar above it.
//!
//! # When the callback runs
//!
//! In the dispatch that changed the position: the input event of a drag or a
//! wheel step, the tick of a fling or an animation, the call of a jump, the
//! end of the frame whose layout changed the extents. The callback receives
//! an [`EventContext`] and may write signals. A notification that arises
//! while a build runs (a scroll view attached or replaced in the middle of
//! its scroll) waits for the end of that frame, and the ones after it keep
//! their order behind it.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fmt;
use std::rc::{Rc, Weak};

use flui_foundation::panic::FirstPanic;
use flui_foundation::{BuildPhase, Subscription};
use flui_rendering::constraints::AxisDirection;
use flui_scheduler::PostFrameHandle;
use flui_view::prelude::StatefulView;
use flui_view::{
    BoxedView, BuildContext, EventContext, EventOutcome, IntoView, LifecycleContext, ViewState,
    WriterSource,
};

use super::ScrollMetrics;
use super::scroll_observer::{Observation, ObservedScroll, ScrollObserver, ScrollObserverScope};
use crate::support::{ValueCallback, value_callback};

/// What a scroll view did, as a [`ScrollNotification`] reports it.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum ScrollChange {
    /// A scroll began: a drag, a wheel or key step, a fling, an animation.
    /// Each `Started` is followed by one [`Ended`](Self::Ended).
    Started,
    /// The offset moved. A jump moves it outside any scroll, so a `Moved`
    /// need not sit between a `Started` and an `Ended`.
    Moved {
        /// How far the offset moved, in logical pixels along the
        /// [axis direction](ScrollNotification::axis_direction), since the
        /// position last notified this listener. The deltas of a scroll
        /// view add up to its travel while the listener follows it.
        delta: f64,
    },
    /// The scroll that began with [`Started`](Self::Started) is over.
    Ended,
    /// Layout changed the scroll extents or the viewport's length. The
    /// offset may have been clamped into the new range; a
    /// [`Moved`](Self::Moved) follows when it was.
    ExtentsChanged,
}

/// One change of a scroll view below a [`ScrollListener`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct ScrollNotification {
    /// What happened.
    pub change: ScrollChange,
    /// The scroll view's offset and extents after the change.
    pub metrics: ScrollMetrics,
    /// The direction the scroll view's offset grows in.
    pub axis_direction: AxisDirection,
}

/// Hears the scroll views at depth zero below it.
///
/// ```rust,ignore
/// ScrollListener::new(ListView::builder(rows, |_, index| row(index)))
///     .on_scroll(move |ctx, notification| {
///         let metrics = notification.metrics;
///         if metrics.max_scroll_extent - metrics.pixels < 200.0 {
///             load_more.set(ctx, true)?;
///         }
///         Ok::<_, SignalError>(())
///     })
/// ```
///
/// See the [module docs](self) for which scroll views it hears and when the
/// callback runs.
#[derive(Clone, StatefulView)]
pub struct ScrollListener {
    child: BoxedView,
    on_scroll: Option<ValueCallback<ScrollNotification>>,
    absorb: bool,
}

impl fmt::Debug for ScrollListener {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScrollListener")
            .field("has_on_scroll", &self.on_scroll.is_some())
            .field("absorb", &self.absorb)
            .finish_non_exhaustive()
    }
}

impl ScrollListener {
    /// A listener over the scroll views in `child`.
    #[must_use]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            child: BoxedView::new(child.into_view()),
            on_scroll: None,
            absorb: false,
        }
    }

    /// Called with each [`ScrollNotification`] of a scroll view at depth
    /// zero below. A listener unmounted in the middle of a scroll hears no
    /// [`Ended`](ScrollChange::Ended) for it.
    #[must_use]
    pub fn on_scroll<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, ScrollNotification) -> R + 'static,
        R: EventOutcome,
    {
        self.on_scroll = Some(value_callback(callback));
        self
    }

    /// Keep the scroll views this listener hears from the listeners and
    /// bars above it (default `false`).
    #[must_use]
    pub fn absorb(mut self, absorb: bool) -> Self {
        self.absorb = absorb;
        self
    }
}

/// One scroll view a listener follows.
struct Followed {
    scroll: ObservedScroll,
    /// The metrics at the position's last notification, or those it had
    /// when the listener began to follow it.
    last: Cell<ScrollMetrics>,
    /// Whether a [`ScrollChange::Started`] is out with no
    /// [`ScrollChange::Ended`] yet.
    scrolling: Cell<bool>,
    /// On the position's offset channel and its activity channel.
    subscriptions: RefCell<Option<(Subscription, Subscription)>>,
}

impl Followed {
    fn notification(&self, change: ScrollChange) -> ScrollNotification {
        ScrollNotification {
            change,
            metrics: ScrollMetrics::from(&self.scroll.controller.position()),
            axis_direction: self.scroll.axis_direction,
        }
    }
}

/// Whether layout changed what `now` scrolls within since `before`. Bits,
/// so an extent that is not a number compares equal to itself.
fn extents_differ(before: &ScrollMetrics, now: &ScrollMetrics) -> bool {
    [
        before.min_scroll_extent.to_bits(),
        before.max_scroll_extent.to_bits(),
        before.viewport_dimension.to_bits(),
    ] != [
        now.min_scroll_extent.to_bits(),
        now.max_scroll_extent.to_bits(),
        now.viewport_dimension.to_bits(),
    ]
}

/// What the state and the position subscriptions share.
struct Hearing {
    /// This very value, for the callback a deferral queues.
    this: Weak<Self>,
    observer: Rc<ScrollObserver>,
    /// The callback of the latest view.
    callback: RefCell<Option<ValueCallback<ScrollNotification>>>,
    writer: WriterSource,
    build_phase: BuildPhase,
    post_frame: RefCell<Option<PostFrameHandle>>,
    followed: RefCell<Vec<Rc<Followed>>>,
    /// Notifications that arose while a build ran, oldest first. They are
    /// delivered before any later one, at the latest when the frame ends.
    waiting: RefCell<VecDeque<ScrollNotification>>,
    /// Whether a post-frame callback is queued to deliver `waiting`.
    drain_queued: Cell<bool>,
}

impl Hearing {
    /// Follow the scroll views attached to the observer now: subscribe to
    /// the new ones and leave the ones that are gone. A scroll view left in
    /// the middle of its scroll is heard to end, and one taken up in the
    /// middle of its scroll is heard to start.
    fn resolve(self: &Rc<Self>) {
        let mut left = std::mem::take(&mut *self.followed.borrow_mut());
        let mut next: Vec<Rc<Followed>> = Vec::with_capacity(left.len());
        let mut taken_up: Vec<Rc<Followed>> = Vec::new();
        for scroll in self.observer.all_observed() {
            if next.iter().any(|held| held.scroll.same_as(&scroll)) {
                continue;
            }
            if let Some(index) = left.iter().position(|held| held.scroll.same_as(&scroll)) {
                next.push(left.swap_remove(index));
            } else {
                let followed = self.follow(scroll);
                taken_up.push(Rc::clone(&followed));
                next.push(followed);
            }
        }
        *self.followed.borrow_mut() = next;
        // The set is committed; what follows runs the callback.
        let mut first = FirstPanic::new();
        for gone in left {
            first.retire(gone.subscriptions.take());
            if gone.scrolling.replace(false) {
                first.contain(|| self.deliver(gone.notification(ScrollChange::Ended)));
            }
            // Its controller may be the last handle to a user's listeners.
            first.retire(gone);
        }
        for followed in taken_up {
            if followed.scroll.controller.position().is_scrolling()
                && !followed.scrolling.replace(true)
            {
                first.contain(|| self.deliver(followed.notification(ScrollChange::Started)));
            }
        }
        first.resume();
    }

    fn follow(self: &Rc<Self>, scroll: ObservedScroll) -> Rc<Followed> {
        let position = scroll.controller.position();
        let followed = Rc::new(Followed {
            last: Cell::new(ScrollMetrics::from(&position)),
            scrolling: Cell::new(false),
            subscriptions: RefCell::new(None),
            scroll,
        });
        let (hearing, target) = (Rc::downgrade(self), Rc::downgrade(&followed));
        let moved = position.listenable().listen(Rc::new(move || {
            if let (Some(hearing), Some(target)) = (hearing.upgrade(), target.upgrade()) {
                hearing.moved(&target);
            }
        }));
        let (hearing, target) = (Rc::downgrade(self), Rc::downgrade(&followed));
        let activity = position.add_activity_listener(Rc::new(move || {
            if let (Some(hearing), Some(target)) = (hearing.upgrade(), target.upgrade()) {
                hearing.activity_changed(&target);
            }
        }));
        *followed.subscriptions.borrow_mut() = Some((moved, activity));
        followed
    }

    /// The position notified: its offset moved, layout changed its extents,
    /// or neither.
    fn moved(&self, followed: &Followed) {
        let now = ScrollMetrics::from(&followed.scroll.controller.position());
        let before = followed.last.replace(now);
        let delta = now.pixels - before.pixels;
        let mut first = FirstPanic::new();
        if extents_differ(&before, &now) {
            first.contain(|| self.deliver(followed.notification(ScrollChange::ExtentsChanged)));
        }
        if delta.is_finite() && delta != 0.0 {
            first.contain(|| self.deliver(followed.notification(ScrollChange::Moved { delta })));
        }
        first.resume();
    }

    /// The position's activity changed: a scroll started or ended, or the
    /// user's direction changed, which is not reported.
    fn activity_changed(&self, followed: &Followed) {
        let scrolling = followed.scroll.controller.position().is_scrolling();
        if followed.scrolling.replace(scrolling) == scrolling {
            return;
        }
        self.deliver(followed.notification(if scrolling {
            ScrollChange::Started
        } else {
            ScrollChange::Ended
        }));
    }

    /// Run the callback with `notification` now, after any that wait, or
    /// make it wait when a build runs: a callback's writes are refused
    /// there.
    fn deliver(&self, notification: ScrollNotification) {
        if self.build_phase.is_building() {
            self.defer(notification);
            return;
        }
        if self.waiting.borrow().is_empty() {
            self.run(notification);
            return;
        }
        let mut first = FirstPanic::new();
        first.contain(|| self.drain());
        first.contain(|| self.run(notification));
        first.resume();
    }

    fn run(&self, notification: ScrollNotification) {
        // Cloned out: the callback may rebuild this listener.
        let callback = self.callback.borrow().clone();
        if let Some(callback) = callback {
            self.writer.write(|ctx| callback(ctx, notification));
        }
    }

    /// Deliver every waiting notification, oldest first. One whose callback
    /// panics does not hold back the ones behind it.
    fn drain(&self) {
        let mut first = FirstPanic::new();
        loop {
            // The borrow ends before the callback runs.
            let next = self.waiting.borrow_mut().pop_front();
            let Some(notification) = next else { break };
            first.contain(|| self.run(notification));
        }
        first.resume();
    }

    /// Keep `notification` until the frame under way ends. Only a build
    /// defers, so the queue holds at most what one frame's builds attach
    /// and detach.
    fn defer(&self, notification: ScrollNotification) {
        if self.callback.borrow().is_none() {
            return;
        }
        self.waiting.borrow_mut().push_back(notification);
        if self.drain_queued.replace(true) {
            return;
        }
        let handle = self.post_frame.borrow().clone();
        let queued = handle.is_some_and(|handle| {
            let hearing = Weak::clone(&self.this);
            let queued = handle
                .schedule(move |_timing| {
                    if let Some(hearing) = hearing.upgrade() {
                        hearing.drain_queued.set(false);
                        hearing.drain();
                    }
                })
                .is_ok();
            // The callback waits for a frame to end; a build outside one
            // (a mount) has to ask for it.
            queued && handle.schedule_frame().is_ok()
        });
        if !queued {
            self.drain_queued.set(false);
            let dropped = std::mem::take(&mut *self.waiting.borrow_mut());
            tracing::warn!(
                count = dropped.len(),
                "ScrollListener: dropping notifications that arose during a build: the \
                 context has no post-frame lane, and running on_scroll now would run it \
                 inside the build"
            );
        }
    }
}

/// Persistent state for [`ScrollListener`]: the observer its scroll views
/// attach to and the subscriptions to their positions.
pub struct ScrollListenerState {
    hearing: Rc<Hearing>,
    /// On the observer: the scroll views attached to it changed.
    observed: Option<Subscription>,
}

impl fmt::Debug for ScrollListenerState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScrollListenerState")
            .field("followed", &self.hearing.followed.borrow().len())
            .field("waiting", &self.hearing.waiting.borrow().len())
            .finish_non_exhaustive()
    }
}

impl StatefulView for ScrollListener {
    type State = ScrollListenerState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let hearing = Rc::new_cyclic(|this| Hearing {
            this: Weak::clone(this),
            observer: Rc::new(ScrollObserver::default()),
            callback: RefCell::new(self.on_scroll.clone()),
            writer: ctx.writer_source(),
            build_phase: ctx.build_phase(),
            post_frame: RefCell::new(ctx.post_frame_handle()),
            followed: RefCell::new(Vec::new()),
            waiting: RefCell::new(VecDeque::new()),
            drain_queued: Cell::new(false),
        });
        ScrollListenerState {
            hearing,
            observed: None,
        }
    }
}

impl ViewState<ScrollListener> for ScrollListenerState {
    fn init_state(&mut self, _ctx: &dyn LifecycleContext) {
        let hearing = Rc::downgrade(&self.hearing);
        self.observed = Some(self.hearing.observer.listen(Rc::new(move || {
            if let Some(hearing) = hearing.upgrade() {
                hearing.resolve();
            }
        })));
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        let outgoing = self.hearing.post_frame.replace(ctx.post_frame_handle());
        drop(outgoing);
    }

    fn build(&self, view: &ScrollListener, ctx: &dyn BuildContext) -> impl IntoView {
        ScrollObserverScope::new(
            ctx,
            Rc::clone(&self.hearing.observer),
            Observation {
                paints_scrollbar: false,
                absorbs: view.absorb,
            },
            view.child.clone(),
        )
    }

    fn did_update_view(&mut self, _old_view: &ScrollListener, new_view: &ScrollListener) {
        let outgoing = self.hearing.callback.replace(new_view.on_scroll.clone());
        // The replaced callback's captures drop with nothing borrowed.
        drop(outgoing);
    }

    fn dispose(&mut self) {
        drop(self.observed.take());
        let followed = std::mem::take(&mut *self.hearing.followed.borrow_mut());
        let waiting = std::mem::take(&mut *self.hearing.waiting.borrow_mut());
        let callback = self.hearing.callback.take();
        // Subscriptions, controllers and the callback drop with nothing
        // borrowed.
        drop((followed, waiting, callback));
    }
}
