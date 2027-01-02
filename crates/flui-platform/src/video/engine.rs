//! What an engine of videos implements, and the end of a video it reports to.

use std::rc::{Rc, Weak};
use std::time::Duration;

use flui_foundation::geometry::Size;

use super::held::Core;
use super::rules::{AudioMixing, SeekTo, Speed, VideoSource, Volume};
use super::state::{VideoFacts, VideoFailure};
use crate::Unsupported;
use crate::native_view::NativeContainer;

/// The system's player, which a capability crate implements (ADR-0604 §5).
///
/// It is called on the owner thread, as the videos it opens are. It decides nothing: when a video
/// plays, what becomes of it out of sight and what a stop means is the contract's.
pub trait VideoEngine: 'static {
    /// Begins on `source` at `from`, as `order` says, and reports to `end`. It answers before
    /// anything of the film is there. A live stream begins at its edge where `from` is zero.
    ///
    /// # Errors
    /// Why there is no player here.
    fn open(
        &self,
        end: VideoEnd,
        source: &VideoSource,
        order: &VideoOrder,
        from: Duration,
    ) -> Result<Box<dyn EngineVideo>, Unsupported>;
}

/// A video an engine opened. Dropping it ends the video and gives back what it held of the film.
///
/// The methods take `&self` and may come at any moment after [`VideoEngine::open`]: what comes
/// before the film does is kept by the player or by the engine.
pub trait EngineVideo: 'static {
    /// Does as `order` says from now on: the whole of it, not what changed. An order to play that
    /// is there already is asked again, as a browser may have refused it.
    fn order(&self, order: &VideoOrder);

    /// Goes to `to` and answers [`VideoEnd::sought`]. The next one comes after that answer.
    fn seek(&self, seek: SeekId, to: Duration, how: SeekTo);

    /// Tells the clock now ([`VideoEnd::course`]).
    fn look(&self);

    /// Shows the picture in `place`, from the one it is in if it is in one, or in none.
    ///
    /// The picture fills the place to its edges, in whatever proportion that is: the widget gives
    /// it the film's own, and cuts what is not to be seen.
    fn place(&self, place: Option<&PicturePlace>);

    /// The place has another size, in logical pixels, and `scale` device pixels to each.
    fn resized(&self, _size: Size<f64>, _scale: f64) {}
}

/// Where a picture goes: a container of the window's.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct PicturePlace {
    /// The host's own parent for the picture.
    pub container: NativeContainer,
    /// Its size, in logical pixels.
    pub size: Size<f64>,
    /// Device pixels to a logical one.
    pub scale: f64,
}

impl PicturePlace {
    pub(super) const fn new(container: NativeContainer, size: Size<f64>, scale: f64) -> Self {
        Self {
            container,
            size,
            scale,
        }
    }
}

/// Which order of a video's it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OrderId(u64);

impl OrderId {
    pub(super) const fn next(self) -> Self {
        Self(self.0 + 1)
    }
}

/// Which seek of a video's it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SeekId(u64);

impl SeekId {
    pub(super) const fn next(self) -> Self {
        Self(self.0 + 1)
    }
}

/// What an engine is to do.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct VideoOrder {
    /// Its number, which the reports of what it did name.
    pub id: OrderId,
    /// It plays; it stands still without this.
    pub plays: bool,
    /// How loud.
    pub volume: Volume,
    /// Silent, whatever the volume.
    pub is_muted: bool,
    /// How fast.
    pub speed: Speed,
    /// It begins again at its end by itself, and tells its clock then ([`VideoEnd::course`]).
    pub goes_round: bool,
    /// What its sound does to that of other applications.
    pub mixing: AudioMixing,
}

/// What the clock of an engine says, read together with how long ago that was.
#[derive(Clone, Copy, Debug, PartialEq)]
#[expect(clippy::exhaustive_structs, reason = "an engine writes it whole")]
pub struct EngineClock {
    /// The place of the film.
    pub at: Duration,
    /// How long ago the clock was read: nothing where it is told in the same call.
    pub age: Duration,
    /// How many times its own time the film goes on: 0 while it stands.
    pub speed: f64,
}

