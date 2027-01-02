//! The native views a window holds, on the owner thread: what every host does with them.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;

use flui_foundation::NativeViewId;
use flui_foundation::geometry::{Point, Size};
use flui_foundation::panic::FirstPanic;
use flui_foundation::sync::CrossThreadMutex;

use super::{
    FocusSide, FramePlaces, MountedNativeView, NativeContainer, NativeViewCommand, NativeViewError,
    NativeViewEvent, NativeViewEvents, NativeViewMessage, NativeViewMount, NativeViewMounting,
    NativeViewPlacement, NativeViewPlaces, NativeViewReport, NotPlaced,
};

/// A window whose host puts native views under its surface.
///
/// No method is called with a borrow of the window's [`NativeViews`] held.
pub trait NativeViewHost {
    /// What the host has of a view's container.
    type Container: Clone;

    /// A container for `view`, of `size` in logical pixels: hidden, under the window's surface,
    /// with an opaque backing in the window's colour.
    ///
    /// # Errors
    /// The window system makes none.
    fn open_container(
        &self,
        view: NativeViewId,
        size: Size<f64>,
    ) -> Result<Self::Container, NativeViewError>;

    /// `container` as the source of its view gets it.
    fn native(&self, container: &Self::Container) -> NativeContainer;

    /// Has `container` stand as `place` says, over those placed since the frame's first; out of
    /// sight with `None`. One that has the keyboard then keeps it: taking it runs code of the
    /// source, and this is called in the middle of a frame. [`Self::take_keyboard`] comes at the
    /// owner's next turn, and this once more after it, with nothing in it that has the keyboard.
    fn place(&self, container: &Self::Container, place: Option<&NativeViewPlacement>);

    /// The window lets go of `container`, whose view is gone.
    fn close_container(&self, container: Self::Container);

    /// The view in `container` is about to take the keyboard by code of its own, if it has any:
    /// for a host that the system does not tell which view has it.
    fn give_keyboard(&self, _container: &Self::Container) {}

    /// Brings the keyboard back to the window's own content from what is in `container`: `false`
    /// where the keyboard was elsewhere, which stays there.
    fn take_keyboard(&self, container: &Self::Container) -> bool;

    /// Whether an assistive technology finds what is in `container`: `false` for a view the
    /// interface keeps from it, which is in sight all the same.
    fn show_to_readers(&self, container: &Self::Container, does: bool);

    /// Tells [`NativeViews::keyboard_moved`] who has the keyboard, now or at the owner's next turn:
    /// a source may have taken it as its view was made, before the window knew of the view.
    fn look_for_keyboard(&self);

    /// Device pixels to a logical one.
    fn scale(&self) -> f64;

    /// Whether the user may see the window. What it showed last keeps no view alive while not.
    fn is_on_screen(&self) -> bool;

    /// Tells the window's handler of `view`.
    fn report(&self, view: NativeViewId, event: NativeViewEvent);

    /// Asks for [`NativeViews::follow`] at the owner's next turn. Any thread may call the answer.
    fn waker(&self) -> Arc<dyn Fn() + Send + Sync>;
}

/// The views of a window, `C` being the host's container ([`NativeViewHost::Container`]).
///
/// A command only queues; the source's code runs in [`follow`](Self::follow), which the host calls
/// at the owner's turn with nothing borrowed.
pub struct NativeViews<C> {
    places: Arc<NativeViewPlaces>,
    asked: RefCell<VecDeque<NativeViewCommand>>,
    held: RefCell<Vec<HostedView<C>>>,
    heard: Arc<CrossThreadMutex<Vec<(NativeViewId, NativeViewReport)>>>,
    /// Code of a view may run, inside which no other view is brought up to date.
    is_following: Cell<bool>,
    /// Another was asked for meanwhile.
    is_asked_again: Cell<bool>,
    is_closed: Cell<bool>,
    /// The view that has the keyboard, as the host saw it last.
    has_keyboard: Cell<Option<NativeViewId>>,
}

/// Tells the window of `view`; what hears it is the application's.
fn report_to(
    host: &impl NativeViewHost,
    view: NativeViewId,
    event: NativeViewEvent,
    failure: &mut FirstPanic,
) {
    failure.contain(|| host.report(view, event));
}

