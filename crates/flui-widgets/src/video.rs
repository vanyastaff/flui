//! [`Video`]: a film or a stream the application holds, which the system plays (ADR-0604).

mod picture;
mod progress;
mod view;

use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::Subscription;
use flui_foundation::geometry::Size;
use flui_platform::video::{
    HeldVideo, Length, Playing, Position, SeekTo, Speed, VideoCapability, VideoEngineState,
    VideoFailure, VideoRules, VideoSource, VideoState, Volume,
};
use flui_platform::{EngineValue, Unsupported};
use flui_view::WriterSource;
use flui_view::prelude::*;

use picture::Pictures;
pub use progress::{VideoProgress, VideoProgressState};
pub use view::{VideoView, VideoViewState};

/// A video the application holds. A [`VideoView`] shows it, and the video outlives the widget: one
/// that goes to a page of its own in full screen and back plays on, with no gap in its picture.
///
/// It is made in `create_state` and kept in the state. Its facts are signals of that state: they are
/// read in `build`, in the window the state is of, for as long as the state lives. Another state
/// reads the same video by [`shared_with`](Self::shared_with); a [`VideoView`] shows it in any
/// window as it is. A fact the player never tells is [`EngineValue::Never`]. Clones are the same
/// video.
///
/// ```
/// use flui_platform::http::HttpUrl;
/// use flui_platform::video::{VideoRules, VideoSource};
/// use flui_widgets::prelude::*;
/// use flui_widgets::{Video, VideoProgress, VideoView};
///
/// #[derive(Clone, StatefulView)]
/// struct Tour(HttpUrl);
///
/// struct TourState(Video);
///
/// impl StatefulView for Tour {
///     type State = TourState;
///
///     fn create_state(&self, ctx: &dyn LifecycleContext) -> TourState {
///         let source = VideoSource::address(self.0.clone());
///         TourState(Video::open(ctx, source, VideoRules::new()))
///     }
/// }
///
/// impl ViewState<Tour> for TourState {
///     fn build(&self, _: &Tour, ctx: &dyn BuildContext) -> impl IntoView {
///         let (film, waits) = (self.0.clone(), self.0.playing().get(ctx).waits_for_play());
///         let press = move |_: &mut EventContext<'_>| if waits { film.play() } else { film.pause() };
///         Column::new((
///             GestureDetector::new().on_tap(press).child(VideoView::new(&self.0)),
///             VideoProgress::new(&self.0),
///         ))
///     }
/// }
/// ```
///
/// # What was asked and what is
///
/// The commands may be called at any moment, and nothing is to be awaited. What a video was asked
/// for and what it does are two facts: [`playing`](Self::playing) says [`Playing::Held`] with the
/// reason where a video that is to play does not. It goes on by itself once nothing is in the way.
///
/// # What it costs
///
/// A video that plays builds nothing and asks for no frame: the system shows its pictures.
/// [`position`](Self::position) is not a number that is told anew many times a second, but a place,
/// a moment and a speed, from which the place of any moment follows. One that nobody sees stands
/// still, and gives its decoder back once enough others were seen after it
/// ([`Videos::keeps`](flui_platform::video::Videos::keeps)), so a list of videos needs no code of
/// the application to stay within memory.
#[derive(Clone)]
pub struct Video(Rc<Film>);

struct Film {
    /// Or why there is none, as where no player is registered.
    pictures: Result<Rc<Pictures>, Unsupported>,
    told: Facts,
    _following: Option<Subscription>,
}

/// What a video is, a signal for each fact.
#[derive(Clone, Copy)]
struct Facts {
    playing: Signal<Playing>,
    position: Signal<Position>,
    length: Signal<EngineValue<Length>>,
    size: Signal<EngineValue<Size<f64>>>,
    buffered: Signal<EngineValue<Duration>>,
    has_volume: Signal<EngineValue<bool>>,
    volume: Signal<Volume>,
    is_muted: Signal<bool>,
    speed: Signal<Speed>,
    engine: Signal<VideoEngineState>,
    failure: Signal<Option<VideoFailure>>,
}

impl Facts {
    fn new(ctx: &dyn LifecycleContext, state: VideoState) -> Self {
        Self {
            playing: ctx.signal(state.playing),
            position: ctx.signal(state.position),
            length: ctx.signal(state.facts.length),
            size: ctx.signal(state.facts.size),
            buffered: ctx.signal(state.facts.buffered),
            has_volume: ctx.signal(state.facts.has_volume),
            volume: ctx.signal(state.volume),
            is_muted: ctx.signal(state.is_muted),
            speed: ctx.signal(state.speed),
            engine: ctx.signal(state.engine),
            failure: ctx.signal(state.failure),
        }
    }

    /// The signals are those of `state`. One whose widget is off the tree takes nothing.
    fn follow(self, ctx: &EventContext<'_>, state: VideoState) {
        let _ = self.playing.set_if_changed(ctx, state.playing);
        let _ = self.position.set_if_changed(ctx, state.position);
        let _ = self.length.set_if_changed(ctx, state.facts.length);
        let _ = self.size.set_if_changed(ctx, state.facts.size);
        let _ = self.buffered.set_if_changed(ctx, state.facts.buffered);
        let _ = self.has_volume.set_if_changed(ctx, state.facts.has_volume);
        let _ = self.volume.set_if_changed(ctx, state.volume);
        let _ = self.is_muted.set_if_changed(ctx, state.is_muted);
        let _ = self.speed.set_if_changed(ctx, state.speed);
        let _ = self.engine.set_if_changed(ctx, state.engine);
        let _ = self.failure.set_if_changed(ctx, state.failure);
    }
}

