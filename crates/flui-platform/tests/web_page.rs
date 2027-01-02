//! The life of a page the application holds, and what it may do (ADR-0597), over the scripted
//! engine: what holds here holds on every system, as the engines ask and decide nothing.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use flui_foundation::ManualClock;
use flui_foundation::geometry::Size;
use flui_foundation::sync::CrossThreadMutex;
use flui_platform::capability::{HostBridge, ProviderContext, RuntimeLocals};
use flui_platform::http::HttpUrl;
use flui_platform::launch::{LaunchResult, Launcher};
use flui_platform::native_view::{
    MountedNativeView, NativeContainer, NativeViewError, NativeViewEvents, NativeViewMounting,
    NativeViewReport,
};
use flui_platform::testing::{
    LaunchRequest, PageCall, ScriptedEngine, ScriptedLauncher, ScriptedPage,
};
use flui_platform::web_page::{
    GoingBy, GoingTo, HeldPage, Loading, NavigationDecision, NavigationEnd, PageChannel,
    PageEngine, PageMessage, PageShowing, PageStep, PageTarget, WebContent, WebPageRules, WebPages,
};
use flui_platform::{EngineValue, Unsupported, UnsupportedReason};

use crate::capability::Owner;

const HELP: &str = "https://flui.rs/help";
const GUIDE: &str = "https://flui.rs/guide";
const OTHER: &str = "https://other.example/";

fn url(address: &str) -> HttpUrl {
    HttpUrl::try_new(address).expect("a web address")
}

fn at(address: &str) -> PageTarget {
    PageTarget::Address(url(address))
}

fn is_gone(answer: NavigationDecision) -> bool {
    matches!(answer, NavigationDecision::Go(..))
}

/// An owner, an engine and the user's browser.
struct Scene {
    owner: Owner,
    engine: ScriptedEngine,
    pages: WebPages,
    browser: ScriptedLauncher,
    launcher: Launcher,
    clock: ManualClock,
}

impl Scene {
    fn over(engine: ScriptedEngine) -> Self {
        let owner = Owner::new();
        let clock = ManualClock::default();
        let pages =
            WebPages::with_clock(engine.clone(), owner.source.clone(), Rc::new(clock.clone()));
        let browser = ScriptedLauncher::new();
        browser.script().otherwise(|_| LaunchResult::Ok(()));
        let (locals, host) = (RuntimeLocals::new(), HostBridge::default());
        let context =
            ProviderContext::new(owner.source.poster(), &owner.source, &locals, &host, None);
        let launcher = Launcher::new(browser.clone(), &context);
        Self {
            owner,
            engine,
            pages,
            browser,
            launcher,
            clock,
        }
    }

    fn new() -> Self {
        Self::over(ScriptedEngine::new())
    }

    fn open(&self, target: PageTarget, rules: WebPageRules) -> HeldPage {
        let page = self.pages.open(target, rules, Some(self.launcher.clone()));
        page.expect("a short text at most")
    }

    /// `HELP` under `rules`, shown and there.
    fn shown(&self, rules: WebPageRules) -> (HeldPage, View, ScriptedPage) {
        let page = self.open(at(HELP), rules);
        let view = Self::mounted(page.showing());
        self.turns();
        let engine = self.engine.page();
        let _ = engine.take_calls();
        assert_eq!(address(&page).as_deref(), Some(HELP));
        (page, view, engine)
    }

    fn mounted(showing: PageShowing) -> View {
        Self::try_mounted(showing).expect("the page is mounted")
    }

    fn try_mounted(showing: PageShowing) -> Result<View, NativeViewError> {
        let (number, source) = showing.view().expect("it is this one's to show");
        let reports = Arc::new(CrossThreadMutex::new(Vec::new()));
        let told = Arc::clone(&reports);
        let mounted = source.mount(NativeViewMounting::new(
            NativeContainer::new(()),
            Size::new(300.0, 200.0),
            2.0,
            NativeViewEvents::new(move |report| told.lock().push(report)),
        ))?;
        Ok(View {
            showing,
            number,
            reports,
            mounted,
        })
    }

    /// Turns until nothing is owed: a report of one turn is told at the next.
    fn turns(&self) {
        for _ in 0..4 {
            self.owner.turn();
        }
    }

