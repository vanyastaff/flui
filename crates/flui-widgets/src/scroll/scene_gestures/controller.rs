//! [`SceneController`]: the place a scene is looked at from, whether anything moves it, and who
//! hears of either.

use std::cell::Cell;
use std::fmt;
use std::rc::Rc;

use flui_animation::{Animation, AnimationStatus, StatusObserver};
use flui_foundation::{
    ChangeNotifier, Listenable, ListenerCallback, ListenerObserver, Subscription,
};

struct Inner<P> {
    place: Cell<P>,
    /// How many gestures and runs move the place, over every view of the scene.
    movers: Cell<usize>,
    /// Tells of another place.
    places: Rc<ChangeNotifier>,
    /// Tells that the first mover has come or the last has gone.
    motion: ChangeNotifier,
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
pub(crate) struct SceneController<P> {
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
    pub(crate) fn new(place: P) -> Self {
        Self {
            inner: Rc::new(Inner {
                place: Cell::new(place),
                movers: Cell::new(0),
                places: Rc::new(ChangeNotifier::new()),
                motion: ChangeNotifier::new(),
            }),
        }
    }

    /// Whether both are handles of one place.
    pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }

    /// The place looked at now.
    pub(crate) fn place(&self) -> P {
        self.inner.place.get()
    }

    /// Looks at `place` and tells the listeners, if it is another one. No bound is applied: the
    /// rules of the scene judge a gesture's step before it is written here.
    pub(crate) fn set_place(&self, place: P) {
        if self.inner.place.get() == place {
            return;
        }
        self.inner.place.set(place);
        self.inner.places.notify_listeners();
    }

    /// Tells of each new place, and of nothing else; every call answers the same channel.
    pub(crate) fn listenable(&self) -> Rc<dyn Listenable> {
        Rc::clone(&self.inner.places) as Rc<dyn Listenable>
    }

    /// How many listen to the places.
    pub(crate) fn listeners(&self) -> usize {
        self.inner.places.len()
    }

    /// The place with its motion, for what is drawn from it: a render object that follows it is
    /// built and laid out for no move.
    pub(crate) fn animation(&self) -> Rc<dyn Animation<P>> {
        Rc::clone(&self.inner) as Rc<dyn Animation<P>>
    }

    /// The scene moves for as long as the answer lives.
    pub(super) fn begin_move(&self) -> SceneMove<P> {
        let movers = self.inner.movers.get();
        self.inner.movers.set(movers + 1);
        if movers == 0 {
            self.inner.motion.notify_listeners();
        }
        SceneMove {
            inner: Rc::clone(&self.inner),
        }
    }
}

/// A gesture or a run that moves a scene, until it is dropped.
#[must_use]
pub(super) struct SceneMove<P> {
    inner: Rc<Inner<P>>,
}

impl<P> Drop for SceneMove<P> {
    fn drop(&mut self) {
        let movers = self.inner.movers.get() - 1;
        self.inner.movers.set(movers);
        if movers == 0 {
            self.inner.motion.notify_listeners();
        }
    }
}

impl<P> fmt::Debug for SceneMove<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SceneMove").finish_non_exhaustive()
    }
}
