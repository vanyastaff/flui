//! What a system's player does with a real film (ADR-0604 §2 to §5): the same rows for each, over a
//! film of two seconds, from its file and from a server of the run's own.

use std::cell::Cell;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use flui_foundation::geometry::{Point, Size};
use flui_foundation::panic::catch;
use flui_foundation::sync::CrossThreadMutex;

use crate::capability::{
    CompletionSource, OwnerJob, OwnerPoster, OwnerRetired, OwnerScope, PendingCompletions,
};
use crate::http::HttpUrl;
use crate::native_view::{
    MountedNativeView, NativeContainer, NativeViewEvents, NativeViewMounting, NativeViewReport,
};
use crate::video::{
    EngineVideo, HeldVideo, Length, Playing, SeekTo, Sight, Speed, VideoEnd, VideoEngine,
    VideoEngineState, VideoFailureKind, VideoOrder, VideoRules, VideoShowing, VideoSource, Videos,
};
use crate::{EngineValue, Unsupported};

/// How long a row waits for what is to come. Windows asks a server that is not there for many
/// seconds.
const PATIENCE: Duration = Duration::from_secs(60);
/// How long the film is.
const LONG: Duration = Duration::from_secs(2);
/// How far what the application is told may be from what the player says of itself.
const NEAR: Duration = Duration::from_millis(150);
/// The list of the parts of the film.
const STREAM: &str = "stream.m3u8";
/// What the server gives to nobody.
const KEPT: &str = "kept.mp4";
/// The size of the place a video is shown in.
const VIEW: Size<f64> = Size::new(320.0, 180.0);

/// The host a player's videos are shown on, as far as the rows need it.
pub trait VideoHost {
    /// Runs what waits on the system's queue of this thread, for some milliseconds at most.
    fn pump(&self);

    /// A place for one picture, of 320 by 180, and its scale.
    fn container(&self) -> (NativeContainer, f64);

    /// The folder of `film.mp4`, whose two seconds are 64 by 36 in H.264, red on the left and blue
    /// on the right, and have a tone in AAC; of `stream.m3u8`, which is the same film as a stream;
    /// and of `words.mp4`, which has words in it.
    fn films(&self) -> &Path;

    /// The colour the screen has at `at` of the place made last, in red, green and blue. None where
    /// the screen cannot be read.
    fn screen(&self, at: Point<f64>) -> Option<[u8; 3]>;

    /// Where the player of the video that was opened last says it is, and whether it runs.
    fn clock(&self) -> (Duration, bool);
}

/// Runs every row over the engine that `engine` makes, whose answers from other threads come by
/// the source it is given, and then says which failed.
///
/// # Panics
/// If one failed.
pub fn conformance<H: VideoHost, E: VideoEngine>(
    engine: impl FnOnce(&CompletionSource) -> E,
    host: &H,
) {
    let scene = Scene::new(engine, host);
    let rows: &[Row<H>] = &[
        ("a film plays and says where it is", plays),
        ("a film stands until it is to play", stands),
        ("a film stops and goes on", stops_and_goes_on),
        ("a film goes where it is sent", seeks),
        ("of many seeks the last one counts", many_seeks),
        ("a film begins where it is to", begins_elsewhere),
        ("a film ends and plays again", ends),
        ("a film sent to its end and back", to_the_end_and_back),
        ("a paused film sent to its end", paused_at_the_end),
        ("a film goes round", goes_round),
        ("a film at twice its speed", at_twice_its_speed),
        ("a picture is as large as its place", as_large_as_its_place),
        ("a picture goes to another place", to_another_place),
        ("a film nobody shows goes on", nobody_shows_it),
        ("a film of a server", of_a_server),
        ("a stream of a server", a_stream),
        ("another film in its place", another_film),
        ("no such file and no such address", not_there),
        ("a film kept from the reader", kept_from_the_reader),
        ("a server that is not there", no_server),
        ("a file that is no film", no_film),
    ];
    let failed: Vec<_> = rows
        .iter()
        .filter(|(name, row)| {
            let began = Instant::now();
            let is_failed = catch(|| row(&scene)).is_err();
            println!("{name}: {:?}", began.elapsed());
            is_failed
        })
        .map(|(name, _)| *name)
        .collect();
    assert!(failed.is_empty(), "failing rows: {failed:?}");
}

