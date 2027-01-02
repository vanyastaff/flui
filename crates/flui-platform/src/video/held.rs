//! A video the application holds: who sees it, whether an engine has it, and what is owed to either.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::fmt;
use std::rc::{Rc, Weak};
use std::time::Duration;

use flui_foundation::geometry::Size;
use flui_foundation::panic::{catch, discard_payload};
use flui_foundation::{ChangeNotifier, MonotonicClock, Subscription, SystemClock};

use web_time::Instant;

use super::course::Course;
use super::engine::{EngineVideo, PicturePlace, VideoEnd, VideoEngine};
use super::rules::{SeekTo, Speed, VideoRules, VideoSource, Volume};
use super::state::{VideoEngineState, VideoFailure, VideoState};
use crate::Unsupported;
use crate::capability::{Capability, CompletionSource};
use crate::held_engine::{EngineObject, OwedTurn};
use crate::native_view::{
    MountedNativeView, NativeViewError, NativeViewEvents, NativeViewMounting, NativeViewSource,
};

/// The capability of videos: `ctx.capability::<VideoCapability>()` hands out [`Videos`].
#[derive(Debug)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a capability marker has no values; it is only ever named"
)]
pub enum VideoCapability {}

impl Capability for VideoCapability {
    type Handle = Videos;
    const NAME: &'static str = "video";
}

/// The videos of an application.
///
/// Cheap to clone; clones share the engine.
#[derive(Clone)]
pub struct Videos {
    shared: Rc<Shelf>,
}

/// The engine, and the videos that keep a player of it though nobody sees them.
struct Shelf {
    engine: Box<dyn VideoEngine>,
    completions: CompletionSource,
    clock: Rc<dyn MonotonicClock>,
    keeps: usize,
    /// The one that was put here first is the next to give its player back.
    resting: RefCell<VecDeque<Weak<Core>>>,
}

impl Videos {
    /// How many videos that nobody sees keep their player, where nothing else was asked for
    /// ([`keeps`](Self::keeps)): what a swipe back or a list that turns shows again.
    pub const KEPT: usize = 4;

    /// A handle over `engine`, whose reports settle on the owner `completions` is of.
    #[must_use]
    pub fn new(engine: impl VideoEngine, completions: CompletionSource) -> Self {
        Self::with_clock(engine, completions, Rc::new(SystemClock))
    }

    /// [`new`](Self::new) whose videos count their time by `clock`.
    #[must_use]
    pub fn with_clock(
        engine: impl VideoEngine,
        completions: CompletionSource,
        clock: Rc<dyn MonotonicClock>,
    ) -> Self {
        Self {
            shared: Rc::new(Shelf {
                engine: Box::new(engine),
                completions,
                clock,
                keeps: Self::KEPT,
                resting: RefCell::default(),
            }),
        }
    }

    /// Has `count` videos that nobody sees keep their player, for a handle nobody has a clone or
    /// a video of yet; another one stays as it is.
    #[must_use]
    pub fn keeps(mut self, count: usize) -> Self {
        if let Some(shelf) = Rc::get_mut(&mut self.shared) {
            shelf.keeps = count;
        }
        self
    }

    /// The video of `source` under `rules`. Nothing is loaded, and no engine asked, before
    /// somebody sees it, or before it plays where its rules say that it plays unseen.
    #[must_use]
    pub fn open(&self, source: VideoSource, rules: VideoRules) -> HeldVideo {
        let now = self.shared.clock.now();
        HeldVideo(Rc::new(Core {
            shelf: Rc::clone(&self.shared),
            state: RefCell::new(State {
                source,
                course: Course::new(rules, now),
                engine: VideoEngineState::None,
                video: None,
                gone: Vec::new(),
                serial: 0,
                has_picture: false,
                losses: Losses::default(),
                showings: Vec::new(),
                last_showing: 0,
                shows: None,
                view: 0,
                placing: None,
                last_placing: 0,
                places: 0,
                has_changed: false,
            }),
            owed_turn: OwedTurn::default(),
            changes: ChangeNotifier::new(),
        }))
    }
}

