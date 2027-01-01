//! [`SceneController`]: the place a scene is looked at from, whether anything moves it, and who
//! hears of either.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::{Rc, Weak};
use std::time::Duration;

use flui_animation::{Animation, AnimationStatus, StatusObserver};
use flui_foundation::geometry::Size;
use flui_foundation::panic::FirstPanic;
use flui_foundation::{
    ChangeNotifier, Listenable, ListenerCallback, ListenerObserver, Subscription,
};

struct Inner<P> {
    place: Cell<P>,
    /// How many gestures and runs move the place, over every view of the scene.
    movers: Cell<usize>,
    /// Where the run under way ends, as far as is known.
    ahead: Cell<Option<P>>,
    /// The run under way: one at most, in whichever view.
    running: RefCell<Option<Weak<dyn Running>>>,
    /// How many handovers are under way; see [`SceneController::hand_over`].
    handovers: Cell<usize>,
    /// The motion is another than was told last.
    owed: Cell<bool>,
    /// How many tellings of a step are under way: what is written meanwhile answers the step.
    telling: Cell<usize>,
    /// The views that show the scene and can take it along a route.
    views: RefCell<Vec<Weak<dyn SceneGuide<P>>>>,
    /// Tells of another place.
    places: Rc<ChangeNotifier>,
    /// Tells that the first mover has come or the last has gone.
    motion: ChangeNotifier,
}

/// A way through the places of a scene, from the one it is at.
#[derive(Clone)]
pub struct SceneRoute<P> {
    at: Rc<dyn Fn(f64) -> P>,
    lasts: Duration,
}

impl<P> SceneRoute<P> {
    /// Goes for `lasts` and is at `at(t)` after the share `t` of that time, from 0 to 1. A route
    /// that lasts no time is at `at(1.0)` at once.
    #[must_use]
    pub fn new(lasts: Duration, at: impl Fn(f64) -> P + 'static) -> Self {
        Self {
            at: Rc::new(at),
            lasts,
        }
    }

    pub(super) fn at(&self, share: f64) -> P {
        (self.at)(share)
    }

    pub(super) const fn lasts(&self) -> Duration {
        self.lasts
    }
}

impl<P> fmt::Debug for SceneRoute<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SceneRoute")
            .field("lasts", &self.lasts)
            .finish_non_exhaustive()
    }
}

/// Makes a route from the place a scene is at, in a view of a size.
pub(super) type RouteFrom<P> = Rc<dyn Fn(P, Size<f64>) -> SceneRoute<P>>;

/// A view that can take its scene along a route.
pub(super) trait SceneGuide<P> {
    /// Whether it shows the scene of `controller` still.
    fn shows(&self, controller: &SceneController<P>) -> bool;

    /// The size it is laid out in.
    fn size(&self) -> Option<Size<f64>>;

    /// Whether its clock runs: that of a view that is kept and not shown stands still.
    fn ticks(&self) -> bool;

    /// Goes along the route `from` makes for its size.
    fn go(self: Rc<Self>, from: RouteFrom<P>, size: Size<f64>);
}

/// A run that moves a scene by itself.
pub(super) trait Running {
    /// Whether it moves the scene still.
    fn is_live(&self) -> bool;

    /// Whether it goes to another place, rather than back inside the bounds.
    fn travels(&self) -> bool;

    /// Whether it goes on from wherever the scene is, rather than to a place it was told.
    fn coasts(&self) -> bool;

    /// Ends it where it is, or inside the bounds it was coming back to.
    fn retire(&self);
}

/// Hears the place and the motion: a gesture released at no speed and the end of a run leave the
/// place as it is, and what is drawn at rest is drawn otherwise (ADR-0425 §2).
impl<P> Listenable for Inner<P> {
    fn listen(&self, listener: ListenerCallback) -> Subscription {
        Subscription::joined(
            self.places.listen(Rc::clone(&listener)),
            self.motion.listen(listener),
        )
    }

    fn listen_with_recovery(&self, relay: ListenerObserver) -> Subscription {
        Subscription::joined(
            Listenable::listen_with_recovery(&*self.places, Rc::clone(&relay)),
            Listenable::listen_with_recovery(&self.motion, relay),
        )
    }
}

impl<P: Copy + fmt::Debug + 'static> Animation<P> for Inner<P> {
    fn value(&self) -> P {
        self.place.get()
    }

    /// A place has no direction.
    fn status(&self) -> AnimationStatus {
        AnimationStatus::Forward
    }

    fn listen_status_with_recovery(&self, observer: StatusObserver) -> Subscription {
        drop(observer);
        Subscription::inert()
    }

    fn is_animating(&self) -> bool {
        self.movers.get() > 0
    }
}

impl<P: Copy + fmt::Debug> fmt::Debug for Inner<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SceneController")
            .field("place", &self.place.get())
            .field("movers", &self.movers.get())
            .finish_non_exhaustive()
    }
}

