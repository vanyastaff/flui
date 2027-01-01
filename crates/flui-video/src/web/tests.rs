//! The browser's player in a browser (headless Chrome in CI), under videos held as an application
//! holds them. The film has two seconds, ten pictures in each, 64 by 36, and a tone.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use flui_foundation::geometry::Size;
use flui_foundation::sync::CrossThreadMutex;
use flui_platform::capability::{
    CompletionSource, OwnerJob, OwnerPoster, OwnerRetired, OwnerScope, PendingCompletions,
};
use flui_platform::http::HttpUrl;
use flui_platform::native_view::{
    MountedNativeView, NativeContainer, NativeViewEvents, NativeViewMounting, NativeViewReport,
};
use flui_platform::video::{
    EngineVideo, HeldVideo, Hold, Length, Playing, SeekTo, Sight, Speed, VideoEnd, VideoEngine,
    VideoEngineState, VideoFailureKind, VideoOrder, VideoRules, VideoShowing, VideoSource, Videos,
    Volume,
};
use flui_platform::{EngineValue, Unsupported};
use js_sys::{Array, Function, Promise, Reflect, Uint8Array};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast as _, JsValue};
use wasm_bindgen_futures::JsFuture;
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};
use web_sys::{Blob, Document, HtmlElement, HtmlVideoElement, Url, Window};

use super::{Elements, Player};

wasm_bindgen_test_configure!(run_in_browser);

const FILM: &[u8] = include_bytes!("../../testdata/two-seconds.webm");
const LONG: Duration = Duration::from_secs(2);

type Jobs = Arc<CrossThreadMutex<Vec<OwnerJob>>>;

/// The browser's player of the film above, whichever address it is given: the server of the tests
/// has none.
struct OfTheFilm;

impl VideoEngine for OfTheFilm {
    fn open(
        &self,
        end: VideoEnd,
        _source: &VideoSource,
        order: &VideoOrder,
        from: Duration,
    ) -> Result<Box<dyn EngineVideo>, Unsupported> {
        let bytes = Array::of1(&Uint8Array::from(FILM));
        let blob = Blob::new_with_u8_array_sequence(&bytes).expect("a blob");
        let address = Url::create_object_url_with_blob(&blob).expect("its address");
        let player = Player::put(&document(), end, *order).expect("an element");
        player.0.begin(&address, from);
        Ok(Box::new(player))
    }
}

/// An owner whose turns are the test's.
struct Scene {
    jobs: Jobs,
    pending: PendingCompletions,
    videos: Videos,
}

impl Scene {
    fn over(engine: impl VideoEngine) -> Self {
        let jobs = Jobs::default();
        let queue = Arc::clone(&jobs);
        let poster = OwnerPoster::new(move |job| {
            queue.lock().push(job);
            Ok::<_, OwnerRetired>(())
        });
        let pending = PendingCompletions::new();
        let completions = CompletionSource::new(poster, pending.clone());
        Self {
            jobs,
            pending,
            videos: Videos::new(engine, completions),
        }
    }

    fn open(&self, rules: VideoRules) -> HeldVideo {
        self.videos.open(at("film.webm"), rules)
    }

    fn turn(&self) {
        for _ in 0..4 {
            let jobs = std::mem::take(&mut *self.jobs.lock());
            let scope = OwnerScope::new(&self.pending);
            for job in jobs {
                job.run(&scope);
            }
        }
    }

    /// Turns until `is_so`, for twenty seconds at most.
    async fn until(&self, what: &str, is_so: impl Fn() -> bool) {
        for _ in 0..2000 {
            self.turn();
            if is_so() {
                return;
            }
            wait(10).await;
        }
        panic!("in twenty seconds: {what}");
    }

    async fn becomes(&self, video: &HeldVideo, playing: Playing) {
        for _ in 0..2000 {
            self.turn();
            if video.state().playing == playing {
                return;
            }
            wait(10).await;
        }
        panic!(
            "in twenty seconds: {playing:?}, and not {:?}",
            video.state()
        );
    }
}