struct HostedView<C> {
    id: NativeViewId,
    container: C,
    /// `None` once the view went, its container still under a frame that shows it, and while its
    /// code runs.
    view: Option<Box<dyn MountedNativeView>>,
    /// The view is to go.
    is_unmounted: bool,
    /// The size and the scale the view was told last.
    told_size: (Size<f64>, f64),
    /// Where its top left corner is, as it was told last.
    told_origin: Option<Point<f64>>,
    /// Whether it is placed, as the window was told last.
    told_place: Option<Result<(), NotPlaced>>,
}

impl<C> fmt::Debug for NativeViews<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeViews")
            .field("held", &self.held.borrow().len())
            .finish_non_exhaustive()
    }
}

/// Clears the flag of a view's code, one that unwinds too.
struct Following<'a>(&'a Cell<bool>);

impl Drop for Following<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

impl<C: Clone> NativeViews<C> {
    /// No view yet, in the window whose [`SurfaceTarget`](crate::SurfaceTarget) answers from
    /// `places`.
    #[must_use]
    pub fn new(places: Arc<NativeViewPlaces>) -> Self {
        Self {
            places,
            asked: RefCell::default(),
            held: RefCell::new(Vec::new()),
            heard: Arc::default(),
            is_following: Cell::new(false),
            is_asked_again: Cell::new(false),
            is_closed: Cell::new(false),
            has_keyboard: Cell::new(None),
        }
    }

    /// Every container, for a host that changes something of all of them.
    pub fn each_container(&self, mut change: impl FnMut(&C)) {
        for (_, container) in self.containers() {
            change(&container);
        }
    }

    /// The user leaves the view in whose container `is_in` says the keyboard is, past `side` of it:
    /// for a host that sees it where the source does not.
    pub fn left(
        &self,
        host: &impl NativeViewHost<Container = C>,
        is_in: impl Fn(&C) -> bool,
        side: FocusSide,
    ) {
        let left = (self.containers().into_iter()).find(|(_, container)| is_in(container));
        if let Some((view, _)) = left {
            self.heard
                .lock()
                .push((view, NativeViewReport::Leaves(side)));
            host.waker()();
        }
    }

    /// Every view with its container, to go through with nothing borrowed.
    fn containers(&self) -> Vec<(NativeViewId, C)> {
        let held = self.held.borrow();
        (held.iter().map(|held| (held.id, held.container.clone()))).collect()
    }

    /// The keyboard went somewhere: `is_in` tells whether it is in a container now, and is asked
    /// of each. The window hears of the view it left and of the one it came to, in that order, and
    /// the source has nothing to say of it.
    pub fn keyboard_moved(
        &self,
        host: &impl NativeViewHost<Container = C>,
        is_in: impl Fn(&C) -> bool,
    ) {
        let mut now = None;
        for (id, container) in self.containers() {
            if is_in(&container) {
                now = Some(id);
            }
        }
        let before = self.has_keyboard.replace(now);
        if before == now {
            return;
        }
        let left = before.map(|view| (view, NativeViewReport::Unfocused));
        let came = now.map(|view| (view, NativeViewReport::Focused));
        self.heard.lock().extend(left.into_iter().chain(came));
        host.waker()();
    }

    /// Hands `message` to view `id`, from inside the call the system makes with it: the view's
    /// answer, `None` too for a view that is gone, going, or running its own code already.
    pub fn message(
        &self,
        host: &impl NativeViewHost<Container = C>,
        id: NativeViewId,
        message: &NativeViewMessage,
        failure: &mut FirstPanic,
    ) -> Option<isize> {
        let mut answer = None;
        // The view may open a menu inside the call, whose loop brings the owner's next turn.
        let is_outermost = !self.is_following.replace(true);
        let following = is_outermost.then(|| Following(&self.is_following));
        self.run(host, id, failure, |view| answer = view.message(message));
        drop(following);
        if is_outermost {
            self.follow_again(host);
        }
        answer
    }

    /// The window itself moved on the screen, on a host whose views have no window of their own
    /// that would tell them: each hears at the owner's next turn where it is.
    pub fn window_moved(&self, host: &impl NativeViewHost<Container = C>) {
        let mut held = self.held.borrow_mut();
        if held.is_empty() {
            return;
        }
        for held in held.iter_mut() {
            held.told_origin = None;
        }
        drop(held);
        host.waker()();
    }

    /// Takes a command of the window, for the owner's next turn. A window that closed takes none.
    pub fn ask(&self, host: &impl NativeViewHost<Container = C>, command: NativeViewCommand) {
        if self.is_closed.get() {
            return;
        }
        self.asked.borrow_mut().push_back(command);
        host.waker()();
    }