impl fmt::Debug for Videos {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Videos")
            .field("keeps", &self.shared.keeps)
            .finish_non_exhaustive()
    }
}

/// A video the application holds. It ends with the last clone and the last window that shows it.
///
/// Owner-thread. It takes a command at any moment, also before an engine has it, and nothing is to
/// be awaited: what is asked for is kept, and an engine that comes begins by it. A command calls
/// the engine before it returns, so that a browser counts [`play`](Self::play) as the press it is
/// called in.
#[derive(Clone)]
pub struct HeldVideo(Rc<Core>);

impl HeldVideo {
    /// What the video is at this moment.
    #[must_use]
    pub fn state(&self) -> VideoState {
        let state = self.0.state.borrow();
        let refused = state.refused_by_all().map(VideoEngineState::Refused);
        VideoState {
            playing: state.course.playing(),
            position: state.course.position(),
            facts: state.course.facts(),
            engine: refused.unwrap_or_else(|| state.engine.clone()),
            failure: state.course.failure().cloned(),
            volume: state.course.volume(),
            is_muted: state.course.is_muted(),
            speed: state.course.speed(),
            places: state.places,
        }
    }

    /// Has it play: from the start where it is at its end, and once more what failed, was lost, or
    /// waits for a press ([`Hold::NeedsPress`](super::Hold::NeedsPress)).
    pub fn play(&self) {
        self.command(|state, now| {
            state.clear_losses();
            state.course.play(now);
        });
    }

    /// Has it stand still where it is.
    pub fn pause(&self) {
        self.command(|state, _| state.course.pause());
    }

    /// Has it go on from `to`, or stand there, as it does now. Its [position] is that place from
    /// now on. Of several asked for in a row, as a finger on a bar does, the player gets one at a
    /// time and always the last.
    ///
    /// [position]: VideoState::position
    pub fn seek(&self, to: Duration, how: SeekTo) {
        self.command(|state, now| state.course.seek(to, how, now));
    }

    /// Sets how loud it is.
    pub fn set_volume(&self, volume: Volume) {
        self.command(|state, _| state.course.set_volume(volume));
    }

    /// Silences it, or lets it be heard again as loud as it was.
    pub fn set_muted(&self, is_muted: bool) {
        self.command(|state, _| state.course.set_muted(is_muted));
    }

    /// Sets how fast it plays.
    pub fn set_speed(&self, speed: Speed) {
        self.command(|state, _| state.course.set_speed(speed));
    }

    /// Puts `source` in the place of the film, at its beginning. It plays if the last one did, how
    /// loud and how fast it is stays.
    pub fn load(&self, source: VideoSource) {
        self.command(|state, now| {
            state.source = source;
            state.clear_losses();
            let events = state.gives_its_engine_up(VideoEngineState::None, now);
            state.course.replace_film(now);
            events
        });
    }

    /// Asks the player where it is, for whoever shows the position: its clock may go another way
    /// than was told. To be called about once a second while the video runs; it does nothing else.
    pub fn look(&self) {
        let video = {
            let state = self.0.state.borrow();
            let runs = state.course.position().speed() > 0.0;
            runs.then(|| state.video.clone()).flatten()
        };
        if let Some(video) = video {
            self.0.contain(&video, EngineVideo::look);
        }
    }

    /// Calls `follow` with the video at the owner's next turn, and at each one after the video
    /// changed, until the subscription is dropped. It holds no video.
    ///
    /// A video that plays changes nothing by that: [`Position`](super::Position) says where it is
    /// at any moment.
    #[must_use = "nothing is followed once it is dropped"]
    pub fn follow(&self, follow: impl Fn(&Self) + 'static) -> Subscription {
        let core = Rc::downgrade(&self.0);
        let following = self.0.changes.listen(Rc::new(move || {
            if let Some(core) = core.upgrade() {
                follow(&Self(core));
            }
        }));
        self.0.changed();
        following
    }