    fn opened_in_the_browser(&self) -> Vec<String> {
        let requests = self.browser.requests().into_iter();
        requests
            .map(|request| match request {
                LaunchRequest::OpenUri(uri) => uri.as_str().to_owned(),
                other => panic!("{other:?}"),
            })
            .collect()
    }
}

/// A native view of a page in some window.
struct View {
    showing: PageShowing,
    number: u64,
    reports: Arc<CrossThreadMutex<Vec<NativeViewReport>>>,
    mounted: Box<dyn MountedNativeView>,
}

impl View {
    fn told(&self) -> Vec<NativeViewReport> {
        std::mem::take(&mut *self.reports.lock())
    }
}

fn address(page: &HeldPage) -> Option<String> {
    match page.state().facts.shown {
        EngineValue::Is(WebContent::Address(address)) => Some(address.as_str().to_owned()),
        _ => None,
    }
}

/// Where the main frame may go, asked of a page of `https://flui.rs/help` that names
/// `https://docs.rs`.
///
/// Red-check: compare an origin by its beginning, and `https://flui.rs.other.example/` is let in.
/// ```diff
/// src/web_page/rules.rs
/// -            || self.asked_for.contains(origin)
/// +            || self.asked_for.iter().any(|asked| origin.starts_with(&**asked))
/// ```
/// Red-check: send a form to the browser as a link, and what the user typed is lost.
/// ```diff
/// src/web_page/rules.rs
/// -            GoingBy::Form | GoingBy::History | GoingBy::Reload | GoingBy::Other => {
/// +            GoingBy::Form => (None, false, true),
/// +            GoingBy::History | GoingBy::Reload | GoingBy::Other => {
/// ```
#[test]
fn a_page_goes_where_it_was_named_and_a_pressed_link_to_the_browser() {
    #[derive(Debug, PartialEq)]
    enum Goes {
        Here,
        ToTheBrowser,
        Nowhere,
    }
    use Goes::{Here, Nowhere, ToTheBrowser};
    let pressed = GoingBy::Link { pressed: true };
    let cases = [
        (GUIDE, pressed, Here),
        (GUIDE, GoingBy::Other, Here),
        (GUIDE, GoingBy::Form, Here),
        ("https://flui.rs:443/a", GoingBy::Other, Here),
        ("https://FLUI.rs/a", GoingBy::Other, Here),
        ("https://docs.rs/flui", GoingBy::Other, Here),
        ("https://flui.rs:8443/", GoingBy::Other, Nowhere),
        ("http://flui.rs/", GoingBy::Other, Nowhere),
        ("https://flui.rs.other.example/", GoingBy::Other, Nowhere),
        ("https://flui.rs@other.example/", GoingBy::Other, Nowhere),
        ("https://a.flui.rs/", GoingBy::Other, Nowhere),
        (OTHER, pressed, ToTheBrowser),
        (OTHER, GoingBy::Link { pressed: false }, Nowhere),
        (OTHER, GoingBy::Form, Nowhere),
        (OTHER, GoingBy::Other, Nowhere),
        (OTHER, GoingBy::History, Nowhere),
        ("about:blank", GoingBy::Other, Nowhere),
        ("javascript:alert(1)", pressed, Nowhere),
        ("data:text/html,hi", pressed, Nowhere),
        ("file:///etc/passwd", pressed, Nowhere),
        ("tel:112", pressed, Nowhere),
        ("", pressed, Nowhere),
    ];
    for (address, by, goes) in cases {
        let scene = Scene::new();
        let rules = WebPageRules::new().allows(&url("https://docs.rs/"));
        let (page, _view, engine) = scene.shown(rules);
        let is_here = is_gone(engine.navigate(address, by));
        scene.turns();
        let in_the_browser = scene.opened_in_the_browser();
        let went = match (is_here, in_the_browser.len()) {
            (true, 0) => Here,
            (false, 1) => ToTheBrowser,
            (false, 0) => Nowhere,
            other => panic!("{address} {by:?}: {other:?}"),
        };
        assert_eq!(went, goes, "{address} {by:?}");
        let state = page.state();
        let refused = u64::from(goes == Nowhere);
        assert_eq!(state.refusals.count, refused, "{address} {by:?}");
        assert_eq!(state.loading, Loading::Finished, "{address} {by:?}");
    }
}