    /// The frame announced last was `presented` or not, on a host whose frames are presented on
    /// the owner thread: brings the containers where a presented one has them. It calls nothing of
    /// a source; the system lays out what stands in a container whose size changed.
    pub fn frame_settled(&self, host: &impl NativeViewHost<Container = C>, presented: bool) {
        let moved = self.places.settle(presented);
        if let Some(frame) = &moved {
            self.bring(host, frame);
        }
        if moved.is_some() || !presented {
            // Views to go may go now, and those that moved hear of their size.
            host.waker()();
        }
    }

    /// Brings every container where `frame` has it.
    fn bring(&self, host: &impl NativeViewHost<Container = C>, frame: &FramePlaces) {
        let container = |id: NativeViewId| {
            let held = self.held.borrow();
            let held = held.iter().find(|held| held.id == id)?;
            Some(held.container.clone())
        };
        let hidden: Vec<C> = (self.held.borrow().iter())
            .filter(|held| frame.of(held.id).is_none())
            .map(|held| held.container.clone())
            .collect();
        for container in hidden {
            host.place(&container, None);
        }
        for place in &frame.placed {
            if let Some(container) = container(place.view) {
                host.place(&container, Some(place));
            }
        }
    }

    /// Does what the window was asked and what its views said since the last turn, and tells the
    /// views and the window what the frames did. A panic of a source's code takes its view down,
    /// and the first one goes to `failure`.
    pub fn follow(&self, host: &impl NativeViewHost<Container = C>, failure: &mut FirstPanic) {
        if self.is_following.replace(true) {
            // A source may run a loop of its own inside the call: asking for a turn there spins it.
            self.is_asked_again.set(true);
            return;
        }
        let following = Following(&self.is_following);
        loop {
            let asked = self.asked.borrow_mut().pop_front();
            let Some(asked) = asked else { break };
            match asked {
                NativeViewCommand::Mount(mount) => {
                    self.mount(host, &mount, failure);
                    failure.retire(mount);
                }
                NativeViewCommand::Unmount(id) => {
                    self.take_keyboard(host, id);
                    self.with_held(id, |held| held.is_unmounted = true);
                }
                NativeViewCommand::Focus(id, from) => {
                    // Where the page's focus went last is the newer word of the two, about every
                    // view; what this one's code moves is heard after it.
                    self.forget(|of, report| match report {
                        NativeViewReport::Focused => of != id,
                        NativeViewReport::Unfocused => true,
                        NativeViewReport::Ready
                        | NativeViewReport::Leaves(_)
                        | NativeViewReport::Failed(_) => false,
                    });
                    if let Some(container) = self.with_held(id, |held| held.container.clone()) {
                        host.give_keyboard(&container);
                    }
                    self.run(host, id, failure, |view| view.focus(from));
                }
                NativeViewCommand::Unfocus(id) => {
                    self.take_keyboard(host, id);
                    self.forget(|of, report| of == id && *report == NativeViewReport::Focused);
                    self.run(host, id, failure, MountedNativeView::unfocus);
                }
                NativeViewCommand::ShowToReaders(id, does) => {
                    if let Some(container) = self.with_held(id, |held| held.container.clone()) {
                        host.show_to_readers(&container, does);
                    }
                }
            }
        }
        let heard = std::mem::take(&mut *self.heard.lock());
        for (id, report) in heard {
            if self.with_held(id, |held| held.view.is_none() || held.is_unmounted) != Some(false) {
                continue;
            }
            match report {
                NativeViewReport::Ready => report_to(host, id, NativeViewEvent::Ready, failure),
                NativeViewReport::Focused => {
                    // A source may say it where the host sees nothing.
                    self.has_keyboard.set(Some(id));
                    report_to(host, id, NativeViewEvent::Focused, failure);
                }
                NativeViewReport::Unfocused => {
                    if self.has_keyboard.get() == Some(id) {
                        self.has_keyboard.set(None);
                    }
                    report_to(host, id, NativeViewEvent::Unfocused, failure);
                }
                NativeViewReport::Leaves(side) => {
                    self.take_keyboard(host, id);
                    report_to(host, id, NativeViewEvent::Leaves(side), failure);
                }
                NativeViewReport::Failed(error) => self.take_down(host, id, error, failure),
            }
        }
        self.tell_of_the_frame(host, failure);
        self.let_go(host, failure);
        self.places.hold_views(!self.held.borrow().is_empty());
        drop(following);
        self.follow_again(host);
    }

