//! What an application reads of a video.

use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::Size;
use web_time::Instant;

use super::rules::{Speed, Volume};
use crate::{EngineValue, Unsupported};

/// What a video does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Playing {
    /// It stands still because it was asked to, or was never asked to play.
    #[default]
    Paused,
    /// It plays.
    Running,
    /// It is to play and something is in the way.
    Held(Hold),
    /// It stands at its end. [`play`](super::HeldVideo::play) begins it again.
    Ended,
}

impl Playing {
    /// Whether the next step is the user's, by [`play`](super::HeldVideo::play): what a button that
    /// plays and pauses shows, and what a press of it does. One that is held by anything else goes
    /// on by itself, and the button pauses it.
    #[must_use]
    pub const fn waits_for_play(self) -> bool {
        match self {
            Self::Paused | Self::Ended => true,
            Self::Held(hold) => matches!(hold, Hold::NeedsPress | Hold::Interrupted),
            Self::Running => false,
        }
    }
}

/// Why a video that is to play does not. Where there are several the first of them in this order is
/// told, and the video goes on once none is left.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Hold {
    /// Nobody sees it, and its rules do not say that it plays then
    /// ([`VideoRules::plays_unseen`](super::VideoRules::plays_unseen)).
    Unseen,
    /// A call or another application took the sound, or the system stopped one that plays unseen
    /// as the application went out of sight. It goes on by itself where the system says so, and is
    /// paused where it says the other; [`play`](super::HeldVideo::play) lets it go too, and a
    /// window that shows it again.
    Interrupted,
    /// The system plays nothing before the user presses something, as a browser does with a film
    /// that is heard. [`play`](super::HeldVideo::play), called as the user presses a button, lets
    /// it go.
    NeedsPress,
    /// There is no picture yet.
    Opening,
    /// What comes next has not come.
    Buffering,
}

/// How long a video is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(clippy::exhaustive_enums, reason = "it has an end or it has none")]
pub enum Length {
    /// This long.
    Whole(Duration),
    /// It is being made as it is shown, and has no end.
    Live,
}

/// Where a video is: a place, the moment it was there and how fast it goes on from there.
///
/// It is told when the video takes another course (a start, a stop, a seek, another speed, a
/// stall) and not as it plays, so that nothing is built while it does. What shows a place asks
/// [`at`](Self::at) as it is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Position {
    /// The place it was at.
    from: Duration,
    /// The moment it was there.
    since: Instant,
    /// How many times its own time it goes on: 0 while it stands.
    speed: f64,
    /// Where it stops by itself.
    end: Option<Duration>,
}

impl Position {
    pub(super) const fn new(
        from: Duration,
        since: Instant,
        speed: f64,
        end: Option<Duration>,
    ) -> Self {
        Self {
            from,
            since,
            speed,
            end,
        }
    }

    /// Where the video is at the moment `now`: at its end once that is past. A moment before the
    /// place was told is taken for that one.
    #[must_use]
    pub fn at(&self, now: Instant) -> Duration {
        let gone = now.saturating_duration_since(self.since);
        // A video that ran for longer than a `Duration` holds is at its end too.
        let gone = Duration::try_from_secs_f64(gone.as_secs_f64() * self.speed);
        let place = self.from.saturating_add(gone.unwrap_or(Duration::MAX));
        self.end.map_or(place, |end| place.min(end))
    }

    /// How many times its own time it goes on: 0 while it stands.
    #[must_use]
    pub const fn speed(&self) -> f64 {
        self.speed
    }

    /// The moment the video comes to `place`; `None` where it does not on this course, being there
    /// or past it already, standing still, or ending before.
    #[must_use]
    pub fn reaches(&self, place: Duration) -> Option<Instant> {
        let is_past_the_end = self.end.is_some_and(|end| place > end);
        let way = place.checked_sub(self.from).filter(|way| !way.is_zero())?;
        if self.speed <= 0.0 || is_past_the_end {
            return None;
        }
        let way = way.as_secs_f64() / self.speed;
        (self.since).checked_add(Duration::try_from_secs_f64(way).ok()?)
    }

