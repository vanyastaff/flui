//! The life of a video the application holds (ADR-0604), over the scripted player: what a stop
//! means, who has a player and where the film is hold on every system, as the players report and
//! decide nothing.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use flui_foundation::geometry::Size;
use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::{ManualClock, MonotonicClock as _};
use flui_platform::http::HttpUrl;
use flui_platform::native_view::{
    MountedNativeView, NativeContainer, NativeViewError, NativeViewEvents, NativeViewMounting,
    NativeViewReport,
};
use flui_platform::testing::{ScriptedPlayer, ScriptedVideo, VideoCall};
use flui_platform::video::{
    AudioMixing, EngineClock, HeldVideo, Hold, Length, OrderId, Playing, SeekTo, Sight, Speed,
    Stop, VideoEngineState, VideoFacts, VideoFailure, VideoFailureKind, VideoRules, VideoShowing,
    VideoSource, Videos, Volume,
};
use flui_platform::{EngineValue, Unsupported, UnsupportedReason};

use crate::capability::Owner;

const fn secs(count: u64) -> Duration {
    Duration::from_secs(count)
}

const fn millis(count: u64) -> Duration {
    Duration::from_millis(count)
}

fn film(name: &str) -> VideoSource {
    let address = HttpUrl::try_new(&format!("https://flui.rs/{name}.mp4"));
    VideoSource::address(address.expect("a web address"))
}

/// An owner, a player and a clock they share.
struct Scene {
    owner: Owner,
    player: ScriptedPlayer,
    videos: Videos,
    clock: ManualClock,
}

impl Scene {
    fn over(change: impl FnOnce(ScriptedPlayer) -> ScriptedPlayer) -> Self {
        let (owner, clock) = (Owner::new(), ManualClock::default());
        let player = change(ScriptedPlayer::new(Rc::new(clock.clone())));
        let (completions, own) = (owner.source.clone(), Rc::new(clock.clone()));
        let videos = Videos::with_clock(player.clone(), completions, own);
        Self {
            owner,
            player,
            videos,
            clock,
        }
    }

    fn new() -> Self {
        Self::over(|player| player)
    }

    /// The same, whose application keeps `count` players out of sight.
    fn keeps(self, count: usize) -> Self {
        let (player, clock) = (self.player.clone(), Rc::new(self.clock.clone()));
        let videos = Videos::with_clock(player, self.owner.source.clone(), clock);
        Self {
            videos: videos.keeps(count),
            ..self
        }
    }

    fn open(&self, rules: VideoRules) -> HeldVideo {
        self.videos.open(film("tour"), rules)
    }

    /// Turns until nothing is owed: a report of one turn is told at the next.
    fn turns(&self) {
        for _ in 0..4 {
            self.owner.turn();
        }
    }

    /// Lets `time` go by.
    fn after(&self, time: Duration) {
        self.clock.advance(time);
        self.turns();
    }

    /// A video under `rules` in a window that is seen, with its player.
    fn shown(&self, rules: VideoRules) -> (HeldVideo, VideoShowing, ScriptedVideo) {
        let video = self.open(rules);
        let showing = self.seen(&video);
        let film = self.player.video();
        let _ = film.take_calls();
        (video, showing, film)
    }

    fn seen(&self, video: &HeldVideo) -> VideoShowing {
        let showing = video.showing();
        showing.sight(Sight::Seen);
        self.turns();
        showing
    }

    fn place(&self, video: &HeldVideo) -> Duration {
        video.state().position.at(self.clock.now())
    }
}

/// A native view of a video in some window.
struct View {
    number: u64,
    reports: Arc<CrossThreadMutex<Vec<NativeViewReport>>>,
    mounted: Box<dyn MountedNativeView>,
}

impl View {
    fn of(showing: &VideoShowing) -> Self {
        let (number, source) = showing.view().expect("it is this one's to show");
        let reports = Arc::new(CrossThreadMutex::new(Vec::new()));
        let told = Arc::clone(&reports);
        let events = NativeViewEvents::new(move |report| told.lock().push(report));
        let mounted = source.mount(NativeViewMounting::new(
            NativeContainer::new(()),
            Size::new(300.0, 200.0),
            2.0,
            events,
        ));
        Self {
            number,
            reports,
            mounted: mounted.expect("the video is mounted"),
        }
    }

    fn told(&self) -> Vec<NativeViewReport> {
        std::mem::take(&mut *self.reports.lock())
    }
}

/// The orders among `calls`: whether each lets the film play.
fn plays(calls: &[VideoCall]) -> Vec<bool> {
    let orders = calls.iter().filter_map(|call| match call {
        VideoCall::Order(order) => Some(order.plays),
        _ => None,
    });
    orders.collect()
}

fn not_here() -> Unsupported {
    Unsupported::new(UnsupportedReason::NotOnThisDevice)
}

/// A player costs a decoder, so none is there before somebody sees the video, whatever was asked.
#[test]
fn a_player_is_made_as_the_video_is_first_seen() {
    let scene = Scene::new();
    let video = scene.open(VideoRules::new());
    video.play();
    video.seek(secs(4), SeekTo::Exact);
    let showing = video.showing();
    scene.turns();
    assert!(scene.player.videos().is_empty());
    assert!(showing.view().is_none(), "there is nothing to show");
    assert_eq!(video.state().engine, VideoEngineState::None);
    assert_eq!(video.state().playing, Playing::Held(Hold::Unseen));

    showing.sight(Sight::Seen);
    scene.turns();
    let film = scene.player.video();
    assert_eq!(film.began_at(), secs(4));
    assert!(film.order().plays);
    let state = video.state();
    assert_eq!(state.playing, Playing::Running);
    assert_eq!(state.engine, VideoEngineState::Live);
    let length = Length::Whole(ScriptedPlayer::LENGTH);
    assert_eq!(state.facts.length, EngineValue::Is(length));
    assert_eq!(state.facts.size, EngineValue::Is(ScriptedPlayer::SIZE));
    assert_eq!(scene.player.videos().len(), 1);
}