/// Holds the place a scene is looked at from. Every clone is a handle of one place, on the
/// owning UI thread.
pub struct SceneController<P> {
    inner: Rc<Inner<P>>,
}

impl<P> Clone for SceneController<P> {
    fn clone(&self) -> Self {
        Self {
            inner: Rc::clone(&self.inner),
        }
    }
}

impl<P: Copy + fmt::Debug> fmt::Debug for SceneController<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.inner.fmt(f)
    }
}

impl<P: Copy + PartialEq + fmt::Debug + 'static> SceneController<P> {
    /// A controller that looks at `place`.
    #[must_use]
    pub fn new(place: P) -> Self {
        Self {
            inner: Rc::new(Inner {
                place: Cell::new(place),
                movers: Cell::new(0),
                ahead: Cell::new(None),
                running: RefCell::new(None),
                handovers: Cell::new(0),
                owed: Cell::new(false),
                telling: Cell::new(0),
                views: RefCell::new(Vec::new()),
                places: Rc::new(ChangeNotifier::new()),
                motion: ChangeNotifier::new(),
            }),
        }
    }

    /// Whether both are handles of one place.
    #[must_use]
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }

    /// The place looked at now.
    #[must_use]
    pub fn place(&self) -> P {
        self.inner.place.get()
    }

    /// Looks at `place` and tells the listeners, if it is another one. A fling, a route and a way
    /// back inside the bounds end. No bound is applied: the rules of the scene judge a gesture's
    /// step before it is written here.
    ///
    /// Written by a listener as it hears of a step of a fling, `place` corrects the step and the
    /// fling goes on from it: so an application holds a scene to bounds of its own, and a fling
    /// that meets them in one direction glides along them.
    pub fn set_place(&self, place: P) {
        if self.inner.place.get() == place {
            return;
        }
        let corrects = self.inner.telling.get() > 0;
        if (self.running()).is_none_or(|run| corrects && run.coasts()) {
            self.move_to(place);
            return;
        }
        self.hand_over(|| {
            self.retire();
            self.move_to(place);
        });
    }

    /// Ends a fling or a route where the scene is.
    pub fn stop(&self) {
        if let Some(run) = self.running()
            && run.travels()
        {
            run.retire();
        }
    }

    /// The run under way, in whichever view.
    pub(super) fn running(&self) -> Option<Rc<dyn Running>> {
        let run = self.inner.running.borrow().as_ref()?.upgrade()?;
        run.is_live().then_some(run)
    }

    /// Ends the run under way, in whichever view: something else moves the scene now.
    pub(super) fn retire(&self) {
        if let Some(run) = self.running() {
            run.retire();
        }
    }

    /// Whether a run is under way, in whichever view.
    pub(super) fn is_running(&self) -> bool {
        self.running().is_some()
    }

    /// `run` moves the scene from now on. The one before has ended.
    pub(super) fn set_active_run(&self, run: Weak<dyn Running>) {
        self.inner.running.replace(Some(run));
    }

    /// Gives the scene from what moves it to what `change` starts or writes. Who listens to the
    /// motion hears of it once, when all of it is done: not of a rest between the two, and not
    /// while there is a run that nobody has a hold of yet. The scene is moving all along.
    ///
    /// A listener of the place that panics in `change` leaves the motion told all the same.
    pub(super) fn hand_over(&self, change: impl FnOnce()) {
        let mut failure = FirstPanic::new();
        let handover = Handover::begin(&self.inner);
        failure.contain(change);
        drop(handover);
        failure.contain(|| self.inner.tell_motion());
        failure.resume();
    }

    /// A step of a gesture or a run, which leaves its end where it was told to be.
    pub(super) fn move_to(&self, place: P) {
        if self.inner.place.get() == place {
            return;
        }
        self.inner.place.set(place);
        if self.inner.handovers.get() > 0 {
            // Who hears of the place now hears that the scene moves.
            self.inner.owed.set(true);
        }
        let _telling = Telling::begin(&self.inner.telling);
        self.inner.places.notify_listeners();
    }

    /// Tells of each new place, and of nothing else; every call answers the same channel.
    #[must_use]
    pub fn listenable(&self) -> Rc<dyn Listenable> {
        Rc::clone(&self.inner.places) as Rc<dyn Listenable>
    }

    /// How many listen to the places.
    #[must_use]
    pub fn listeners(&self) -> usize {
        self.inner.places.len()
    }

    /// The place with its motion, for what is drawn from it: a render object that follows it is
    /// built and laid out for no move.
    #[must_use]
    pub fn animation(&self) -> Rc<dyn Animation<P>> {
        Rc::clone(&self.inner) as Rc<dyn Animation<P>>
    }

    /// Whether a gesture or a run moves the scene.
    #[must_use]
    pub fn is_moving(&self) -> bool {
        self.inner.movers.get() > 0
    }

    /// Where the scene comes to rest if nothing else moves it: the end of a route, the end of a
    /// fling by what the friction has left, or the place it is at. A fling may end earlier, where
    /// a scrollable around the scene takes a part of it.
    ///
    /// [`Self::animation`] tells when it changes.
    #[must_use]
    pub fn rests_at(&self) -> P {
        self.inner.ahead.get().unwrap_or_else(|| self.place())
    }

    /// Goes along the route that `from` makes, given the place the scene is at and the size of a
    /// view that shows it. A press, a gesture, another route, [`Self::stop`] and another place
    /// written meanwhile end it where it is.
    ///
    /// A view that gets another size on the way asks `from` again, for the route from the same
    /// place in the new size, and goes on at the same share of the time. Where the view goes away
    /// the scene is at the end of the route.
    ///
    /// Without a view whose clock runs the scene is at the end at once; the route is made for a
    /// view that is laid out, or for one of no size.
    pub fn go(&self, from: impl Fn(P, Size<f64>) -> SceneRoute<P> + 'static) {
        // Taken out: a view may be mounted or dropped by what the route calls.
        let mut views: Vec<_> = {
            let views = self.inner.views.borrow();
            views.iter().filter_map(Weak::upgrade).collect()
        };
        views.retain(|view| view.shows(self));
        let mut laid = (views.into_iter())
            .filter_map(|view| view.size().map(|size| (view, size)))
            .collect::<Vec<_>>();
        if let Some(at) = laid.iter().position(|(view, _)| view.ticks()) {
            let (view, size) = laid.swap_remove(at);
            view.go(Rc::new(from), size);
        } else {
            let size = laid.first().map_or(Size::ZERO, |&(_, size)| size);
            self.set_place(from(self.place(), size).at(1.0));
        }
    }

    /// `view` shows the scene from now on, for as long as it lives.
    pub(super) fn shown_by(&self, view: Weak<dyn SceneGuide<P>>) {
        let mut views = self.inner.views.borrow_mut();
        views.retain(|other| other.strong_count() > 0 && !other.ptr_eq(&view));
        views.push(view);
    }

    /// The scene moves for as long as the answer lives. Begun in [`Self::hand_over`], which tells
    /// of it once the answer is kept: a listener is code of the application, and may end it.
    pub(super) fn begin_move(&self) -> SceneMove<P> {
        self.begin_run(None)
    }

    /// The same for a run that ends at `ahead`.
    pub(super) fn begin_run(&self, ahead: Option<P>) -> SceneMove<P> {
        debug_assert!(
            self.inner.handovers.get() > 0,
            "BUG: a move begins in a handover"
        );
        self.inner.movers.set(self.inner.movers.get() + 1);
        if ahead.is_some() {
            self.set_run_target(ahead);
        }
        SceneMove {
            inner: Rc::clone(&self.inner),
            leads: ahead.is_some(),
        }
    }

    /// The run under way ends at `ahead`.
    pub(super) fn set_run_target(&self, ahead: Option<P>) {
        self.inner.ahead.set(ahead);
        self.inner.owed.set(true);
    }
}