    /// Asks for the turn that was put off while the code of a view ran.
    fn follow_again(&self, host: &impl NativeViewHost<Container = C>) {
        if self.is_asked_again.replace(false) {
            host.waker()();
        }
    }

    /// The window closes: every view goes now, before its surface, and nobody is told.
    pub fn close(&self, host: &impl NativeViewHost<Container = C>, failure: &mut FirstPanic) {
        self.is_closed.set(true);
        let asked = self.asked.take();
        failure.retire(asked);
        self.heard.lock().clear();
        loop {
            let held = self.held.borrow_mut().pop();
            let Some(held) = held else { break };
            failure.retire(held.view);
            failure.contain(|| host.close_container(held.container));
        }
        self.places.hold_views(false);
    }

    /// Drops the news of the keyboard that `is_old` names: the window has moved it since.
    fn forget(&self, is_old: impl Fn(NativeViewId, &NativeViewReport) -> bool) {
        let mut heard = self.heard.lock();
        heard.retain(|(of, report)| !is_old(*of, report));
    }

    /// Brings the keyboard back from view `id`, one that is going too: its element would take the
    /// keyboard with it. Whether it was there.
    fn take_keyboard(&self, host: &impl NativeViewHost<Container = C>, id: NativeViewId) -> bool {
        let container = self.with_held(id, |held| held.container.clone());
        // Before the host moves it: one that hears of that inside the call has no news then.
        if self.has_keyboard.get() == Some(id) {
            self.has_keyboard.set(None);
        }
        container.is_some_and(|container| host.take_keyboard(&container))
    }

    fn with_held<R>(
        &self,
        id: NativeViewId,
        read: impl FnOnce(&mut HostedView<C>) -> R,
    ) -> Option<R> {
        let mut held = self.held.borrow_mut();
        held.iter_mut().find(|held| held.id == id).map(read)
    }

    fn mount(
        &self,
        host: &impl NativeViewHost<Container = C>,
        mount: &NativeViewMount,
        failure: &mut FirstPanic,
    ) {
        let id = mount.view;
        if self.with_held(id, |_| ()).is_some() {
            return;
        }
        // One that went again before its turn is not made at all.
        let is_to_go = |command: &NativeViewCommand| *command == NativeViewCommand::Unmount(id);
        if self.asked.borrow().iter().any(is_to_go) {
            return;
        }
        let container = match host.open_container(id, mount.size) {
            Ok(container) => container,
            Err(error) => {
                report_to(host, id, NativeViewEvent::Gone(error), failure);
                return;
            }
        };
        let (heard, wake) = (Arc::clone(&self.heard), host.waker());
        let events = NativeViewEvents::new(move |report| {
            heard.lock().push((id, report));
            wake();
        });
        let scale = host.scale();
        let mounting = NativeViewMounting::new(host.native(&container), mount.size, scale, events);
        let made = (failure.contain(|| mount.source.mount(mounting)))
            .unwrap_or(Err(NativeViewError::Panicked));
        match made {
            // The source closed the window inside the call.
            Ok(view) if self.is_closed.get() => {
                failure.retire(view);
                host.close_container(container);
            }
            Ok(view) => {
                self.held.borrow_mut().push(HostedView {
                    id,
                    container,
                    view: Some(view),
                    is_unmounted: false,
                    told_size: (mount.size, scale),
                    told_origin: None,
                    told_place: None,
                });
                self.places.hold_views(true);
                host.look_for_keyboard();
            }
            Err(error) => {
                host.close_container(container);
                report_to(host, id, NativeViewEvent::Gone(error), failure);
            }
        }
    }

    /// Runs `code` of view `id`, whose panic takes it down.
    fn run(
        &self,
        host: &impl NativeViewHost<Container = C>,
        id: NativeViewId,
        failure: &mut FirstPanic,
        code: impl FnOnce(&mut dyn MountedNativeView),
    ) {
        let view = self.with_held(id, |held| {
            let is_kept = !held.is_unmounted;
            is_kept.then(|| held.view.take()).flatten()
        });
        let Some(mut view) = view.flatten() else {
            return;
        };
        let ran = failure.contain(|| code(&mut *view)).is_some();
        // The window may have closed meanwhile, and the view then goes here.
        let mut view = Some(view);
        self.with_held(id, |held| held.view = view.take());
        failure.retire(view);
        if !ran {
            self.take_down(host, id, NativeViewError::Panicked, failure);
        }
    }

