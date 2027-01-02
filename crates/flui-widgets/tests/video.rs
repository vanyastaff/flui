//! `Video`, `VideoView` and `VideoProgress` (ADR-0604): one picture in a window whoever shows it,
//! a stop where nobody sees it, and no frame while it plays. How a video lives is tested below
//! them, in `flui-platform`.

use std::cell::{Cell, OnceCell, RefCell};
use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::Size;
use flui_foundation::{ChangeNotifier, Listenable, MonotonicClock, TextDirection};
use flui_painting::{Alignment, BoxFit};
use flui_platform::capability::{CapabilityRegistrar, Plugin, ProviderContext};
use flui_platform::http::HttpUrl;
use flui_platform::testing::{ScriptedPlayer, VideoCall};
use flui_platform::video::{
    Length, Playing, VideoCapability, VideoEngineState, VideoFacts, VideoRules, VideoSource, Videos,
};
use flui_platform::{EngineValue, Unsupported, UnsupportedReason};
use flui_protocol::geometry::LogicalPoint;
use flui_scheduler::Instant;
use flui_testing::host::{HeadlessHost, HeadlessWindow, HostClock};
use flui_testing::scenario::gesture::tap_at;
use flui_testing::scenario::{Role, TestWindow, Tester, WindowSpec, find, matcher};
use flui_widgets::prelude::*;
use flui_widgets::{
    AnimatedBuilder, IndexedStack, ListView, ScrollController, Video, VideoProgress, VideoView,
};

const FRAME: Duration = Duration::from_millis(16);
const SECOND: Duration = Duration::from_secs(1);

/// The clock of a host that is made after what reads it.
#[derive(Clone, Default)]
struct LateClock(Rc<OnceCell<Rc<dyn MonotonicClock>>>);

impl fmt::Debug for LateClock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LateClock").finish_non_exhaustive()
    }
}

impl MonotonicClock for LateClock {
    fn now(&self) -> Instant {
        self.0.get().expect("the host is there").now()
    }

    fn epoch(&self) -> Instant {
        self.0.get().expect("the host is there").epoch()
    }
}

#[derive(Clone)]
struct Player(ScriptedPlayer, LateClock);

impl Player {
    fn new() -> Self {
        let clock = LateClock::default();
        Self(ScriptedPlayer::new(Rc::new(clock.clone())), clock)
    }

    fn videos(&self, ctx: &ProviderContext<'_>) -> Videos {
        let clock = Rc::new(self.1.clone());
        Videos::with_clock(self.0.clone(), ctx.completions().clone(), clock)
    }

    fn runs_by(&self, clock: impl MonotonicClock + 'static) {
        assert!(self.1.0.set(Rc::new(clock)).is_ok(), "one host has it");
    }
}

impl Plugin for Player {
    fn register(&self, registrar: &mut CapabilityRegistrar) {
        let player = self.clone();
        registrar
            .provide::<VideoCapability>(move |ctx: &ProviderContext<'_>| Ok(player.videos(ctx)));
    }
}

type Build = Rc<dyn Fn(&[Video; 2]) -> BoxedView>;

/// Holds two videos and shows what `build` makes of them.
#[derive(Clone, StatefulView)]
struct Holder {
    rules: VideoRules,
    build: Build,
    kept: Rc<RefCell<Option<Video>>>,
    told: Rc<Facts>,
}

/// What the widget of the first video's facts read.
#[derive(Default)]
struct Facts {
    built: Cell<usize>,
    playing: Cell<Option<Playing>>,
    engine: RefCell<VideoEngineState>,
}

struct HolderState([Video; 2]);

fn film(name: &str) -> VideoSource {
    let address = format!("https://flui.rs/{name}.mp4");
    VideoSource::address(HttpUrl::try_new(&address).expect("a web address"))
}

impl StatefulView for Holder {
    type State = HolderState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> HolderState {
        let videos = ["tour", "other"].map(|name| Video::open(ctx, film(name), self.rules));
        self.kept.replace(Some(videos[0].clone()));
        HolderState(videos)
    }
}

impl ViewState<Holder> for HolderState {
    fn build(&self, view: &Holder, _ctx: &dyn BuildContext) -> impl IntoView {
        Stack::new(vec![
            (view.build)(&self.0),
            Life(self.0[0].clone(), Rc::clone(&view.told)).boxed(),
        ])
    }
}

#[derive(Clone, StatelessView)]
struct Life(Video, Rc<Facts>);

impl StatelessView for Life {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let Self(video, told) = self;
        told.built.set(told.built.get() + 1);
        told.playing.set(Some(video.playing().get(ctx)));
        told.engine.replace(video.engine().get(ctx));
        let _ = video.position().get(ctx);
        SizedBox::shrink()
    }
}

