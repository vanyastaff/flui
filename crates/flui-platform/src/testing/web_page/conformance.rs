//! What an engine that asks where a page goes does with real pages (ADR-0597 §4): the same rows for
//! each, over pages of two servers of the run's own.

use std::cell::RefCell;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use flui_foundation::geometry::{Point, Size};
use flui_foundation::panic::catch;
use flui_foundation::sync::CrossThreadMutex;

use crate::EngineValue;
use crate::capability::{
    CompletionSource, HostBridge, OwnerJob, OwnerPoster, OwnerRetired, OwnerScope,
    PendingCompletions, ProviderContext, RuntimeLocals,
};
use crate::http::HttpUrl;
use crate::launch::{LaunchResult, Launcher};
use crate::native_view::{
    MountedNativeView, NativeContainer, NativeViewEvents, NativeViewMounting, NativeViewReport,
};
use crate::testing::{LaunchRequest, ScriptedLauncher};
use crate::web_page::{
    HeldPage, Loading, PageEngine, PageFacts, PageShowing, PageStep, PageTarget, WebContent,
    WebPageEngine, WebPageRules, WebPages,
};

/// How long a row waits for what is to come: the first page starts the system's browser.
const PATIENCE: Duration = Duration::from_secs(20);
/// How long one waits for what is not to come.
const QUIET: Duration = Duration::from_millis(300);

/// The host an engine's pages are shown on, as far as the rows need it.
pub trait EngineHost {
    /// Runs what waits on the system's queue of this thread, for some milliseconds at most.
    fn pump(&self);

    /// A place for one view of a page, of [`VIEW`](Self::VIEW), and its scale.
    fn container(&self) -> (NativeContainer, f64);

    /// The user presses the page at `at` with the mouse's first button, and lets go.
    fn press(&self, view: &mut dyn MountedNativeView, at: Point<f64>);

    /// Ends a process of the engine's as a crash does. `false` where the system lets nobody, and
    /// then the row of it proves nothing.
    fn end_process(&self, which: EngineProcess) -> bool;

    /// Whether the page that was opened last is hidden, muted and suspended, each of them, or none
    /// of them where `is` is `false`. A host whose system does not say agrees to both.
    fn is_asleep(&self, is: bool) -> bool {
        let _ = is;
        true
    }

    /// The size of a page.
    const VIEW: Size<f64> = Size::new(400.0, 300.0);

    /// Whether a text that was shown is in the page's history, as an address is.
    const KEEPS_TEXTS: bool = true;
}

/// A process of an engine's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(clippy::exhaustive_enums, reason = "a host matches it whole")]
pub enum EngineProcess {
    /// The one that runs the scripts of a page.
    Page,
    /// The one all pages share.
    Browser,
}

/// Runs every row over `engine`, and then says which failed.
///
/// # Panics
/// If one failed.
pub fn conformance<H: EngineHost>(engine: impl WebPageEngine, host: &H) {
    let scene = Scene::new(engine, host);
    let rows: &[Row<H>] = &[
        ("an address is shown with its title", an_address_is_shown),
        ("a page without a title has none", a_page_without_a_title),
        ("a text has nobody's origin", a_text_is_shown),
        ("a server sends its page on", a_server_sends_on),
        ("a script goes nowhere else", a_script_goes_nowhere_else),
        ("a pressed link is the browser's", a_pressed_link),
        ("a form opens no browser", a_form),
        ("a window is the page itself", a_window),
        ("a form's window has what was typed", a_window_of_a_form),
        ("a window stops no page", a_window_beside_the_target),
        ("a page goes back and forward", history),
        ("a place in the page is the page's", a_place_in_the_page),
        ("a page names itself anew", a_page_that_names_itself),
        ("a page of an error is a page", a_page_of_an_error),
        ("a server that is not there", a_server_that_is_not_there),
        ("a file is no page", a_file),
        ("a page that never comes is stopped", stopped),
        ("one origin is heard", heard),
        ("a page that rests is kept", at_rest),
        ("a page cannot keep the application", a_page_that_would_stay),
        ("nobody is asked for anything", asked_for_nothing),
        (
            "a page whose process ended comes again",
            a_process_that_ended,
        ),
    ];
    let failed: Vec<_> = rows
        .iter()
        .filter(|(name, row)| {
            println!("{name}");
            catch(|| row(&scene)).is_err()
        })
        .map(|(name, _)| *name)
        .collect();
    assert!(failed.is_empty(), "failing rows: {failed:?}");
}