/// A new video waits; one whose rules say so plays as it is seen.
#[test]
fn the_rules_say_whether_a_video_begins_by_itself() {
    let scene = Scene::new();
    let (video, _showing, _) = scene.shown(VideoRules::new());
    assert_eq!(video.state().playing, Playing::Paused);
    let rules = VideoRules::new().plays_at_once().muted();
    let (video, _showing, film) = scene.shown(rules);
    assert_eq!(video.state().playing, Playing::Running);
    assert!(film.order().is_muted && video.state().is_muted);
}

/// A browser counts a start as the user's press only inside the call of the press.
#[test]
fn a_command_reaches_the_player_in_its_own_call() {
    let scene = Scene::new();
    let (video, _showing, film) = scene.shown(VideoRules::new());
    video.play();
    assert_eq!(plays(&film.take_calls()), [true]);
    video.pause();
    assert_eq!(plays(&film.take_calls()), [false]);
    // What the player is told already is not told again, but for a start.
    video.pause();
    assert_eq!(film.take_calls(), []);
    video.play();
    let first = film.order().id;
    video.play();
    assert!(
        film.order().id > first,
        "a browser may have refused the first"
    );

    let listened = scene.open(VideoRules::new().plays_unseen());
    listened.play();
    assert_eq!(scene.player.videos().len(), 2, "made in the call as well");
}

/// How loud, how silent and how fast it is comes to the player whole, also to one made later.
#[test]
fn a_player_is_told_the_whole_of_what_was_asked() {
    let scene = Scene::new();
    let video = scene.open(VideoRules::new());
    let (volume, speed) = (Volume::try_new(0.25), Speed::try_new(1.5));
    let (volume, speed) = (volume.expect("a number"), speed.expect("a number"));
    video.set_volume(volume);
    video.set_speed(speed);
    let _showing = scene.seen(&video);
    let film = scene.player.video();
    let order = film.order();
    assert_eq!((order.volume, order.speed), (volume, speed));
    video.set_muted(true);
    assert!(film.order().is_muted);
    let state = video.state();
    assert_eq!((state.volume, state.speed), (volume, speed));
    assert!(state.is_muted);
}

/// Every cause of a stop, told of a video that was to play and did.
#[test]
fn each_stop_has_one_meaning() {
    // The stop, what the video does then, and what the player was told of it.
    let rows: [(Stop, Playing, &[bool]); 7] = [
        (Stop::Asked, Playing::Running, &[]),
        (Stop::Waiting, Playing::Held(Hold::Buffering), &[]),
        (Stop::Ended, Playing::Ended, &[false]),
        (Stop::NotAllowed, Playing::Held(Hold::NeedsPress), &[false]),
        (
            Stop::Interrupted,
            Playing::Held(Hold::Interrupted),
            &[false],
        ),
        (Stop::Hidden, Playing::Held(Hold::Unseen), &[false]),
        (Stop::BySystem, Playing::Paused, &[false]),
    ];
    for (why, playing, told) in rows {
        let scene = Scene::over(ScriptedPlayer::by_hand);
        let (video, _showing, film) = scene.shown(VideoRules::new());
        film.end().ready();
        video.play();
        film.start();
        scene.after(secs(2));
        assert_eq!(video.state().playing, Playing::Running, "{why:?}");
        let _ = film.take_calls();

        film.stop(why);
        scene.after(secs(1));
        assert_eq!(video.state().playing, playing, "{why:?}");
        assert_eq!(scene.place(&video), secs(2), "{why:?}: it stands");
        assert_eq!(plays(&film.take_calls()), told, "{why:?}");
    }
}

/// A stop the system tells late, of the time before the application's last word.
#[test]
fn a_stop_from_before_an_order_does_not_undo_it() {
    for why in [Stop::Ended, Stop::NotAllowed, Stop::BySystem, Stop::Hidden] {
        let scene = Scene::over(ScriptedPlayer::by_hand);
        let (video, _showing, film) = scene.shown(VideoRules::new());
        film.end().ready();
        video.play();
        let first = film.order().id;
        video.play();
        film.end().stopped(first, why, EngineClock::stands(secs(1)));
        scene.turns();
        assert_eq!(video.state().playing, Playing::Running, "{why:?}");
    }
}

/// A video that waits for the network goes on by itself, one that needs a press with a press.
#[test]
fn what_holds_a_video_lets_it_go() {
    let scene = Scene::over(ScriptedPlayer::by_hand);
    let (video, showing, film) = scene.shown(VideoRules::new());
    film.end().ready();
    video.play();
    film.stop(Stop::Waiting);
    scene.turns();
    assert_eq!(video.state().playing, Playing::Held(Hold::Buffering));
    film.start();
    scene.turns();
    assert_eq!(video.state().playing, Playing::Running);

    film.stop(Stop::NotAllowed);
    scene.turns();
    let _ = film.take_calls();
    video.set_volume(Volume::try_new(0.5).expect("a number"));
    showing.sight(Sight::Away);
    showing.sight(Sight::Seen);
    scene.turns();
    assert!(!plays(&film.take_calls()).contains(&true), "nobody pressed");
    video.play();
    assert!(film.order().plays);
    assert_eq!(video.state().playing, Playing::Running);

    for (goes_on, after) in [(true, Playing::Running), (false, Playing::Paused)] {
        film.stop(Stop::Interrupted);
        scene.turns();
        assert_eq!(video.state().playing, Playing::Held(Hold::Interrupted));
        film.end().interruption_over(goes_on);
        scene.turns();
        assert_eq!(video.state().playing, after);
        assert_eq!(film.order().plays, goes_on);
        // The end of one that is over says nothing.
        film.end().interruption_over(!goes_on);
        scene.turns();
        assert_eq!(video.state().playing, after);
    }

    // The system may never say that it is over.
    video.play();
    film.stop(Stop::Interrupted);
    showing.sight(Sight::Away);
    showing.sight(Sight::Seen);
    scene.turns();
    assert_eq!(video.state().playing, Playing::Running);
}