/// Red-check: leave out the time between two openings.
/// ```diff
/// src/web_page/rules.rs
/// -                        .is_none_or(|at| now.saturating_duration_since(at) >= BETWEEN_OPENINGS)
/// +                        .is_none_or(|at| now.saturating_duration_since(at) < BETWEEN_OPENINGS * 2)
/// ```
#[test]
fn a_page_opens_the_browser_once_a_second_at_most() {
    let scene = Scene::new();
    let (page, _view, engine) = scene.shown(WebPageRules::new());
    for step in [0, 400, 400, 300] {
        scene.clock.advance(Duration::from_millis(step));
        assert_eq!(engine.press_link(OTHER), NavigationDecision::Stay);
        scene.turns();
    }
    assert_eq!(scene.opened_in_the_browser(), [OTHER, OTHER]);
    assert_eq!(page.state().refusals.count, 2);
}

/// The server of what the application asked for may send it on, and that origin is the page's for
/// good; a redirect of anything else is held to the rules.
///
/// Red-check: forget the origins of the last target as another is asked for, and going back is
/// refused.
/// ```diff
/// src/web_page/rules.rs
/// -        self.target = target;
/// +        if self.is_taken {
/// +            self.asked_for.retain(|asked| matches!(&target, PageTarget::Address(to) if **asked == *to.origin()));
/// +        }
/// +        self.target = target;
/// ```
#[test]
fn a_redirect_of_the_applications_own_load_names_its_origin() {
    let scene = Scene::over(ScriptedEngine::new().redirecting(HELP, OTHER));
    let page = scene.open(at(HELP), WebPageRules::new());
    let _view = Scene::mounted(page.showing());
    scene.turns();
    assert_eq!(address(&page).as_deref(), Some(OTHER));

    page.show(at(GUIDE)).expect("no text");
    scene.turns();
    assert_eq!(address(&page).as_deref(), Some(GUIDE));
    page.step(PageStep::Back);
    scene.turns();
    assert_eq!(
        address(&page).as_deref(),
        Some(OTHER),
        "back goes there again"
    );

    // Of a link the user pressed, the redirect is the link's still.
    let third = "https://third.example/";
    for (is_pressed, in_the_browser) in [(false, 0), (true, 1)] {
        let scene = Scene::over(ScriptedEngine::new().redirecting(GUIDE, third));
        let (page, _view, engine) = scene.shown(WebPageRules::new());
        let by = GoingBy::Link {
            pressed: is_pressed,
        };
        assert_eq!(engine.navigate(GUIDE, by), NavigationDecision::Stay);
        scene.turns();
        assert_eq!(scene.opened_in_the_browser().len(), in_the_browser);
        assert_eq!(page.state().loading, Loading::Idle, "nothing failed");
        assert_eq!(address(&page).as_deref(), Some(HELP));
    }
}

/// Red-check: count the refusal of what the application asked for as one of the page's own.
/// ```diff
/// src/web_page/rules.rs
/// -            return refused(text, is_own);
/// +            return refused(text, false);
/// ```
#[test]
fn a_refused_target_is_told_and_a_refused_link_only_counted() {
    let app = "shop://pay";
    let scene = Scene::over(ScriptedEngine::new().redirecting(HELP, app));
    let page = scene.open(at(HELP), WebPageRules::new());
    let _view = Scene::mounted(page.showing());
    scene.turns();
    let state = page.state();
    assert_eq!(state.loading, Loading::Refused(app.into()));
    assert_eq!(state.refusals.count, 0);
}