struct Scene {
    host: HeadlessHost,
    player: ScriptedPlayer,
    video: Video,
    changed: Rc<ChangeNotifier>,
    told: Rc<Facts>,
}

fn window() -> HeadlessWindow {
    HeadlessWindow::new(200, 100).with_native_views()
}

impl Scene {
    fn open(build: impl Fn(&[Video; 2]) -> BoxedView + 'static) -> Self {
        Self::under(VideoRules::new().plays_at_once(), window(), build)
    }

    fn under(
        rules: VideoRules,
        window: HeadlessWindow,
        build: impl Fn(&[Video; 2]) -> BoxedView + 'static,
    ) -> Self {
        let player = Player::new();
        let mut host = HeadlessHost::with_plugin(window, &player);
        player.runs_by(host.clock().clone());
        let changed = Rc::new(ChangeNotifier::new());
        let (kept, told) = (Rc::default(), Rc::default());
        let app = held(rules, build, &kept, &told, &changed);
        host.attach(&app).expect("a fresh host has no root");
        let _ = host.pump(FRAME);
        let mut scene = Self {
            host,
            player: player.0,
            video: kept.take().expect("the video is made"),
            changed,
            told,
        };
        scene.runs(FRAME * 6);
        scene
    }

    /// Goes on for `time` and answers how many frames were drawn.
    fn runs(&mut self, time: Duration) -> u64 {
        let before = self.host.sink().submits();
        let mut left = time;
        while !left.is_zero() {
            let step = left.min(FRAME);
            let _ = self.host.pump(step);
            left -= step;
        }
        self.host.sink().submits() - before
    }

    fn rebuild(&mut self) {
        self.changed.notify_listeners();
        self.runs(FRAME * 6);
    }

    /// The places of the native views the window shows: from the left, from the top, the size.
    fn views(&self) -> Vec<(f64, f64, Size)> {
        let shown = self.host.window().native_views();
        let place = |view: &flui_platform::native_view::NativeViewPlacement| {
            (view.transform.m[12], view.transform.m[13], view.size)
        };
        shown.iter().map(place).collect()
    }

    fn playing(&self) -> Playing {
        self.told.playing.get().expect("the facts were read")
    }

    fn is_playing(&self) -> bool {
        self.player.video().order().plays
    }
}

fn held(
    rules: VideoRules,
    build: impl Fn(&[Video; 2]) -> BoxedView + 'static,
    kept: &Rc<RefCell<Option<Video>>>,
    told: &Rc<Facts>,
    changed: &Rc<ChangeNotifier>,
) -> Directionality {
    let build: Build = Rc::new(build);
    let (kept, told) = (Rc::clone(kept), Rc::clone(told));
    let app = move || {
        // Another builder each time, so that what is around the video is built again.
        let build = Rc::clone(&build);
        Holder {
            rules,
            build: Rc::new(move |videos| build(videos)),
            kept: Rc::clone(&kept),
            told: Rc::clone(&told),
        }
    };
    let changed = Rc::clone(changed) as Rc<dyn Listenable>;
    Directionality::new(TextDirection::Ltr, AnimatedBuilder::new(changed, app))
}

fn first([video, _]: &[Video; 2]) -> BoxedView {
    Center::new().child(VideoView::new(video)).boxed()
}

/// Red-check: the view opens and the widget never says that it is seen.
/// ```diff
/// src/video/view.rs
/// -                    place.painted(seen.fraction > 0.0);
/// +                    place.painted(false);
/// ```
#[test]
fn a_video_takes_the_proportion_of_its_picture_and_plays_as_it_is_seen() {
    let scene = Scene::open(first);
    // 320 by 180 in a room of 200 by 100.
    let height = 100.0;
    let width = height * 16.0 / 9.0;
    let left = (200.0 - width) / 2.0;
    let [(x, y, size)] = scene.views()[..] else {
        panic!("{:?}", scene.views());
    };
    assert!((x - left).abs() < 1.0 && y == 0.0, "{x} {y}");
    assert!(
        (size.width - width).abs() < 1.0 && size.height == height,
        "{size:?}"
    );
    assert_eq!(scene.playing(), Playing::Running);
    assert_eq!(*scene.told.engine.borrow(), VideoEngineState::Live);
}