/// How a page speaks to the application, on every engine.
const SPEAK: &str = "const app = window.chrome?.webview ?? window.webkit?.messageHandlers?.flui;
    const speak = (text) => app ? app.postMessage(text) : parent.postMessage(text, '*');";

/// What an engine is to do, and whether it does.
type Row<H> = (&'static str, for<'a, 'b> fn(&'a Scene<'b, H>));

struct Scene<'a, H> {
    host: &'a H,
    jobs: Arc<CrossThreadMutex<Vec<OwnerJob>>>,
    pending: PendingCompletions,
    pages: WebPages,
    browser: ScriptedLauncher,
    launcher: Launcher,
    /// Where the pages of a row are, and an origin that is another's.
    own: Server,
    other: Server,
}

impl<'a, H: EngineHost> Scene<'a, H> {
    fn new(engine: impl WebPageEngine, host: &'a H) -> Self {
        let jobs = Arc::new(CrossThreadMutex::new(Vec::new()));
        let queue = Arc::clone(&jobs);
        let poster = OwnerPoster::new(move |job| {
            queue.lock().push(job);
            Ok::<_, OwnerRetired>(())
        });
        let pending = PendingCompletions::new();
        let completions = CompletionSource::new(poster, pending.clone());
        let browser = ScriptedLauncher::new();
        browser.script().otherwise(|_| LaunchResult::Ok(()));
        let (locals, bridge) = (RuntimeLocals::new(), HostBridge::default());
        let context =
            ProviderContext::new(completions.poster(), &completions, &locals, &bridge, None);
        let launcher = Launcher::new(browser.clone(), &context);
        Self {
            host,
            jobs,
            pending,
            pages: WebPages::new(engine, completions),
            browser,
            launcher,
            own: Server::start(),
            other: Server::start(),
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
    fn until(&self, page: &HeldPage, what: &str, is_so: impl Fn() -> bool) {
        let end = Instant::now() + PATIENCE;
        while !is_so() {
            let state = page.state();
            assert!(Instant::now() < end, "{what} never came: {state:?}");
            self.turn();
        }
    }

    fn quiet(&self) {
        let end = Instant::now() + QUIET;
        while Instant::now() < end {
            self.turn();
        }
    }

    fn open(&self, target: PageTarget, rules: WebPageRules) -> HeldPage {
        let page = (self.pages).open(target, rules, Some(self.launcher.clone()));
        page.expect("a short text")
    }

    fn show(&self, page: &HeldPage) -> View {
        let (container, scale) = self.host.container();
        let showing = page.showing();
        let (_, source) = showing.view().expect("it is this one's to show");
        let reports = Arc::new(CrossThreadMutex::new(Vec::new()));
        let told = Arc::clone(&reports);
        let events = NativeViewEvents::new(move |report| told.lock().push(report));
        let mounting = NativeViewMounting::new(container, H::VIEW, scale, events);
        let mounted = source.mount(mounting).expect("a view of the page");
        View {
            mounted: RefCell::new(mounted),
            _showing: showing,
            reports,
        }
    }

    /// The page at `path` of the row's own server, once all of it is there.
    #[track_caller]
    fn at(&self, path: &str, rules: WebPageRules) -> (HeldPage, View) {
        let page = self.open(self.own.at(path), rules);
        let view = self.show(&page);
        self.finished(&page);
        (page, view)
    }

    #[track_caller]
    fn finished(&self, page: &HeldPage) {
        self.until(page, "the page", || {
            page.state().loading == Loading::Finished
        });
    }

    #[track_caller]
    fn is_titled(&self, page: &HeldPage, title: &str) {
        self.until(page, title, || {
            page.state().facts.title == EngineValue::Is(title.into())
        });
    }

    fn press(&self, view: &View) {
        let middle = Point::new(H::VIEW.width / 2.0, H::VIEW.height / 2.0);
        self.host.press(&mut **view.mounted.borrow_mut(), middle);
    }

    /// Presses until `is_so`: a page takes a press only once it is laid out, which no engine tells.
    #[track_caller]
    fn press_until(&self, page: &HeldPage, view: &View, what: &str, is_so: impl Fn() -> bool) {
        let end = Instant::now() + PATIENCE;
        while !is_so() {
            assert!(
                Instant::now() < end,
                "{what} never came: {:?}",
                page.state()
            );
            self.press(view);
            self.quiet();
        }
    }
}

struct View {
    mounted: RefCell<Box<dyn MountedNativeView>>,
    _showing: PageShowing,
    reports: Arc<CrossThreadMutex<Vec<NativeViewReport>>>,
}

impl View {
    fn is_ready(&self) -> bool {
        self.reports.lock().contains(&NativeViewReport::Ready)
    }
}

fn a_page_without_a_title(scene: &Scene<'_, impl EngineHost>) {
    let (page, _view) = scene.at("/untitled", WebPageRules::new());
    scene.quiet();
    assert_eq!(page.state().facts.shown, scene.own.shows("/untitled"));
    assert_eq!(page.state().facts.title, EngineValue::Is("".into()));
}

fn an_address_is_shown(scene: &Scene<'_, impl EngineHost>) {
    let (page, view) = scene.at("/page", WebPageRules::new());
    scene.is_titled(&page, "A page");
    let state = page.state();
    assert_eq!(state.engine, PageEngine::Live);
    assert_eq!(state.facts.shown, scene.own.shows("/page"));
    assert_eq!(state.facts.can_go_back, EngineValue::Is(false));
    assert!(view.is_ready());
}

fn a_text_is_shown(scene: &Scene<'_, impl EngineHost>) {
    let text = format!("<script>{SPEAK} try {{ speak('text') }} catch {{}}</script>");
    let rules = WebPageRules::new().hears(&scene.own.address("/"));
    let page = scene.open(PageTarget::Text(text.into()), rules);
    let view = scene.show(&page);
    scene.finished(&page);
    scene.until(&page, "the text", || {
        page.state().facts.shown == EngineValue::Is(WebContent::Text)
    });
    scene.quiet();
    assert_eq!(page.state().facts.title, EngineValue::Is("".into()));
    assert_eq!(page.state().waiting, 0);
    assert!(view.is_ready());
}

fn a_server_sends_on(scene: &Scene<'_, impl EngineHost>) {
    let there = scene.other.address("/page");
    let (page, _view) = scene.at(&format!("/sent-on?{there}"), WebPageRules::new());
    scene.is_titled(&page, "A page");
    assert_eq!(page.state().facts.shown, scene.other.shows("/page"));
    assert_eq!(page.state().refusals.count, 0);
}

fn a_script_goes_nowhere_else(scene: &Scene<'_, impl EngineHost>) {
    let there = scene.other.address("/script");
    let before = scene.opened();
    let (page, _view) = scene.at(&format!("/goes?{there}"), WebPageRules::new());
    scene.until(&page, "a refusal", || page.state().refusals.count == 1);
    scene.quiet();
    let state = page.state();
    assert_eq!(state.refusals.last.as_deref(), Some(there.as_str()));
    assert_eq!(state.facts.title, EngineValue::Is("Goes".into()));
    assert_eq!(state.engine, PageEngine::Live);
    assert_eq!(scene.opened(), before);
}

fn a_pressed_link(scene: &Scene<'_, impl EngineHost>) {
    let there = scene.other.address("/link");
    let (page, view) = scene.at(&format!("/link?{there}"), WebPageRules::new());
    let before = scene.opened();
    scene.press_until(&page, &view, "the browser", || scene.opened() > before);
    let asked = scene.browser.requests();
    let Some(LaunchRequest::OpenUri(asked)) = asked.last() else {
        panic!("the browser was asked for no page");
    };
    assert_eq!(asked.as_str(), there.as_str());
    assert_eq!(page.state().facts.title, EngineValue::Is("Link".into()));
    assert_eq!(scene.other.asked("/link"), 0, "nothing was asked of it");
}

fn a_form(scene: &Scene<'_, impl EngineHost>) {
    let there = scene.other.address("/form");
    let (page, view) = scene.at(&format!("/form?{there}"), WebPageRules::new());
    let before = scene.opened();
    scene.press_until(&page, &view, "a refusal", || {
        page.state().refusals.count > 0
    });
    assert_eq!(scene.opened(), before);
    assert_eq!(page.state().facts.title, EngineValue::Is("Form".into()));
}

fn a_window(scene: &Scene<'_, impl EngineHost>) {
    let there = scene.own.address("/page");
    let (page, view) = scene.at(&format!("/window?{there}"), WebPageRules::new());
    scene.press_until(&page, &view, "the page", || {
        page.state().facts.shown == scene.own.shows("/page")
    });
}

fn a_window_of_a_form(scene: &Scene<'_, impl EngineHost>) {
    let there = scene.own.address("/sent");
    // By the word for a new one, by a name, by the page's base and by a script.
    for form in ["blank", "named", "base", "script"] {
        println!("  {form}");
        let (page, view) = scene.at(&format!("/form-window-{form}?{there}"), WebPageRules::new());
        scene.press_until(&page, &view, "the answer", || {
            page.state().facts.shown == scene.own.shows("/sent")
        });
        scene.is_titled(&page, "POST a=b");
    }
}

/// A window of the page's own that is refused does not end what the application asked for.
fn a_window_beside_the_target(scene: &Scene<'_, impl EngineHost>) {
    let there = scene.other.address("/pop");
    let (page, _view) = scene.at(&format!("/pops?{there}"), WebPageRules::new());
    let (before, asked) = (scene.opened(), scene.own.asked("/never"));
    page.show(scene.own.at("/never")).expect("an address");
    scene.until(&page, "the question", || scene.own.asked("/never") > asked);
    let refused = page.state().refusals.count;
    scene.until(&page, "two refusals more", || {
        page.state().refusals.count > refused + 1
    });
    assert_eq!(page.state().loading, Loading::Started);
    assert_eq!(scene.own.asked("/never"), asked + 1);
    assert_eq!(scene.other.asked("/pop"), 0);
    assert_eq!(scene.opened(), before);
}

fn history<H: EngineHost>(scene: &Scene<'_, H>) {
    let (page, _view) = scene.at("/page", WebPageRules::new());
    let is_at = |title: &str, web_content: EngineValue<WebContent>| {
        scene.is_titled(&page, title);
        let what = format!("{web_content:?}");
        scene.until(&page, &what, || page.state().facts.shown == web_content);
    };
    let is_text = || is_at("A text", EngineValue::Is(WebContent::Text));
    let is_way = |what: &str, way: fn(&PageFacts) -> &EngineValue<bool>| {
        scene.until(&page, what, || {
            *way(&page.state().facts) == EngineValue::Is(true)
        });
    };
    let text = "<title>A text</title>words";
    page.show(PageTarget::Text(text.into())).expect("a text");
    is_text();
    is_way("a way back from the text", |facts| &facts.can_go_back);
    page.step(PageStep::Back);
    is_at("A page", scene.own.shows("/page"));

    page.show(PageTarget::Text(text.into())).expect("a text");
    is_text();
    page.show(scene.other.at("/second")).expect("an address");
    is_at("Second", scene.other.shows("/second"));
    is_way("a way back", |facts| &facts.can_go_back);
    page.step(PageStep::Back);
    if H::KEEPS_TEXTS {
        is_text();
        page.step(PageStep::Reload);
        scene.quiet();
        is_text();
        page.step(PageStep::Back);
    }
    is_at("A page", scene.own.shows("/page"));
    is_way("a way on", |facts| &facts.can_go_forward);
    page.step(PageStep::Forward);
    if H::KEEPS_TEXTS {
        is_text();
    } else {
        is_at("Second", scene.other.shows("/second"));
    }
    assert_eq!(page.state().refusals.count, 0);
}

/// A page that names itself anew asks nobody, and its address is followed there and back.
fn a_page_that_names_itself(scene: &Scene<'_, impl EngineHost>) {
    let (page, view) = scene.at("/pushes", WebPageRules::new());
    let is_at = |path: &str| page.state().facts.shown == scene.own.shows(path);
    scene.press_until(&page, &view, "its other name", || is_at("/pushed"));
    page.step(PageStep::Back);
    scene.until(&page, "its first name", || is_at("/pushes"));
    scene.press_until(&page, &view, "its other name again", || is_at("/pushed"));
    assert_eq!(scene.own.asked("/pushes"), 1);
    assert_eq!(scene.own.asked("/pushed"), 0);
    assert_eq!(page.state().refusals.count, 0);
}

/// Nobody is asked about a link to a place in what is shown, be it a text.
fn a_place_in_the_page(scene: &Scene<'_, impl EngineHost>) {
    let before = scene.opened();
    for target in [PageTarget::Text(place().into()), scene.own.at("/place")] {
        let is_a_text = matches!(target, PageTarget::Text(_));
        let page = scene.open(target, WebPageRules::new());
        let view = scene.show(&page);
        scene.is_titled(&page, "Place");
        let there = EngineValue::Is("#two".into());
        scene.press_until(&page, &view, "the place", || {
            page.state().facts.title == there
        });
        assert_eq!(page.state().refusals.count, 0);
        if !is_a_text {
            page.step(PageStep::Back);
            scene.is_titled(&page, "Place");
            assert_eq!(page.state().facts.shown, scene.own.shows("/place"));
            assert_eq!(scene.own.asked("/place"), 1, "it is one document");
        }
    }
    assert_eq!(scene.opened(), before);
}

fn a_page_of_an_error(scene: &Scene<'_, impl EngineHost>) {
    let (page, _view) = scene.at("/missing", WebPageRules::new());
    scene.is_titled(&page, "Missing");
}

fn a_server_that_is_not_there(scene: &Scene<'_, impl EngineHost>) {
    let gone = Server::start();
    let there = gone.at("/page");
    drop(gone);
    let page = scene.open(there.clone(), WebPageRules::new());
    let _view = scene.show(&page);
    let is_failed = || matches!(page.state().loading, Loading::Failed(_));
    scene.until(&page, "the failure", is_failed);
    assert_eq!(page.state().engine, PageEngine::Live);
    page.show(scene.own.at("/page")).expect("an address");
    scene.is_titled(&page, "A page");

    // After a page it is told of no more than that: an engine leaves it, or has its own in place.
    page.show(there).expect("an address");
    scene.until(&page, "the failure", is_failed);
    scene.quiet();
    let web_content = page.state().facts.shown;
    assert!(
        web_content == EngineValue::NotYet || web_content == scene.own.shows("/page"),
        "{web_content:?}"
    );
}

fn a_file(scene: &Scene<'_, impl EngineHost>) {
    let (page, _view) = scene.at("/page", WebPageRules::new());
    page.show(scene.own.at("/file")).expect("an address");
    scene.until(&page, "the end of it", || {
        page.state().loading == Loading::Idle
    });
    assert_eq!(page.state().facts.shown, scene.own.shows("/page"));
}

fn stopped(scene: &Scene<'_, impl EngineHost>) {
    let asked = scene.own.asked("/never");
    let page = scene.open(scene.own.at("/never"), WebPageRules::new());
    let _view = scene.show(&page);
    scene.until(&page, "the question", || scene.own.asked("/never") > asked);
    assert_eq!(page.state().loading, Loading::Started);
    page.step(PageStep::Stop);
    scene.until(&page, "the end of it", || {
        page.state().loading == Loading::Idle
    });
    page.show(scene.own.at("/page")).expect("an address");
    scene.is_titled(&page, "A page");
}

fn heard(scene: &Scene<'_, impl EngineHost>) {
    let rules = WebPageRules::new().hears(&scene.own.address("/"));
    let (page, _view) = scene.at("/speaks", rules);
    scene.until(&page, "two words", || page.state().waiting == 2);
    scene.quiet();
    let said: Vec<_> = std::iter::from_fn(|| page.take_message())
        .map(|said| (said.origin.to_string(), said.text.to_string()))
        .collect();
    let origin = scene.own.address("/").origin().to_owned();
    let by_the_page = |text: &str| (origin.clone(), text.to_owned());
    assert_eq!(said, [by_the_page("one"), by_the_page("two")]);

    // Another origin has no way to speak, and gets one no more than the first loses it.
    page.show(scene.other.at("/speaks")).expect("an address");
    scene.is_titled(&page, "Spoke");
    scene.quiet();
    assert_eq!((page.state().waiting, page.state().dropped), (0, 0));
    page.show(scene.own.at("/speaks")).expect("an address");
    scene.until(&page, "two words", || page.state().waiting == 2);
}

fn at_rest(scene: &Scene<'_, impl EngineHost>) {
    let before = scene.own.asked("/kept");
    let (page, view) = scene.at("/kept", WebPageRules::new());
    let is_asleep = |what: &str, is: bool| {
        scene.until(&page, what, || scene.host.is_asleep(is));
    };
    is_asleep("a page that is awake", false);
    drop(view);
    is_asleep("its sleep", true);
    scene.quiet();
    assert_eq!(page.state().engine, PageEngine::Live);
    let view = scene.show(&page);
    scene.until(&page, "something to show", || view.is_ready());
    is_asleep("its waking", false);
    // Its script runs again.
    let title = page.state().facts.title;
    scene.until(&page, "another title", || page.state().facts.title != title);
    assert_eq!(scene.own.asked("/kept"), before + 1, "it was loaded once");

    // What the application asks of a page at rest is there when it is shown.
    drop(view);
    scene.quiet();
    page.show(scene.own.at("/page")).expect("an address");
    scene.is_titled(&page, "A page");
    is_asleep("its sleep after a load", true);
    let view = scene.show(&page);
    scene.until(&page, "something to show", || view.is_ready());
}

fn a_page_that_would_stay(scene: &Scene<'_, impl EngineHost>) {
    let (page, view) = scene.at("/stays", WebPageRules::new());
    // Engines heed the page only once the user has touched it.
    scene.press_until(&page, &view, "a touch", || {
        page.state().facts.title == EngineValue::Is("Touched".into())
    });
    page.show(scene.own.at("/page")).expect("an address");
    scene.is_titled(&page, "A page");
}

fn asked_for_nothing(scene: &Scene<'_, impl EngineHost>) {
    let (page, _view) = scene.at("/asks", WebPageRules::new());
    scene.is_titled(&page, "false,null,false,NotAllowedError,1");
}

fn a_process_that_ended(scene: &Scene<'_, impl EngineHost>) {
    for which in [EngineProcess::Page, EngineProcess::Browser] {
        let (page, _view) = scene.at("/page", WebPageRules::new());
        if !scene.host.end_process(which) {
            println!("  not here: {which:?}");
            continue;
        }
        let is_lost = || matches!(page.state().engine, PageEngine::Lost(_));
        scene.until(&page, "the loss", is_lost);
        page.step(PageStep::Reload);
        // The view of an engine that is gone is gone with it.
        let _view = scene.show(&page);
        scene.finished(&page);
        assert_eq!(page.state().engine, PageEngine::Live);
        scene.is_titled(&page, "A page");
    }
}

impl<H> Scene<'_, H> {
    /// How many pages the user's browser was asked for.
    fn opened(&self) -> usize {
        let asked = self.browser.requests();
        let is_an_address = |asked: &&LaunchRequest| matches!(asked, LaunchRequest::OpenUri(_));
        asked.iter().filter(is_an_address).count()
    }
}

/// A server of pages on this machine, which ends with this.
struct Server {
    at: SocketAddr,
    asked: Arc<CrossThreadMutex<Vec<String>>>,
    /// The streams of those nobody is to answer, open while it is there.
    _unanswered: Arc<CrossThreadMutex<Vec<TcpStream>>>,
    is_over: Arc<AtomicBool>,
    serves: Option<JoinHandle<()>>,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let at = listener.local_addr().expect("its address");
        let asked = Arc::new(CrossThreadMutex::new(Vec::new()));
        let is_over = Arc::new(AtomicBool::new(false));
        let unanswered = Arc::new(CrossThreadMutex::new(Vec::new()));
        let (told, ends) = (Arc::clone(&asked), Arc::clone(&is_over));
        let held = Arc::clone(&unanswered);
        let serves = std::thread::spawn(move || {
            for came in listener.incoming() {
                if ends.load(Ordering::Acquire) {
                    return;
                }
                let Ok(stream) = came else { continue };
                // A browser opens some that it says nothing on.
                let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                held.lock().extend(serve(stream, &told));
            }
        });
        Self {
            at,
            asked,
            _unanswered: unanswered,
            is_over,
            serves: Some(serves),
        }
    }