/// A view of the video's, in an element of the test's document.
struct View {
    /// Dropped before its container, as a window does.
    mounted: Option<Box<dyn MountedNativeView>>,
    showing: VideoShowing,
    container: HtmlElement,
    reports: Arc<CrossThreadMutex<Vec<NativeViewReport>>>,
}

impl View {
    fn of(scene: &Scene, video: &HeldVideo) -> Self {
        let showing = video.showing();
        showing.sight(Sight::Seen);
        scene.turn();
        let container: HtmlElement =
            (document().create_element("div").expect("an element")).unchecked_into();
        let style = "position:relative;width:300px;height:200px";
        container.set_attribute("style", style).expect("a style");
        let body = document().body().expect("a body");
        body.append_child(&container).expect("a child");
        let (_, source) = showing.view().expect("it is this one's to show");
        let reports = Arc::new(CrossThreadMutex::new(Vec::new()));
        let told = Arc::clone(&reports);
        let mounted = source.mount(NativeViewMounting::new(
            NativeContainer::new(container.clone()),
            Size::new(300.0, 200.0),
            1.0,
            NativeViewEvents::new(move |report| told.lock().push(report)),
        ));
        Self {
            mounted: Some(mounted.expect("the browser has videos")),
            showing,
            container,
            reports,
        }
    }

    fn is_ready(&self) -> bool {
        self.reports.lock().contains(&NativeViewReport::Ready)
    }

    fn element(&self) -> HtmlVideoElement {
        let children = self.container.children();
        assert_eq!(children.length(), 1, "a video is one element");
        children.item(0).expect("a child").unchecked_into()
    }
}

impl Drop for View {
    fn drop(&mut self) {
        self.mounted = None;
        self.container.remove();
    }
}

fn window() -> Window {
    web_sys::window().expect("a page")
}

fn document() -> Document {
    window().document().expect("a document")
}

fn elements() -> u32 {
    document().get_elements_by_tag_name("video").length()
}

async fn wait(milliseconds: i32) {
    let waited = Promise::new(&mut |done, _| {
        let set =
            window().set_timeout_with_callback_and_timeout_and_arguments_0(&done, milliseconds);
        set.expect("a timer");
    });
    JsFuture::from(waited).await.expect("a timer ends");
}

fn at(path: &str) -> VideoSource {
    let address = format!("http://127.0.0.1:1/{path}");
    VideoSource::address(HttpUrl::try_new(&address).expect("an address"))
}

fn silent() -> VideoRules {
    VideoRules::new().plays_at_once().muted()
}

fn place(video: &HeldVideo) -> f64 {
    let now = web_time::Instant::now();
    video.state().position.at(now).as_secs_f64()
}

/// The clock the application is told goes with the element's, and the picture fills its view.
#[wasm_bindgen_test]
async fn a_film_plays_and_the_application_knows_where_it_is() {
    let scene = Scene::over(OfTheFilm);
    let video = scene.open(silent());
    let view = View::of(&scene, &video);
    scene.becomes(&video, Playing::Running).await;
    assert!(view.is_ready());
    let state = video.state();
    assert_eq!(state.facts.size, EngineValue::Is(Size::new(64.0, 36.0)));
    let EngineValue::Is(Length::Whole(length)) = state.facts.length else {
        panic!("{:?}", state.facts.length);
    };
    assert!(
        length.abs_diff(LONG) < Duration::from_millis(100),
        "{length:?}"
    );
    assert_eq!(state.facts.has_volume, EngineValue::Is(true));
    let (width, height) = (
        view.element().offset_width(),
        view.element().offset_height(),
    );
    assert_eq!((width, height), (300, 200));

    wait(400).await;
    scene.turn();
    let (told, own) = (place(&video), view.element().current_time());
    assert!(own > 0.2 && (told - own).abs() < 0.15, "{told} and {own}");

    video.pause();
    scene.becomes(&video, Playing::Paused).await;
    // The element's own word on where it stopped comes after the command.
    wait(100).await;
    scene.turn();
    let stands = place(&video);
    wait(100).await;
    assert_eq!(place(&video), stands);
    assert!((stands - view.element().current_time()).abs() < 0.05);
}