/// Red-check: its clock is read twice as often.
/// ```diff
/// src/video/picture.rs
/// -const LOOK: Duration = Duration::from_secs(1);
/// +const LOOK: Duration = Duration::from_millis(500);
/// ```
#[test]
fn a_video_that_plays_draws_no_frame_and_builds_nothing() {
    let mut scene = Scene::open(first);
    let built = scene.told.built.get();
    scene.runs(SECOND);
    let _ = scene.player.video().take_calls();
    assert_eq!(scene.runs(SECOND * 5), 0, "the system shows the pictures");
    assert_eq!(scene.told.built.get(), built);
    let looks = scene.player.video().take_calls();
    assert!(
        looks.iter().all(|call| *call == VideoCall::Look),
        "{looks:?}"
    );
    assert_eq!(looks.len(), 5, "its clock is read once a second");

    scene.video.pause();
    scene.runs(SECOND);
    let _ = scene.player.video().take_calls();
    scene.runs(SECOND * 3);
    assert_eq!(scene.player.video().take_calls(), [], "nothing to look at");
}

/// Red-check: each widget opens a view of its own.
/// ```diff
/// src/video/picture.rs
/// -        if let Some(picture) = known.into_iter().find(|picture| picture.window == window) {
/// +        if let Some(picture) = known.into_iter().find(|_| false) {
/// ```
#[test]
fn a_page_over_another_takes_the_picture_over() {
    let is_open = Rc::new(Cell::new(false));
    let open = Rc::clone(&is_open);
    let mut scene = Scene::open(move |[video, _]| {
        let small = SizedBox::new(64.0, 36.0).child(VideoView::new(video));
        let mut widgets = vec![Align::new(Alignment::TOP_LEFT).child(small).boxed()];
        if open.get() {
            widgets.push(SizedBox::expand().child(VideoView::new(video)).boxed());
        }
        Stack::new(widgets).boxed()
    });
    assert_eq!(scene.views(), [(0.0, 0.0, Size::new(64.0, 36.0))]);
    let _ = scene.player.video().take_calls();

    // Each frame has the picture, in the place that was painted last in it.
    let goes = |scene: &mut Scene| -> Vec<bool> {
        scene.changed.notify_listeners();
        let is_large = (0..6).map(|_| {
            scene.runs(FRAME);
            let [(_, _, size)] = scene.views()[..] else {
                panic!("one picture: {:?}", scene.views());
            };
            size.height > 90.0
        });
        is_large.collect()
    };
    is_open.set(true);
    let large = goes(&mut scene);
    assert!(large.is_sorted() && large[5], "{large:?}");
    is_open.set(false);
    let large = goes(&mut scene);
    assert!(large.is_sorted_by(|a, b| a >= b) && !large[5], "{large:?}");
    assert_eq!(scene.views(), [(0.0, 0.0, Size::new(64.0, 36.0))]);
    let calls = scene.player.video().take_calls();
    let is_a_move = |call: &VideoCall| matches!(call, VideoCall::Resized(_) | VideoCall::Look);
    assert!(
        calls.iter().all(is_a_move),
        "nothing stopped and nothing was opened: {calls:?}"
    );
    assert_eq!(scene.player.videos().len(), 1);
}