impl EngineClock {
    /// The clock stands at `at` now.
    #[must_use]
    pub const fn stands(at: Duration) -> Self {
        Self::runs(at, 0.0)
    }

    /// The clock is at `at` now and goes on `speed` times as fast as the film's own time.
    #[must_use]
    pub const fn runs(at: Duration, speed: f64) -> Self {
        Self {
            at,
            age: Duration::ZERO,
            speed,
        }
    }

    pub(super) const fn standing(mut self) -> Self {
        self.speed = 0.0;
        self
    }
}

/// Why the clock of an engine stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "an engine writes it, and the contract has a rule for each"
)]
pub enum Stop {
    /// The order said so.
    Asked,
    /// What comes next has not come. It goes on by itself.
    Waiting,
    /// The film stands at its end, also where a seek brought it there as it stood still. Not while
    /// a seek is on its way: that one says where it goes.
    Ended,
    /// The system plays nothing before the user presses something.
    NotAllowed,
    /// A call or another application took the sound. [`VideoEnd::interruption_over`] follows, if
    /// the system says when.
    Interrupted,
    /// The application went out of sight, and the system stopped it with that. One that plays
    /// unseen is interrupted by it.
    Hidden,
    /// The user stopped it by something that is not of the application: a key for all players,
    /// headphones pulled out. It is what is left where nothing else is known.
    BySystem,
}

/// The end of a video that its engine holds, and reports to.
///
/// Owner-thread, cheap to clone. What is reported reaches the application at a turn of the owner,
/// never inside the engine's call. One whose video is gone, or has another engine by now, hears
/// nothing.
#[derive(Clone, Debug)]
pub struct VideoEnd {
    core: Weak<Core>,
    /// Which engine of the video it is.
    serial: u64,
}

impl VideoEnd {
    pub(super) fn new(core: &Rc<Core>, serial: u64) -> Self {
        Self {
            core: Rc::downgrade(core),
            serial,
        }
    }

    fn with(&self, call: impl FnOnce(&Rc<Core>, u64)) {
        if let Some(core) = self.core.upgrade() {
            call(&core, self.serial);
        }
    }

    /// There is a picture to show, or the sound of a film that has none.
    pub fn ready(&self) {
        self.with(Core::ready);
    }

    /// The film plays, by `order`, the last one there was.
    pub fn running(&self, order: OrderId, clock: EngineClock) {
        self.with(|core, serial| {
            core.report(serial, |course, now| course.on_running(order, clock, now));
        });
    }

    /// The film stands for `why`; `order` is the last one there was.
    pub fn stopped(&self, order: OrderId, why: Stop, clock: EngineClock) {
        self.with(|core, serial| {
            core.report(serial, |course, now| {
                course.on_stopped(order, why, clock, now);
            });
        });
    }

    /// The system gives the sound back. `goes_on` says whether the video is to go on by itself.
    pub fn interruption_over(&self, goes_on: bool) {
        self.with(|core, serial| {
            core.report(serial, |course, _| course.interruption_is_over(goes_on));
        });
    }

    /// The clock went another way than its course: a round, a jump, another speed. Told after
    /// [`EngineVideo::look`] too.
    pub fn course(&self, clock: EngineClock) {
        self.with(|core, serial| {
            core.report(serial, |course, now| course.sync_to_clock(clock, now));
        });
    }

    /// The seek is at an end, and the film where `clock` says, which may be elsewhere than asked.
    pub fn sought(&self, seek: SeekId, clock: EngineClock) {
        self.with(|core, serial| {
            core.report(serial, |course, now| {
                course.on_seek_finished(seek, clock, now);
            });
        });
    }

    /// What the film is, whole.
    pub fn facts(&self, facts: VideoFacts) {
        self.with(|core, serial| core.report(serial, |course, _| course.set_facts(facts)));
    }

    /// The film cannot be played, and will not by itself.
    pub fn failed(&self, failure: VideoFailure) {
        self.with(|core, serial| core.failed(serial, failure));
    }

    /// The player went by itself, not for the film's sake: the system's service ended, the
    /// graphics device was lost. Another one is made in its place.
    pub fn lost(&self, why: &str) {
        self.with(|core, serial| core.lost(serial, why));
    }
}
