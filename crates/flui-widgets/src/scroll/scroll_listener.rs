//! [`ScrollListener`]: hears the scroll views below it start, move, end and
//! change extents.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use flui_foundation::panic::FirstPanic;
use flui_foundation::{CreationSite, Subscription};
use flui_rendering::constraints::AxisDirection;
use flui_rendering::pipeline::WeakPipelineCell;
use flui_view::prelude::StatefulView;
use flui_view::{
    BoxedView, BuildContext, EventContext, EventOutcome, IntoView, LifecycleContext, ViewState,
    WriterSource,
};

use super::ScrollMetrics;
use super::nested::presentation_device_pixel_ratio;
use super::scroll_observer::{Observation, ObservedScroll, ScrollObserver, ScrollObserverScope};
use flui_view::handler::{ValueCallback, value_callback};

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
    /// offset may have been clamped into the new range; the
    /// [`Moved`](Self::Moved) of that clamp comes just before.
    ExtentsChanged,
}

/// One change of a scroll view below a [`ScrollListener`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct ScrollNotification {
    /// What happened.
    pub change: ScrollChange,
    /// The scroll view's offset and extents after the change, at the device
    /// pixel ratio of the presentation the listener is in when it is heard.
    pub metrics: ScrollMetrics,
    /// The direction the scroll view's offset grows in.
    pub axis_direction: AxisDirection,
}

/// Hears the scroll views at depth zero below it.
///
/// The counterpart of Flutter's `NotificationListener<ScrollNotification>`
/// and its `ScrollMetricsNotification`. Nothing bubbles: the listener
/// installs a scroll observer scope, each scroll view at depth zero under it
/// attaches its position, and the listener subscribes to that position. A
/// scroll step then costs one listener call and a [`ScrollNotification`]
/// passed by value, and allocates nothing
/// (`a_scroll_listener_adds_nothing_to_what_a_scroll_asks_of_the_heap`).
///
/// ```no_run
/// # use flui_view::{BoxedView, IntoView, ViewExt};
/// # use flui_widgets::prelude::*;
/// # use flui_view::SignalError;
/// # use flui_view::Signal;
/// # use flui_widgets::{ListView, ScrollListener};
/// # fn row(index: usize) -> BoxedView { Text::new(index.to_string()).boxed() }
/// # fn example(rows: usize, load_more: Signal<bool>) {
/// # let _ = {
/// ScrollListener::new(ListView::builder(rows, 48.0, |index| Some(row(index))))
///     .on_scroll(move |ctx, notification| {
///         let metrics = notification.metrics;
///         if metrics.max_scroll_extent - metrics.pixels < 200.0 {
///             load_more.set(ctx, true)?;
///         }
///         Ok::<_, SignalError>(())
///     })
/// # };
/// # }
/// ```
///
/// # Depth
///
/// A listener hears the scroll views no other scroll view separates it from.
/// A list nested inside one of them is heard by a listener placed inside
/// that outer list, not by this one, so no callback filters by a depth.
///
/// # Stacked listeners
///
/// Listeners over one scroll view all hear it, as does a
/// [`Scrollbar`](super::Scrollbar) among them.
/// [`absorb`](Self::absorb) keeps the scroll views a listener
/// hears from every listener and bar above it.
///
/// # When the callback runs
///
/// In the dispatch that changed the position: the input event of a drag or a
/// wheel step, the tick of a fling or an animation, the call of a jump, the
/// end of the frame whose layout changed the extents. The callback receives
/// an [`EventContext`] and may write signals. A scroll view joins and leaves
/// its listeners as its view is applied, before its own build begins, and
/// when it is disposed, so the start or end a listener hears there is
/// delivered with no element building and its writes are accepted. A
/// callback that moves the position it hears of is heard at once, inside
/// the call, before whatever the change under way still has to deliver.
#[derive(Clone, StatefulView)]
pub struct ScrollListener {
    child: BoxedView,
    on_scroll: Option<ValueCallback<ScrollNotification>>,
    absorb: bool,
    #[view(site)]
    site: CreationSite,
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
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            child: BoxedView::new(child.into_view()),
            on_scroll: None,
            absorb: false,
            site: CreationSite::here(),
        }
    }

    /// Called with each [`ScrollNotification`] of a scroll view at depth
    /// zero below. A listener unmounted with its scroll view in the middle
    /// of a scroll hears the [`Ended`](ScrollChange::Ended) first: the scroll
    /// view below it is disposed before it.
    #[must_use]
    #[track_caller]
    pub fn on_scroll<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, ScrollNotification) -> R + 'static,
        R: EventOutcome,
    {
        self.on_scroll = Some(value_callback(callback));
        self
    }

    /// Keep the scroll views this listener hears from the listeners and
    /// bars above it (default `false`). A [`Scrollbar`](super::Scrollbar)
    /// above then has no scroll view to follow, and the scroll view keeps
    /// the bar its behavior gives it.
    #[must_use]
    pub fn absorb(mut self, absorb: bool) -> Self {
        self.absorb = absorb;
        self
    }
}