/// A place that is not on the screen gives no size, and the picture waits for no other's.
///
/// Red-check: wait for the first one.
/// ```diff
/// src/video/picture.rs
/// -        if number != had || self.waits_for_no_size() {
/// +        if number != had {
/// ```
#[test]
fn a_picture_goes_to_the_place_that_is_seen_first() {
    let is_open = Rc::new(Cell::new(false));
    let open = Rc::clone(&is_open);
    let rules = VideoRules::new().plays_at_once().plays_unseen();
    let mut scene = Scene::under(rules, window(), move |[video, _]| {
        let height = if open.get() { 100.0 } else { 0.0 };
        let wide = SizedBox::new(200.0, height).child(VideoView::new(video));
        let none = SizedBox::new(0.0, 0.0).child(VideoView::new(video));
        let at_the_top = |child| Align::new(Alignment::TOP_LEFT).child(child).boxed();
        Stack::new(vec![at_the_top(wide), at_the_top(none)]).boxed()
    });
    assert!(scene.is_playing() && scene.views().is_empty());
    is_open.set(true);
    scene.rebuild();
    assert_eq!(scene.views().len(), 1, "{:?}", scene.views());

    // Nobody sees it as another film comes, and a view of that one is there before a place is.
    is_open.set(false);
    scene.rebuild();
    scene.runs(SECOND);
    scene.video.load(film("next"));
    scene.runs(SECOND);
    assert!(scene.is_playing() && scene.views().is_empty());
    is_open.set(true);
    scene.rebuild();
    assert_eq!(scene.views().len(), 1, "{:?}", scene.views());
}

/// Red-check: the player is told at once.
/// ```diff
/// src/video/picture.rs
/// -const GRACE: Duration = Duration::from_millis(300);
/// +const GRACE: Duration = Duration::from_millis(0);
/// ```
#[test]
fn a_video_that_is_gone_for_a_moment_plays_on() {
    let is_there = Rc::new(Cell::new(true));
    let there = Rc::clone(&is_there);
    let mut scene = Scene::open(move |videos| {
        if there.get() {
            first(videos)
        } else {
            SizedBox::shrink().boxed()
        }
    });
    is_there.set(false);
    scene.rebuild();
    assert!(scene.is_playing(), "a tenth of a second");
    is_there.set(true);
    scene.rebuild();
    scene.runs(SECOND);
    assert!(scene.is_playing());
    assert_eq!(scene.views().len(), 1);

    is_there.set(false);
    scene.rebuild();
    scene.runs(SECOND);
    assert!(!scene.is_playing(), "nobody sees it");
    is_there.set(true);
    scene.rebuild();
    assert_eq!((scene.is_playing(), scene.views().len()), (true, 1));
}

/// A page kept behind another stops its video, and the window's own state does.
///
/// Red-check: a window nobody sees counts as seen.
/// ```diff
/// src/video/picture.rs
/// -        } else if self.is_window_seen.get() {
/// +        } else if true {
/// ```
#[test]
fn a_video_stops_behind_another_page_and_in_a_window_nobody_sees() {
    let tab = Rc::new(Cell::new(0));
    let given = Rc::clone(&tab);
    let mut scene = Scene::open(move |videos| {
        IndexedStack::new(vec![first(videos), SizedBox::expand().boxed()])
            .index(Some(given.get()))
            .boxed()
    });
    assert!(scene.is_playing());
    tab.set(1);
    scene.rebuild();
    scene.runs(SECOND);
    assert!(!scene.is_playing());
    tab.set(0);
    scene.rebuild();
    assert!(scene.is_playing());

    let window = scene.host.primary_window();
    scene.host.set_window_occluded(window, true);
    scene.runs(FRAME * 4);
    assert!(!scene.is_playing());
    scene.host.set_window_occluded(window, false);
    scene.runs(FRAME * 4);
    assert!(scene.is_playing());
}

/// A list builds rows it does not show yet: none of them asks for a player.
#[test]
fn a_row_nobody_scrolled_to_loads_nothing() {
    let scrolled = Rc::new(ScrollController::new());
    let controller = Rc::clone(&scrolled);
    let mut scene = Scene::open(move |[video, other]| {
        let blank = || SizedBox::shrink().boxed();
        let rows = vec![
            VideoView::new(other).boxed(),
            blank(),
            VideoView::new(video).boxed(),
            blank(),
            blank(),
        ];
        ListView::new(100.0, rows)
            .controller((*controller).clone())
            .boxed()
    });
    let names = |scene: &Scene| -> Vec<VideoSource> {
        scene
            .player
            .videos()
            .iter()
            .map(|video| video.source().clone())
            .collect()
    };
    assert_eq!(names(&scene), [film("other")]);
    scrolled.jump_to(200.0).expect("outside a build");
    scene.runs(SECOND);
    assert_eq!(names(&scene), [film("other"), film("tour")]);
    let videos = scene.player.videos();
    assert!(!videos[0].order().plays && videos[1].order().plays);
}

