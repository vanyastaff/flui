//! The picture of a video in a window: one native view, which every [`VideoView`](super::VideoView)
//! of the window draws, so that one that goes from page to page is handed to nobody.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use flui_foundation::geometry::Size;
use flui_foundation::{NativeViewId, Subscription};
use flui_objects::SubtreeAnchor;
use flui_platform::SubmitError;
use flui_platform::native_view::{NativeViewError, NativeViewEvent, NativeViewSource};
use flui_platform::video::{HeldVideo, Playing, Sight, VideoShowing, VideoState};
use flui_scheduler::{AsyncDriver, Instant, TaskToken, TimerHandle};
use flui_view::prelude::*;
use flui_view::{WindowHandle, WindowNativeView, WindowSubscription, WriterSource};

/// How long a video that went out of sight plays on: a page that slides over another, or a line
/// that a list builds anew, is no reason for a stop.
const GRACE: Duration = Duration::from_millis(300);

/// How often a video that plays is asked where it is.
const LOOK: Duration = Duration::from_secs(1);

/// What runs a function later, until it is dropped.
#[derive(Clone)]
pub(super) struct Clock {
    driver: AsyncDriver,
    timer: TimerHandle,
}

/// A function that is to run once.
pub(super) type Wait = TaskToken;

impl Clock {
    pub(super) fn of(ctx: &dyn LifecycleContext) -> Option<Self> {
        let (driver, timer) = ctx.async_driver().zip(ctx.timer())?;
        Some(Self { driver, timer })
    }

    pub(super) fn now(&self) -> Instant {
        self.timer.now()
    }

    /// Runs `then` after `time`, unless what this answers is dropped before.
    pub(super) fn after(&self, time: Duration, then: impl FnOnce() + 'static) -> Wait {
        let sleep = self.timer.sleep(time);
        self.driver.spawn_local(Box::pin(async move {
            sleep.await;
            then();
        }))
    }
}

/// A video and its picture in each window that shows it.
pub(super) struct Pictures {
    video: HeldVideo,
    of_windows: RefCell<Vec<Weak<Picture>>>,
    clock: Option<Clock>,
    /// The next look at where the player is.
    look: RefCell<Option<Wait>>,
    following: Cell<Option<Subscription>>,
}

impl Pictures {
    pub(super) fn of(ctx: &dyn LifecycleContext, video: HeldVideo) -> Rc<Self> {
        let pictures = Rc::new(Self {
            video,
            of_windows: RefCell::default(),
            clock: Clock::of(ctx),
            look: RefCell::default(),
            following: Cell::new(None),
        });
        let own = Rc::downgrade(&pictures);
        let following = pictures.video.follow(move |video| {
            if let Some(pictures) = own.upgrade() {
                pictures.follow(&video.state());
            }
        });
        pictures.following.set(Some(following));
        pictures
    }

    pub(super) const fn video(&self) -> &HeldVideo {
        &self.video
    }

    pub(super) const fn clock(&self) -> Option<&Clock> {
        self.clock.as_ref()
    }

    fn follow(self: &Rc<Self>, state: &VideoState) {
        let runs = state.position.speed() > 0.0;
        if !runs {
            drop(self.look.take());
        } else if self.look.borrow().is_none() {
            self.looks_later();
        }
        for picture in self.each() {
            picture.follow(state);
        }
    }

    fn each(&self) -> Vec<Rc<Picture>> {
        self.of_windows
            .borrow()
            .iter()
            .filter_map(Weak::upgrade)
            .collect()
    }

    /// Asks the player each second it plays where it is: its clock may run another way than ours.
    fn looks_later(self: &Rc<Self>) {
        let Some(clock) = &self.clock else { return };
        let own = Rc::downgrade(self);
        let look = clock.after(LOOK, move || {
            if let Some(pictures) = own.upgrade() {
                pictures.video.look();
                pictures.looks_later();
            }
        });
        drop(self.look.replace(Some(look)));
    }

    /// The picture in `window`, of which `place` is to be one place.
    fn in_window(self: &Rc<Self>, window: WindowHandle) -> Rc<Picture> {
        let known = self.each().into_iter();
        if let Some(picture) = known.into_iter().find(|picture| picture.window == window) {
            return picture;
        }
        let picture = Picture::new(self, window);
        let mut of_windows = self.of_windows.borrow_mut();
        of_windows.retain(|picture| picture.strong_count() > 0);
        of_windows.push(Rc::downgrade(&picture));
        picture
    }
}