    /// Begins to show the video in a window. Of the windows that are seen the last one that began
    /// has the picture.
    #[must_use]
    pub fn showing(&self) -> VideoShowing {
        let id = {
            let mut state = self.0.state.borrow_mut();
            state.last_showing += 1;
            let id = state.last_showing;
            state.showings.push(Showing {
                id,
                sight: Sight::Away,
                refused: None,
            });
            id
        };
        VideoShowing {
            core: Rc::clone(&self.0),
            id,
        }
    }

    /// Runs `change`. What it answers goes with nothing borrowed: a window's own function may be
    /// in it.
    fn command<R>(&self, change: impl FnOnce(&mut State, Instant) -> R) {
        let now = self.0.shelf.clock.now();
        let left = change(&mut self.0.state.borrow_mut(), now);
        drop(left);
        self.0.settle();
        self.0.changed();
    }
}

/// Two are equal where one is a clone of the other.
impl PartialEq for HeldVideo {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl fmt::Debug for HeldVideo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HeldVideo").finish_non_exhaustive()
    }
}

/// Whether the user sees a video in a window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "each one says what becomes of the player"
)]
pub enum Sight {
    /// It is on the screen.
    Seen,
    /// Its window is hidden, and it would be seen in it. It stands still and keeps its player, so
    /// that a window shown again loads nothing.
    WindowHidden,
    /// It is in no place of the window that is seen: a page back, a tab beside, scrolled off. It
    /// stands still, and gives its player back once enough others rest that were seen later.
    #[default]
    Away,
}

/// One window that shows a video, until it is dropped. A new one is [`Away`](Sight::Away).
#[derive(Debug)]
pub struct VideoShowing {
    core: Rc<Core>,
    id: u64,
}

impl VideoShowing {
    /// The user sees the video in this window from now on, or does not.
    pub fn sight(&self, sight: Sight) {
        {
            let mut state = self.core.state.borrow_mut();
            let Some(own) = state.showing(self.id) else {
                return;
            };
            own.sight = sight;
            state.another_may_see();
        }
        self.core.changed();
    }

    /// Where the picture is to be shown by this window: what makes the native view of it, and which
    /// view of the video's it is. A view is mounted once, so another number asks for another one.
    /// `None` while the picture is in another window, or no player is to have the video.
    #[must_use]
    pub fn view(&self) -> Option<(u64, NativeViewSource)> {
        let view = {
            let state = self.core.state.borrow();
            (state.shows == Some(self.id) && state.is_to_be_shown()).then_some(state.view)
        };
        view.map(|view| {
            let core = Rc::clone(&self.core);
            let source = NativeViewSource::new(move |mounting| core.mount(view, mounting));
            (view, source)
        })
    }

    /// The window has no such views, and why: it shows the video no more.
    fn refuse(&self, why: Unsupported) {
        {
            let mut state = self.core.state.borrow_mut();
            if let Some(own) = state.showing(self.id) {
                own.refused = Some(why);
            }
            state.another_may_see();
        }
        self.core.changed();
    }

    /// The window lost `view`, a number of [`view`](Self::view), or never made it.
    ///
    /// One that has no such views shows the video no more; where it is told as the video is
    /// [seen](Self::sight) there first, no player begins for nobody. For any other reason the
    /// video gets another player and another view.
    pub fn went(&self, view: u64, why: &NativeViewError) {
        let events = {
            let mut state = self.core.state.borrow_mut();
            if state.shows != Some(self.id) || state.view != view || !state.is_to_be_shown() {
                return;
            }
            let words = match why {
                NativeViewError::Unsupported(why) => {
                    drop(state);
                    return self.refuse(*why);
                }
                NativeViewError::Platform(words) => words.as_str(),
                NativeViewError::Panicked => "the window lost the view",
            };
            state.loses_its_engine(words, self.core.shelf.clock.now())
        };
        // The window's own word is the reason, so nobody is told of the view.
        drop(events);
        self.core.changed();
    }
}

