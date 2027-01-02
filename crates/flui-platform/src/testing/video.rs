//! The double of the system's player of videos (ADR-0154 §10, ADR-0604 §5).

#[cfg(not(target_arch = "wasm32"))]
pub(super) mod conformance;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::MonotonicClock;
use flui_foundation::geometry::Size;
use web_time::Instant;

use crate::video::{
    EngineClock, EngineVideo, Length, OrderId, PicturePlace, SeekId, SeekTo, Stop, VideoEnd,
    VideoEngine, VideoFacts, VideoOrder, VideoSource,
};
use crate::{EngineValue, Unsupported};

/// What a [`ScriptedVideo`] was asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum VideoCall {
    /// [`EngineVideo::order`].
    Order(VideoOrder),
    /// [`EngineVideo::seek`].
    Seek(SeekId, Duration, SeekTo),
    /// [`EngineVideo::look`].
    Look,
    /// [`EngineVideo::place`] into a container of this size.
    Placed(Size<f64>),
    /// [`EngineVideo::place`] nowhere.
    Unplaced,
    /// [`EngineVideo::resized`].
    Resized(Size<f64>),
    /// The player was dropped.
    Dropped,
}

/// A system's player without a system. Every film it opens is [as long](Self::LENGTH) and [as
/// large](Self::SIZE), is there at once and does what it is told by the clock it is given; a test
/// does the rest by its [`ScriptedVideo`].
///
/// Cheap to clone; clones are one engine, so a test keeps one and hands another to the provider.
#[derive(Clone)]
pub struct ScriptedPlayer {
    shared: Rc<Shared>,
}

struct Shared {
    clock: Rc<dyn MonotonicClock>,
    /// The test tells what the films do.
    is_by_hand: Cell<bool>,
    refuses: Cell<Option<Unsupported>>,
    panics: Cell<bool>,
    videos: RefCell<Vec<ScriptedVideo>>,
}

impl ScriptedPlayer {
    /// How long each film is.
    pub const LENGTH: Duration = Duration::from_secs(10);
    /// How large the picture of each film is.
    pub const SIZE: Size<f64> = Size {
        width: 320.0,
        height: 180.0,
    };

    /// A player whose films run by `clock`.
    #[must_use]
    pub fn new(clock: Rc<dyn MonotonicClock>) -> Self {
        Self {
            shared: Rc::new(Shared {
                clock,
                is_by_hand: Cell::new(false),
                refuses: Cell::new(None),
                panics: Cell::new(false),
                videos: RefCell::default(),
            }),
        }
    }

    /// Its films do nothing by themselves: the test tells what they do by the video's
    /// [end](ScriptedVideo::end).
    #[must_use]
    pub fn by_hand(self) -> Self {
        self.shared.is_by_hand.set(true);
        self
    }

    /// It opens no film, for this reason.
    #[must_use]
    pub fn refusing(self, why: Unsupported) -> Self {
        self.shared.refuses.set(Some(why));
        self
    }

    /// The next call of a film of its panics, or the next film it opens.
    pub fn panic_next(&self) {
        self.shared.panics.set(true);
    }

    /// The films it opened, the first one first.
    #[must_use]
    pub fn videos(&self) -> Vec<ScriptedVideo> {
        self.shared.videos.borrow().clone()
    }

    /// The film it opened last.
    ///
    /// # Panics
    /// If it opened none.
    #[must_use]
    #[track_caller]
    pub fn video(&self) -> ScriptedVideo {
        let last = self.shared.videos.borrow().last().cloned();
        last.expect("the player was asked for a film")
    }
}

impl std::fmt::Debug for ScriptedPlayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptedPlayer").finish_non_exhaustive()
    }
}

impl VideoEngine for ScriptedPlayer {
    fn open(
        &self,
        end: VideoEnd,
        source: &VideoSource,
        order: &VideoOrder,
        from: Duration,
    ) -> Result<Box<dyn EngineVideo>, Unsupported> {
        assert!(!self.shared.panics.take(), "the player was told to panic");
        if let Some(why) = self.shared.refuses.get() {
            return Err(why);
        }
        let video = ScriptedVideo(Rc::new(Film {
            player: Rc::clone(&self.shared),
            end,
            source: source.clone(),
            from,
            order: Cell::new(*order),
            clock: Cell::new((EngineClock::stands(from), self.shared.clock.now())),
            calls: RefCell::default(),
            is_dropped: Cell::new(false),
        }));
        self.shared.videos.borrow_mut().push(video.clone());
        if !self.shared.is_by_hand.get() {
            let mut facts = VideoFacts::new();
            facts.length = EngineValue::Is(Length::Whole(Self::LENGTH));
            facts.size = EngineValue::Is(Self::SIZE);
            facts.buffered = EngineValue::Is(Self::LENGTH);
            facts.has_volume = EngineValue::Is(true);
            video.0.end.facts(facts);
            video.0.end.ready();
            video.0.apply_order(order);
        }
        Ok(Box::new(Player(video)))
    }
}

/// A film a [`ScriptedPlayer`] opened, as a test holds it.
#[derive(Clone)]
pub struct ScriptedVideo(Rc<Film>);