/// What the application hears.
///
/// Red-check: hear whoever speaks.
/// ```diff
/// src/web_page/held.rs
/// -            let origin = state.passage.hears(origin).filter(|_| state.is_of(serial));
/// +            let origin = Some(Box::<str>::from(origin));
/// ```
#[test]
fn a_page_is_heard_where_it_is_named_and_within_bounds() {
    let scene = Scene::new();
    let rules = WebPageRules::new().hears(&url("https://flui.rs/"));
    let (page, _view, engine) = scene.shown(rules);
    for origin in [
        "https://flui.rs",
        "https://flui.rs/help?a#b",
        "https://flui.rs:443",
    ] {
        engine.post_message(origin, "hi");
        let said = page.take_message().expect(origin);
        let is_so = (&*said.origin, &*said.text) == ("https://flui.rs", "hi");
        assert!(is_so, "one word for an origin on every system: {said:?}");
    }
    for origin in [
        "null",
        "",
        "http://flui.rs",
        "https://flui.rs.other.example",
        OTHER,
    ] {
        engine.post_message(origin, "hi");
        assert_eq!(page.take_message(), None, "{origin}");
    }
    assert_eq!(page.state().dropped, 0, "what is not heard is not counted");

    engine.post_message("https://flui.rs", &"a".repeat(PageMessage::MAX_LEN));
    engine.post_message("https://flui.rs", &"a".repeat(PageMessage::MAX_LEN + 1));
    assert_eq!((page.state().waiting, page.state().dropped), (1, 1));
    for _ in 0..PageMessage::MAX_WAITING {
        engine.post_message("https://flui.rs", "more");
    }
    assert_eq!((page.state().waiting, page.state().dropped), (64, 2));

    let channel = |address| match engine.navigate(address, GoingBy::Other) {
        NavigationDecision::Go(_, channel) => Some(channel),
        NavigationDecision::Stay => None,
    };
    assert_eq!(channel(GUIDE), Some(PageChannel::Open));
    page.show(at(OTHER)).expect("no text");
    assert_eq!(channel(OTHER), Some(PageChannel::Closed));
}

/// Red-check: let a text pass where none is awaited, and a page puts an empty one of nobody's in
/// its place.
/// ```diff
/// src/web_page/rules.rs
/// -                    None => return refused("about:blank", false),
/// +                    None => {}
/// ```
#[test]
fn a_text_is_shown_once_and_has_no_origin() {
    let scene = Scene::new();
    let rules = WebPageRules::new().hears(&url(HELP));
    let page = scene.open(PageTarget::Text("<p>hi".into()), rules);
    let _view = Scene::mounted(page.showing());
    scene.turns();
    assert_eq!(page.state().facts.shown, EngineValue::Is(WebContent::Text));
    let engine = scene.engine.page();
    let again = (engine.end()).may_go(GoingTo::Text, GoingBy::Other);
    assert_eq!(again, NavigationDecision::Stay);
    engine.post_message("null", "hi");
    assert_eq!(page.take_message(), None);

    let _ = engine.take_calls();
    page.step(PageStep::Reload);
    scene.turns();
    assert_eq!(
        engine.take_calls(),
        [PageCall::Go(PageTarget::Text("<p>hi".into()))],
        "an engine reloads a text as an empty page"
    );

    // Back to it from an address, which the page can.
    let refused = page.state().refusals;
    page.show(at(GUIDE)).expect("no text");
    scene.turns();
    page.step(PageStep::Back);
    scene.turns();
    assert_eq!(page.state().facts.shown, EngineValue::Is(WebContent::Text));
    assert_eq!(page.state().refusals, refused);
    // The target is the address now, and a reload stays at the text.
    let _ = engine.take_calls();
    page.step(PageStep::Reload);
    scene.turns();
    assert_eq!(engine.take_calls(), [PageCall::Step(PageStep::Reload)]);
    let reload = (engine.end()).may_go(GoingTo::Text, GoingBy::Reload);
    assert_eq!(reload, NavigationDecision::Stay, "it would come empty");
    scene.turns();
    assert_eq!(page.state().facts.shown, EngineValue::Is(WebContent::Text));
    assert_eq!(page.state().refusals, refused, "nothing was refused");

    // The limit counts UTF-16.
    let longest = "ж".repeat(HeldPage::MAX_TEXT_LEN / 2);
    page.show(PageTarget::Text(longest.as_str().into()))
        .expect("the longest text");
    let longer = PageTarget::Text(format!("{longest}a").into());
    assert!(page.show(longer).is_err());
}