/// The picture of a video in one window.
struct Picture {
    window: WindowHandle,
    showing: VideoShowing,
    clock: Option<Clock>,
    opened_view: RefCell<Option<OpenedView>>,
    /// The view has a picture.
    is_ready: Cell<bool>,
    /// The frame on the screen shows it.
    is_placed: Cell<bool>,
    /// What the window's own state says.
    is_window_seen: Cell<bool>,
    /// What the player was told of.
    sight: Cell<Sight>,
    /// It is out of sight, and soon the player is told so.
    leaves: RefCell<Option<Wait>>,
    places: RefCell<Vec<Weak<Place>>>,
    video: Weak<Pictures>,
    watching: Cell<Option<WindowSubscription>>,
}

/// The native view of a picture.
struct OpenedView {
    number: u64,
    view: WindowNativeView,
    /// The place whose layout gives the view its first size.
    by: Weak<Place>,
}

impl Picture {
    fn new(video: &Rc<Pictures>, window: WindowHandle) -> Rc<Self> {
        let picture = Rc::new(Self {
            showing: video.video.showing(),
            clock: video.clock.clone(),
            opened_view: RefCell::default(),
            is_ready: Cell::new(false),
            is_placed: Cell::new(false),
            is_window_seen: Cell::new(false),
            sight: Cell::new(Sight::Away),
            leaves: RefCell::default(),
            places: RefCell::default(),
            video: Rc::downgrade(video),
            watching: Cell::new(None),
            window,
        });
        let own = Rc::downgrade(&picture);
        let watched = picture.window.subscribe(move |state| {
            if let Some(picture) = own.upgrade() {
                picture.is_window_seen.set(state.is_seen());
                picture.follow_sight();
            }
        });
        if let Ok((state, watching)) = watched {
            picture.is_window_seen.set(state.is_seen());
            picture.watching.set(Some(watching));
        }
        picture
    }

    fn each(&self) -> Vec<Rc<Place>> {
        self.places
            .borrow()
            .iter()
            .filter_map(Weak::upgrade)
            .collect()
    }

    /// The place that has the picture of those on the screen: each draws it, and the frame shows it
    /// where it is painted last, which is the one that came last but for one that was put before
    /// others that were there.
    fn seen(&self) -> Option<Rc<Place>> {
        let places = self.each().into_iter();
        places.rev().find(|place| place.is_painted())
    }

    /// Another place may have the picture now, and the first size of a view may be another's to
    /// give.
    fn follow_places(self: &Rc<Self>) {
        self.follow_sight();
        if let Some(video) = self.video.upgrade() {
            self.follow(&video.video.state());
        }
    }

    /// What the places of the window say together: seen where one of them is.
    fn follow_sight(self: &Rc<Self>) {
        let sight = if self.seen().is_none() {
            Sight::Away
        } else if self.is_window_seen.get() {
            Sight::Seen
        } else {
            Sight::WindowHidden
        };
        if sight == Sight::Away
            && self.sight.get() == Sight::Seen
            && let Some(clock) = &self.clock
        {
            if self.leaves.borrow().is_none() {
                // The wait holds the picture: its last place may be gone, and another come.
                let own = Rc::clone(self);
                let leaves = clock.after(GRACE, move || own.set_sight(Sight::Away));
                drop(self.leaves.replace(Some(leaves)));
            }
            return;
        }
        self.set_sight(sight);
    }

    fn set_sight(&self, sight: Sight) {
        drop(self.leaves.take());
        if self.sight.replace(sight) != sight {
            self.showing.sight(sight);
        }
    }

    /// The video is as `state` says: another view may be the one to show it.
    fn follow(self: &Rc<Self>, state: &VideoState) {
        let wanted = self.showing.view();
        let number = wanted.as_ref().map(|(number, _)| *number);
        let had = self
            .opened_view
            .borrow()
            .as_ref()
            .map(|opened_view| opened_view.number);
        if number != had || self.waits_for_no_size() {
            self.opens(wanted);
        }
        self.tell(state);
    }

    /// The view there is waits for the size of a place that is gone, or is not on the screen while
    /// another one is.
    fn waits_for_no_size(&self) -> bool {
        if self.is_ready.get() {
            return false;
        }
        let by = match &*self.opened_view.borrow() {
            Some(opened_view) => opened_view.by.upgrade(),
            None => return false,
        };
        by.is_none_or(|by| !by.is_painted() && self.seen().is_some())
    }