impl Video {
    /// The video of `source` under `rules`, for the state that `ctx` creates. Nothing is loaded
    /// before somebody sees it, or before it plays where its rules say that it plays unseen.
    #[must_use]
    pub fn open(ctx: &dyn LifecycleContext, source: VideoSource, rules: VideoRules) -> Self {
        match ctx.capability::<VideoCapability>() {
            Ok(videos) => Self::held(ctx, Pictures::of(ctx, videos.open(source, rules))),
            Err(why) => Self::absent(ctx, why),
        }
    }

    fn held(ctx: &dyn LifecycleContext, pictures: Rc<Pictures>) -> Self {
        let held = pictures.video();
        let (writer, told): (WriterSource, _) =
            (ctx.writer_source(), Facts::new(ctx, held.state()));
        let following = held.follow(move |video| {
            writer.write(|ctx| told.follow(ctx, video.state()));
        });
        Self(Rc::new(Film {
            pictures: Ok(pictures),
            told,
            _following: Some(following),
        }))
    }

    fn absent(ctx: &dyn LifecycleContext, why: Unsupported) -> Self {
        Self(Rc::new(Film {
            pictures: Err(why),
            told: Facts::new(ctx, VideoState::refused(why)),
            _following: None,
        }))
    }

    /// The same video with facts of their own for the state that `ctx` creates: one in another
    /// window, or one that outlives the state the video was opened in.
    #[must_use]
    pub fn shared_with(&self, ctx: &dyn LifecycleContext) -> Self {
        match &self.0.pictures {
            Ok(pictures) => Self::held(ctx, Rc::clone(pictures)),
            Err(why) => Self::absent(ctx, *why),
        }
    }

    /// What it does, and why not where it was asked to play and does not.
    #[must_use]
    pub fn playing(&self) -> Signal<Playing> {
        self.0.told.playing
    }

    /// Where it is, at any moment ([`Position::at`]). It is told anew when the video takes another
    /// course, and not as it plays.
    #[must_use]
    pub fn position(&self) -> Signal<Position> {
        self.0.told.position
    }

    /// How long it is.
    #[must_use]
    pub fn length(&self) -> Signal<EngineValue<Length>> {
        self.0.told.length
    }

    /// The size of its picture as it is shown, in the pixels of the film.
    #[must_use]
    pub fn size(&self) -> Signal<EngineValue<Size<f64>>> {
        self.0.told.size
    }

    /// How far from its beginning what the player has of it goes without a gap, from where it is.
    #[must_use]
    pub fn buffered(&self) -> Signal<EngineValue<Duration>> {
        self.0.told.buffered
    }

    /// Whether [`set_volume`](Self::set_volume) does something: a browser on a phone may leave the
    /// volume to the keys of the phone.
    #[must_use]
    pub fn has_volume(&self) -> Signal<EngineValue<bool>> {
        self.0.told.has_volume
    }

    /// How loud it is to be.
    #[must_use]
    pub fn volume(&self) -> Signal<Volume> {
        self.0.told.volume
    }

    /// Whether it is silenced, whatever its volume.
    #[must_use]
    pub fn is_muted(&self) -> Signal<bool> {
        self.0.told.is_muted
    }

    /// How fast it is to play.
    #[must_use]
    pub fn speed(&self) -> Signal<Speed> {
        self.0.told.speed
    }

    /// Whether a player has the video, and why not.
    #[must_use]
    pub fn engine(&self) -> Signal<VideoEngineState> {
        self.0.told.engine
    }

    /// Why it does not play, where it cannot. [`play`](Self::play) tries once more.
    #[must_use]
    pub fn failure(&self) -> Signal<Option<VideoFailure>> {
        self.0.told.failure
    }

    fn command(&self, command: impl FnOnce(&HeldVideo)) {
        if let Ok(pictures) = &self.0.pictures {
            command(pictures.video());
        }
    }

    /// Has it play: from the start where it is at its end, and once more what failed or was lost.
    /// To be called as the user presses a button: a browser starts a film that is heard in no other
    /// call.
    pub fn play(&self) {
        self.command(HeldVideo::play);
    }

    /// Has it stand still where it is.
    pub fn pause(&self) {
        self.command(HeldVideo::pause);
    }

    /// Goes to `to`, and plays on there if it played. [`position`](Self::position) is that place
    /// from now on. It may be called for each move of a finger, with [`SeekTo::Near`]: the player
    /// is asked for the last of them each time it is free.
    pub fn seek(&self, to: Duration, how: SeekTo) {
        self.command(|video| video.seek(to, how));
    }

    /// Sets how loud it is.
    pub fn set_volume(&self, volume: Volume) {
        self.command(|video| video.set_volume(volume));
    }

    /// Silences it, or lets it be heard again as loud as it was.
    pub fn set_muted(&self, is_muted: bool) {
        self.command(|video| video.set_muted(is_muted));
    }

    /// Sets how fast it plays.
    pub fn set_speed(&self, speed: Speed) {
        self.command(|video| video.set_speed(speed));
    }

    /// Puts `source` in the place of the film, from its beginning. It plays if the last one did.
    pub fn load(&self, source: VideoSource) {
        self.command(|video| video.load(source));
    }
}

/// Two are equal where one is a clone of the other. The same video [shared](Video::shared_with)
/// with another state is not: its facts are other signals.
impl PartialEq for Video {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl fmt::Debug for Video {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Video").finish_non_exhaustive()
    }
}