/// Nothing is asked of an engine before the page is shown, and it is given what was asked last.
///
/// Red-check: call an engine that is not there yet.
/// ```diff
/// src/web_page/held.rs
/// -            let page = state.live_engine().filter(|_| state.is_go_owed);
/// +            let page = state.page.clone().filter(|_| state.is_go_owed);
/// ```
#[test]
fn an_engine_is_given_what_was_asked_for_last() {
    let scene = Scene::over(ScriptedEngine::new().slow());
    let page = scene.open(at(HELP), WebPageRules::new());
    page.step(PageStep::Back);
    scene.turns();
    assert_eq!(scene.engine.pages().len(), 0);
    assert_eq!(page.state().engine, PageEngine::None);

    let _view = Scene::mounted(page.showing());
    page.show(at(GUIDE)).expect("no text");
    page.show(at(OTHER)).expect("no text");
    scene.turns();
    let engine = scene.engine.page();
    assert_eq!(
        engine.take_calls(),
        [PageCall::Placed],
        "it is not there yet"
    );
    assert_eq!(page.state().engine, PageEngine::Making);
    engine.finish_opening();
    assert_eq!(engine.take_calls(), [], "nothing inside the engine's call");
    scene.turns();
    assert_eq!(engine.take_calls(), [PageCall::Go(at(OTHER))]);
    assert_eq!(address(&page).as_deref(), Some(OTHER));
}

/// An engine that asks turns after it was told, as WebKit does, asks of what was given up or
/// replaced by then too.
///
/// Red-check: forget what was given up, and a stopped page comes.
/// ```diff
/// src/web_page/rules.rs
/// -            handed_target.is_given_up = true;
/// ```
/// Red-check: let a stopped load name the origin its server sends it to.
/// ```diff
/// src/web_page/rules.rs
/// -            GoingBy::Redirect(of) => (Some(of), self.own == Some(of), self.pressed == Some(of)),
/// +            GoingBy::Redirect(of) => (Some(of), true, self.pressed == Some(of)),
/// ```
#[test]
fn what_an_engine_asks_late_goes_only_where_it_is_asked_for_still() {
    let scene = Scene::over(ScriptedEngine::new().late());
    let page = scene.open(at(HELP), WebPageRules::new());
    let _view = Scene::mounted(page.showing());
    scene.turns();
    let engine = scene.engine.page();
    let stops = || {
        page.step(PageStep::Stop);
        scene.turns();
    };
    let is_idle = || (page.state().loading, page.state().refusals.count) == (Loading::Idle, 0);

    stops();
    assert_eq!(
        engine.begin_navigation(HELP, GoingBy::Other),
        NavigationDecision::Stay
    );
    scene.turns();
    assert!(is_idle(), "{:?}", page.state());

    // It is asked for once more, and stopped on its way.
    page.step(PageStep::Reload);
    scene.turns();
    let NavigationDecision::Go(asked_for, _) = engine.begin_navigation(HELP, GoingBy::Other) else {
        panic!("the application asks for it");
    };
    stops();
    let sent_on = GoingTo::Address(OTHER);
    let sent_on = (engine.end()).may_go(sent_on, GoingBy::Redirect(asked_for));
    assert_eq!(sent_on, NavigationDecision::Stay);

    // A text replaces the first while the page is on its way back to that one.
    let asks = |by| is_gone(engine.end().may_go(GoingTo::Text, by));
    let shows = |text: &str| {
        let text = PageTarget::Text(text.into());
        page.show(text).expect("a short text");
        scene.turns();
    };
    shows("one");
    assert!(asks(GoingBy::Other));
    shows("two");
    assert!(asks(GoingBy::History), "to the first one");
    assert!(asks(GoingBy::Other), "the second one");
    assert!(!asks(GoingBy::Other), "a page's own");

    // An address handed over between two texts asks for itself alone.
    page.show(at(GUIDE)).expect("no text");
    scene.turns();
    assert!(!asks(GoingBy::Other), "a page's own again");
    let NavigationDecision::Go(asked_for, _) = engine.begin_navigation(GUIDE, GoingBy::Other)
    else {
        panic!("the application asks for it");
    };
    let sent_on = GoingTo::Address(OTHER);
    let sent_on = (engine.end()).may_go(sent_on, GoingBy::Redirect(asked_for));
    assert!(is_gone(sent_on), "its server's word");
    shows("three");
    page.show(at(HELP)).expect("no text");
    scene.turns();
    assert!(asks(GoingBy::Other), "of the third text, later");

    // Given up for something else, and asked about after that.
    page.step(PageStep::Stop);
    shows("four");
    assert_eq!(
        engine.begin_navigation(HELP, GoingBy::Other),
        NavigationDecision::Stay
    );
}