impl Drop for VideoShowing {
    fn drop(&mut self) {
        {
            let mut state = self.core.state.borrow_mut();
            state.showings.retain(|showing| showing.id != self.id);
            state.another_may_see();
        }
        self.core.changed();
    }
}

/// A window that shows the video or waits to.
struct Showing {
    id: u64,
    sight: Sight,
    /// It shows no such picture, and why.
    refused: Option<Unsupported>,
}

/// The player an engine made.
type MadeVideo = EngineObject<dyn EngineVideo>;

/// The players a video lost in a row.
#[derive(Clone, Copy, Debug, Default)]
struct Losses {
    count: u8,
    last: Option<Instant>,
}

impl Losses {
    /// How often another one is made in the place of one that was lost.
    const MADE_AGAIN: u8 = 3;
    /// One that worked for so long was not lost in a row with the one before.
    const IN_A_ROW: Duration = Duration::from_secs(10);

    /// Counts one more. Answers whether another player is to be made.
    fn is_made_again(&mut self, now: Instant) -> bool {
        let is_in_a_row =
            (self.last).is_some_and(|last| now.saturating_duration_since(last) < Self::IN_A_ROW);
        self.count = if is_in_a_row { self.count + 1 } else { 1 };
        self.last = Some(now);
        self.count <= Self::MADE_AGAIN
    }
}

struct State {
    source: VideoSource,
    course: Course,
    engine: VideoEngineState,
    /// The player `engine` is of.
    video: Option<Rc<MadeVideo>>,
    /// Players that are to be dropped once nothing is borrowed.
    gone: Vec<Rc<MadeVideo>>,
    /// Which player the video has: what another one says is not heard.
    serial: u64,
    /// The player has something to show.
    has_picture: bool,
    losses: Losses,
    /// The windows that show the video, the one that began last at the end.
    showings: Vec<Showing>,
    last_showing: u64,
    /// The one of them that has the picture.
    shows: Option<u64>,
    /// The number of the native view that shows the picture: another one for each window and each
    /// player, so that the placeholder is there until that has something to show.
    view: u64,
    /// The view the picture is in.
    placing: Option<Placing>,
    last_placing: u64,
    places: u64,
    /// The listeners are to be told.
    has_changed: bool,
}

struct Placing {
    number: u64,
    place: PicturePlace,
    events: NativeViewEvents,
}

impl State {
    fn showing(&mut self, id: u64) -> Option<&mut Showing> {
        self.showings.iter_mut().find(|showing| showing.id == id)
    }

    /// The windows that can show the video, the one that began last first.
    fn able(&self) -> impl Iterator<Item = &Showing> {
        let last_first = self.showings.iter().rev();
        last_first.filter(|showing| showing.refused.is_none())
    }

    /// Why no window of those that are to show the video can.
    fn refused_by_all(&self) -> Option<Unsupported> {
        let last = self.showings.last();
        let last = last.filter(|_| self.able().next().is_none());
        last.and_then(|showing| showing.refused)
    }

    /// What a window told may have changed who has the picture and whether anybody sees it.
    fn another_may_see(&mut self) {
        let seen = self.able().find(|showing| showing.sight == Sight::Seen);
        let shows = seen
            // One that nobody sees stays where it is.
            .or_else(|| self.able().find(|showing| Some(showing.id) == self.shows))
            .or_else(|| self.able().next())
            .map(|showing| showing.id);
        let is_seen = seen.is_some();
        if shows != self.shows {
            self.shows = shows;
            self.move_to_another_view();
        }
        self.course.set_seen(is_seen);
    }

    fn move_to_another_view(&mut self) {
        self.view += 1;
        self.places += 1;
    }