/// What a player is to do, and whether it does.
type Row<H> = (&'static str, for<'a, 'b> fn(&'a Scene<'b, H>));

/// An engine, and how many players it opened.
#[derive(Debug)]
struct Counted<E> {
    engine: E,
    opened: Rc<Cell<u32>>,
}

impl<E: VideoEngine> VideoEngine for Counted<E> {
    fn open(
        &self,
        end: VideoEnd,
        source: &VideoSource,
        order: &VideoOrder,
        from: Duration,
    ) -> Result<Box<dyn EngineVideo>, Unsupported> {
        self.opened.set(self.opened.get() + 1);
        self.engine.open(end, source, order, from)
    }
}

struct Scene<'a, H> {
    host: &'a H,
    /// How many players there were, and for how many films.
    opened: Rc<Cell<u32>>,
    films: Cell<u32>,
    jobs: Arc<CrossThreadMutex<Vec<OwnerJob>>>,
    pending: PendingCompletions,
    videos: Videos,
    server: Server,
}

impl<'a, H: VideoHost> Scene<'a, H> {
    fn new<E: VideoEngine>(engine: impl FnOnce(&CompletionSource) -> E, host: &'a H) -> Self {
        let jobs = Arc::new(CrossThreadMutex::new(Vec::new()));
        let queue = Arc::clone(&jobs);
        let poster = OwnerPoster::new(move |job| {
            queue.lock().push(job);
            Ok::<_, OwnerRetired>(())
        });
        let pending = PendingCompletions::new();
        let completions = CompletionSource::new(poster, pending.clone());
        let opened = Rc::new(Cell::new(0));
        let counted = Counted {
            engine: engine(&completions),
            opened: Rc::clone(&opened),
        };
        Self {
            host,
            jobs,
            pending,
            videos: Videos::new(counted, completions),
            opened,
            films: Cell::new(0),
            server: Server::of(host.films()),
        }
    }

    fn turn(&self) {
        self.host.pump();
        let jobs = std::mem::take(&mut *self.jobs.lock());
        let scope = OwnerScope::new(&self.pending);
        for job in jobs {
            job.run(&scope);
        }
    }

    #[track_caller]
    fn until(&self, video: &HeldVideo, what: &str, is_so: impl Fn() -> bool) {
        self.until_or_failure(video, what, || {
            let state = video.state();
            let is_well = state.failure.is_none()
                && matches!(
                    state.engine,
                    VideoEngineState::None | VideoEngineState::Live
                );
            assert!(is_well, "{what} does not come: {state:?}");
            is_so()
        });
    }

    #[track_caller]
    fn until_or_failure(&self, video: &HeldVideo, what: &str, is_so: impl Fn() -> bool) {
        let end = Instant::now() + PATIENCE;
        while !is_so() {
            let state = video.state();
            assert!(Instant::now() < end, "{what} never came: {state:?}");
            assert!(
                !matches!(state.engine, VideoEngineState::Refused(_)),
                "there is no player: {state:?}"
            );
            assert!(
                self.opened.get() <= self.films.get(),
                "a player was lost, and another one made: {state:?}"
            );
            self.turn();
        }
    }

    /// The picture of the film is in the place made last, from edge to edge of `size`.
    #[track_caller]
    fn has_the_picture(&self, video: &HeldVideo, size: Size<f64>) {
        let at = |across: f64| Point::new(size.width * across, size.height / 2.0);
        let is =
            |across, colour: fn([u8; 3]) -> bool| self.host.screen(at(across)).is_none_or(colour);
        self.until(video, "the picture on the screen", || {
            is(0.05, is_red) && is(0.45, is_red) && is(0.55, is_blue) && is(0.95, is_blue)
        });
    }

    #[track_caller]
    fn becomes(&self, video: &HeldVideo, playing: Playing) {
        let what = format!("{playing:?}");
        self.until(video, &what, || video.state().playing == playing);
    }

    fn runs(&self, time: Duration) {
        let end = Instant::now() + time;
        while Instant::now() < end {
            self.turn();
        }
    }

    fn film(&self) -> VideoSource {
        VideoSource::file(self.host.films().join("film.mp4"))
    }