/// Red-check: the widget keeps the view of the player that was lost.
/// ```diff
/// src/video/picture.rs
/// -        if number != had || self.waits_for_no_size() {
/// +        if had.is_none() {
/// ```
#[test]
fn a_player_that_was_lost_gives_way_to_another() {
    let mut scene = Scene::open(first);
    scene.player.video().end().lost("the service went");
    scene.runs(SECOND);
    assert_eq!(scene.player.videos().len(), 2);
    assert_eq!(
        (scene.views().len(), scene.playing()),
        (1, Playing::Running)
    );
}

/// Nothing is black: the placeholder is there until the film has a picture, also the next one.
///
/// Red-check: show the view as soon as there is one.
/// ```diff
/// src/video/picture.rs
/// -        let ready = opened.filter(|_| self.is_ready.get());
/// +        let ready = opened;
/// ```
#[test]
fn a_placeholder_stands_until_there_is_a_picture() {
    let mut scene = Scene::open(first);
    let _ = scene.player.clone().by_hand();
    scene.video.load(film("next"));
    scene.runs(SECOND);
    assert_eq!(scene.player.videos().len(), 2);
    assert!(scene.views().is_empty(), "{:?}", scene.views());
    scene.player.video().end().ready();
    scene.runs(FRAME * 4);
    assert_eq!(scene.views().len(), 1);
}

#[test]
fn a_widget_shows_the_video_it_is_given() {
    let is_second = Rc::new(Cell::new(false));
    let second = Rc::clone(&is_second);
    let mut scene =
        Scene::open(move |videos| VideoView::new(&videos[usize::from(second.get())]).boxed());
    let tour = scene.player.video();
    is_second.set(true);
    scene.rebuild();
    scene.runs(SECOND);
    assert_eq!(*scene.player.video().source(), film("other"));
    assert!(!tour.order().plays && scene.is_playing());
    assert_eq!(scene.views().len(), 1);
}

/// Red-check: a silent video keeps the screen lit.
/// ```diff
/// src/video/picture.rs
/// -                && !state.is_muted,
/// ```
#[test]
fn the_screen_stays_lit_for_a_video_that_is_heard() {
    let mut scene = Scene::open(first);
    assert!(scene.host.window().keeps_screen_on());
    scene.video.set_muted(true);
    scene.runs(FRAME * 4);
    assert!(!scene.host.window().keeps_screen_on());
    scene.video.set_muted(false);
    scene.runs(FRAME * 4);
    assert!(scene.host.window().keeps_screen_on());
    scene.video.pause();
    scene.runs(FRAME * 4);
    assert!(!scene.host.window().keeps_screen_on());
}

/// Red-check: a view the window refuses is waited for, with a player for nobody.
/// ```diff
/// src/video/picture.rs
/// -            Err(error) => self.showing.went(number, &refusal(&error)),
/// +            Err(_) => {}
/// ```
#[test]
fn a_window_without_views_refuses_a_video_and_loads_nothing() {
    let rules = VideoRules::new().plays_at_once();
    let mut scene = Scene::under(rules, HeadlessWindow::new(200, 100), first);
    let engine = scene.told.engine.borrow().clone();
    assert!(matches!(engine, VideoEngineState::Refused(_)), "{engine:?}");
    assert_eq!(scene.player.videos().len(), 0);
    scene.video.play();
    scene.runs(FRAME * 4);
    assert_eq!(scene.player.videos().len(), 0);
}