/// One scroll view a listener follows.
struct FollowedScrollView {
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

impl FollowedScrollView {
    /// `change` with the metrics the position has now.
    fn notification(&self, change: ScrollChange) -> ScrollNotification {
        self.notification_at(
            change,
            ScrollMetrics::from(&self.scroll.controller.position()),
        )
    }

    /// `change` with the metrics it left the position at.
    fn notification_at(&self, change: ScrollChange, metrics: ScrollMetrics) -> ScrollNotification {
        ScrollNotification {
            change,
            metrics,
            axis_direction: self.scroll.axis_direction,
        }
    }
}

/// Whether layout changed what `now` scrolls within since `before`. Bits,
/// so an extent that is not a number compares equal to itself and is not
/// heard as a change on every notification.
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
    observer: Rc<ScrollObserver>,
    /// The callback of the latest view.
    callback: RefCell<Option<ValueCallback<ScrollNotification>>>,
    writer: WriterSource,
    /// The presentation the listener is in, whose ratio each notification
    /// carries (ADR-0415 §5).
    pipeline: RefCell<Option<WeakPipelineCell>>,
    followed_scroll_views: RefCell<Vec<Rc<FollowedScrollView>>>,
}

impl Hearing {
    /// Follow the scroll views attached to the observer now: subscribe to
    /// the new ones and leave the ones that are gone. A scroll view left in
    /// the middle of its scroll is heard to end, and one taken up in the
    /// middle of its scroll is heard to start.
    fn resolve(self: &Rc<Self>) {
        let mut left = std::mem::take(&mut *self.followed_scroll_views.borrow_mut());
        let mut next: Vec<Rc<FollowedScrollView>> = Vec::with_capacity(left.len());
        let mut taken_up: Vec<Rc<FollowedScrollView>> = Vec::new();
        for scroll in self.observer.all_observed() {
            if next.iter().any(|held| held.scroll.same_as(&scroll)) {
                continue;
            }
            if let Some(index) = left.iter().position(|held| held.scroll.same_as(&scroll)) {
                next.push(left.swap_remove(index));
            } else {
                let followed_scroll_view = self.follow(scroll);
                taken_up.push(Rc::clone(&followed_scroll_view));
                next.push(followed_scroll_view);
            }
        }
        *self.followed_scroll_views.borrow_mut() = next;
        // The set is committed; what follows runs the callback.
        let mut first = FirstPanic::new();
        for gone in left {
            first.retire(gone.subscriptions.take());
            if gone.scrolling.get() {
                first.contain(|| self.deliver(gone.notification(ScrollChange::Ended)));
            }
            // Its controller may be the last handle to a user's listeners.
            first.retire(gone);
        }
        for followed_scroll_view in taken_up {
            if followed_scroll_view
                .scroll
                .controller
                .position()
                .is_scrolling()
                && !followed_scroll_view.scrolling.replace(true)
            {
                first.contain(|| {
                    self.deliver(followed_scroll_view.notification(ScrollChange::Started));
                });
            }
        }
        first.resume();
    }