    fn show(&self, video: &HeldVideo) -> View {
        let showing = video.showing();
        showing.sight(Sight::Seen);
        self.turn();
        let (_, source) = showing.view().expect("it is this one's to show");
        let (container, scale) = self.host.container();
        let reports = Arc::new(CrossThreadMutex::new(Vec::new()));
        let told = Arc::clone(&reports);
        let events = NativeViewEvents::new(move |report| told.lock().push(report));
        let mounting = NativeViewMounting::new(container, VIEW, scale, events);
        View {
            mounted: source.mount(mounting).expect("a view of the video"),
            scale,
            showing,
            reports,
        }
    }

    /// The film with its picture, as `rules` say.
    #[track_caller]
    fn open(&self, rules: VideoRules) -> (HeldVideo, View) {
        self.open_source(self.film(), rules)
    }

    /// One more film, which gets one player.
    fn video(&self, source: VideoSource, rules: VideoRules) -> HeldVideo {
        self.films.update(|films| films + 1);
        self.videos.open(source, rules.muted())
    }

    #[track_caller]
    fn open_source(&self, source: VideoSource, rules: VideoRules) -> (HeldVideo, View) {
        let video = self.video(source, rules);
        let view = self.show(&video);
        self.until(&video, "a picture", || view.is_ready());
        (video, view)
    }

    /// What the application is told is what the player says.
    #[track_caller]
    fn agrees(&self, video: &HeldVideo) {
        // It may be on its way there, or have a word on its way to us.
        self.until(video, "that it runs, or stands", || {
            self.host.clock().1 == (video.state().position.speed() > 0.0)
        });
        // The place is right from the first moment on: a wrong one would meet the right one some
        // time, in a film that ends or goes round.
        let (own, told) = (self.host.clock().0, place(video));
        assert!(told.abs_diff(own) < NEAR, "{told:?}, and it says {own:?}");
    }
}

struct View {
    /// Dropped before the window's hold on the video, as a window does.
    mounted: Box<dyn MountedNativeView>,
    scale: f64,
    showing: VideoShowing,
    reports: Arc<CrossThreadMutex<Vec<NativeViewReport>>>,
}

impl View {
    fn is_ready(&self) -> bool {
        self.reports.lock().contains(&NativeViewReport::Ready)
    }
}

fn place(video: &HeldVideo) -> Duration {
    video.state().position.at(web_time::Instant::now())
}

fn is_red([red, green, blue]: [u8; 3]) -> bool {
    red > 150 && green < 100 && blue < 100
}

fn is_blue([red, green, blue]: [u8; 3]) -> bool {
    blue > 150 && green < 100 && red < 100
}

fn at_once() -> VideoRules {
    VideoRules::new().plays_at_once()
}

fn plays(scene: &Scene<'_, impl VideoHost>) {
    let (video, _view) = scene.open(at_once());
    scene.becomes(&video, Playing::Running);
    let state = video.state();
    assert_eq!(state.engine, VideoEngineState::Live);
    assert_eq!(state.facts.size, EngineValue::Is(Size::new(64.0, 36.0)));
    let EngineValue::Is(Length::Whole(length)) = state.facts.length else {
        panic!("{:?}", state.facts.length);
    };
    assert!(
        length.abs_diff(LONG) < Duration::from_millis(100),
        "{length:?}"
    );
    assert_eq!(state.facts.has_volume, EngineValue::Is(true));
    let began = place(&video);
    scene.runs(Duration::from_millis(500));
    scene.agrees(&video);
    assert!(place(&video) > began + Duration::from_millis(300));
}

fn stands(scene: &Scene<'_, impl VideoHost>) {
    let (video, _view) = scene.open(VideoRules::new());
    assert_eq!(video.state().playing, Playing::Paused);
    scene.runs(Duration::from_millis(300));
    // Windows counts from the first picture, which has another time than zero in a film whose
    // pictures refer to later ones: by two of them here.
    let (at, runs) = scene.host.clock();
    assert!(!runs && at <= Duration::from_millis(200), "{at:?}");
    assert!(place(&video) <= at);
}

fn stops_and_goes_on(scene: &Scene<'_, impl VideoHost>) {
    let (video, _view) = scene.open(at_once());
    scene.becomes(&video, Playing::Running);
    scene.runs(Duration::from_millis(300));
    video.pause();
    scene.becomes(&video, Playing::Paused);
    scene.runs(Duration::from_millis(200));
    scene.agrees(&video);
    let stood = place(&video);
    scene.runs(Duration::from_millis(200));
    assert_eq!(place(&video), stood, "it stands");
    video.play();
    scene.becomes(&video, Playing::Running);
    scene.runs(Duration::from_millis(300));
    scene.agrees(&video);
    assert!(place(&video) > stood);
}