struct Film {
    player: Rc<Shared>,
    end: VideoEnd,
    source: VideoSource,
    from: Duration,
    order: Cell<VideoOrder>,
    /// What its clock said at that moment.
    clock: Cell<(EngineClock, Instant)>,
    calls: RefCell<Vec<VideoCall>>,
    is_dropped: Cell<bool>,
}

impl ScriptedVideo {
    /// What it reports to.
    #[must_use]
    pub fn end(&self) -> VideoEnd {
        self.0.end.clone()
    }

    /// Where the film is from.
    #[must_use]
    pub fn source(&self) -> &VideoSource {
        &self.0.source
    }

    /// The place it was to begin at.
    #[must_use]
    pub fn began_at(&self) -> Duration {
        self.0.from
    }

    /// The last order it was given.
    #[must_use]
    pub fn order(&self) -> VideoOrder {
        self.0.order.get()
    }

    /// Whether it was given back.
    #[must_use]
    pub fn is_dropped(&self) -> bool {
        self.0.is_dropped.get()
    }

    /// What it was asked for since this was called last.
    #[must_use]
    pub fn take_calls(&self) -> Vec<VideoCall> {
        self.0.calls.take()
    }

    /// The system lets the film come to where the clock is: one that is past its end tells so.
    pub fn reach_clock(&self) {
        self.0.finish_past_end();
    }

    /// The system stops the film for `why`, whatever it was told to do.
    pub fn stop(&self, why: Stop) {
        self.0.stop(why);
    }

    /// The system starts the film, as by a key of the keyboard.
    pub fn start(&self) {
        self.0.start();
    }

    /// The film's clock jumps to `at`, and nobody is told before it is [asked](EngineVideo::look).
    pub fn drift_to(&self, at: Duration) {
        let mut clock = self.0.reads();
        clock.at = at;
        self.0.clock.set((clock, self.0.player.clock.now()));
    }
}

impl std::fmt::Debug for ScriptedVideo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptedVideo")
            .field("source", &self.0.source)
            .field("order", &self.0.order.get())
            .finish_non_exhaustive()
    }
}

impl Film {
    fn is_by_hand(&self) -> bool {
        self.player.is_by_hand.get()
    }

    fn id(&self) -> OrderId {
        self.order.get().id
    }

    fn reads(&self) -> EngineClock {
        let (clock, then) = self.clock.get();
        let gone = self.player.clock.now().saturating_duration_since(then);
        EngineClock {
            at: clock.at + gone.mul_f64(clock.speed),
            age: Duration::ZERO,
            speed: clock.speed,
        }
    }

    fn set_clock(&self, at: Duration, speed: f64) -> EngineClock {
        let clock = EngineClock::runs(at.min(ScriptedPlayer::LENGTH), speed);
        self.clock.set((clock, self.player.clock.now()));
        clock
    }

    fn start(&self) {
        let clock = self.set_clock(self.reads().at, self.order.get().speed.get());
        self.end.running(self.id(), clock);
    }

    fn stop(&self, why: Stop) {
        let clock = self.set_clock(self.reads().at, 0.0);
        self.end.stopped(self.id(), why, clock);
    }

    fn apply_order(&self, order: &VideoOrder) {
        if order.plays {
            self.start();
        } else {
            self.stop(Stop::Asked);
        }
    }

    fn finish_past_end(&self) {
        let clock = self.reads();
        if clock.at < ScriptedPlayer::LENGTH || clock.speed <= 0.0 {
            return;
        }
        if self.order.get().goes_round {
            let past = clock.at.as_secs_f64() % ScriptedPlayer::LENGTH.as_secs_f64();
            let clock = self.set_clock(Duration::from_secs_f64(past), clock.speed);
            self.end.course(clock);
        } else {
            self.stop(Stop::Ended);
        }
    }
}

/// The film as the contract holds it.
struct Player(ScriptedVideo);

impl Player {
    fn called(&self, call: VideoCall) -> &Film {
        let film = &self.0.0;
        film.calls.borrow_mut().push(call);
        assert!(!film.player.panics.take(), "the film was told to panic");
        film
    }
}

impl EngineVideo for Player {
    fn order(&self, order: &VideoOrder) {
        let film = self.called(VideoCall::Order(*order));
        film.order.set(*order);
        if !film.is_by_hand() {
            film.apply_order(order);
        }
    }

    fn seek(&self, seek: SeekId, to: Duration, how: SeekTo) {
        let film = self.called(VideoCall::Seek(seek, to, how));
        if !film.is_by_hand() {
            let clock = film.set_clock(to, film.reads().speed);
            film.end.sought(seek, clock);
        }
    }

    fn look(&self) {
        let film = self.called(VideoCall::Look);
        if !film.is_by_hand() {
            film.finish_past_end();
            film.end.course(film.reads());
        }
    }

    fn place(&self, place: Option<&PicturePlace>) {
        self.called(place.map_or(VideoCall::Unplaced, |place| VideoCall::Placed(place.size)));
    }

    fn resized(&self, size: Size<f64>, _scale: f64) {
        self.called(VideoCall::Resized(size));
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let film = &self.0.0;
        film.is_dropped.set(true);
        film.calls.borrow_mut().push(VideoCall::Dropped);
    }
}