/// Red-check: follow every report, and the end of the first address is the second one's.
/// ```diff
/// src/web_page/held.rs
/// -            if state.followed != Some(navigation) {
/// +            if state.followed.is_none() {
/// @@
/// -        if self.followed.is_none_or(|followed| followed <= navigation) {
/// +        if true {
/// ```
#[test]
fn what_an_engine_says_of_a_replaced_navigation_changes_nothing() {
    let scene = Scene::new();
    let (page, _view, engine) = scene.shown(WebPageRules::new());
    let go = |address| match engine.begin_navigation(address, GoingBy::Other) {
        NavigationDecision::Go(navigation, _) => navigation,
        NavigationDecision::Stay => panic!("{address}"),
    };
    let (first, second) = (go(GUIDE), go(HELP));
    assert_eq!(page.state().loading, Loading::Started);
    engine
        .end()
        .ended(first, NavigationEnd::Failed("cancelled"));
    engine.end().began(first);
    assert_eq!(page.state().loading, Loading::Started);
    engine.end().ended(second, NavigationEnd::Finished);
    assert_eq!(page.state().loading, Loading::Finished);

    // A link to a place in the same document is let go and never begins.
    let started = go(GUIDE);
    let place = engine.end().may_go(
        GoingTo::Address("https://flui.rs/help#top"),
        GoingBy::Link { pressed: true },
    );
    assert!(is_gone(place));
    engine.end().ended(started, NavigationEnd::Finished);
    assert_eq!(page.state().loading, Loading::Finished);

    // One that was let go before the end of the one before it was told begins after that.
    let first = go(GUIDE);
    let answer = (engine.end()).may_go(GoingTo::Address(HELP), GoingBy::Other);
    let NavigationDecision::Go(second, _) = answer else {
        panic!("it may go there");
    };
    engine.end().ended(first, NavigationEnd::GivenUp);
    engine.end().began(second);
    assert_eq!(page.state().loading, Loading::Started);
    engine
        .end()
        .ended(second, NavigationEnd::Failed("no answer"));
    assert_eq!(page.state().loading, Loading::Failed("no answer".into()));

    let stopped = go(GUIDE);
    page.step(PageStep::Stop);
    assert_eq!(page.state().loading, Loading::Idle);
    engine
        .end()
        .ended(stopped, NavigationEnd::Failed("stopped"));
    assert_eq!(page.state().loading, Loading::Idle);
}

/// The one who came last has the page. A window drops its view a frame after the page went on to
/// another, which takes nothing from that one.
///
/// Red-check: have the drop of any view place the page nowhere, and the second one's page rests.
/// ```diff
/// src/web_page/held.rs
/// -            if (state.placing.as_ref()).is_none_or(|placing| placing.number != number) {
/// +            if state.placing.is_none() {
/// ```
#[test]
fn a_page_goes_to_whoever_shows_it_last_and_back() {
    let scene = Scene::new();
    let (page, first, engine) = scene.shown(WebPageRules::new());
    let told = first.told();
    assert_eq!(told, [NativeViewReport::Ready]);
    let number = first.number;

    let showing = page.showing();
    assert!(first.showing.view().is_none());
    let second = Scene::mounted(showing);
    assert_eq!(
        second.told(),
        [NativeViewReport::Ready],
        "it has something to show"
    );
    let View {
        showing: waits,
        mounted: old,
        ..
    } = first;
    drop(old);
    assert_eq!(engine.take_calls(), [PageCall::Placed]);

    let View {
        showing, mounted, ..
    } = second;
    drop(showing);
    let back = Scene::mounted(waits);
    assert_ne!(back.number, number, "the window may still have the first");
    drop(mounted);
    assert_eq!(engine.take_calls(), [PageCall::Placed]);

    drop(back);
    assert_eq!(engine.take_calls(), [PageCall::Rested]);
    assert_eq!(address(&page).as_deref(), Some(HELP), "it is kept");
    drop(page);
    assert_eq!(engine.take_calls(), [PageCall::Dropped]);
}