fn seeks(scene: &Scene<'_, impl VideoHost>) {
    let (video, _view) = scene.open(VideoRules::new());
    for (to, how) in [
        (1500, SeekTo::Exact),
        (400, SeekTo::Exact),
        (1200, SeekTo::Near),
    ] {
        let to = Duration::from_millis(to);
        video.seek(to, how);
        assert_eq!(place(&video), to, "told at once");
        scene.runs(Duration::from_millis(400));
        scene.agrees(&video);
        if how == SeekTo::Exact {
            let (at, _) = scene.host.clock();
            assert!(at.abs_diff(to) < Duration::from_millis(10), "{at:?}");
        }
        assert_eq!(video.state().playing, Playing::Paused);
    }
}

fn many_seeks(scene: &Scene<'_, impl VideoHost>) {
    let (video, _view) = scene.open(at_once());
    scene.becomes(&video, Playing::Running);
    for tenth in 0..15 {
        video.seek(Duration::from_millis(100 * tenth), SeekTo::Near);
        scene.turn();
    }
    video.pause();
    video.seek(Duration::from_millis(700), SeekTo::Exact);
    scene.runs(Duration::from_millis(500));
    scene.agrees(&video);
    let (at, _) = scene.host.clock();
    let to = Duration::from_millis(700);
    assert!(at.abs_diff(to) < Duration::from_millis(10), "{at:?}");
}

/// A player that comes later begins at the place the application asked for.
fn begins_elsewhere(scene: &Scene<'_, impl VideoHost>) {
    let video = scene.video(scene.film(), VideoRules::new());
    let to = Duration::from_millis(1200);
    video.seek(to, SeekTo::Exact);
    let view = scene.show(&video);
    scene.until(&video, "a picture", || view.is_ready());
    scene.runs(Duration::from_millis(200));
    assert!(place(&video).abs_diff(to) < Duration::from_millis(10));
    let (at, _) = scene.host.clock();
    assert!(at.abs_diff(to) < Duration::from_millis(10), "{at:?}");
}

fn ends(scene: &Scene<'_, impl VideoHost>) {
    let (video, _view) = scene.open(at_once());
    scene.becomes(&video, Playing::Ended);
    assert!(place(&video).abs_diff(LONG) < NEAR, "{:?}", place(&video));
    video.play();
    scene.becomes(&video, Playing::Running);
    scene.runs(Duration::from_millis(300));
    scene.agrees(&video);
    assert!(place(&video) < Duration::from_secs(1), "from the start");
}

fn to_the_end_and_back(scene: &Scene<'_, impl VideoHost>) {
    let (video, _view) = scene.open(at_once());
    scene.becomes(&video, Playing::Running);
    video.seek(LONG, SeekTo::Exact);
    scene.runs(Duration::from_millis(100));
    video.seek(Duration::from_millis(200), SeekTo::Exact);
    video.play();
    scene.runs(Duration::from_millis(400));
    assert_eq!(video.state().playing, Playing::Running);
    scene.agrees(&video);
    assert!(place(&video) < Duration::from_secs(1));
}

fn paused_at_the_end(scene: &Scene<'_, impl VideoHost>) {
    let (video, _view) = scene.open(VideoRules::new());
    video.seek(LONG * 2, SeekTo::Exact);
    scene.becomes(&video, Playing::Ended);
    video.play();
    scene.becomes(&video, Playing::Running);
    scene.runs(Duration::from_millis(200));
    assert!(place(&video) < Duration::from_secs(1), "at one press");
}

fn goes_round(scene: &Scene<'_, impl VideoHost>) {
    let (video, _view) = scene.open(at_once().goes_round());
    scene.becomes(&video, Playing::Running);
    video.seek(Duration::from_millis(1500), SeekTo::Exact);
    scene.until(&video, "the end", || {
        scene.host.clock().0 > Duration::from_millis(1600)
    });
    scene.until(&video, "the round", || {
        scene.host.clock().0 < Duration::from_secs(1)
    });
    scene.runs(Duration::from_millis(150));
    assert_eq!(video.state().playing, Playing::Running);
    scene.agrees(&video);
}