/// A film that is listened to with no widget at all: the system stops it as the browser's tab goes
/// to the back, and no window ever says that the video is seen again.
///
/// Red-check: hold it until it is seen.
/// ```diff
/// src/video/course.rs
/// -            Stop::Hidden if self.rules.does_play_unseen() => {
/// +            Stop::Hidden if false => {
/// ```
#[test]
fn a_video_the_system_hid_plays_at_a_press_though_nobody_sees_it() {
    let scene = Scene::over(ScriptedPlayer::by_hand);
    let video = scene.open(VideoRules::new().plays_unseen());
    video.play();
    let film = scene.player.video();
    film.end().ready();
    film.start();
    film.stop(Stop::Hidden);
    scene.turns();
    assert_eq!(video.state().playing, Playing::Held(Hold::Interrupted));
    assert!(!film.order().plays);
    video.play();
    assert!(film.order().plays);
    assert_eq!(video.state().playing, Playing::Running);
}

/// A call goes on whatever another window does with the video.
///
/// Red-check: end it at each word of a window.
/// ```diff
/// src/video/course.rs
/// -        if is_seen && !was_seen {
/// +        if is_seen {
/// ```
#[test]
fn another_window_does_not_end_an_interruption() {
    let scene = Scene::new();
    let (video, showing, film) = scene.shown(VideoRules::new().plays_at_once());
    film.stop(Stop::Interrupted);
    scene.turns();
    let other = scene.seen(&video);
    drop(other);
    scene.turns();
    assert_eq!(video.state().playing, Playing::Held(Hold::Interrupted));
    showing.sight(Sight::WindowHidden);
    showing.sight(Sight::Seen);
    scene.turns();
    assert_eq!(video.state().playing, Playing::Running);
}

/// A film without its sound has no reason to stop the user's music.
#[test]
fn a_silent_video_leaves_the_sound_of_others_alone() {
    let scene = Scene::new();
    let (video, _showing, film) = scene.shown(VideoRules::new().muted());
    assert_eq!(film.order().mixing, AudioMixing::Mixed);
    video.set_muted(false);
    assert_eq!(film.order().mixing, AudioMixing::Alone);
    video.set_muted(true);
    assert_eq!(film.order().mixing, AudioMixing::Mixed);
}

/// Of several holds the first in their order is told, and the video goes on when none is left.
#[test]
fn several_holds_are_kept_at_once() {
    let scene = Scene::over(ScriptedPlayer::by_hand);
    let video = scene.open(VideoRules::new().plays_at_once());
    let showing = scene.seen(&video);
    let film = scene.player.video();
    assert_eq!(video.state().playing, Playing::Held(Hold::Opening));
    film.end().ready();
    film.stop(Stop::Waiting);
    film.stop(Stop::Interrupted);
    showing.sight(Sight::WindowHidden);
    scene.turns();
    assert_eq!(video.state().playing, Playing::Held(Hold::Unseen));
    assert!(!film.order().plays);
    showing.sight(Sight::Seen);
    scene.turns();
    assert_eq!(video.state().playing, Playing::Held(Hold::Buffering));
    assert!(
        film.order().plays,
        "the player goes on by itself once it can"
    );
}

/// A key for all players starts and stops a video as the application's own button does.
#[test]
fn the_system_starts_and_stops_a_video() {
    let scene = Scene::new();
    let (video, showing, film) = scene.shown(VideoRules::new());
    film.start();
    scene.turns();
    assert_eq!(video.state().playing, Playing::Running);
    assert!(film.order().plays);
    film.stop(Stop::BySystem);
    scene.turns();
    assert_eq!(video.state().playing, Playing::Paused);

    // One that nobody sees is stopped again, and plays as it is seen.
    showing.sight(Sight::WindowHidden);
    scene.turns();
    film.start();
    scene.turns();
    assert_eq!(video.state().playing, Playing::Held(Hold::Unseen));
    assert!(!film.order().plays);
    assert!(video.state().position.speed() == 0.0, "it stands");
    showing.sight(Sight::Seen);
    scene.turns();
    assert_eq!(video.state().playing, Playing::Running);
}

/// The players differ in what a start at the end does, so it is asked for as a seek.
#[test]
fn a_start_at_the_end_is_one_from_the_beginning() {
    let scene = Scene::new();
    let (video, _showing, film) = scene.shown(VideoRules::new().plays_at_once());
    scene.after(secs(11));
    film.reach_clock();
    scene.turns();
    assert_eq!(video.state().playing, Playing::Ended);
    assert_eq!(scene.place(&video), ScriptedPlayer::LENGTH);
    let _ = film.take_calls();

    video.play();
    let calls = film.take_calls();
    let is_start =
        |call: &VideoCall| matches!(call, VideoCall::Seek(_, Duration::ZERO, SeekTo::Exact));
    assert!(is_start(&calls[0]), "{calls:?}");
    assert_eq!(plays(&calls[1..]), [true]);
    scene.after(secs(3));
    assert_eq!(video.state().playing, Playing::Running);
    assert_eq!(scene.place(&video), secs(3));
}