fn tester(
    provide: impl Fn(&ProviderContext<'_>) -> Result<Videos, Unsupported> + 'static,
    build: impl Fn(&[Video; 2]) -> BoxedView + 'static,
) -> (Tester, Video, Rc<Facts>) {
    let window = TestWindow::new(WindowSpec::new(200, 100)).native_views();
    let (kept, told, changed) = (Rc::default(), Rc::default(), Rc::new(ChangeNotifier::new()));
    let app = held(VideoRules::new(), build, &kept, &told, &changed);
    let mut t = Tester::mount_in(app, window.capability::<VideoCapability>(provide));
    for _ in 0..6 {
        t.pump();
    }
    let video = kept.take().expect("the video is made");
    (t, video, told)
}

/// Where there is no player the widget is its placeholder, the video says why, and its commands do
/// nothing.
#[test]
fn without_a_player_a_video_says_why() {
    let why = Unsupported::new(UnsupportedReason::NotOnThisDevice);
    let build = |[video, _]: &[Video; 2]| {
        let view = VideoView::new(video).placeholder(Text::new("No film"));
        view.semantic_label("The tour").boxed()
    };
    let (mut t, video, told) = tester(move |_: &ProviderContext<'_>| Err(why), build);
    assert_eq!(*told.engine.borrow(), VideoEngineState::Refused(why));
    video.play();
    video.seek(SECOND, flui_platform::video::SeekTo::Near);
    t.pump();
    assert_eq!(told.playing.get(), Some(Playing::Paused));
    assert_eq!(t.find_all(&find::text("No film").all()).len(), 1);
}

/// A bar of 200 pixels for ten seconds: its edge comes one pixel further each 50 ms.
///
/// Red-check: the bar is painted again on each look at the player.
/// ```diff
/// src/video/progress.rs
/// -        if before.look(width) != self.drawn.get().look(width) {
/// +        if true {
/// ```
#[test]
fn a_bar_draws_a_frame_for_each_pixel_and_builds_nothing() {
    let mut scene = Scene::open(|[video, _]| {
        let bar = VideoProgress::new(video).height(10.0);
        Column::new((Expanded::new(VideoView::new(video)), bar)).boxed()
    });
    let built = scene.told.built.get();
    let frames = scene.runs(SECOND * 5);
    assert!(
        (95..=105).contains(&frames),
        "100 pixels in five seconds: {frames}"
    );
    assert_eq!(scene.told.built.get(), built);

    scene.video.pause();
    scene.runs(FRAME * 4);
    assert_eq!(scene.runs(SECOND * 2), 0, "a bar that stands still");

    // What is there of the film goes on by a tenth of a pixel.
    let mut facts = VideoFacts::new();
    facts.size = EngineValue::Is(ScriptedPlayer::SIZE);
    facts.length = EngineValue::Is(Length::Whole(ScriptedPlayer::LENGTH));
    facts.buffered = EngineValue::Is(Duration::from_secs(8));
    scene.player.video().end().facts(facts);
    assert!(scene.runs(FRAME * 4) > 0);
    facts.buffered = EngineValue::Is(Duration::from_millis(8005));
    scene.player.video().end().facts(facts);
    assert_eq!(scene.runs(FRAME * 4), 0, "the same picture");
}

#[test]
fn the_bar_of_a_live_video_stands_still() {
    let mut scene = Scene::open(|[video, _]| {
        let bar = VideoProgress::new(video).height(10.0);
        Column::new((Expanded::new(VideoView::new(video)), bar)).boxed()
    });
    let mut facts = VideoFacts::new();
    facts.length = EngineValue::Is(Length::Live);
    scene.player.video().end().facts(facts);
    scene.runs(FRAME * 4);
    assert_eq!(scene.runs(SECOND * 5), 0);
}

/// The value of a bar is a percent also where a pixel of it is more: 20 pixels for ten seconds.
///
/// Red-check: wait for the edge alone.
/// ```diff
/// src/video/progress.rs
/// -        let share = next(width).min(next(100.0)).min(1.0);
/// +        let share = next(width).min(1.0);
/// ```
#[test]
fn a_narrow_bar_says_each_percent() {
    let mut scene = Scene::open(|[video, _]| {
        let bar = SizedBox::new(20.0, 10.0).child(VideoProgress::new(video));
        Column::new((Expanded::new(VideoView::new(video)), bar)).boxed()
    });
    let frames = scene.runs(SECOND * 5);
    assert!((45..=55).contains(&frames), "50 percent: {frames}");
}

/// A bar that is made wide goes on by its new pixels, not by the wait of the narrow one.
///
/// Red-check: keep the wait.
/// ```diff
/// src/video/progress.rs
/// -        if self.width.replace(width).to_bits() != width.to_bits() {
/// +        if self.width.replace(width) < 0.0 {
/// ```
#[test]
fn a_bar_that_grows_goes_on_by_its_new_width() {
    let is_wide = Rc::new(Cell::new(false));
    let wide = Rc::clone(&is_wide);
    let mut scene = Scene::open(move |[video, _]| {
        let width = if wide.get() { 200.0 } else { 2.0 };
        let bar = SizedBox::new(width, 10.0).child(VideoProgress::new(video));
        Column::new((Expanded::new(VideoView::new(video)), bar)).boxed()
    });
    // A film of two hours: the narrow bar waits a minute for its percent.
    let _ = scene.player.clone().by_hand();
    let mut facts = VideoFacts::new();
    facts.length = EngineValue::Is(Length::Whole(SECOND * 7200));
    scene.player.video().end().facts(facts);
    scene.runs(SECOND);
    assert_eq!(scene.runs(SECOND * 30), 0);
    is_wide.set(true);
    scene.rebuild();
    assert!(scene.runs(SECOND * 37) >= 1, "a pixel is 36 seconds");
}

/// Red-check: a bar out of sight waits on.
/// ```diff
/// src/video/progress.rs
/// -        if !self.is_painted.get() || !self.is_window_seen.get() || width < 1.0 {
/// +        if width < 1.0 {
/// ```
#[test]
fn a_bar_nobody_sees_waits_for_nothing() {
    let is_there = Rc::new(Cell::new(true));
    let there = Rc::clone(&is_there);
    let mut scene = Scene::open(move |[video, _]| {
        let bar = VideoProgress::new(video);
        let at = if there.get() { 0.0 } else { 300.0 };
        let bar = Positioned::new(bar).left(0.0).top(at).width(200.0);
        Stack::new(vec![VideoView::new(video).boxed(), bar.boxed()]).boxed()
    });
    assert!(scene.runs(SECOND) >= 15);
    is_there.set(false);
    scene.rebuild();
    assert_eq!(scene.runs(SECOND), 0);
}

/// Red-check: a bar in a hidden window waits on.
/// ```diff
/// src/video/progress.rs
/// -                    bar.window_seen(state.is_seen());
/// ```
#[test]
fn a_bar_in_a_hidden_window_waits_for_nothing() {
    let rules = VideoRules::new().plays_at_once().plays_unseen();
    let mut scene = Scene::under(rules, window(), |[video, _]| {
        Column::new((
            Expanded::new(VideoView::new(video)),
            VideoProgress::new(video),
        ))
        .boxed()
    });
    let window = scene.host.primary_window();
    scene.host.set_window_occluded(window, true);
    scene.runs(FRAME * 4);
    assert!(scene.is_playing(), "it is listened to");
    let (mut left, mut turns) = (SECOND * 3, 0);
    while let Some(wait) = scene.host.time_to_next_frame().filter(|wait| *wait < left) {
        let _ = scene.host.pump(wait);
        left -= wait;
        turns += 1;
        assert!(turns < 100, "it wakes for nothing");
    }
    assert!(turns <= 6, "a look at the player each second: {turns}");
}

#[test]
fn a_reader_finds_the_bar_and_the_percent() {
    let player = Player::new();
    let provided = player.clone();
    let build = |[video, _]: &[Video; 2]| {
        let view = VideoView::new(video)
            .semantic_label("The tour")
            .fit(BoxFit::Cover);
        let bar = VideoProgress::new(video).semantic_label("Played");
        Column::new((Expanded::new(view), bar)).boxed()
    };
    // The reader's test needs no time: the video goes where it is sent.
    player.runs_by(flui_foundation::ManualClock::new());
    let (mut t, video, _) = tester(
        move |ctx: &ProviderContext<'_>| Ok(provided.videos(ctx)),
        build,
    );
    assert_eq!(t.find_all(&find::role(Role::Image).all()).len(), 1);
    let bar = find::role(Role::ProgressIndicator);
    t.expect(&bar, matcher::value("0%"));
    video.seek(SECOND * 4, flui_platform::video::SeekTo::Exact);
    for _ in 0..4 {
        t.pump();
    }
    t.expect(&bar, matcher::value("40%"));
}

/// Of two places beside each other one has the picture; what stands in the other is all there is of
/// it, and is pressed as such.
///
/// Red-check: each place takes the picture for its own.
/// ```diff
/// src/video/picture.rs
/// -                is_placed: has_it && self.is_placed.get(),
/// +                is_placed: self.is_placed.get(),
/// ```
#[test]
fn a_placeholder_beside_the_picture_is_pressed() {
    let player = Player::new();
    let provided = player.clone();
    player.runs_by(flui_foundation::ManualClock::new());
    let pressed = Rc::new(RefCell::new(Vec::new()));
    let told = Rc::clone(&pressed);
    let build = move |[video, _]: &[Video; 2]| {
        let place = |name: &'static str| {
            let told = Rc::clone(&told);
            let button = GestureDetector::new()
                .on_tap(move |_: &mut EventContext<'_>| told.borrow_mut().push(name))
                .child(SizedBox::expand().child(Text::new(name)));
            Expanded::new(VideoView::new(video).placeholder(button))
        };
        Row::new((place("left"), place("right"))).boxed()
    };
    let provide = move |ctx: &ProviderContext<'_>| Ok(provided.videos(ctx));
    let (mut t, ..) = tester(provide, build);
    t.pump();
    for x in [50.0, 150.0] {
        t.perform(&tap_at(LogicalPoint::new(x, 50.0)));
    }
    assert_eq!(*pressed.borrow(), ["left"], "the picture is on the right");
}

/// The place that has the picture goes out of sight beside another one, which has it in that frame.
///
/// Red-check: one place draws the picture.
/// ```diff
/// src/video/picture.rs
/// -                view: ready,
/// +                view: ready.filter(|_| has_it),
/// ```
#[test]
fn no_frame_is_without_the_picture_while_a_place_is_seen() {
    let is_hidden = Rc::new(Cell::new(false));
    let hidden = Rc::clone(&is_hidden);
    let mut scene = Scene::open(move |[video, _]| {
        let right = Offstage::new()
            .offstage(hidden.get())
            .child(VideoView::new(video));
        Row::new((Expanded::new(VideoView::new(video)), Expanded::new(right))).boxed()
    });
    let left_of = |scene: &Scene| -> Vec<f64> { scene.views().iter().map(|at| at.0).collect() };
    assert_eq!(left_of(&scene), [100.0]);
    is_hidden.set(true);
    scene.changed.notify_listeners();
    for frame in 0..4 {
        scene.runs(FRAME);
        assert_eq!(scene.views().len(), 1, "in frame {frame}");
    }
    assert_eq!(left_of(&scene), [0.0]);
}

/// Opens a video in the state of one window, for whoever wants it.
#[derive(Clone, StatefulView)]
struct Opens(Rc<RefCell<Option<Video>>>);

impl StatefulView for Opens {
    type State = ();

    fn create_state(&self, ctx: &dyn LifecycleContext) {
        let rules = VideoRules::new().plays_at_once();
        self.0.replace(Some(Video::open(ctx, film("tour"), rules)));
    }
}

impl ViewState<Opens> for () {
    fn build(&self, _: &Opens, _: &dyn BuildContext) -> impl IntoView {
        SizedBox::shrink()
    }
}

/// Shows a video another window's state opened, and reads what it does.
#[derive(Clone, StatefulView)]
struct ShowsWhatIsThere(Video, Rc<Facts>);

impl StatefulView for ShowsWhatIsThere {
    type State = Video;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Video {
        self.0.shared_with(ctx)
    }
}

impl ViewState<ShowsWhatIsThere> for Video {
    fn build(&self, view: &ShowsWhatIsThere, _: &dyn BuildContext) -> impl IntoView {
        Stack::new(vec![
            VideoView::new(&view.0).boxed(),
            Life(self.clone(), Rc::clone(&view.1)).boxed(),
        ])
    }
}

#[test]
fn a_video_of_one_windows_state_is_shown_in_another_and_outlives_that_state() {
    let player = Player::new();
    let mut host = HeadlessHost::with_plugin(window(), &player);
    let clock: HostClock = host.clock().clone();
    player.runs_by(clock);
    let opened = Rc::default();
    host.attach(&Opens(Rc::clone(&opened)))
        .expect("a fresh host has no root");
    let frames = |host: &mut HeadlessHost| {
        for _ in 0..8 {
            let _ = host.pump(FRAME);
        }
    };
    frames(&mut host);
    let video = opened.take().expect("the first window's state opened it");
    let other = host.open_window(window());
    let told = Rc::<Facts>::default();
    host.attach_to(other, &ShowsWhatIsThere(video, Rc::clone(&told)))
        .expect("a fresh window");
    frames(&mut host);
    assert_eq!(told.playing.get(), Some(Playing::Running));

    let first = host.primary_window();
    assert!(host.request_close(first, flui_view::CloseReason::User));
    frames(&mut host);
    player.0.video().stop(flui_platform::video::Stop::BySystem);
    frames(&mut host);
    assert_eq!(told.playing.get(), Some(Playing::Paused));
}