fn at_twice_its_speed(scene: &Scene<'_, impl VideoHost>) {
    let (video, _view) = scene.open(VideoRules::new());
    video.set_speed(Speed::try_new(2.0).expect("a speed"));
    video.play();
    scene.becomes(&video, Playing::Running);
    // Its clock may go some time after it says that it does.
    scene.runs(Duration::from_millis(300));
    let (began, from) = (Instant::now(), scene.host.clock().0);
    scene.runs(Duration::from_millis(300));
    let went = scene.host.clock().0.saturating_sub(from);
    let factor = went.as_secs_f64() / began.elapsed().as_secs_f64();
    assert!((1.7..2.3).contains(&factor), "{factor}");
    scene.agrees(&video);
    scene.becomes(&video, Playing::Ended);
}

fn as_large_as_its_place(scene: &Scene<'_, impl VideoHost>) {
    let (video, mut view) = scene.open(VideoRules::new());
    scene.has_the_picture(&video, VIEW);

    let half = Size::new(VIEW.width / 2.0, VIEW.height / 2.0);
    view.mounted.resized(half, view.scale);
    scene.has_the_picture(&video, half);
    let beside = Point::new(VIEW.width * 0.75, VIEW.height * 0.75);
    let is_out = |colour| !is_red(colour) && !is_blue(colour);
    scene.until(&video, "nothing beside it", || {
        scene.host.screen(beside).is_none_or(is_out)
    });
}

fn to_another_place(scene: &Scene<'_, impl VideoHost>) {
    let (video, first) = scene.open(at_once().goes_round());
    scene.becomes(&video, Playing::Running);
    drop(first);
    let second = scene.show(&video);
    scene.until(&video, "the picture", || second.is_ready());
    scene.has_the_picture(&video, VIEW);
    assert_eq!(video.state().playing, Playing::Running);
    scene.agrees(&video);
}

fn nobody_shows_it(scene: &Scene<'_, impl VideoHost>) {
    let (video, view) = scene.open(at_once().goes_round().plays_unseen());
    scene.becomes(&video, Playing::Running);
    view.showing.sight(Sight::Away);
    drop(view);
    let from = scene.host.clock().0;
    scene.runs(Duration::from_millis(300));
    assert_eq!(video.state().playing, Playing::Running);
    assert_ne!(scene.host.clock().0, from, "it goes on");
    scene.agrees(&video);
}

fn of_a_server(scene: &Scene<'_, impl VideoHost>) {
    let (video, _view) = scene.open_source(scene.server.at("film.mp4"), at_once());
    scene.becomes(&video, Playing::Running);
    video.seek(Duration::from_millis(1500), SeekTo::Exact);
    assert_eq!(place(&video), Duration::from_millis(1500), "told at once");
    scene.becomes(&video, Playing::Ended);
    assert!(place(&video).abs_diff(LONG) < NEAR, "{:?}", place(&video));
}

/// A list of parts, which a player asks for one after another (HLS).
fn a_stream(scene: &Scene<'_, impl VideoHost>) {
    let (video, _view) = scene.open_source(scene.server.at(STREAM), at_once());
    scene.becomes(&video, Playing::Running);
    scene.has_the_picture(&video, VIEW);
    scene.agrees(&video);
    scene.becomes(&video, Playing::Ended);
}

fn another_film(scene: &Scene<'_, impl VideoHost>) {
    let (video, view) = scene.open(at_once());
    scene.becomes(&video, Playing::Running);
    scene.runs(Duration::from_secs(1));
    assert!(place(&video) > Duration::from_millis(700));
    drop(view);
    scene.films.update(|films| films + 1);
    video.load(scene.server.at("film.mp4"));
    let view = scene.show(&video);
    scene.until(&video, "a picture", || view.is_ready());
    scene.becomes(&video, Playing::Running);
    assert!(place(&video) < Duration::from_millis(500), "from its start");
    scene.becomes(&video, Playing::Ended);
}

/// The failure of `source`.
#[track_caller]
fn failure(scene: &Scene<'_, impl VideoHost>, source: VideoSource) -> VideoFailureKind {
    let video = scene.video(source, at_once());
    let showing = video.showing();
    showing.sight(Sight::Seen);
    scene.until_or_failure(&video, "a failure", || video.state().failure.is_some());
    let failure = video.state().failure.expect("it failed");
    println!("  {failure}");
    failure.kind
}