/// A place asked for at the end is stood at, and nothing plays by that alone.
#[test]
fn a_seek_from_the_end_does_not_start_a_video() {
    let scene = Scene::new();
    let (video, _showing, film) = scene.shown(VideoRules::new().plays_at_once());
    scene.after(secs(11));
    film.reach_clock();
    scene.turns();
    video.seek(secs(5), SeekTo::Exact);
    scene.turns();
    assert_eq!(video.state().playing, Playing::Paused);
    assert_eq!(scene.place(&video), secs(5));
}

/// A round of the player's own is another course; one that has none is sent back by us.
#[test]
fn a_video_goes_round() {
    let rules = VideoRules::new().plays_at_once().goes_round();
    let scene = Scene::new();
    let (video, _showing, film) = scene.shown(rules);
    scene.after(secs(12));
    film.reach_clock();
    scene.turns();
    assert_eq!(video.state().playing, Playing::Running);
    assert_eq!(scene.place(&video), secs(2));

    film.stop(Stop::Ended);
    scene.turns();
    scene.after(secs(1));
    assert_eq!(video.state().playing, Playing::Running);
    assert_eq!(scene.place(&video), secs(1));
}

/// One that stands still is left where a finger put it, though its rules have it go round.
///
/// Red-check: send it back whenever it is at its end.
/// ```diff
/// src/video/course.rs
/// -            Stop::Ended if self.rules.does_go_round() && self.wish.plays => {
/// +            Stop::Ended if self.rules.does_go_round() => {
/// ```
#[test]
fn a_paused_video_that_goes_round_stands_at_its_end() {
    let scene = Scene::new();
    let (video, _showing, film) = scene.shown(VideoRules::new().goes_round());
    video.seek(ScriptedPlayer::LENGTH, SeekTo::Exact);
    film.stop(Stop::Ended);
    scene.turns();
    assert_eq!(scene.place(&video), ScriptedPlayer::LENGTH);
    assert_eq!(video.state().playing, Playing::Ended);
}

/// A finger on a bar asks sixty times a second, and a player that gets each of them shows none.
#[test]
fn one_seek_is_on_its_way_and_the_newest_waits() {
    let scene = Scene::over(ScriptedPlayer::by_hand);
    let (video, _showing, film) = scene.shown(VideoRules::new().plays_at_once());
    film.end().ready();
    film.start();
    scene.after(secs(1));
    let _ = film.take_calls();
    for second in 2..=5 {
        video.seek(secs(second), SeekTo::Near);
    }
    let calls = film.take_calls();
    let [VideoCall::Seek(first, to, SeekTo::Near)] = calls[..] else {
        panic!("{calls:?}");
    };
    assert_eq!(to, secs(2));
    // The handle stays under the finger, and what the clock says of the old place is not told.
    film.end().course(EngineClock::runs(secs(1), 1.0));
    scene.after(secs(1));
    assert_eq!(scene.place(&video), secs(5));

    film.end().sought(first, EngineClock::runs(secs(2), 1.0));
    scene.turns();
    let calls = film.take_calls();
    let [VideoCall::Seek(last, to, _)] = calls[..] else {
        panic!("{calls:?}");
    };
    assert_eq!(to, secs(5));
    // An answer to the first once more is of no seek there is.
    film.end().sought(first, EngineClock::runs(secs(2), 1.0));
    scene.turns();
    assert_eq!(scene.place(&video), secs(5));
    film.end()
        .sought(last, EngineClock::runs(millis(4900), 1.0));
    scene.after(secs(1));
    assert_eq!(scene.place(&video), millis(5900));
}

/// A finger that goes to the edge of a bar and back: the player stands at the end by the time the
/// second place is asked for, and is to be told to play again.
///
/// Red-check: take the end for nothing.
/// ```diff
/// src/video/course.rs
/// -                self.update_order(true);
/// -                return;
///              }
///              Stop::Ended if self.rules.does_go_round() && self.wish.plays => {
/// ```
#[test]
fn a_finger_that_comes_back_from_the_end_does_not_stop_the_film() {
    let scene = Scene::over(ScriptedPlayer::by_hand);
    let (video, _showing, film) = scene.shown(VideoRules::new().plays_at_once());
    film.end().ready();
    film.start();
    let mut facts = VideoFacts::new();
    facts.length = EngineValue::Is(Length::Whole(ScriptedPlayer::LENGTH));
    film.end().facts(facts);
    scene.turns();
    let _ = film.take_calls();
    video.seek(secs(10), SeekTo::Near);
    video.seek(secs(4), SeekTo::Exact);
    let [VideoCall::Seek(first, ..)] = film.take_calls()[..] else {
        panic!("one at a time");
    };
    let end = EngineClock::stands(ScriptedPlayer::LENGTH);
    film.end().sought(first, end);
    film.end().stopped(film.order().id, Stop::Ended, end);
    scene.turns();
    let calls = film.take_calls();
    assert!(matches!(calls[0], VideoCall::Seek(..)), "{calls:?}");
    assert_eq!(plays(&calls), [true], "it stands, and goes on by a word");
    assert_eq!(video.state().playing, Playing::Running);
}