    /// The moment a text of whole seconds is another one, after `now`.
    #[must_use]
    pub fn next_second(&self, now: Instant) -> Option<Instant> {
        let second = self.at(now).as_secs().checked_add(1)?;
        self.reaches(Duration::from_secs(second))
    }

    pub(super) const fn ends_at(mut self, end: Option<Duration>) -> Self {
        self.end = end;
        self
    }
}

/// Whether an engine has the video.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum VideoEngineState {
    /// None yet: nobody has seen the video.
    #[default]
    None,
    /// One has it.
    Live,
    /// The video was out of sight for so long that its engine was given back, with what it held of
    /// the film. It gets another as it is seen again, at the place it was at.
    Rested,
    /// It went by itself, in its own words, and those made after it too. `play` asks for another.
    Lost(Rc<str>),
    /// There is none here.
    Refused(Unsupported),
}

/// Why a video does not play and will not by itself. [`play`](super::HeldVideo::play) tries once
/// more, and [`load`](super::HeldVideo::load) another source.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{kind}: {words}")]
#[non_exhaustive]
pub struct VideoFailure {
    /// What went wrong.
    pub kind: VideoFailureKind,
    /// The engine's own words, for a log.
    pub words: Rc<str>,
}

impl VideoFailure {
    /// A failure of `kind` in the words of an engine.
    #[must_use]
    pub fn new(kind: VideoFailureKind, words: impl Into<Rc<str>>) -> Self {
        Self {
            kind,
            words: words.into(),
        }
    }
}

/// What went wrong with a video.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum VideoFailureKind {
    /// Nothing is there: no such file, no such address on the server.
    #[error("there is no such video")]
    NotFound,
    /// The server did not answer, or the way to it is closed.
    #[error("the server was not reached")]
    NoNetwork,
    /// The server or the system does not give it to this application or this user.
    #[error("the video is not given to this user")]
    NotAllowed,
    /// No decoder here takes the format.
    #[error("this system has no decoder for the video")]
    NotPlayable,
    /// Something the engine alone has a word for.
    #[error("the engine failed")]
    Other,
}

/// What an engine tells of a film, whole each time.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct VideoFacts {
    /// How long it is.
    pub length: EngineValue<Length>,
    /// The size of its picture as it is to be shown, in the pixels of the film: turned as the film
    /// says, and as wide as its pixels are. Nothing for one that is a sound alone.
    pub size: EngineValue<Size<f64>>,
    /// How far from its beginning what the engine has of it goes without a gap, from where it is.
    pub buffered: EngineValue<Duration>,
    /// Whether the application sets its volume. A browser on a phone may leave that to the keys of
    /// the phone alone.
    pub has_volume: EngineValue<bool>,
}

impl VideoFacts {
    /// Nothing told yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

/// What a video is at a moment.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct VideoState {
    /// What it does.
    pub playing: Playing,
    /// Where it is.
    pub position: Position,
    /// What the engine told of the film. It stays as it was while no engine has the video.
    pub facts: VideoFacts,
    /// Whether an engine has it.
    pub engine: VideoEngineState,
    /// Why it does not play, where it cannot.
    pub failure: Option<VideoFailure>,
    /// How loud it is to be.
    pub volume: Volume,
    /// It is to be silent, whatever the volume.
    pub is_muted: bool,
    /// How fast it is to play.
    pub speed: Speed,
    /// Another number each time a widget may have to show it otherwise.
    pub places: u64,
}

impl VideoState {
    /// That of a video no engine can take, as where none is registered: it stands at its beginning.
    #[must_use]
    pub fn refused(why: Unsupported) -> Self {
        Self {
            playing: Playing::Paused,
            position: Position::new(Duration::ZERO, Instant::now(), 0.0, None),
            facts: VideoFacts::new(),
            engine: VideoEngineState::Refused(why),
            failure: None,
            volume: Volume::FULL,
            is_muted: false,
            speed: Speed::OWN,
            places: 0,
        }
    }
}