fn not_there(scene: &Scene<'_, impl VideoHost>) {
    let file = VideoSource::file(scene.host.films().join("nothing.mp4"));
    assert_eq!(failure(scene, file), VideoFailureKind::NotFound);
    let address = scene.server.at("nothing.mp4");
    assert_eq!(failure(scene, address), VideoFailureKind::NotFound);
}

fn kept_from_the_reader(scene: &Scene<'_, impl VideoHost>) {
    let address = scene.server.at(KEPT);
    assert_eq!(failure(scene, address), VideoFailureKind::NotAllowed);
}

fn no_server(scene: &Scene<'_, impl VideoHost>) {
    // One that was there, so that nobody else has its port.
    let gone = Server::of(scene.host.films()).at("film.mp4");
    assert_eq!(failure(scene, gone), VideoFailureKind::NoNetwork);
}

fn no_film(scene: &Scene<'_, impl VideoHost>) {
    let words = VideoSource::file(scene.host.films().join("words.mp4"));
    assert_eq!(failure(scene, words), VideoFailureKind::NotPlayable);
}

/// The films of a folder at an address of this machine, whole or in the ranges a player asks for.
struct Server {
    at: SocketAddr,
    is_over: Arc<AtomicBool>,
    serves: Option<JoinHandle<()>>,
}

impl Server {
    fn of(films: &Path) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let at = listener.local_addr().expect("its address");
        let is_over = Arc::new(AtomicBool::new(false));
        let (films, ends) = (films.to_owned(), Arc::clone(&is_over));
        let serves = std::thread::spawn(move || {
            for came in listener.incoming() {
                if ends.load(Ordering::Acquire) {
                    return;
                }
                let Ok(stream) = came else { continue };
                let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                let films = films.clone();
                // A player keeps one open while it asks on another.
                std::thread::spawn(move || serve(stream, &films));
            }
        });
        Self {
            at,
            is_over,
            serves: Some(serves),
        }
    }

    fn at(&self, name: &str) -> VideoSource {
        let address = format!("http://{}/{name}", self.at);
        VideoSource::address(HttpUrl::try_new(&address).expect("a web address"))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.is_over.store(true, Ordering::Release);
        // It wakes to one more.
        let _ = TcpStream::connect(self.at);
        if let Some(serves) = self.serves.take() {
            let _ = serves.join();
        }
    }
}

/// Answers one question.
fn serve(mut stream: TcpStream, films: &Path) -> Option<()> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut first = String::new();
    reader.read_line(&mut first).ok()?;
    let mut range = None;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let Some((name, value)) = line.split_once(':') else {
            break;
        };
        if name.eq_ignore_ascii_case("range") {
            range = value.trim().strip_prefix("bytes=").map(str::to_owned);
        }
    }
    let mut words = first.split(' ');
    let (method, path) = (words.next()?, words.next()?);
    let name = path.trim_start_matches('/');
    let film = std::fs::read(films.join(name));
    let refusal = match film {
        _ if name == KEPT => Some("403 Forbidden"),
        Err(_) => Some("404 Not Found"),
        Ok(_) => None,
    };
    if let Some(why) = refusal {
        let none = format!("HTTP/1.1 {why}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return stream.write_all(none.as_bytes()).ok();
    }
    let film = film.ok()?;
    let last = film.len().checked_sub(1)?;
    let part = range.as_deref().and_then(|range| {
        let (from, to) = range.split_once('-')?;
        let from: usize = from.parse().ok()?;
        let to = to.parse().map_or(last, |to: usize| to.min(last));
        (from <= to).then_some((from, to))
    });
    let (from, to) = part.unwrap_or((0, last));
    let status = match part {
        Some(_) => {
            let whole = film.len();
            format!("206 Partial Content\r\nContent-Range: bytes {from}-{to}/{whole}")
        }
        None => "200 OK".to_owned(),
    };
    let kind = if name == STREAM {
        "application/vnd.apple.mpegurl"
    } else {
        "video/mp4"
    };
    let length = to + 1 - from;
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nAccept-Ranges: bytes\r\n\
         Content-Length: {length}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(head.as_bytes()).ok()?;
    if method == "HEAD" {
        return Some(());
    }
    stream.write_all(film.get(from..=to)?).ok()
}