/// The place of a stream may be gone by the time it is seen again.
///
/// Red-check: begin where it stood.
/// ```diff
/// src/video/course.rs
/// -            None if is_live => Duration::ZERO,
/// ```
#[test]
fn a_live_video_joins_its_edge_again() {
    let scene = Scene::over(ScriptedPlayer::by_hand);
    let (video, _showing, film) = scene.shown(VideoRules::new().plays_at_once());
    film.end().ready();
    let mut facts = VideoFacts::new();
    facts.length = EngineValue::Is(Length::Live);
    film.end().facts(facts);
    film.start();
    scene.after(secs(40));
    assert_eq!(scene.place(&video), secs(40));
    film.end().lost("the device went");
    scene.turns();
    assert_eq!(scene.player.video().began_at(), Duration::ZERO);
    // A place the user asked for is another matter.
    video.seek(secs(20), SeekTo::Exact);
    scene.player.video().end().lost("the device went");
    scene.turns();
    assert_eq!(scene.player.video().began_at(), secs(20));
    // Also for the next one, where that did not come so far as to a picture.
    scene.player.video().end().lost("the device went");
    scene.turns();
    assert_eq!(scene.player.video().began_at(), secs(20));
}

/// A player that is asked something as it seeks may say that it waits, and never take it back.
///
/// Red-check: wait for its word.
/// ```diff
/// src/video/course.rs
/// -        if clock.speed > 0.0 {
/// +        if false {
/// ```
#[test]
fn a_clock_that_runs_says_that_nothing_is_missing() {
    let scene = Scene::over(ScriptedPlayer::by_hand);
    let (video, _showing, film) = scene.shown(VideoRules::new().plays_at_once());
    film.end().ready();
    film.start();
    video.seek(secs(5), SeekTo::Exact);
    let calls = film.take_calls();
    let Some(VideoCall::Seek(seek, ..)) = calls.last() else {
        panic!("{calls:?}");
    };
    film.stop(Stop::Waiting);
    scene.turns();
    assert_eq!(video.state().playing, Playing::Held(Hold::Buffering));
    film.end().sought(*seek, EngineClock::runs(secs(5), 1.0));
    scene.turns();
    assert_eq!(video.state().playing, Playing::Running);
}

/// What a button of the application's shows and does.
#[test]
fn a_button_plays_what_does_not_go_on_by_itself() {
    let rows = [
        (Playing::Paused, true),
        (Playing::Ended, true),
        (Playing::Held(Hold::NeedsPress), true),
        (Playing::Held(Hold::Interrupted), true),
        (Playing::Held(Hold::Unseen), false),
        (Playing::Held(Hold::Opening), false),
        (Playing::Held(Hold::Buffering), false),
        (Playing::Running, false),
    ];
    for (playing, waits) in rows {
        assert_eq!(playing.waits_for_play(), waits, "{playing:?}");
    }
}

/// The place is computed between two reports, and a report is told only where it is another course.
#[test]
fn the_position_is_told_when_the_course_changes() {
    let scene = Scene::new();
    let (video, _showing, film) = scene.shown(VideoRules::new().plays_at_once());
    let first = video.state().position;
    for second in 1..=4 {
        scene.after(secs(1));
        film.drift_to(secs(second) + millis(30));
        video.look();
        scene.turns();
        assert_eq!(video.state().position, first, "{second}");
    }
    film.drift_to(millis(4050));
    video.look();
    scene.turns();
    assert_ne!(video.state().position, first);
    assert_eq!(scene.place(&video), millis(4050));

    video.set_speed(Speed::try_new(2.0).expect("a number"));
    scene.after(secs(1));
    assert_eq!(video.state().position.speed(), 2.0);
    assert_eq!(scene.place(&video), millis(6050));
    // A film that stands has no other course to be asked for.
    video.pause();
    scene.turns();
    let _ = film.take_calls();
    video.look();
    assert_eq!(film.take_calls(), []);
}

/// A report that comes late says how long ago the clock was read.
#[test]
fn a_late_turn_is_not_in_the_position() {
    let scene = Scene::over(ScriptedPlayer::by_hand);
    let (video, _showing, film) = scene.shown(VideoRules::new().plays_at_once());
    film.end().ready();
    scene.clock.advance(secs(1));
    let mut clock = EngineClock::runs(Duration::ZERO, 1.0);
    clock.age = millis(300);
    film.end().running(film.order().id, clock);
    scene.turns();
    assert_eq!(scene.place(&video), millis(300));
}

/// What a bar and a text of seconds wait for.
#[test]
fn a_position_says_when_it_comes_to_a_place() {
    let scene = Scene::new();
    let (video, _showing, _) = scene.shown(VideoRules::new().plays_at_once());
    video.set_speed(Speed::try_new(2.0).expect("a number"));
    video.seek(millis(1500), SeekTo::Exact);
    scene.turns();
    let (now, position) = (scene.clock.now(), video.state().position);
    assert_eq!(position.next_second(now), Some(now + millis(250)));
    assert_eq!(position.reaches(millis(2500)), Some(now + millis(500)));
    assert_eq!(position.reaches(secs(1)), None, "it is past that");
    assert_eq!(position.reaches(secs(11)), None, "the film ends before");
    assert_eq!(position.at(now + secs(60)), ScriptedPlayer::LENGTH);
    video.pause();
    scene.turns();
    assert_eq!(video.state().position.next_second(now), None);
}