/// What the application writes the element has, and the film goes where it is sent.
#[wasm_bindgen_test]
async fn a_film_does_as_it_is_told() {
    let scene = Scene::over(OfTheFilm);
    let video = scene.open(VideoRules::new());
    let view = View::of(&scene, &video);
    scene.until("a picture", || view.is_ready()).await;
    let element = view.element();
    assert!(element.paused());
    video.set_volume(Volume::try_new(0.25).expect("a volume"));
    video.set_muted(true);
    video.set_speed(Speed::try_new(2.0).expect("a speed"));
    assert_eq!((element.volume(), element.muted()), (0.25, true));
    assert_eq!(element.playback_rate(), 2.0);

    video.seek(Duration::from_millis(1500), SeekTo::Exact);
    scene.until("the seek", || !element.seeking()).await;
    scene.turn();
    assert!((element.current_time() - 1.5).abs() < 0.01);
    assert!((place(&video) - 1.5).abs() < 0.15, "{}", place(&video));

    video.play();
    scene.becomes(&video, Playing::Ended).await;
    assert!((place(&video) - 2.0).abs() < 0.1, "{}", place(&video));
    video.play();
    scene.becomes(&video, Playing::Running).await;
    assert!(place(&video) < 1.0, "from the start: {}", place(&video));
}

/// The element stops itself at the end, and says so some time after the finger went back.
///
/// Written against a `Player::seek` that leaves it standing.
#[wasm_bindgen_test]
async fn a_film_sent_to_its_end_and_back_plays_on() {
    let scene = Scene::over(OfTheFilm);
    let video = scene.open(silent());
    let view = View::of(&scene, &video);
    scene.becomes(&video, Playing::Running).await;
    let element = view.element();
    let (goes_back, has_gone) = (video.clone(), Rc::new(Cell::new(false)));
    let gone = Rc::clone(&has_gone);
    // The pause of the end comes before the word of it.
    let at_the_end = Closure::<dyn FnMut()>::new(move || {
        if !gone.replace(true) {
            goes_back.seek(Duration::from_millis(200), SeekTo::Exact);
        }
    });
    let listener = at_the_end.as_ref().unchecked_ref();
    (element.add_event_listener_with_callback("pause", listener)).expect("a listener");
    scene.until("the end", || has_gone.get()).await;
    scene
        .until("it goes on", || {
            !element.paused() && element.current_time() < 1.0
        })
        .await;
    scene.becomes(&video, Playing::Running).await;
    let at = element.current_time();
    wait(200).await;
    assert!(element.current_time() > at, "it plays");
}

/// A finger may leave a film that stands at its very end.
///
/// Written against a player that tells of the end only as it plays.
#[wasm_bindgen_test]
async fn a_paused_film_sent_to_its_end_plays_from_the_start_at_one_press() {
    let scene = Scene::over(OfTheFilm);
    let video = scene.open(VideoRules::new().muted());
    let view = View::of(&scene, &video);
    scene.until("a picture", || view.is_ready()).await;
    video.seek(LONG * 2, SeekTo::Exact);
    scene.becomes(&video, Playing::Ended).await;
    video.play();
    scene.becomes(&video, Playing::Running).await;
    assert!(place(&video) < 1.0, "{}", place(&video));
}

/// What a camera or a stream without a past is to the element: nothing it can go back in.
struct Live;

impl VideoEngine for Live {
    fn open(
        &self,
        end: VideoEnd,
        _source: &VideoSource,
        order: &VideoOrder,
        _from: Duration,
    ) -> Result<Box<dyn EngineVideo>, Unsupported> {
        let draws = "const canvas = document.createElement('canvas');\
                     const pen = canvas.getContext('2d');\
                     let at = 0;\
                     setInterval(() => pen.fillRect(at++ % 9, 0, 9, 9), 30);\
                     return canvas.captureStream(30);";
        let stream = Function::new_no_args(draws).call0(&JsValue::NULL);
        let player = Player::put(&document(), end, *order).expect("an element");
        let stream = stream.expect("a stream of a canvas");
        Reflect::set(&player.0.element, &"srcObject".into(), &stream).expect("a stream is taken");
        player.0.obey();
        Ok(Box::new(player))
    }
}