    fn follow(self: &Rc<Self>, scroll: ObservedScroll) -> Rc<FollowedScrollView> {
        let position = scroll.controller.position();
        let followed_scroll_view = Rc::new(FollowedScrollView {
            last: Cell::new(ScrollMetrics::from(&position)),
            scrolling: Cell::new(false),
            subscriptions: RefCell::new(None),
            scroll,
        });
        let (hearing, target) = (Rc::downgrade(self), Rc::downgrade(&followed_scroll_view));
        let moved = position.listenable().listen(Rc::new(move || {
            if let (Some(hearing), Some(target)) = (hearing.upgrade(), target.upgrade()) {
                hearing.moved(&target);
            }
        }));
        let (hearing, target) = (Rc::downgrade(self), Rc::downgrade(&followed_scroll_view));
        let activity = position.add_activity_listener(Rc::new(move || {
            if let (Some(hearing), Some(target)) = (hearing.upgrade(), target.upgrade()) {
                hearing.activity_changed(&target);
            }
        }));
        *followed_scroll_view.subscriptions.borrow_mut() = Some((moved, activity));
        followed_scroll_view
    }

    /// The position notified: its offset moved, layout changed its extents,
    /// or neither.
    fn moved(&self, followed_scroll_view: &FollowedScrollView) {
        let now = ScrollMetrics::from(&followed_scroll_view.scroll.controller.position());
        let before = followed_scroll_view.last.replace(now);
        let delta = now.pixels - before.pixels;
        let mut first = FirstPanic::new();
        // A clamp the new extents caused is heard first, from this reading.
        // The change of extents carries no delta and is built from the
        // position as it is when it is delivered: a callback that moved the
        // position on the move was heard at once, inside the call, and the
        // last notification still says where the position is.
        if delta.is_finite() && delta != 0.0 {
            let moved = followed_scroll_view.notification_at(ScrollChange::Moved { delta }, now);
            first.contain(|| self.deliver(moved));
        }
        if extents_differ(&before, &now) {
            first.contain(|| {
                self.deliver(followed_scroll_view.notification(ScrollChange::ExtentsChanged));
            });
        }
        first.resume();
    }

    /// The position's activity changed: a scroll started or ended, or the
    /// user's direction changed, which is not reported.
    fn activity_changed(&self, followed_scroll_view: &FollowedScrollView) {
        let scrolling = followed_scroll_view
            .scroll
            .controller
            .position()
            .is_scrolling();
        if followed_scroll_view.scrolling.replace(scrolling) == scrolling {
            return;
        }
        self.deliver(followed_scroll_view.notification(if scrolling {
            ScrollChange::Started
        } else {
            ScrollChange::Ended
        }));
    }

    /// Run the callback with `notification`, inside a write of its own.
    fn deliver(&self, mut notification: ScrollNotification) {
        let ratio = presentation_device_pixel_ratio(self.pipeline.borrow().as_ref());
        notification.metrics = notification.metrics.with_device_pixel_ratio(ratio);
        // Cloned out: the callback may rebuild this listener.
        let callback = self.callback.borrow().clone();
        if let Some(callback) = callback {
            self.writer.write(|ctx| callback(ctx, notification));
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
            .field(
                "followed",
                &self.hearing.followed_scroll_views.borrow().len(),
            )
            .finish_non_exhaustive()
    }
}

impl StatefulView for ScrollListener {
    type State = ScrollListenerState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let hearing = Rc::new(Hearing {
            observer: Rc::new(ScrollObserver::default()),
            callback: RefCell::new(self.on_scroll.clone()),
            writer: ctx.writer_source(),
            pipeline: RefCell::new(ctx.pipeline_owner().map(|cell| cell.downgrade())),
            followed_scroll_views: RefCell::new(Vec::new()),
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

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        let pipeline = ctx.pipeline_owner().map(|cell| cell.downgrade());
        *self.hearing.pipeline.borrow_mut() = pipeline;
    }

    fn did_update_view(&mut self, _old_view: &ScrollListener, new_view: &ScrollListener) {
        let outgoing = self.hearing.callback.replace(new_view.on_scroll.clone());
        // The replaced callback's captures drop with nothing borrowed.
        drop(outgoing);
    }

    fn dispose(&mut self) {
        drop(self.observed.take());
        let followed_scroll_views =
            std::mem::take(&mut *self.hearing.followed_scroll_views.borrow_mut());
        let callback = self.hearing.callback.take();
        // Subscriptions, controllers and the callback drop with nothing
        // borrowed.
        drop((followed_scroll_views, callback));
    }
}