    /// Opens the view of `wanted` in place of the one there is.
    fn opens(self: &Rc<Self>, wanted: Option<(u64, NativeViewSource)>) {
        self.is_ready.set(false);
        self.is_placed.set(false);
        drop(self.opened_view.take());
        let Some((number, source)) = wanted else {
            return;
        };
        let Some(by) = self.seen().or_else(|| self.each().pop()) else {
            return;
        };
        let own = Rc::downgrade(self);
        let opened = self
            .window
            .open_native_view(source, by.stands.clone(), move |event| {
                if let Some(picture) = own.upgrade() {
                    picture.hear(number, &event);
                }
            });
        match opened {
            Ok(view) => {
                let by = Rc::downgrade(&by);
                self.opened_view
                    .replace(Some(OpenedView { number, view, by }));
            }
            // No player is at fault, and the places go with their window.
            Err(SubmitError::Closed) => {}
            Err(error) => self.showing.went(number, &refusal(&error)),
        }
    }

    fn hear(self: &Rc<Self>, number: u64, event: &NativeViewEvent) {
        if self
            .opened_view
            .borrow()
            .as_ref()
            .is_none_or(|opened_view| opened_view.number != number)
        {
            return;
        }
        match event {
            NativeViewEvent::Ready => self.is_ready.set(true),
            NativeViewEvent::Placed => self.is_placed.set(true),
            NativeViewEvent::NotPlaced(_) => self.is_placed.set(false),
            NativeViewEvent::Gone(why) => {
                self.is_ready.set(false);
                self.is_placed.set(false);
                self.showing.went(number, why);
            }
            _ => return,
        }
        if let Some(video) = self.video.upgrade() {
            self.tell(&video.video.state());
        }
    }

    fn tell(&self, state: &VideoState) {
        let opened = self
            .opened_view
            .borrow()
            .as_ref()
            .map(|opened_view| opened_view.view.id());
        let ready = opened.filter(|_| self.is_ready.get());
        let seen = self.seen();
        let shown = |place: &Rc<Place>| {
            let has_it = seen.as_ref().is_some_and(|other| Rc::ptr_eq(other, place));
            VideoPlaceState {
                asked: opened,
                // Each draws it, so that one that comes has it from its first frame, and none is
                // without it as another goes.
                view: ready,
                is_placed: has_it && self.is_placed.get(),
                size: state.facts.size.ok(),
                is_heard: self.sight.get() == Sight::Seen
                    && state.playing == Playing::Running
                    && !state.is_muted,
            }
        };
        for place in self.each() {
            let shown = shown(&place);
            place.writer.write(|ctx| {
                // A widget off the tree shows nothing.
                let _ = place.shown.set_if_changed(ctx, shown);
            });
        }
    }

    /// A place is there no more.
    fn leaves(self: &Rc<Self>) {
        let is_there = |place: &Weak<Place>| place.strong_count() > 0;
        self.places.borrow_mut().retain(is_there);
        self.follow_places();
    }
}

fn refusal(error: &SubmitError) -> NativeViewError {
    match error.unsupported() {
        Some(unsupported) => NativeViewError::Unsupported(unsupported),
        None => NativeViewError::Platform(error.to_string()),
    }
}

/// What a place shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct VideoPlaceState {
    /// The view that is to have a picture: another one is made as a frame lays the place out.
    asked: Option<NativeViewId>,
    /// The view, once it has.
    pub(super) view: Option<NativeViewId>,
    /// The frame on the screen shows it, over the placeholder.
    pub(super) is_placed: bool,
    /// The size of the picture.
    pub(super) size: Option<Size<f64>>,
    /// It plays and is heard, so the screen stays lit.
    pub(super) is_heard: bool,
}

/// One widget that draws the picture.
pub(super) struct Place {
    picture: Rc<Picture>,
    stands: SubtreeAnchor,
    /// Some of it is in the window's picture.
    is_painted: Cell<bool>,

    shown: Signal<VideoPlaceState>,
    writer: WriterSource,
}

impl Place {
    /// Another place of `video` in `window`, which `stands` names and which tells `shown` what it
    /// shows.
    pub(super) fn new(
        video: &Rc<Pictures>,
        window: WindowHandle,
        stands: SubtreeAnchor,
        shown: Signal<VideoPlaceState>,
        writer: WriterSource,
    ) -> Rc<Self> {
        let picture = video.in_window(window);
        let place = Rc::new(Self {
            stands,
            is_painted: Cell::new(false),

            shown,
            writer,
            picture,
        });
        place
            .picture
            .places
            .borrow_mut()
            .push(Rc::downgrade(&place));
        place.picture.follow(&video.video.state());
        place
    }

    /// Whether some of the place is in the window's picture.
    pub(super) fn is_painted(&self) -> bool {
        self.is_painted.get()
    }

    /// How much of the place the window shows is something, or nothing.
    pub(super) fn painted(&self, is_painted: bool) {
        self.is_painted.set(is_painted);
        self.picture.follow_places();
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.picture.leaves();
    }
}