/// Out of sight, four players are kept, and the video that rests longest gives its own back.
#[test]
fn a_video_out_of_sight_gives_its_player_back() {
    let scene = Scene::new();
    let films: Vec<_> = (0..6)
        .map(|_| scene.shown(VideoRules::new().plays_at_once()))
        .collect();
    let listened = scene.shown(VideoRules::new().plays_at_once().plays_unseen());
    scene.after(secs(3));
    for (_, showing, _) in films.iter().chain([&listened]) {
        showing.sight(Sight::Away);
        scene.turns();
    }
    let is_dropped =
        || -> Vec<bool> { films.iter().map(|(_, _, film)| film.is_dropped()).collect() };
    assert_eq!(is_dropped(), [true, true, false, false, false, false]);
    assert_eq!(listened.0.state().playing, Playing::Running);
    let (video, showing, _) = &films[0];
    let state = video.state();
    assert_eq!(state.engine, VideoEngineState::Rested);
    assert_eq!(state.playing, Playing::Held(Hold::Unseen));
    assert_eq!(
        state.facts.size,
        EngineValue::Is(ScriptedPlayer::SIZE),
        "a list keeps its height"
    );
    assert!(showing.view().is_none());

    // One that is seen again leaves its place to another.
    films[2].1.sight(Sight::Seen);
    scene.turns();
    showing.sight(Sight::Seen);
    scene.turns();
    assert_eq!(scene.player.video().began_at(), secs(3));
    assert_eq!(video.state().playing, Playing::Running);
    films[2].1.sight(Sight::Away);
    scene.turns();
    assert_eq!(is_dropped(), [true, true, false, false, false, false]);
    showing.sight(Sight::Away);
    scene.turns();
    assert_eq!(is_dropped(), [true, true, false, true, false, false]);

    // Once it is paused, nobody listens to it.
    listened.0.pause();
    scene.turns();
    assert!(films[4].2.is_dropped());
}

/// The turn of the last one comes before that of the one whose player it would take.
///
/// Red-check: take it from whoever is on the shelf.
/// ```diff
/// src/video/held.rs
/// -            if !state.is_at_rest() {
/// +            if false {
/// ```
#[test]
fn a_video_seen_in_the_same_turn_keeps_its_player() {
    let scene = Scene::new();
    let films: Vec<_> = (0..5).map(|_| scene.shown(VideoRules::new())).collect();
    for (_, showing, _) in &films[..4] {
        showing.sight(Sight::Away);
        scene.turns();
    }
    films[4].1.sight(Sight::Away);
    films[0].1.sight(Sight::Seen);
    scene.turns();
    let dropped = films.iter().map(|(_, _, film)| film.is_dropped());
    assert_eq!(dropped.collect::<Vec<_>>(), [false; 5]);
}

/// An application says how many players it keeps.
#[test]
fn an_application_keeps_as_many_as_it_says() {
    let scene = Scene::new().keeps(0);
    let (_video, showing, film) = scene.shown(VideoRules::new());
    showing.sight(Sight::Away);
    scene.turns();
    assert!(film.is_dropped());
}

/// A window hidden and shown again loads nothing.
#[test]
fn the_videos_of_a_hidden_window_keep_their_players() {
    let scene = Scene::new();
    let films: Vec<_> = (0..10)
        .map(|_| scene.shown(VideoRules::new().plays_at_once()))
        .collect();
    for (_, showing, _) in &films {
        showing.sight(Sight::WindowHidden);
    }
    scene.turns();
    for (video, showing, film) in &films {
        assert!(!film.is_dropped() && !film.order().plays);
        assert_eq!(video.state().playing, Playing::Held(Hold::Unseen));
        showing.sight(Sight::Seen);
        scene.turns();
        assert_eq!(video.state().playing, Playing::Running);
    }
    assert_eq!(scene.player.videos().len(), 10);
}

/// The player is told where the picture is, and the window once there is one.
#[test]
fn a_window_is_told_once_there_is_a_picture() {
    let scene = Scene::over(ScriptedPlayer::by_hand);
    let (video, showing, film) = scene.shown(VideoRules::new());
    let mut view = View::of(&showing);
    let size = Size::new(300.0, 200.0);
    assert_eq!(film.take_calls(), [VideoCall::Placed(size)]);
    assert!(view.told().is_empty(), "the placeholder stays");
    film.end().ready();
    film.end().ready();
    assert_eq!(view.told(), [NativeViewReport::Ready]);
    let wide = Size::new(600.0, 200.0);
    view.mounted.resized(wide, 1.0);
    assert_eq!(film.take_calls(), [VideoCall::Resized(wide)]);

    // Another window, where the picture is there already.
    let other = scene.seen(&video);
    assert!(showing.view().is_none(), "the other one has it");
    let there = View::of(&other);
    assert_ne!(there.number, view.number);
    assert_eq!(there.told(), [NativeViewReport::Ready]);
    assert_eq!(film.take_calls(), [VideoCall::Placed(size)]);
    // The first window hears of it a frame later, which takes nothing from the second.
    drop(view);
    assert_eq!(film.take_calls(), []);
    drop(there);
    assert_eq!(film.take_calls(), [VideoCall::Unplaced]);
}

thread_local! {
    /// What an [`Asks`] asks.
    static ASKED: RefCell<Option<HeldVideo>> = const { RefCell::new(None) };
}

/// Asks the video where it is as it goes.
struct Asks;

impl Drop for Asks {
    fn drop(&mut self) {
        ASKED.with_borrow(|video| video.as_ref().map(HeldVideo::state));
    }
}