    fn address(&self, path: &str) -> HttpUrl {
        HttpUrl::try_new(&format!("http://{}{path}", self.at)).expect("a web address")
    }

    fn at(&self, path: &str) -> PageTarget {
        PageTarget::Address(self.address(path))
    }

    fn shows(&self, path: &str) -> EngineValue<WebContent> {
        EngineValue::Is(WebContent::Address(self.address(path)))
    }

    /// How often `path` was asked for.
    fn asked(&self, path: &str) -> usize {
        self.asked.lock().iter().filter(|it| *it == path).count()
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

/// Answers one question; the stream is handed back where nobody is to answer.
fn serve(mut stream: TcpStream, asked: &CrossThreadMutex<Vec<String>>) -> Option<TcpStream> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut first = String::new();
    reader.read_line(&mut first).ok()?;
    // All of the question, so that closing the stream does not reset it.
    let mut length = 0;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let Some((name, value)) = line.split_once(':') else {
            break;
        };
        if name.eq_ignore_ascii_case("content-length") {
            length = value.trim().parse().ok()?;
        }
    }
    let mut typed = String::new();
    reader.take(length).read_to_string(&mut typed).ok()?;
    let whole = first.split(' ').nth(1)?;
    let (path, to) = whole.split_once('?').unwrap_or((whole, ""));
    asked.lock().push(path.to_owned());
    let covers = "style='position:fixed;inset:0;width:100%;height:100%'";
    let (head, body) = match path {
        "/page" => ("200 OK", "<title>A page</title>words".to_owned()),
        "/second" => ("200 OK", "<title>Second</title>words".to_owned()),
        "/place" => ("200 OK", place()),
        "/pushes" => (
            "200 OK",
            "<title>Pushes</title><script>onclick = () => {
                if (location.pathname === '/pushes') history.pushState(0, '', '/pushed');
            }</script>"
                .to_owned(),
        ),
        "/sent-on" => {
            let head = format!("302 Found\r\nLocation: {to}");
            return answer(&mut stream, &head, "");
        }
        "/goes" => (
            "200 OK",
            format!("<title>Goes</title><script>onload = () => location.href = '{to}'</script>"),
        ),
        "/link" => (
            "200 OK",
            format!("<title>Link</title><a href='{to}' {covers}>there</a>"),
        ),
        "/window" => (
            "200 OK",
            format!("<title>Window</title><a href='{to}' target=_blank {covers}>there</a>"),
        ),
        "/form" => (
            "200 OK",
            format!(
                "<title>Form</title><form method=post action='{to}'><input name=a value=b hidden>\
                 <button {covers}>send</button></form>"
            ),
        ),
        "/form-window-blank" => ("200 OK", form("target=_blank", to, "")),
        "/form-window-named" => ("200 OK", form("target=other", to, "")),
        "/form-window-base" => (
            "200 OK",
            format!("<base target=_blank>{}", form("", to, "")),
        ),
        "/form-window-script" => {
            let sends = "type=button onclick='document.forms[0].submit()'";
            ("200 OK", form("target=other", to, sends))
        }
        "/sent" => {
            let method = first.split(' ').next()?;
            ("200 OK", format!("<title>{method} {typed}</title>words"))
        }
        "/pops" => (
            "200 OK",
            format!(
                "<title>Pops</title><script>
                    setInterval(() => window.open('{to}'), 200)
                </script>"
            ),
        ),
        "/untitled" => ("200 OK", "words".to_owned()),
        "/missing" => ("404 Not Found", "<title>Missing</title>none".to_owned()),
        "/file" => (
            "200 OK\r\nContent-Disposition: attachment; filename=file.bin",
            "bytes".to_owned(),
        ),
        "/never" => return Some(stream),
        "/speaks" => ("200 OK", speaks()),
        "/kept" => (
            "200 OK",
            "<script>let n = 0; setInterval(() => document.title = ++n, 50)</script>".to_owned(),
        ),
        "/stays" => (
            "200 OK",
            "<title>Stays</title><script>
                addEventListener('beforeunload', (event) => event.preventDefault());
                addEventListener('click', () => document.title = 'Touched');
            </script>"
                .to_owned(),
        ),
        "/asks" => ("200 OK", ASKS.to_owned()),
        _ => ("404 Not Found", String::new()),
    };
    answer(&mut stream, head, &body)
}