    /// An engine is to have the video now.
    fn wants_an_engine(&self) -> bool {
        let is_seen = self.able().any(|showing| showing.sight == Sight::Seen);
        let may_have = matches!(
            self.engine,
            VideoEngineState::None | VideoEngineState::Rested
        );
        may_have && self.course.failure().is_none() && (is_seen || self.course.is_listened_to())
    }

    fn is_to_be_shown(&self) -> bool {
        self.engine == VideoEngineState::Live || self.wants_an_engine()
    }

    /// Nobody sees the video or is to in a window that is hidden, nor listens to it.
    fn is_at_rest(&self) -> bool {
        self.engine == VideoEngineState::Live
            && !self.course.is_listened_to()
            && self.able().all(|showing| showing.sight == Sight::Away)
    }

    fn clear_losses(&mut self) {
        self.losses = Losses::default();
        if matches!(self.engine, VideoEngineState::Lost(_)) {
            self.engine = VideoEngineState::None;
            self.move_to_another_view();
        }
    }

    /// The player is there no more. Answers who is to be told that its view went.
    fn gives_its_engine_up(
        &mut self,
        then: VideoEngineState,
        now: Instant,
    ) -> Option<NativeViewEvents> {
        if self.engine != VideoEngineState::Live {
            return None;
        }
        self.gone.extend(self.video.take());
        self.engine = then;
        self.has_picture = false;
        self.course.engine_goes(now);
        self.move_to_another_view();
        self.placing.take().map(|placing| placing.events)
    }

    fn loses_its_engine(&mut self, words: &str, now: Instant) -> Option<NativeViewEvents> {
        let then = if self.losses.is_made_again(now) {
            VideoEngineState::None
        } else {
            VideoEngineState::Lost(words.into())
        };
        self.gives_its_engine_up(then, now)
    }

    /// Whether what player `serial` says is of the video's own player.
    fn is_of(&self, serial: u64) -> bool {
        self.serial == serial && self.engine == VideoEngineState::Live
    }
}

impl Shelf {
    /// Puts the video on the shelf where it is at rest, as the last one, and takes it off where it
    /// is not. Answers those that are to give their player back.
    fn put(&self, core: &Rc<Core>, is_at_rest: bool) -> Vec<Rc<Core>> {
        let mut resting = self.resting.borrow_mut();
        resting.retain(|other| other.strong_count() > 0);
        let own = Rc::downgrade(core);
        let place = resting.iter().position(|other| other.ptr_eq(&own));
        match (place, is_at_rest) {
            (None, true) => resting.push_back(own),
            (Some(place), false) => drop(resting.remove(place)),
            (Some(_), true) | (None, false) => {}
        }
        let past = resting.len().saturating_sub(self.keeps);
        let past = resting.drain(..past);
        past.filter_map(|video| video.upgrade()).collect()
    }
}

/// A video, and what is owed to it at the owner's next turn.
pub(super) struct Core {
    shelf: Rc<Shelf>,
    state: RefCell<State>,
    owed_turn: OwedTurn,
    changes: ChangeNotifier,
}

impl fmt::Debug for Core {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Core").finish_non_exhaustive()
    }
}

impl Core {
    fn owe_a_turn(self: &Rc<Self>) {
        self.owed_turn
            .owe(&self.shelf.completions, self, Self::turn);
    }

    fn changed(self: &Rc<Self>) {
        self.state.borrow_mut().has_changed = true;
        self.owe_a_turn();
    }

    fn turn(self: &Rc<Self>) {
        self.owed_turn.begin_turn();
        self.settle();
        let has_changed = std::mem::take(&mut self.state.borrow_mut().has_changed);
        if has_changed {
            self.changes.notify_listeners();
        }
    }