/// What the window's own functions hold may go with a player, and may ask the video something.
///
/// Red-check: let it go where the video is borrowed.
/// ```diff
/// src/video/held.rs
///              state.course.replace_film(now);
/// -            events
/// +            drop(events);
/// ```
#[test]
fn what_a_window_gave_goes_with_nothing_borrowed() {
    type End = fn(&Scene, &HeldVideo, &VideoShowing);
    let ends: [End; 4] = [
        |_, video, _| video.load(film("next")),
        |_, _, showing| {
            let (view, _) = showing.view().expect("it is shown");
            showing.went(view, &NativeViewError::Panicked);
        },
        |scene, _, showing| {
            showing.sight(Sight::Away);
            scene.turns();
        },
        |_, _, showing| drop(View::of(showing)),
    ];
    for end in ends {
        let scene = Scene::new().keeps(0);
        let (video, showing, _) = scene.shown(VideoRules::new());
        let (_, source) = showing.view().expect("it is shown");
        let held = Asks;
        let events = NativeViewEvents::new(move |_| {
            let _ = &held;
        });
        let mounted = source.mount(NativeViewMounting::new(
            NativeContainer::new(()),
            Size::new(300.0, 200.0),
            2.0,
            events,
        ));
        ASKED.set(Some(video.clone()));
        end(&scene, &video, &showing);
        ASKED.set(None);
        drop(mounted);
    }
}

/// A view that comes as its player is lost hears of that alone.
///
/// Red-check: go by what was so before the player was told of the place.
/// ```diff
/// src/video/held.rs
/// -            if is_ready {
/// +            if true || is_ready {
/// ```
#[test]
fn a_view_whose_player_panics_has_no_picture() {
    let scene = Scene::new();
    let (_video, showing, _) = scene.shown(VideoRules::new());
    scene.player.panic_next();
    let view = View::of(&showing);
    assert!(matches!(view.told()[..], [NativeViewReport::Failed(_)]));
}

/// Of two windows the one that is seen has the picture; where none is, it stays.
#[test]
fn the_picture_is_in_the_window_that_is_seen() {
    let scene = Scene::new();
    let video = scene.open(VideoRules::new());
    let (first, second) = (scene.seen(&video), scene.seen(&video));
    let has = || (first.view().is_some(), second.view().is_some());
    assert_eq!(has(), (false, true));
    second.sight(Sight::WindowHidden);
    assert_eq!(has(), (true, false));
    first.sight(Sight::WindowHidden);
    assert_eq!(has(), (true, false));
    second.sight(Sight::Seen);
    assert_eq!(has(), (false, true));
    drop(second);
    assert!(first.view().is_some());
    scene.turns();
    assert_eq!(scene.player.videos().len(), 1);
}

/// A player lost with its graphics device is made again where it was, but not for ever.
#[test]
fn a_lost_player_is_made_again_three_times() {
    let scene = Scene::new();
    let (video, showing, _) = scene.shown(VideoRules::new().plays_at_once());
    scene.after(secs(2));
    let view = View::of(&showing);
    let _ = view.told();
    for lost in 1..=4 {
        scene.player.video().end().lost("the device went");
        scene.turns();
        let made = usize::min(lost + 1, 4);
        assert_eq!(scene.player.videos().len(), made, "{lost}");
    }
    let why = NativeViewError::Platform("the device went".to_owned());
    assert_eq!(view.told(), [NativeViewReport::Failed(why.clone())]);
    // What the window says of the view it was told of is of a view that is no more.
    showing.went(view.number, &why);
    let state = video.state();
    assert_eq!(
        state.engine,
        VideoEngineState::Lost("the device went".into())
    );
    assert!(showing.view().is_none());
    assert_eq!(scene.place(&video), secs(2));

    video.play();
    scene.turns();
    assert_eq!(scene.player.video().began_at(), secs(2));
    assert_eq!(video.state().playing, Playing::Running);
    // Losses an hour apart are not one trouble.
    for _ in 0..5 {
        scene.after(secs(3600));
        scene.player.video().end().lost("the device went");
        scene.turns();
        assert_eq!(video.state().engine, VideoEngineState::Live);
    }
}

/// A new player begins where the finger was, and not where the old one was.
#[test]
fn a_player_lost_with_a_seek_on_its_way_begins_at_its_place() {
    let scene = Scene::over(ScriptedPlayer::by_hand);
    let (video, _showing, film) = scene.shown(VideoRules::new());
    video.seek(secs(3), SeekTo::Near);
    video.seek(secs(6), SeekTo::Exact);
    film.end().lost("the device went");
    scene.turns();
    let next = scene.player.video();
    assert_eq!(next.began_at(), secs(6));
    let _ = next.take_calls();
    video.seek(secs(7), SeekTo::Exact);
    assert!(matches!(next.take_calls()[..], [VideoCall::Seek(..)]));
    // What the old one says is not of this video any more.
    film.end()
        .running(OrderId::default(), EngineClock::runs(secs(1), 1.0));
    film.end().ready();
    scene.turns();
    assert_eq!(video.state().playing, Playing::Paused);
    assert_eq!(scene.place(&video), secs(7));
}

/// A player that panics takes nothing with it: not the video, nor the call that met it.
#[test]
fn a_player_that_panics_is_lost() {
    let scene = Scene::new();
    let (video, _showing, film) = scene.shown(VideoRules::new());
    scene.player.panic_next();
    video.play();
    assert_eq!(video.state().engine, VideoEngineState::None);
    scene.turns();
    assert!(film.is_dropped());
    assert_eq!(video.state().playing, Playing::Running);

    let video = scene.open(VideoRules::new().plays_at_once());
    scene.player.panic_next();
    let _showing = scene.seen(&video);
    assert_eq!(
        video.state().playing,
        Playing::Running,
        "the second one played"
    );
}

/// The window itself may lose the view, as with a device of its own.
#[test]
fn a_view_the_window_lost_is_made_again() {
    let scene = Scene::new();
    let (video, showing, film) = scene.shown(VideoRules::new());
    let (view, _) = showing.view().expect("it is shown");
    showing.went(view, &NativeViewError::Panicked);
    scene.turns();
    assert!(film.is_dropped());
    let (next, _) = showing.view().expect("it is shown again");
    assert_ne!(next, view);
    assert_eq!(video.state().engine, VideoEngineState::Live);
}