    /// View `id` went down by itself for `error`: the window hears of it, and its container goes
    /// as that of any view does.
    fn take_down(
        &self,
        host: &impl NativeViewHost<Container = C>,
        id: NativeViewId,
        error: NativeViewError,
        failure: &mut FirstPanic,
    ) {
        self.take_keyboard(host, id);
        let view = self.with_held(id, |held| {
            held.is_unmounted = true;
            held.view.take()
        });
        let view_was_held = view.is_some();
        failure.retire(view);
        if view_was_held {
            report_to(host, id, NativeViewEvent::Gone(error), failure);
        }
    }

    /// Tells each view of the size and the place the frame on the screen has it at, and the window
    /// which of them that frame shows.
    fn tell_of_the_frame(
        &self,
        host: &impl NativeViewHost<Container = C>,
        failure: &mut FirstPanic,
    ) {
        let (seen, scale) = (self.places.seen(), host.scale());
        let ids: Vec<NativeViewId> = self.held.borrow().iter().map(|held| held.id).collect();
        for id in ids {
            let place = seen.of(id);
            let resized = place.map(|place| (place.size, scale));
            let is_news = self.with_held(id, |held| {
                let news = resized.filter(|now| *now != held.told_size && !held.is_unmounted);
                held.told_size = news.unwrap_or(held.told_size);
                news.is_some()
            });
            if let Some((size, scale)) = resized.filter(|_| is_news == Some(true)) {
                self.run(host, id, failure, |view| view.resized(size, scale));
            }
            let origin = place.map(|place| {
                let (x, y) = place.transform.transform_point(0.0, 0.0);
                Point::new(x / scale, y / scale)
            });
            let is_news = self.with_held(id, |held| {
                let is_news = origin.is_some() && origin != held.told_origin;
                held.told_origin = origin.or(held.told_origin);
                is_news && !held.is_unmounted
            });
            if let Some(origin) = origin.filter(|_| is_news == Some(true)) {
                self.run(host, id, failure, |view| view.moved(origin));
            }
            let now = match (place, seen.is_opaque) {
                (Some(_), _) => Ok(()),
                (None, true) => Err(NotPlaced::OpaqueSurface),
                (None, false) => Err(NotPlaced::NotInTheFrame),
            };
            let news = self.with_held(id, |held| {
                let was_never_placed = held.told_place.is_none();
                let waits_for_a_frame = was_never_placed && now == Err(NotPlaced::NotInTheFrame);
                let is_news = held.told_place != Some(now) && !waits_for_a_frame;
                let left = (held.told_place == Some(Ok(())) && now.is_err())
                    .then(|| held.container.clone());
                if is_news {
                    held.told_place = Some(now);
                }
                (is_news && !held.is_unmounted, left)
            });
            let (is_news, left) = news.unwrap_or_default();
            // The frame took it out of sight, perhaps with the keyboard in it, which nothing may
            // have told of, or which has gone from it since. `NotPlaced` says that it is with the
            // window.
            if let Some(container) = left {
                self.take_keyboard(host, id);
                host.place(&container, None);
            }
            if is_news {
                let event =
                    now.map_or_else(NativeViewEvent::NotPlaced, |()| NativeViewEvent::Placed);
                report_to(host, id, event, failure);
            }
        }
    }

    /// Lets go of the unmounted views no frame needs. While the window is off the screen the views
    /// go at once, so that no closed video plays on, and their containers wait for the frame
    /// without them.
    fn let_go(&self, host: &impl NativeViewHost<Container = C>, failure: &mut FirstPanic) {
        let is_on_screen = host.is_on_screen();
        let unmounted: Vec<NativeViewId> = (self.held.borrow().iter())
            .filter(|held| held.is_unmounted)
            .map(|held| held.id)
            .collect();
        for id in unmounted {
            let is_needed = self.places.is_needed(id);
            if is_needed && is_on_screen {
                continue;
            }
            let view = self.with_held(id, |held| held.view.take());
            failure.retire(view);
            if is_needed {
                continue;
            }
            let gone = {
                let mut held = self.held.borrow_mut();
                let at = held.iter().position(|held| held.id == id);
                at.map(|at| held.remove(at))
            };
            if let Some(gone) = gone {
                failure.contain(|| host.close_container(gone.container));
            }
        }
    }
}