    /// Makes the player that is to be there, tells it what it is to do, and gives back those that
    /// nobody needs.
    fn settle(self: &Rc<Self>) {
        let (gone, wants_an_engine) = {
            let mut state = self.state.borrow_mut();
            (std::mem::take(&mut state.gone), state.wants_an_engine())
        };
        // The one before goes first: two are never heard at once.
        drop(gone);
        if wants_an_engine {
            self.make();
        }
        let (owed, video, is_at_rest) = {
            let mut state = self.state.borrow_mut();
            let video = state.video.clone();
            let owed = video.as_ref().map(|_| state.course.take_owed());
            (owed.unwrap_or_default(), video, state.is_at_rest())
        };
        if let Some(video) = video {
            if let Some((seek, to, how)) = owed.seek {
                self.contain(&video, |video| video.seek(seek, to, how));
            }
            if let Some(order) = owed.order {
                self.contain(&video, |video| video.order(&order));
            }
        }
        for past in self.shelf.put(self, is_at_rest) {
            past.rests();
        }
    }

    /// Gives the player back: enough others rest that were seen later.
    fn rests(self: &Rc<Self>) {
        let events = {
            let mut state = self.state.borrow_mut();
            if !state.is_at_rest() {
                // It is seen again, and its own turn, which takes it off the shelf, is still owed.
                return;
            }
            let now = self.shelf.clock.now();
            state.gives_its_engine_up(VideoEngineState::Rested, now)
        };
        // Its window's view is out of sight, and hears of it by the next build.
        drop(events);
        self.changed();
    }

    /// Runs a call of a player's with nothing borrowed. One that panics is lost.
    fn contain(self: &Rc<Self>, made: &Rc<MadeVideo>, call: impl FnOnce(&dyn EngineVideo)) {
        if made.call(call).is_none() {
            // The video may have another player by the end of a call that ran a loop.
            self.lost(made.serial(), "the engine panicked");
        }
    }

    fn make(self: &Rc<Self>) {
        let now = self.shelf.clock.now();
        let (serial, source, order, from) = {
            let mut state = self.state.borrow_mut();
            state.serial += 1;
            state.engine = VideoEngineState::Live;
            state.has_changed = true;
            let (order, from) = state.course.engine_comes(now);
            (state.serial, state.source.clone(), order, from)
        };
        let end = VideoEnd::new(self, serial);
        match catch(|| self.shelf.engine.open(end, &source, &order, from)) {
            Ok(Ok(video)) => {
                let video = EngineObject::new(video, serial);
                let place = {
                    let mut state = self.state.borrow_mut();
                    // It may have been lost before it came.
                    if state.is_of(serial) {
                        state.video = Some(Rc::clone(&video));
                    } else {
                        state.gone.push(Rc::clone(&video));
                    }
                    let placing = state.placing.as_ref().filter(|_| state.is_of(serial));
                    placing.map(|placing| placing.place.clone())
                };
                if let Some(place) = place {
                    self.contain(&video, |video| video.place(Some(&place)));
                }
            }
            Ok(Err(why)) => {
                let events = {
                    let mut state = self.state.borrow_mut();
                    state.gives_its_engine_up(VideoEngineState::Refused(why), now)
                };
                if let Some(events) = events {
                    events.failed(why.into());
                }
            }
            Err(panic) => {
                discard_payload(panic.into_payload());
                self.lost(serial, "the engine panicked");
            }
        }
        self.owe_a_turn();
    }