/// A system with no player, and a window with no such views.
#[test]
fn a_video_that_cannot_be_shown_says_why() {
    let why = not_here();
    let scene = Scene::over(|player| player.refusing(why));
    let video = scene.open(VideoRules::new().plays_at_once());
    let showing = scene.seen(&video);
    assert_eq!(video.state().engine, VideoEngineState::Refused(why));
    assert!(showing.view().is_none());

    let scene = Scene::new();
    let video = scene.open(VideoRules::new().plays_at_once());
    let (first, second) = (scene.seen(&video), scene.seen(&video));
    let (view, _) = second.view().expect("the last one has it");
    second.went(view, &why.into());
    assert_eq!(video.state().engine, VideoEngineState::Live);
    let (view, _) = first.view().expect("the other window has it");
    first.went(view, &why.into());
    scene.turns();
    assert_eq!(video.state().engine, VideoEngineState::Refused(why));
    assert_eq!(video.state().playing, Playing::Held(Hold::Unseen));
}

/// What failed is told by its kind, and tried once more at the application's word.
#[test]
fn a_failure_is_told_and_tried_again() {
    let scene = Scene::new();
    let (video, showing, film) = scene.shown(VideoRules::new().plays_at_once());
    scene.after(secs(2));
    let view = View::of(&showing);
    let _ = view.told();
    let failure = VideoFailure::new(VideoFailureKind::NoNetwork, "timed out");
    film.end().failed(failure.clone());
    scene.turns();
    let state = video.state();
    assert_eq!(state.failure, Some(failure));
    assert_eq!(state.playing, Playing::Paused);
    assert!(film.is_dropped());
    assert!(matches!(view.told()[..], [NativeViewReport::Failed(_)]));
    assert!(showing.view().is_none(), "the placeholder is there");

    video.play();
    scene.turns();
    assert_eq!(video.state().failure, None);
    assert_eq!(video.state().playing, Playing::Running);
    assert_eq!(scene.player.video().began_at(), secs(2));
}

/// Another film has a player of its own, and what the last one still says is not heard.
#[test]
fn another_film_begins_at_its_beginning() {
    let scene = Scene::new();
    let (video, showing, first) = scene.shown(VideoRules::new());
    video.play();
    video.set_volume(Volume::try_new(0.5).expect("a number"));
    scene.after(secs(4));
    let (view, _) = showing.view().expect("it is shown");
    video.load(film("next"));
    let second = scene.player.video();
    assert!(first.is_dropped(), "two are never heard at once");
    assert_eq!(second.source(), &film("next"));
    assert_eq!(second.began_at(), Duration::ZERO);
    assert_eq!(second.order().volume.get(), 0.5);
    assert!(second.order().id > first.order().id);
    let failure = VideoFailure::new(VideoFailureKind::Other, "late");
    first.end().failed(failure);
    scene.turns();
    assert_eq!(video.state().failure, None);
    assert_eq!(video.state().playing, Playing::Running);
    let (next, _) = showing.view().expect("it is shown");
    assert_ne!(
        view, next,
        "the placeholder is there until the next picture"
    );
}

/// A listener hears at a turn of the owner, once for all of that turn's changes.
#[test]
fn a_change_is_told_once_at_the_owners_turn() {
    let scene = Scene::new();
    let (video, _showing, _) = scene.shown(VideoRules::new());
    let told = Rc::new(Cell::new(0));
    let heard = Rc::clone(&told);
    let following = video.follow(move |_| heard.set(heard.get() + 1));
    scene.turns();
    told.set(0);
    video.play();
    video.pause();
    video.play();
    assert_eq!(told.get(), 0);
    scene.turns();
    assert_eq!(told.get(), 1);
    drop(following);
    video.pause();
    scene.turns();
    assert_eq!(told.get(), 1);
}

/// What is no number of a sound or a speed is refused, and the rest is brought into what every
/// player takes.
#[test]
fn volumes_and_speeds_are_ones_every_player_takes() {
    assert_eq!(Volume::try_new(f64::NAN), None);
    assert_eq!(Speed::try_new(f64::NAN), None);
    let volumes = [-1.0, 0.3, f64::INFINITY].map(|share| Volume::try_new(share).map(Volume::get));
    assert_eq!(volumes, [Some(0.0), Some(0.3), Some(1.0)]);
    let speeds = [0.0, 1.5, 99.0].map(|times| Speed::try_new(times).map(Speed::get));
    assert_eq!(speeds, [Some(0.25), Some(1.5), Some(4.0)]);
}

/// A size that is none, as some systems tell for a sound alone, is no size of a picture.
///
/// Red-check: take the engine at its word.
/// ```diff
/// src/video/course.rs
/// -            facts.size = EngineValue::Never;
/// ```
#[test]
fn a_film_of_no_size_has_no_picture() {
    let scene = Scene::new();
    let (video, _showing, film) = scene.shown(VideoRules::new());
    for (width, height) in [
        (0.0, 0.0),
        (320.0, 0.0),
        (f64::NAN, 180.0),
        (f64::INFINITY, 1.0),
    ] {
        let mut facts = VideoFacts::new();
        facts.size = EngineValue::Is(Size::new(width, height));
        film.end().facts(facts);
        scene.turns();
        assert_eq!(
            video.state().facts.size,
            EngineValue::Never,
            "{width} by {height}"
        );
    }
}