/// Red-check: make another engine's page wherever one was lost, and a page that kills its engine
/// is loaded in a loop.
/// ```diff
/// src/web_page/held.rs
/// -        self.was_lost_in_sight = placing.is_some() && matches!(now, PageEngine::Lost(_));
/// +        self.was_lost_in_sight = false;
/// ```
#[test]
fn a_page_lost_in_sight_waits_for_the_application_and_one_at_rest_for_its_showing() {
    let scene = Scene::new();
    let (page, view, engine) = scene.shown(WebPageRules::new());
    let _ = view.told();
    engine.end().lost("the process ended");
    let gone = NativeViewError::Platform("the process ended".to_owned());
    assert_eq!(view.told(), [NativeViewReport::Failed(gone)]);
    assert!(view.showing.view().is_none(), "the placeholder stays");
    scene.turns();
    assert_eq!(
        page.state().engine,
        PageEngine::Lost("the process ended".into())
    );
    assert_eq!(engine.take_calls(), [PageCall::Dropped]);
    // It is gone, whatever it says.
    engine.end().made();
    assert_eq!(engine.press_link(GUIDE), NavigationDecision::Stay);

    page.step(PageStep::Reload);
    let View {
        showing,
        number,
        mounted,
        ..
    } = view;
    let (other, _) = showing.view().expect("the application asked for it");
    assert_ne!(
        other, number,
        "another view, as the first one is gone for good"
    );
    drop(mounted);
    let view = Scene::mounted(showing);
    scene.turns();
    assert_eq!(address(&page).as_deref(), Some(HELP));

    let View {
        showing, mounted, ..
    } = view;
    drop(mounted);
    let engine = scene.engine.page();
    assert!(is_gone(engine.press_link(GUIDE)));
    engine.end().lost("the system took it");
    let _view = Scene::mounted(showing);
    scene.turns();
    assert_eq!(scene.engine.pages().len(), 3);
    assert_eq!(
        address(&page).as_deref(),
        Some(HELP),
        "its target, not where it was"
    );
}

/// Red-check: call the engine outside `catch`.
/// ```diff
/// src/held_engine.rs
/// -        catch(|| call(made))
/// +        let answer = call(made);
/// +        catch(|| answer)
/// ```
#[test]
fn an_engine_that_panics_is_lost_and_another_one_made() {
    let scene = Scene::new();
    let (page, view, _) = scene.shown(WebPageRules::new());
    scene.engine.panic_next();
    page.step(PageStep::Back);
    assert!(matches!(page.state().engine, PageEngine::Lost(_)));
    page.show(at(GUIDE)).expect("no text");
    let _view = Scene::mounted(view.showing);
    scene.turns();
    assert_eq!(address(&page).as_deref(), Some(GUIDE));

    // In the call that mounts it.
    let scene = Scene::new();
    let page = scene.open(at(HELP), WebPageRules::new());
    scene.engine.panic_next();
    assert!(Scene::try_mounted(page.showing()).is_err());
}

#[test]
fn a_page_no_engine_makes_says_why() {
    let why = Unsupported::new(UnsupportedReason::NotOnThisDevice);
    let (guarded, anywhere) = (WebPageRules::new(), WebPageRules::new().anywhere());
    for (engine, rules, answer) in [
        (
            ScriptedEngine::new().refusing(why),
            guarded.clone(),
            PageEngine::Refused(why),
        ),
        (
            ScriptedEngine::new().blind(),
            guarded,
            PageEngine::Unguarded,
        ),
        (ScriptedEngine::new().blind(), anywhere, PageEngine::Live),
    ] {
        let scene = Scene::over(engine);
        let page = scene.open(at(HELP), rules);
        let mounted = Scene::try_mounted(page.showing());
        scene.turns();
        let is_live = answer == PageEngine::Live;
        assert_eq!(page.state().engine, answer);
        assert_eq!(mounted.is_ok(), is_live);
        assert_eq!(page.showing().view().is_some(), is_live);
    }
}