    /// The native view `view` of the video was mounted.
    fn mount(
        self: &Rc<Self>,
        view: u64,
        mounting: NativeViewMounting,
    ) -> Result<Box<dyn MountedNativeView>, NativeViewError> {
        let place = PicturePlace::new(mounting.container, mounting.size, mounting.scale);
        let (number, video, before) = {
            let mut state = self.state.borrow_mut();
            if state.view != view || !state.is_to_be_shown() {
                let why = "the video is not to be shown here now".to_owned();
                return Err(NativeViewError::Platform(why));
            }
            state.last_placing += 1;
            let number = state.last_placing;
            let before = state.placing.replace(Placing {
                number,
                place: place.clone(),
                events: mounting.events.clone(),
            });
            (number, state.video.clone(), before)
        };
        drop(before);
        if let Some(video) = video {
            self.contain(&video, |video| video.place(Some(&place)));
            // The player may be gone by that.
            let is_ready = {
                let state = self.state.borrow();
                let is_there = |placing: &Placing| placing.number == number;
                state.has_picture && state.placing.as_ref().is_some_and(is_there)
            };
            if is_ready {
                mounting.events.ready();
            }
        }
        Ok(Box::new(PlacedPicture {
            core: Rc::clone(self),
            number,
        }))
    }

    /// The view `number` of the video is gone.
    fn vacate(self: &Rc<Self>, number: u64) {
        let (placing, video) = {
            let mut state = self.state.borrow_mut();
            // A window drops its view a frame after the picture went to another one.
            if (state.placing.as_ref()).is_none_or(|placing| placing.number != number) {
                return;
            }
            (state.placing.take(), state.video.clone())
        };
        drop(placing);
        if let Some(video) = video {
            self.contain(&video, |video| video.place(None));
        }
    }
}

/// What the engine reports.
impl Core {
    /// Takes a report of player `serial` of what its film does.
    pub(super) fn report(self: &Rc<Self>, serial: u64, report: impl FnOnce(&mut Course, Instant)) {
        let now = self.shelf.clock.now();
        {
            let mut state = self.state.borrow_mut();
            if !state.is_of(serial) {
                return;
            }
            report(&mut state.course, now);
        }
        self.changed();
    }

    pub(super) fn ready(self: &Rc<Self>, serial: u64) {
        let events = {
            let mut state = self.state.borrow_mut();
            if !state.is_of(serial) || state.has_picture {
                return;
            }
            state.has_picture = true;
            state.course.on_opened();
            state.placing.as_ref().map(|placing| placing.events.clone())
        };
        if let Some(events) = events {
            events.ready();
        }
        self.changed();
    }

    /// The film cannot be played: the player is of no more use.
    pub(super) fn failed(self: &Rc<Self>, serial: u64, failure: VideoFailure) {
        let words = NativeViewError::Platform(failure.to_string());
        self.ends(serial, &words, |state, now| {
            state.course.on_failed(failure);
            state.gives_its_engine_up(VideoEngineState::None, now)
        });
    }

    pub(super) fn lost(self: &Rc<Self>, serial: u64, words: &str) {
        let error = NativeViewError::Platform(words.to_owned());
        self.ends(serial, &error, |state, now| {
            state.loses_its_engine(words, now)
        });
    }

    fn ends(
        self: &Rc<Self>,
        serial: u64,
        error: &NativeViewError,
        end: impl FnOnce(&mut State, Instant) -> Option<NativeViewEvents>,
    ) {
        let now = self.shelf.clock.now();
        let events = {
            let mut state = self.state.borrow_mut();
            if !state.is_of(serial) {
                return;
            }
            end(&mut state, now)
        };
        if let Some(events) = events {
            events.failed(error.clone());
        }
        self.changed();
    }
}

/// The picture in one view of a window's.
struct PlacedPicture {
    core: Rc<Core>,
    number: u64,
}

impl MountedNativeView for PlacedPicture {
    fn resized(&mut self, size: Size<f64>, scale: f64) {
        let video = {
            let mut state = self.core.state.borrow_mut();
            let own = (state.placing.as_mut()).filter(|placing| placing.number == self.number);
            let Some(placing) = own else { return };
            (placing.place.size, placing.place.scale) = (size, scale);
            state.video.clone()
        };
        if let Some(video) = video {
            (self.core).contain(&video, |video| video.resized(size, scale));
        }
    }
}

impl Drop for PlacedPicture {
    fn drop(&mut self) {
        self.core.vacate(self.number);
    }
}