/// Written against a `Player::seek` that waits for an event that never comes.
#[wasm_bindgen_test]
async fn a_seek_in_a_live_film_is_over_at_once() {
    let scene = Scene::over(Live);
    let video = scene.open(silent());
    let _view = View::of(&scene, &video);
    scene.becomes(&video, Playing::Running).await;
    assert_eq!(video.state().facts.length, EngineValue::Is(Length::Live));
    video.seek(Duration::from_secs(60), SeekTo::Exact);
    video.look();
    scene
        .until("the clock goes on", || video.state().position.speed() > 0.0)
        .await;
    assert!(place(&video) < 30.0, "it is where it was");
}

/// Written against a player that takes a round for nothing.
#[wasm_bindgen_test]
async fn a_film_that_goes_round_begins_again_by_itself() {
    let scene = Scene::over(OfTheFilm);
    let video = scene.open(silent().goes_round());
    let view = View::of(&scene, &video);
    scene.becomes(&video, Playing::Running).await;
    video.seek(Duration::from_millis(1800), SeekTo::Exact);
    let element = view.element();
    scene
        .until("the seek", || element.current_time() >= 1.8)
        .await;
    scene
        .until("the round", || element.current_time() < 1.0)
        .await;
    wait(100).await;
    scene.turn();
    let (told, own) = (place(&video), element.current_time());
    assert_eq!(video.state().playing, Playing::Running);
    assert!((told - own).abs() < 0.15, "{told} and {own}");
}

/// A browser starts no sound by itself: it is asked again as the user presses something.
#[wasm_bindgen_test]
async fn a_film_that_is_heard_waits_for_a_press() {
    let scene = Scene::over(OfTheFilm);
    let video = scene.open(VideoRules::new().plays_at_once());
    let _view = View::of(&scene, &video);
    scene.becomes(&video, Playing::Held(Hold::NeedsPress)).await;
    video.set_muted(true);
    video.play();
    scene.becomes(&video, Playing::Running).await;
}

/// The element goes from view to view with its picture, waits in the document while no view has it
/// and leaves nothing behind.
#[wasm_bindgen_test]
async fn an_element_outlives_its_view_and_goes_with_the_video() {
    let before = elements();
    let scene = Scene::over(OfTheFilm);
    let video = scene.open(silent().plays_unseen());
    let first = View::of(&scene, &video);
    scene.becomes(&video, Playing::Running).await;
    let element = first.element();
    first.showing.sight(Sight::Away);
    drop(first);
    scene.turn();
    wait(50).await;
    assert!(
        element.is_connected() && !element.paused(),
        "it is still heard"
    );
    let second = View::of(&scene, &video);
    assert!(second.element().is_same_node(Some(&element)));
    assert!(!element.paused());
    drop((second, video));
    scene.turn();
    assert_eq!(elements(), before);
    assert_eq!(
        element.get_attribute("src"),
        None,
        "the browser may forget the film"
    );
}

#[wasm_bindgen_test]
async fn an_address_without_a_film_says_so() {
    let scene = Scene::over(Elements);
    let video = scene.open(silent());
    let showing = video.showing();
    showing.sight(Sight::Seen);
    scene
        .until("a failure", || video.state().failure.is_some())
        .await;
    let kind = video.state().failure.expect("a failure").kind;
    assert_eq!(kind, VideoFailureKind::Other);

    let file = scene.videos.open(VideoSource::file("film.webm"), silent());
    let showing = file.showing();
    showing.sight(Sight::Seen);
    scene.turn();
    let state = file.state();
    assert_eq!(
        state.failure.expect("a failure").kind,
        VideoFailureKind::NotFound
    );
    assert_ne!(state.engine, VideoEngineState::Live);
}