/// A window that makes no view, or loses one, says so to nobody but its widget.
#[test]
fn a_page_whose_window_lost_the_view_says_why() {
    let why = Unsupported::new(UnsupportedReason::NotYetOnThisHost);
    let scene = Scene::new();
    let page = scene.open(at(HELP), WebPageRules::new());
    let showing = page.showing();
    let (number, _) = showing.view().expect("it is this one's to show");
    showing.went(number - 1, &why.into());
    assert_eq!(page.state().engine, PageEngine::None, "of an older view");
    showing.went(number, &why.into());
    assert_eq!(page.state().engine, PageEngine::Refused(why));
    assert!(showing.view().is_none());

    let (page, view, engine) = scene.shown(WebPageRules::new());
    let View {
        showing,
        number,
        mounted,
        ..
    } = view;
    drop(mounted);
    showing.went(number, &NativeViewError::Platform("no surface".to_owned()));
    scene.turns();
    assert_eq!(page.state().engine, PageEngine::Lost("no surface".into()));
    assert_eq!(engine.take_calls(), [PageCall::Rested, PageCall::Dropped]);
    assert!(showing.view().is_none(), "no view after view");
    page.step(PageStep::Reload);
    assert!(showing.view().is_some());
}

/// Red-check: refuse the page wherever it is shown.
/// ```diff
/// src/web_page/held.rs
/// -        last_first.find(|showing| showing.refused.is_none())
/// +        last_first.next().filter(|showing| showing.refused.is_none())
/// ```
#[test]
fn a_window_without_native_views_leaves_the_page_to_another() {
    let why = Unsupported::new(UnsupportedReason::NotYetOnThisHost);
    let scene = Scene::new();
    let (page, view, engine) = scene.shown(WebPageRules::new());
    let there = page.showing();
    let (number, _) = there.view().expect("it began last");
    there.went(number, &why.into());
    scene.turns();
    assert!(there.view().is_none());
    assert_eq!(page.state().engine, PageEngine::Live);
    let shows_it = Scene::mounted(view.showing);
    drop(view.mounted);
    scene.turns();
    assert_eq!(engine.take_calls(), [PageCall::Placed], "it is as it was");

    drop(shows_it);
    scene.turns();
    assert_eq!(page.state().engine, PageEngine::Refused(why));
    drop(there);
    assert_eq!(page.state().engine, PageEngine::Live, "at rest");
}

/// Red-check: tell the engine of the label as it is set alone, and a page has the name of the
/// widget that is gone.
/// ```diff
/// src/web_page/held.rs
/// -        self.tell_the_label();
/// -        let page = self.state.borrow().page.clone();
/// +        let page = self.state.borrow().page.clone();
/// ```
#[test]
fn a_page_has_the_label_of_the_one_who_shows_it() {
    let scene = Scene::new();
    let (page, first, engine) = scene.shown(WebPageRules::new());
    let labels = || {
        let calls = engine.take_calls().into_iter();
        let labels = calls.filter_map(|call| match call {
            PageCall::Labelled(label) => Some(label),
            _ => None,
        });
        labels.collect::<Vec<_>>()
    };
    assert_eq!(labels(), [""; 0]);
    first.showing.label("Help");
    first.showing.label("Help");
    assert_eq!(labels(), ["Help"]);
    let second = page.showing();
    second.label("Help, larger");
    first.showing.label("Help, smaller");
    let second = Scene::mounted(second);
    assert_eq!(labels(), ["Help, larger"]);
    drop(second);
    let _back = Scene::mounted(first.showing);
    assert_eq!(labels(), ["Help, smaller"]);
}

/// A listener hears of a change at a turn of the owner, once for all of that turn's.
#[test]
fn a_change_is_told_once_at_the_owners_turn() {
    let scene = Scene::new();
    let (page, _view, engine) = scene.shown(WebPageRules::new());
    let told = Rc::new(std::cell::Cell::new(0));
    let heard = Rc::clone(&told);
    let _following = page.follow(move |_| heard.set(heard.get() + 1));
    for _ in 0..10 {
        assert!(is_gone(engine.press_link(GUIDE)));
    }
    assert_eq!(told.get(), 0);
    scene.owner.turn();
    scene.owner.turn();
    assert_eq!(told.get(), 1);
}

/// The longest address that is kept of a refusal ends between two characters.
#[test]
fn a_long_refused_address_is_cut() {
    let scene = Scene::new();
    let (page, _view, engine) = scene.shown(WebPageRules::new());
    let long = format!("ab:{}", "ж".repeat(5000));
    assert_eq!(
        engine.navigate(&long, GoingBy::Other),
        NavigationDecision::Stay
    );
    let last = page.state().refusals.last.expect("one was refused");
    assert_eq!(last.len(), 2047);
}