fn answer(stream: &mut TcpStream, head: &str, body: &str) -> Option<TcpStream> {
    let length = body.len();
    let _ = write!(
        stream,
        "HTTP/1.1 {head}\r\nContent-Type: text/html\r\nCache-Control: no-store\r\n\
         Content-Length: {length}\r\nConnection: close\r\n\r\n{body}"
    );
    None
}

/// A link to a place in the same document, whose title is where it is.
fn place() -> String {
    "<title>Place</title>
        <script>onhashchange = () => document.title = location.hash || 'Place'</script>
        <a href='#two' style='position:fixed;inset:0;width:100%;height:100%'>to two</a>
        <p id=two>words"
        .to_owned()
}

/// A form that is sent `to` by a press, with what was typed into it.
fn form(is: &str, to: &str, sends: &str) -> String {
    format!(
        "<title>Form</title><form method=post {is} action='{to}'><input name=a value=b hidden>\
         <button {sends} style='position:fixed;inset:0;width:100%;height:100%'>send</button></form>"
    )
}

/// Two words of the page's, and between them one of a frame inside it and one that is no text.
fn speaks() -> String {
    format!(
        "<script>{SPEAK}
            const says = (...what) => {{ try {{ speak(...what) }} catch {{}} }};
            onload = () => {{
                says('one');
                const frame = document.createElement('iframe');
                frame.srcdoc = `<script>{SPEAK} try {{ speak('inside') }} catch {{}}</${{''}}script>`;
                frame.onload = () => {{
                    says({{ no: 'text' }});
                    says('two');
                    document.title = 'Spoke';
                }};
                document.body.append(frame);
            }};
        </script>"
    )
}

const ASKS: &str = "<script>onload = async () => {
    const answers = [confirm('?'), String(prompt('?'))];
    alert('!');
    print();
    answers.push(document.execCommand('Print'));
    try { await window.showSaveFilePicker?.(); answers.push('NotAllowedError'); }
    catch (refused) { answers.push(refused.name); }
    navigator.geolocation.getCurrentPosition(
        () => document.title = [...answers, 'there'].join(),
        (failed) => document.title = [...answers, failed.code].join());
}</script>";