impl<P> Inner<P> {
    /// Tells that the motion is another, unless it is changing hands still.
    fn tell_motion(&self) {
        if self.handovers.get() == 0 && self.owed.take() {
            self.motion.notify_listeners();
        }
    }
}

/// While it lives the listeners hear of a place.
struct Telling<'a>(&'a Cell<usize>);

impl<'a> Telling<'a> {
    fn begin(count: &'a Cell<usize>) -> Self {
        count.set(count.get() + 1);
        Self(count)
    }
}

impl Drop for Telling<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

/// While it lives the scene is moving and nobody is told of its motion.
struct Handover<'a, P> {
    inner: &'a Inner<P>,
    was_moving: bool,
}

impl<'a, P> Handover<'a, P> {
    fn begin(inner: &'a Inner<P>) -> Self {
        let movers = inner.movers.get();
        inner.handovers.set(inner.handovers.get() + 1);
        inner.movers.set(movers + 1);
        Self {
            inner,
            was_moving: movers > 0,
        }
    }
}

impl<P> Drop for Handover<'_, P> {
    fn drop(&mut self) {
        let movers = self.inner.movers.get() - 1;
        self.inner.movers.set(movers);
        self.inner.handovers.set(self.inner.handovers.get() - 1);
        if (movers > 0) != self.was_moving {
            self.inner.owed.set(true);
        }
    }
}

/// A gesture or a run that moves a scene, until it is dropped.
#[must_use]
pub(super) struct SceneMove<P> {
    inner: Rc<Inner<P>>,
    /// It said where the scene comes to rest.
    leads: bool,
}

impl<P> Drop for SceneMove<P> {
    fn drop(&mut self) {
        let movers = self.inner.movers.get() - 1;
        self.inner.movers.set(movers);
        if self.leads {
            self.inner.ahead.set(None);
        }
        if movers == 0 || self.leads {
            self.inner.owed.set(true);
        }
        self.inner.tell_motion();
    }
}

impl<P> fmt::Debug for SceneMove<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SceneMove").finish_non_exhaustive()
    }
}
