//! The presentation's URL owner (ADR-0330 §5) through a headless host: a
//! [`NavigationIntent`] addressed to one window reaches the outermost
//! `Router` of that window's tree, as a URL the platform opens for it does.
//!
//! # Scenarios
//!
//! Each window has its own owner; a tree without a Router has none; a path no
//! route matches reaches `on_unknown` and leaves the stack; a `Pop` honours the
//! page's `PopScope`; an intent that arrives inside another edit, inside its
//! own parse or during a build is refused; an unmounted Router lets go of its
//! hook; and when the owning Router leaves, a sibling Router takes the URL over.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use flui_foundation::ChangeNotifier;
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_view::CloseReason;
use flui_view::navigation::{NavigationIntent, NavigationOp, NavigationRefused, RouteParseError};
use flui_view::navigation::{OpenDeclarations, OpenUrlRefused, OpenedUrl};
use flui_widgets::prelude::*;
use flui_widgets::{AnimatedBuilder, PopOutcome, PopScope, Restore, SizedBox, Stack};

const FRAME: Duration = Duration::from_millis(50);

/// What the URL-owner slot warns when a second Router claims it.
const CLAIM_WARNING: &str = "claim one presentation's URL";

#[derive(Routable, Debug, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    #[route("/note/:id")]
    Note { id: u32 },
}

/// The handle of the Router a page was built under, captured from its page
/// builder.
type Captured<R> = Rc<RefCell<Option<RouterHandle<R>>>>;

fn path(location: &str) -> RoutePath {
    RoutePath::parse(location).expect("a valid location")
}

fn push(location: &str) -> NavigationIntent {
    NavigationIntent::new(NavigationOp::Push(path(location)))
}

fn go(location: &str) -> NavigationIntent {
    NavigationIntent::new(NavigationOp::Go(path(location)))
}

/// A Router whose pages are empty boxes and which hands its handle to
/// `captured` each time it builds one.
fn router<R: Routable>(initial: R, captured: &Captured<R>) -> Router<R> {
    let captured = Rc::clone(captured);
    Router::new(initial, move |_route: &R, ctx: &dyn BuildContext| {
        *captured.borrow_mut() = Router::<R>::of(ctx).ok();
        SizedBox::new(10.0, 10.0).into_view().boxed()
    })
}

fn stack<R: Routable>(captured: &Captured<R>) -> Vec<R> {
    captured
        .borrow()
        .as_ref()
        .expect("the Router built a page")
        .stack()
}

fn settle(host: &mut HeadlessHost) {
    for _ in 0..10 {
        let _ = host.pump(FRAME);
    }
}

#[test]
pub(crate) fn an_intent_reaches_only_the_router_of_its_window() {
    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let first = host.primary_window();
    let second = host.open_window(HeadlessWindow::new(400, 400));
    let first_router = Captured::default();
    let second_router = Captured::default();
    host.attach(&router(AppRoute::Home, &first_router))
        .expect("a fresh window");
    host.attach_to(second, &router(AppRoute::Home, &second_router))
        .expect("a fresh window");
    settle(&mut host);

    assert_eq!(host.navigate(second, push("/note/7")), Ok(()));
    assert_eq!(
        stack(&second_router),
        [AppRoute::Home, AppRoute::Note { id: 7 }]
    );
    assert_eq!(stack(&first_router), [AppRoute::Home], "the other window");

    assert_eq!(host.navigate(first, go("/note/3")), Ok(()));
    settle(&mut host);
    assert_eq!(
        stack(&first_router),
        [AppRoute::Home, AppRoute::Note { id: 3 }]
    );
    assert_eq!(
        stack(&second_router),
        [AppRoute::Home, AppRoute::Note { id: 7 }],
        "the other window"
    );

    assert_eq!(
        host.navigate(first, NavigationIntent::new(NavigationOp::Pop)),
        Ok(())
    );
    assert_eq!(stack(&first_router), [AppRoute::Home]);
    assert_eq!(
        host.navigate(first, NavigationIntent::new(NavigationOp::Pop)),
        Err(NavigationRefused::NothingToPop),
        "the last page stays and the platform handles the Back"
    );
    settle(&mut host);
}

#[test]
pub(crate) fn a_window_without_a_router_has_no_url_owner() {
    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let second = host.open_window(HeadlessWindow::new(400, 400));
    host.attach(&SizedBox::new(10.0, 10.0))
        .expect("a fresh window");
    host.attach_to(second, &SizedBox::new(10.0, 10.0))
        .expect("a fresh window");
    settle(&mut host);

    assert_eq!(
        host.navigate(host.primary_window(), push("/note/1")),
        Err(NavigationRefused::NoUrlOwner)
    );
    assert!(host.request_close(second, CloseReason::Owner));
    assert_eq!(
        host.navigate(second, push("/note/1")),
        Err(NavigationRefused::NoPresentation),
        "a closed window"
    );
}

#[test]
pub(crate) fn an_unmatched_path_reaches_on_unknown_and_leaves_the_stack() {
    let host = Rc::new(RefCell::new(HeadlessHost::new(HeadlessWindow::new(
        400, 400,
    ))));
    let window = host.borrow().primary_window();
    let captured = Captured::default();
    let unknown = Rc::new(RefCell::new(Vec::new()));
    let redirected = Rc::new(RefCell::new(None));
    // The hook redirects to a page of its own: it runs with no borrow of the
    // Router held, so it may navigate.
    let weak: Weak<RefCell<HeadlessHost>> = Rc::downgrade(&host);
    let hook = {
        let unknown = Rc::clone(&unknown);
        let redirected = Rc::clone(&redirected);
        move |path: &RoutePath| {
            unknown.borrow_mut().push(path.clone());
            let host = weak.upgrade().expect("the host outlives its tree");
            *redirected.borrow_mut() = Some(host.borrow().navigate(window, push("/note/404")));
        }
    };
    host.borrow()
        .attach(&router(AppRoute::Home, &captured).on_unknown(hook))
        .expect("a fresh window");
    settle(&mut host.borrow_mut());

    let missing = path("/settings/display");
    let refused = host.borrow().navigate(window, push(missing.as_str()));
    assert_eq!(refused, Err(NavigationRefused::NoMatch(missing.clone())));
    assert_eq!(*unknown.borrow(), std::slice::from_ref(&missing));
    assert_eq!(*redirected.borrow(), Some(Ok(())), "the hook navigated");
    assert_eq!(
        stack(&captured),
        [AppRoute::Home, AppRoute::Note { id: 404 }]
    );

    // A parameter that does not parse is no match either, and `go` reports it
    // the same way.
    let bad = path("/note/seven");
    let refused = host.borrow().navigate(window, go(bad.as_str()));
    assert_eq!(refused, Err(NavigationRefused::NoMatch(bad.clone())));
    assert_eq!(*unknown.borrow(), [missing, bad]);
    settle(&mut host.borrow_mut());
}

thread_local! {
    // Run once by the next comparison of two `EqRoute`s.
    #[cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local, reason = "Const initializer; Android std macro false positive: https://github.com/rust-lang/rust-clippy/issues/13422"))]
    static ON_EQ: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    // Run once by the next parse of an `EqRoute`.
    #[cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local, reason = "Const initializer; Android std macro false positive: https://github.com/rust-lang/rust-clippy/issues/13422"))]
    static ON_PARSE: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    // How many times an `EqRoute` was asked for its path.
    static PATHS_ASKED: Cell<usize> = const { Cell::new(0) };
}

/// A route whose comparison and parse run test hooks: `go` compares the stack it
/// opens with the current one in the middle of its edit, and an intent
/// parses its path inside its own.
#[derive(Debug, Clone)]
enum EqRoute {
    Home,
    Note(u32),
}

impl PartialEq for EqRoute {
    fn eq(&self, other: &Self) -> bool {
        let hook = ON_EQ.with(|slot| slot.borrow_mut().take());
        if let Some(hook) = hook {
            hook();
        }
        match (self, other) {
            (Self::Home, Self::Home) => true,
            (Self::Note(a), Self::Note(b)) => a == b,
            _ => false,
        }
    }
}

impl Routable for EqRoute {
    fn to_path(&self) -> RoutePath {
        PATHS_ASKED.with(|asked| asked.set(asked.get() + 1));
        match self {
            Self::Home => RoutePath::root(),
            Self::Note(id) => RoutePath::root().join("note").join(id),
        }
    }

    fn from_path(path: &RoutePath) -> Result<Self, RouteParseError> {
        let hook = ON_PARSE.with(|slot| slot.borrow_mut().take());
        if let Some(hook) = hook {
            hook();
        }
        let segments: Vec<_> = path.segments().collect();
        match segments.as_slice() {
            [] => Ok(Self::Home),
            [note, id] if note == "note" => id
                .parse()
                .map(Self::Note)
                .map_err(|_| RouteParseError::NoMatch { path: path.clone() }),
            _ => Err(RouteParseError::NoMatch { path: path.clone() }),
        }
    }
}

#[test]
pub(crate) fn an_intent_inside_another_edit_is_refused_as_busy() {
    let host = Rc::new(RefCell::new(HeadlessHost::new(HeadlessWindow::new(
        400, 400,
    ))));
    let window = host.borrow().primary_window();
    let captured = Captured::default();
    host.borrow()
        .attach(&router(EqRoute::Home, &captured))
        .expect("a fresh window");
    settle(&mut host.borrow_mut());

    let inner = Rc::new(RefCell::new(None));
    {
        let host = Rc::downgrade(&host);
        let inner = Rc::clone(&inner);
        let hook: Box<dyn FnOnce()> = Box::new(move || {
            let host = host.upgrade().expect("the host is alive");
            *inner.borrow_mut() = Some(host.borrow().navigate(window, push("/note/9")));
        });
        ON_EQ.with(|slot| *slot.borrow_mut() = Some(hook));
    }
    let outer = host.borrow().navigate(window, go("/note/3"));
    ON_EQ.with(|slot| slot.borrow_mut().take());

    assert_eq!(*inner.borrow(), Some(Err(NavigationRefused::Busy)));
    assert_eq!(outer, Ok(()), "the edit in progress commits");
    assert_eq!(stack(&captured), [EqRoute::Home, EqRoute::Note(3)]);
    assert_eq!(
        host.borrow().navigate(window, push("/note/9")),
        Ok(()),
        "the owner takes the next intent"
    );
    settle(&mut host.borrow_mut());
}

#[test]
pub(crate) fn a_sibling_router_takes_the_url_over_when_the_owner_leaves() {
    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let window = host.primary_window();
    let first = Captured::default();
    let second = Captured::default();
    let show_first = Rc::new(Cell::new(true));
    let toggle = Rc::new(ChangeNotifier::new());
    let root = {
        let (first, second, show_first) = (
            Rc::clone(&first),
            Rc::clone(&second),
            Rc::clone(&show_first),
        );
        AnimatedBuilder::new(
            Rc::clone(&toggle) as Rc<dyn flui_foundation::Listenable>,
            move || {
                // The first child changes type when the first Router leaves, so
                // the second keeps its element and its state.
                let lead = if show_first.get() {
                    router(AppRoute::Home, &first).into_view().boxed()
                } else {
                    SizedBox::new(10.0, 10.0).into_view().boxed()
                };
                Stack::new(vec![
                    lead,
                    router(AppRoute::Home, &second).into_view().boxed(),
                ])
            },
        )
    };
    let ((), log) = flui_testing::log_capture::capture(|| {
        host.attach(&root).expect("a fresh window");
        settle(&mut host);
    });
    assert_eq!(
        log.count_containing(CLAIM_WARNING),
        1,
        "two siblings claim the URL: {log}"
    );

    assert_eq!(host.navigate(window, push("/note/1")), Ok(()));
    assert_eq!(stack(&first), [AppRoute::Home, AppRoute::Note { id: 1 }]);
    assert_eq!(
        stack(&second),
        [AppRoute::Home],
        "the first mounted owns it"
    );

    show_first.set(false);
    toggle.notify_listeners();
    settle(&mut host);
    assert_eq!(host.navigate(window, push("/note/2")), Ok(()));
    assert_eq!(stack(&second), [AppRoute::Home, AppRoute::Note { id: 2 }]);
    settle(&mut host);
}

#[test]
pub(crate) fn a_router_inside_a_page_does_not_own_the_url() {
    #[derive(Routable, Debug, Clone, PartialEq)]
    enum Tab {
        #[route("/")]
        Inbox,
        #[route("/note/:id")]
        Note { id: u32 },
    }

    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let window = host.primary_window();
    let outer = Captured::<AppRoute>::default();
    let inner = Captured::<Tab>::default();
    let outer_router = {
        let (outer, inner) = (Rc::clone(&outer), Rc::clone(&inner));
        Router::new(
            AppRoute::Home,
            move |route: &AppRoute, ctx: &dyn BuildContext| {
                *outer.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
                match route {
                    AppRoute::Home => router(Tab::Inbox, &inner).into_view().boxed(),
                    AppRoute::Note { .. } => SizedBox::new(10.0, 10.0).into_view().boxed(),
                }
            },
        )
    };
    let ((), log) = flui_testing::log_capture::capture(|| {
        host.attach(&outer_router).expect("a fresh window");
        settle(&mut host);
    });
    assert_eq!(stack(&inner), [Tab::Inbox], "the inner Router is mounted");
    assert_eq!(
        log.count_containing(CLAIM_WARNING),
        0,
        "the inner Router makes no claim: {log}"
    );

    // Both route types match the path; the outer Router owns it.
    assert_eq!(host.navigate(window, push("/note/5")), Ok(()));
    assert_eq!(stack(&outer), [AppRoute::Home, AppRoute::Note { id: 5 }]);
    assert_eq!(stack(&inner), [Tab::Inbox]);
    settle(&mut host);
}

#[test]
pub(crate) fn a_parser_that_navigates_again_is_refused_as_busy() {
    let host = Rc::new(RefCell::new(HeadlessHost::new(HeadlessWindow::new(
        400, 400,
    ))));
    let window = host.borrow().primary_window();
    let captured = Captured::default();
    host.borrow()
        .attach(&router(EqRoute::Home, &captured))
        .expect("a fresh window");
    settle(&mut host.borrow_mut());

    let inner = Rc::new(RefCell::new(None));
    {
        let host = Rc::downgrade(&host);
        let inner = Rc::clone(&inner);
        let hook: Box<dyn FnOnce()> = Box::new(move || {
            let host = host.upgrade().expect("the host is alive");
            *inner.borrow_mut() = Some(host.borrow().navigate(window, push("/note/9")));
        });
        ON_PARSE.with(|slot| *slot.borrow_mut() = Some(hook));
    }
    let outer = host.borrow().navigate(window, push("/note/3"));
    ON_PARSE.with(|slot| slot.borrow_mut().take());

    assert_eq!(*inner.borrow(), Some(Err(NavigationRefused::Busy)));
    assert_eq!(outer, Ok(()));
    assert_eq!(stack(&captured), [EqRoute::Home, EqRoute::Note(3)]);
    settle(&mut host.borrow_mut());
}

#[test]
pub(crate) fn an_intent_during_a_build_is_busy_before_it_is_parsed() {
    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let captured = Captured::default();
    let unknown = Rc::new(Cell::new(0));
    let answers = Rc::new(RefCell::new(Vec::new()));
    // A sibling of the Router: it reaches the slot the Router owns and
    // navigates while it builds.
    let sibling = NavigatesInBuild {
        answers: Rc::clone(&answers),
    };
    let owner = {
        let unknown = Rc::clone(&unknown);
        router(AppRoute::Home, &captured).on_unknown(move |_: &RoutePath| {
            unknown.set(unknown.get() + 1);
        })
    };
    host.attach(&Stack::new(vec![
        owner.into_view().boxed(),
        sibling.into_view().boxed(),
    ]))
    .expect("a fresh window");
    settle(&mut host);

    assert_eq!(
        *answers.borrow(),
        [Err(NavigationRefused::Busy), Err(NavigationRefused::Busy)]
    );
    assert_eq!(unknown.get(), 0, "no hook ran during the build");
    assert_eq!(stack(&captured), [AppRoute::Home]);
}

#[test]
pub(crate) fn a_pop_intent_honours_the_pages_pop_scope() {
    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let window = host.primary_window();
    let captured = Captured::<AppRoute>::default();
    let invoked = Rc::new(RefCell::new(Vec::new()));
    let guarded = {
        let (captured, invoked) = (Rc::clone(&captured), Rc::clone(&invoked));
        Router::new(
            AppRoute::Home,
            move |route: &AppRoute, ctx: &dyn BuildContext| {
                *captured.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
                let page = SizedBox::new(10.0, 10.0);
                match route {
                    AppRoute::Home => page.into_view().boxed(),
                    AppRoute::Note { .. } => {
                        let invoked = Rc::clone(&invoked);
                        PopScope::new(page)
                            .can_pop(false)
                            .on_pop_invoked(move |_ctx, pop| {
                                invoked.borrow_mut().push(pop.outcome());
                            })
                            .into_view()
                            .boxed()
                    }
                }
            },
        )
    };
    host.attach(&guarded).expect("a fresh window");
    settle(&mut host);
    assert_eq!(host.navigate(window, push("/note/1")), Ok(()));
    settle(&mut host);

    assert_eq!(
        host.navigate(window, NavigationIntent::new(NavigationOp::Pop)),
        Ok(()),
        "the veto handled the Back"
    );
    settle(&mut host);
    assert_eq!(stack(&captured), [AppRoute::Home, AppRoute::Note { id: 1 }]);
    assert_eq!(
        *invoked.borrow(),
        [PopOutcome::Refused],
        "the scope heard the refused pop"
    );
}

#[test]
pub(crate) fn an_unmounted_router_lets_go_of_its_unknown_hook() {
    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let captured = Captured::<AppRoute>::default();
    let token = Rc::new(());
    let kept = Rc::downgrade(&token);
    let show = Rc::new(Cell::new(true));
    let toggle = Rc::new(ChangeNotifier::new());
    let root = {
        let show = Rc::clone(&show);
        // The hook holds the cell the Router's own handle is captured in: a
        // cycle through the Router's shared state.
        let held = Rc::clone(&captured);
        let owner = router(AppRoute::Home, &captured).on_unknown(move |_: &RoutePath| {
            let _ = (&token, &held);
        });
        AnimatedBuilder::new(
            Rc::clone(&toggle) as Rc<dyn flui_foundation::Listenable>,
            move || {
                if show.get() {
                    owner.clone().into_view().boxed()
                } else {
                    SizedBox::new(10.0, 10.0).into_view().boxed()
                }
            },
        )
    };
    host.attach(&root).expect("a fresh window");
    settle(&mut host);
    assert!(captured.borrow().is_some(), "the Router built its page");

    show.set(false);
    toggle.notify_listeners();
    settle(&mut host);
    drop((host, root, captured));
    assert!(
        kept.upgrade().is_none(),
        "the unmounted Router released its hook and the cycle through it"
    );
}

/// What each navigation answered.
type Answers = Rc<RefCell<Vec<Result<(), NavigationRefused>>>>;

/// Navigates through its presentation's URL-owner slot each time it builds,
/// to a path no route matches and to one a route does, and records the
/// answers.
#[derive(Clone, Debug, StatefulView)]
struct NavigatesInBuild {
    answers: Answers,
}

#[derive(Debug)]
struct NavigatesInBuildState {
    slot: flui_view::__runtime::UrlOwnerSlot,
}

impl StatefulView for NavigatesInBuild {
    type State = NavigatesInBuildState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        NavigatesInBuildState {
            slot: ctx
                .url_owner()
                .expect("the runtime installs the presentation's slot"),
        }
    }
}

impl ViewState<NavigatesInBuild> for NavigatesInBuildState {
    fn build(&self, view: &NavigatesInBuild, _ctx: &dyn BuildContext) -> impl IntoView {
        for location in ["/missing", "/note/1"] {
            let answer = self.slot.navigate(push(location));
            view.answers.borrow_mut().push(answer);
        }
        SizedBox::new(10.0, 10.0)
    }
}

/// What [`OpenedUrl::parse`] makes of `url`: its scheme, host and route
/// location, or the refusal.
fn split(url: &str) -> Result<(String, Option<String>, String), OpenUrlRefused> {
    OpenedUrl::parse(url).map(|url| {
        (
            url.scheme().to_owned(),
            url.host().map(str::to_owned),
            url.path().to_string(),
        )
    })
}

fn opened(url: &str, scheme: &str, host: Option<&str>, location: &str) {
    assert_eq!(
        split(url),
        Ok((
            scheme.to_owned(),
            host.map(str::to_owned),
            location.to_owned()
        )),
        "{url:?}"
    );
}

fn malformed_url(url: &str) {
    assert!(
        matches!(split(url), Err(OpenUrlRefused::Malformed { url: given, .. }) if given == url),
        "{url:?} is not a URL"
    );
}

fn not_a_location(url: &str) {
    assert!(
        matches!(
            split(url),
            Err(OpenUrlRefused::Path(RouteParseError::Malformed { .. }))
        ),
        "{url:?} has no route location"
    );
}

fn three_slashes_open_the_whole_path() {
    opened("myapp:///note/3", "myapp", None, "/note/3");
}
fn the_authority_is_not_part_of_the_path() {
    opened("myapp://note/3", "myapp", Some("note"), "/3");
}
fn a_scheme_without_authority_opens_its_path() {
    opened("myapp:/note/3", "myapp", None, "/note/3");
    opened("myapp:note/3", "myapp", None, "/note/3");
}
fn an_empty_path_opens_the_root() {
    opened("https://example.com", "https", Some("example.com"), "/");
    opened("myapp:", "myapp", None, "/");
}
fn scheme_and_host_compare_in_lower_case() {
    opened(
        "HTTPS://user:pw@Example.COM.:443/a",
        "https",
        Some("example.com"),
        "/a",
    );
    opened("https://[::1]:8080/x", "https", Some("[::1]"), "/x");
}
fn escapes_and_query_reach_the_location() {
    opened(
        "myapp:///tag/a%2fb?q=a+b#top",
        "myapp",
        None,
        "/tag/a%2Fb?q=a%20b",
    );
    opened("myapp:///s?next=/a#x?y", "myapp", None, "/s?next=/a");
}
fn text_without_a_scheme_is_refused() {
    malformed_url("/note/3");
    malformed_url(":note");
    malformed_url("//example.com/note");
    malformed_url("3app:///x");
    malformed_url("my_app:///x");
}
fn a_path_that_is_no_location_is_refused() {
    not_a_location("myapp:///a//b");
    not_a_location("myapp:///a%");
    not_a_location("myapp:///a?q=%FF");
}
fn a_url_over_the_bound_is_refused_unread() {
    let prefix = "myapp:///";
    let fits = format!("{prefix}{}", "a".repeat(OpenedUrl::MAX_LEN - prefix.len()));
    assert!(OpenedUrl::parse(&fits).is_ok(), "a URL of the bound opens");
    let over = format!("{fits}a");
    assert_eq!(
        OpenedUrl::parse(&over),
        Err(OpenUrlRefused::TooLong {
            len: OpenedUrl::MAX_LEN + 1
        })
    );
}
fn the_port_is_read_and_checked() {
    let port = |url: &str| OpenedUrl::parse(url).expect("a URL").port();
    assert_eq!(port("https://example.com:8443/a"), Some(8443));
    assert_eq!(port("https://user:pw@example.com/a"), None);
    assert_eq!(
        port("https://example.com:/a"),
        None,
        "an empty port names none"
    );
    assert_eq!(port("https://[::1]:8080/x"), Some(8080));
    assert_eq!(port("https://[::1]/x"), None);
    malformed_url("https://example.com:80a/");
    malformed_url("https://example.com:65536/");
}
fn an_origin_is_scheme_host_and_port() {
    let url = |text: &str| OpenedUrl::parse(text).expect("a URL");
    let page = url("https://app.example.com");
    assert!(page.same_origin(&url("https://APP.example.com/note/3?q=1")));
    assert!(
        page.same_origin(&url("https://app.example.com:443/")),
        "443 is https's own port"
    );
    assert!(
        !page.same_origin(&url("http://app.example.com/")),
        "another scheme"
    );
    assert!(
        !page.same_origin(&url("https://app.example.com:8443/")),
        "another port"
    );
    assert!(
        !page.same_origin(&url("https://www.app.example.com/")),
        "a subdomain"
    );
    assert!(
        !page.same_origin(&url("https://example.com/")),
        "the parent domain"
    );
    assert!(
        !url("myapp:///a").same_origin(&url("myapp:///a")),
        "no host, no origin"
    );
}
fn declarations_admit_by_scheme_and_by_domain() {
    let declared = OpenDeclarations::new()
        .url_schemes(&["myapp", "https"])
        .associated_domains(&["Example.com"]);
    let admit = |url: &str| declared.admit(&OpenedUrl::parse(url).expect("a URL"), None);
    assert_eq!(admit("MyApp:///note/1"), Ok(()));
    assert_eq!(admit("https://EXAMPLE.com./note/1"), Ok(()));
    assert_eq!(
        admit("other:///note/1"),
        Err(OpenUrlRefused::UndeclaredScheme {
            scheme: "other".to_owned()
        })
    );
    assert_eq!(
        admit("https://evil.example/note/1"),
        Err(OpenUrlRefused::UndeclaredDomain {
            host: Some("evil.example".to_owned())
        }),
        "a declared `https` scheme admits no web URL by itself"
    );
    assert_eq!(
        admit("http://www.example.com/"),
        Err(OpenUrlRefused::UndeclaredDomain {
            host: Some("www.example.com".to_owned())
        }),
        "a subdomain is a domain of its own"
    );
    assert_eq!(
        admit("https:///note/1"),
        Err(OpenUrlRefused::UndeclaredDomain { host: None })
    );
    assert_eq!(
        OpenDeclarations::default().admit(&OpenedUrl::parse("myapp:///").expect("a URL"), None),
        Err(OpenUrlRefused::UndeclaredScheme {
            scheme: "myapp".to_owned()
        }),
        "an application that declares nothing opens nothing"
    );
}

#[test]
fn opened_urls_split_into_scheme_host_and_route_location() {
    crate::common::cases::run_cases(
        "opened URL",
        &[
            ("three slashes", three_slashes_open_the_whole_path),
            ("authority", the_authority_is_not_part_of_the_path),
            ("no authority", a_scheme_without_authority_opens_its_path),
            ("empty path", an_empty_path_opens_the_root),
            ("lower case", scheme_and_host_compare_in_lower_case),
            ("escapes and query", escapes_and_query_reach_the_location),
            ("no scheme", text_without_a_scheme_is_refused),
            ("no location", a_path_that_is_no_location_is_refused),
            ("length bound", a_url_over_the_bound_is_refused_unread),
            ("port", the_port_is_read_and_checked),
            ("origin", an_origin_is_scheme_host_and_port),
            ("declarations", declarations_admit_by_scheme_and_by_domain),
        ],
    );
}

#[test]
pub(crate) fn an_opened_url_navigates_only_when_declared() {
    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let window = host.primary_window();
    let captured = Captured::default();
    host.attach(&router(AppRoute::Home, &captured))
        .expect("a fresh window");
    settle(&mut host);

    assert_eq!(
        host.open_url(window, "myapp:///note/3"),
        Err(OpenUrlRefused::UndeclaredScheme {
            scheme: "myapp".to_owned()
        }),
        "a fresh host declares nothing"
    );
    host.set_open_declarations(
        OpenDeclarations::new()
            .url_schemes(&["myapp"])
            .associated_domains(&["example.com"]),
    );

    assert_eq!(host.open_url(window, "myapp:///note/3"), Ok(()));
    settle(&mut host);
    assert_eq!(stack(&captured), [AppRoute::Home, AppRoute::Note { id: 3 }]);

    for (url, refused) in [
        (
            "other:///note/4",
            OpenUrlRefused::UndeclaredScheme {
                scheme: "other".to_owned(),
            },
        ),
        (
            "https:///note/4",
            OpenUrlRefused::UndeclaredDomain { host: None },
        ),
        (
            "https://example.org/note/4",
            OpenUrlRefused::UndeclaredDomain {
                host: Some("example.org".to_owned()),
            },
        ),
        (
            "myapp:///nowhere",
            OpenUrlRefused::Navigation(NavigationRefused::NoMatch(path("/nowhere"))),
        ),
    ] {
        assert_eq!(host.open_url(window, url), Err(refused), "{url:?}");
        settle(&mut host);
        assert_eq!(
            stack(&captured),
            [AppRoute::Home, AppRoute::Note { id: 3 }],
            "{url:?} leaves the stack"
        );
    }

    // A web link of the associated domain opens as a `go`: the page it shares
    // with the stack stays, the fragment is dropped.
    assert_eq!(
        host.open_url(window, "https://Example.com/note/5?from=mail#top"),
        Ok(())
    );
    settle(&mut host);
    assert_eq!(stack(&captured), [AppRoute::Home, AppRoute::Note { id: 5 }]);

    let second = host.open_window(HeadlessWindow::new(400, 400));
    host.attach_to(second, &router(AppRoute::Home, &Captured::default()))
        .expect("a fresh window");
    settle(&mut host);
    assert!(host.request_close(second, CloseReason::Owner));
    assert_eq!(
        host.open_url(second, "myapp:///note/6"),
        Err(OpenUrlRefused::Navigation(
            NavigationRefused::NoPresentation
        )),
        "a closed window"
    );
}

/// A page opens the URLs of its own origin, as a web application is opened
/// by its address, without declaring its domain; another scheme, port,
/// subdomain or domain is still admitted by the declarations alone.
#[test]
pub(crate) fn a_page_opens_the_urls_of_its_own_origin() {
    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let window = host.primary_window();
    let captured = Captured::default();
    host.attach(&router(AppRoute::Home, &captured))
        .expect("a fresh window");
    settle(&mut host);
    assert_eq!(
        host.open_url(window, "https://app.example.com/note/3"),
        Err(OpenUrlRefused::UndeclaredDomain {
            host: Some("app.example.com".to_owned())
        }),
        "before the page's origin is set, its domain is undeclared"
    );
    assert_eq!(
        host.set_page_origin("myapp:"),
        Err(OpenUrlRefused::UndeclaredDomain { host: None }),
        "an origin names a host"
    );

    host.set_page_origin("https://app.example.com")
        .expect("an origin");
    assert_eq!(
        host.open_url(window, "https://app.example.com/note/3"),
        Ok(())
    );
    settle(&mut host);
    assert_eq!(stack(&captured), [AppRoute::Home, AppRoute::Note { id: 3 }]);

    for url in [
        "https://other.example/note/4",
        "https://www.app.example.com/note/4",
        "https://app.example.com:8443/note/4",
        "http://app.example.com/note/4",
    ] {
        assert!(
            matches!(
                host.open_url(window, url),
                Err(OpenUrlRefused::UndeclaredDomain { .. })
            ),
            "{url:?} is not the page's origin"
        );
        settle(&mut host);
        assert_eq!(
            stack(&captured),
            [AppRoute::Home, AppRoute::Note { id: 3 }],
            "{url:?} leaves the stack"
        );
    }
}

/// What a Router built pages for, in order.
type Built = Rc<RefCell<Vec<AppRoute>>>;

/// [`router`], also recording each route it builds a page for in `built`.
fn recording_router(
    initial: AppRoute,
    captured: &Captured<AppRoute>,
    built: &Built,
) -> Router<AppRoute> {
    let (captured, built) = (Rc::clone(captured), Rc::clone(built));
    Router::new(initial, move |route: &AppRoute, ctx: &dyn BuildContext| {
        built.borrow_mut().push(route.clone());
        *captured.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        SizedBox::new(10.0, 10.0).into_view().boxed()
    })
}

fn declaring_host() -> HeadlessHost {
    let host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    host.set_open_declarations(OpenDeclarations::new().url_schemes(&["myapp"]));
    host
}

/// What the cold start warns when no Router took the URL.
const DROPPED_WARNING: &str = "found no Router to open it";

#[test]
pub(crate) fn a_url_opened_before_the_first_frame_opens_the_router_on_it() {
    let mut host = declaring_host();
    let window = host.primary_window();
    assert_eq!(host.open_url(window, "myapp:///note/1"), Ok(()));
    assert_eq!(
        host.open_url(window, "myapp:///note/3"),
        Ok(()),
        "a second link replaces the first"
    );
    let captured = Captured::default();
    let built = Built::default();
    host.attach(&recording_router(
        AppRoute::Note { id: 9 },
        &captured,
        &built,
    ))
    .expect("a fresh window");
    settle(&mut host);

    assert_eq!(stack(&captured), [AppRoute::Home, AppRoute::Note { id: 3 }]);
    let built = built.borrow();
    assert!(
        !built.contains(&AppRoute::Note { id: 9 }),
        "the initial page is never built: {built:?}"
    );
    assert!(
        !built.contains(&AppRoute::Note { id: 1 }),
        "the replaced link opens nothing: {built:?}"
    );
}

#[test]
pub(crate) fn a_cold_url_no_route_matches_reaches_on_unknown_after_the_frame() {
    let mut host = declaring_host();
    let window = host.primary_window();
    assert_eq!(host.open_url(window, "myapp:///nowhere"), Ok(()));
    let captured = Captured::default();
    let unknown = Rc::new(RefCell::new(Vec::new()));
    let redirected = Rc::new(RefCell::new(None));
    // The hook runs after the frame, not inside its build, so its redirect
    // is not refused.
    let hook = {
        let (captured, unknown, redirected) = (
            Rc::clone(&captured),
            Rc::clone(&unknown),
            Rc::clone(&redirected),
        );
        move |path: &RoutePath| {
            unknown.borrow_mut().push(path.clone());
            let handle = captured
                .borrow()
                .clone()
                .expect("the Router built its page");
            *redirected.borrow_mut() = Some(handle.push(AppRoute::Note { id: 404 }));
        }
    };
    host.attach(&router(AppRoute::Home, &captured).on_unknown(hook))
        .expect("a fresh window");
    settle(&mut host);

    assert_eq!(*unknown.borrow(), [path("/nowhere")]);
    assert_eq!(*redirected.borrow(), Some(Ok(())), "the hook navigated");
    assert_eq!(
        stack(&captured),
        [AppRoute::Home, AppRoute::Note { id: 404 }],
        "the initial stack, then the redirect"
    );
}

/// A link that launches the application replaces a restored stack; one no
/// route matches is reported, and the restored stack opens.
#[test]
pub(crate) fn a_cold_url_replaces_a_restored_stack() {
    let restored = [AppRoute::Home, AppRoute::Note { id: 9 }];
    for (url, opened, reported) in [
        (
            "myapp:///note/3",
            [AppRoute::Home, AppRoute::Note { id: 3 }],
            vec![],
        ),
        ("myapp:///nowhere", restored.clone(), vec![path("/nowhere")]),
    ] {
        let mut host = declaring_host();
        let window = host.primary_window();
        assert_eq!(host.open_url(window, url), Ok(()));
        let captured = Captured::default();
        let built = Built::default();
        let unknown = Rc::new(RefCell::new(Vec::new()));
        let hook = {
            let unknown = Rc::clone(&unknown);
            move |path: &RoutePath| unknown.borrow_mut().push(path.clone())
        };
        host.attach(
            &recording_router(AppRoute::Home, &captured, &built)
                .restore(Restore::new(restored.to_vec()))
                .on_unknown(hook),
        )
        .expect("a fresh window");
        settle(&mut host);

        assert_eq!(stack(&captured), opened, "{url}");
        assert_eq!(*unknown.borrow(), reported, "{url}");
        let restored_is_built = built.borrow().contains(&AppRoute::Note { id: 9 });
        assert_eq!(restored_is_built, opened == restored, "{url}");
    }
}

#[test]
pub(crate) fn a_cold_url_no_router_took_is_dropped_after_the_first_frame() {
    let mut host = declaring_host();
    let window = host.primary_window();
    let captured = Captured::default();
    let show_router = Rc::new(Cell::new(false));
    let toggle = Rc::new(ChangeNotifier::new());
    let root = {
        let (captured, show_router) = (Rc::clone(&captured), Rc::clone(&show_router));
        AnimatedBuilder::new(
            Rc::clone(&toggle) as Rc<dyn flui_foundation::Listenable>,
            move || {
                if show_router.get() {
                    router(AppRoute::Home, &captured).into_view().boxed()
                } else {
                    SizedBox::new(10.0, 10.0).into_view().boxed()
                }
            },
        )
    };
    assert_eq!(host.open_url(window, "myapp:///note/3"), Ok(()));
    let ((), log) = flui_testing::log_capture::capture(|| {
        host.attach(&root).expect("a fresh window");
        settle(&mut host);
    });
    assert_eq!(log.count_containing(DROPPED_WARNING), 1, "{log}");
    assert_eq!(
        host.open_url(window, "myapp:///note/3"),
        Err(OpenUrlRefused::Navigation(NavigationRefused::NoUrlOwner)),
        "after the first frame a URL is not held for a later Router"
    );

    show_router.set(true);
    toggle.notify_listeners();
    settle(&mut host);
    assert_eq!(
        stack(&captured),
        [AppRoute::Home],
        "the old link opens nothing"
    );
    assert_eq!(host.open_url(window, "myapp:///note/3"), Ok(()));
    settle(&mut host);
    assert_eq!(stack(&captured), [AppRoute::Home, AppRoute::Note { id: 3 }]);

    // A window that closes before its first frame drops the URL it held, and
    // says so.
    let closing = host.open_window(HeadlessWindow::new(400, 400));
    assert_eq!(host.open_url(closing, "myapp:///note/4"), Ok(()));
    let (closed, log) = flui_testing::log_capture::capture(|| {
        let closed = host.request_close(closing, CloseReason::Owner);
        settle(&mut host);
        closed
    });
    assert!(closed);
    assert_eq!(log.count_containing(DROPPED_WARNING), 1, "{log}");
}

#[test]
pub(crate) fn system_back_updates_window_state_and_honours_root_pop_scope() {
    use flui_platform::SystemNavigationState;

    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let window = host.primary_window();
    let captured = Captured::<AppRoute>::default();
    let root_can_pop = Rc::new(Cell::new(true));
    let toggle = Rc::new(ChangeNotifier::new());
    let root_invoked = Rc::new(RefCell::new(Vec::new()));

    let app = {
        let captured = Rc::clone(&captured);
        let root_can_pop = Rc::clone(&root_can_pop);
        let toggle = Rc::clone(&toggle);
        let root_invoked = Rc::clone(&root_invoked);
        Router::new(
            AppRoute::Home,
            move |route: &AppRoute, ctx: &dyn BuildContext| {
                *captured.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
                match route {
                    AppRoute::Home => {
                        let root_can_pop = Rc::clone(&root_can_pop);
                        let root_invoked = Rc::clone(&root_invoked);
                        AnimatedBuilder::new(
                            Rc::clone(&toggle) as Rc<dyn flui_foundation::Listenable>,
                            move || {
                                let root_invoked = Rc::clone(&root_invoked);
                                PopScope::new(SizedBox::new(10.0, 10.0))
                                    .can_pop(root_can_pop.get())
                                    .on_pop_invoked(move |_ctx, pop| {
                                        root_invoked.borrow_mut().push(pop.outcome());
                                    })
                                    .into_view()
                                    .boxed()
                            },
                        )
                        .into_view()
                        .boxed()
                    }
                    AppRoute::Note { .. } => SizedBox::new(10.0, 10.0).into_view().boxed(),
                }
            },
        )
    };
    host.attach(&app).expect("a fresh window");
    settle(&mut host);

    assert_eq!(
        host.window().system_navigation_state(),
        SystemNavigationState::with_stack(false, Some("/".to_owned()), vec!["/".to_owned()]),
        "unguarded root page reports handles_back = false, root location, and stack"
    );
    assert!(
        !host.simulate_system_back(window),
        "unguarded root page declines system Back"
    );

    assert_eq!(host.navigate(window, push("/note/7")), Ok(()));
    assert_eq!(
        host.window().system_navigation_state(),
        SystemNavigationState::with_stack(
            true,
            Some("/note/7".to_owned()),
            vec!["/".to_owned(), "/note/7".to_owned()]
        ),
        "pushed page updates handles_back, location, and stack synchronously"
    );

    assert!(
        host.simulate_system_back(window),
        "system Back pops the second page"
    );
    settle(&mut host);
    assert_eq!(stack(&captured), [AppRoute::Home]);
    assert_eq!(
        host.window().system_navigation_state(),
        SystemNavigationState::with_stack(false, Some("/".to_owned()), vec!["/".to_owned()])
    );

    // Guard the root page with PopScope(can_pop: false) without ever pressing Tab.
    root_can_pop.set(false);
    toggle.notify_listeners();
    settle(&mut host);
    assert_eq!(
        host.window().system_navigation_state(),
        SystemNavigationState::with_stack(true, Some("/".to_owned()), vec!["/".to_owned()]),
        "root PopScope(can_pop: false) reports handles_back = true"
    );
    assert!(
        host.simulate_system_back(window),
        "system Back on guarded root page is consumed even when unfocused"
    );
    settle(&mut host);
    assert_eq!(stack(&captured), [AppRoute::Home]);
    assert_eq!(*root_invoked.borrow(), [PopOutcome::Refused]);
}

/// Multi-entry web history seam (ADR-0546): `SystemNavigationState` publishes
/// the full flat `stack`, `simulate_system_location` applies `Go` and notifies
/// `RouterHandle` listeners (`Dioxus#1657`), and a guard refusal still resyncs
/// `SystemNavigationState` so the browser rolls back.
#[test]
pub(crate) fn system_location_request_applies_go_notifies_listeners_and_resyncs_on_guard_refusal() {
    use flui_foundation::Listenable;
    use flui_widgets::Guard;

    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let window = host.primary_window();
    let captured: Captured<AppRoute> = Captured::default();
    let captured_p = Rc::clone(&captured);

    let app = Router::new(
        AppRoute::Home,
        move |_route: &AppRoute, ctx: &dyn BuildContext| {
            *captured_p.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
            SizedBox::new(10.0, 10.0).boxed()
        },
    )
    .guard(|nav| match nav.to() {
        AppRoute::Note { id: 99 } => Guard::Refuse,
        _ => Guard::Allow,
    });
    host.attach(&app).expect("attach router");
    settle(&mut host);

    let handle = captured.borrow().clone().expect("router handle");
    let listener_hits = Rc::new(Cell::new(0usize));
    let hits_clone = Rc::clone(&listener_hits);
    let _sub = handle.listen(Rc::new(move || {
        hits_clone.set(hits_clone.get() + 1);
    }));

    // Initial state publishes stack `["/"]`.
    let nav_state = host.window().system_navigation_state();
    assert_eq!(nav_state.stack, vec!["/".to_owned()]);
    assert!(!nav_state.handles_back);

    // Simulated browser Forward / history jump to `/note/7` applies `Go`, updates
    // `SystemNavigationState::stack` to `["/", "/note/7"]`, and notifies listeners.
    assert_eq!(host.simulate_system_location(window, "/note/7"), Ok(()));
    settle(&mut host);
    assert_eq!(
        handle.stack(),
        vec![AppRoute::Home, AppRoute::Note { id: 7 }]
    );
    assert!(
        listener_hits.get() >= 1,
        "RouterHandle Listenable must fire on browser location traversal (Dioxus#1657)"
    );
    let nav_state = host.window().system_navigation_state();
    assert_eq!(nav_state.stack, vec!["/".to_owned(), "/note/7".to_owned()]);
    assert!(nav_state.handles_back);

    // Guard-refused traversal returns `Refused`, keeps the published stack
    // intact, and delivers a fresh resync to the host so a browser adapter rolls back.
    let deliveries_before_refusal = host.window().system_navigation_delivery_count();
    assert_eq!(
        host.simulate_system_location(window, "/note/99"),
        Err(NavigationRefused::Refused(
            RoutePath::parse("/note/99").expect("valid route path")
        ))
    );
    assert!(
        host.window().system_navigation_delivery_count() > deliveries_before_refusal,
        "guard refusal must push a fresh SystemNavigationState delivery to resync the host"
    );
    settle(&mut host);
    assert_eq!(
        handle.stack(),
        vec![AppRoute::Home, AppRoute::Note { id: 7 }]
    );
    let nav_state = host.window().system_navigation_state();
    assert_eq!(nav_state.stack, vec!["/".to_owned(), "/note/7".to_owned()]);

    // Oversized location strings above `OpenedUrl::MAX_LEN` are rejected before
    // parsing and still resync the host.
    let deliveries_before_oversized = host.window().system_navigation_delivery_count();
    let oversized = format!("/{}", "a".repeat(OpenedUrl::MAX_LEN));
    assert_eq!(
        host.simulate_system_location(window, &oversized),
        Err(NavigationRefused::NoMatch(RoutePath::root()))
    );
    assert!(host.window().system_navigation_delivery_count() > deliveries_before_oversized);
    assert_eq!(
        handle.stack(),
        vec![AppRoute::Home, AppRoute::Note { id: 7 }]
    );
}

/// Live predictive-back gesture (ADR-0547): `Started` + `Progressed(p)` scrubs
/// the top `TransitionRoute`'s animation to `1.0 - p`, `Cancelled` restores it
/// to `1.0` without popping, `Committed` pops cleanly, and a `PopScope(can_pop: false)`
/// refuses scrubbing and still hears `PopOutcome::Refused` on commit.
#[test]
pub(crate) fn predictive_back_scrubs_transition_cancels_cleanly_commits_pop_and_respects_pop_scope()
{
    use flui_platform::{BackGestureEdge, BackGestureEvent};
    use flui_widgets::{PopOutcome, PopScope};

    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let window = host.primary_window();
    let captured: Captured<AppRoute> = Captured::default();
    let captured_p = Rc::clone(&captured);
    let last_anim: Rc<RefCell<Option<flui_widgets::RouteAnimation>>> = Rc::default();
    let last_anim_t = Rc::clone(&last_anim);
    let veto_note = Rc::new(Cell::new(false));
    let veto_p = Rc::clone(&veto_note);
    let refused_count = Rc::new(Cell::new(0usize));
    let refused_p = Rc::clone(&refused_count);

    let app = Router::new(
        AppRoute::Home,
        move |route: &AppRoute, ctx: &dyn BuildContext| {
            *captured_p.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
            match route {
                AppRoute::Note { id: 2 } => {
                    let refused_p = Rc::clone(&refused_p);
                    PopScope::new(SizedBox::new(10.0, 10.0))
                        .can_pop(!veto_p.get())
                        .on_pop_invoked(move |_ctx, pop| {
                            if pop.outcome() == PopOutcome::Refused {
                                refused_p.set(refused_p.get() + 1);
                            }
                        })
                        .boxed()
                }
                _ => SizedBox::new(10.0, 10.0).boxed(),
            }
        },
    )
    .transitions(move |_ctx, anim, _secondary, child| {
        *last_anim_t.borrow_mut() = Some(anim.clone());
        child
    });

    host.attach(&app).expect("attach router");
    settle(&mut host);

    let handle = captured.borrow().clone().expect("router handle");
    handle.push(AppRoute::Note { id: 1 }).expect("push note 1");
    settle(&mut host);
    let anim = last_anim.borrow().clone().expect("note 1 animation");
    assert!((anim.value() - 1.0).abs() < 1e-6);

    // 1. Start + Progress(0.4) -> animation scrubs live to 0.6.
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Started {
            edge: BackGestureEdge::Left,
            touch_x: 0.0,
            touch_y: 200.0,
        }
    ));
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Progressed {
            progress: 0.4,
            edge: BackGestureEdge::Left,
            touch_x: 80.0,
            touch_y: 200.0,
        }
    ));
    assert!(
        (anim.value() - 0.6).abs() < 1e-4,
        "predictive progress 0.4 must scrub route animation to 0.6, got {}",
        anim.value()
    );

    // 2. Cancelled -> restores animation to 1.0 and keeps Note(1) on stack.
    assert!(host.simulate_back_gesture(window, BackGestureEvent::Cancelled));
    settle(&mut host);
    assert_eq!(
        handle.stack(),
        vec![AppRoute::Home, AppRoute::Note { id: 1 }]
    );
    assert!((anim.value() - 1.0).abs() < 1e-4);

    // 3. Start + Progress(0.75) + Committed -> pops Note(1) back to Home.
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Started {
            edge: BackGestureEdge::Right,
            touch_x: 400.0,
            touch_y: 200.0,
        }
    ));
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Progressed {
            progress: 0.75,
            edge: BackGestureEdge::Right,
            touch_x: 100.0,
            touch_y: 200.0,
        }
    ));
    assert!((anim.value() - 0.25).abs() < 1e-4);
    assert!(host.simulate_back_gesture(window, BackGestureEvent::Committed));
    settle(&mut host);
    assert_eq!(handle.stack(), vec![AppRoute::Home]);

    // 4. PopScope(can_pop: false) refuses scrubbing on Started, and Committed
    //    falls back to handle_system_back so PopScope hears `Refused`.
    veto_note.set(true);
    handle
        .push(AppRoute::Note { id: 2 })
        .expect("push vetoed note 2");
    settle(&mut host);
    let anim2 = last_anim.borrow().clone().expect("note 2 animation");
    assert!(!host.simulate_back_gesture(
        window,
        BackGestureEvent::Started {
            edge: BackGestureEdge::Left,
            touch_x: 0.0,
            touch_y: 200.0,
        }
    ));
    assert!(!host.simulate_back_gesture(
        window,
        BackGestureEvent::Progressed {
            progress: 0.5,
            edge: BackGestureEdge::Left,
            touch_x: 100.0,
            touch_y: 200.0,
        }
    ));
    assert!(
        (anim2.value() - 1.0).abs() < 1e-6,
        "vetoed route must not scrub off-screen"
    );
    assert!(host.simulate_back_gesture(window, BackGestureEvent::Committed));
    settle(&mut host);
    assert_eq!(
        handle.stack(),
        vec![AppRoute::Home, AppRoute::Note { id: 2 }]
    );
    assert_eq!(refused_count.get(), 1);
}

/// Predictive-back hardening (ADR-0547):
/// - Unbalanced `Progressed`/`Cancelled` without `Started` are rejected at the
///   runtime seam;
/// - Pushing a new route mid-gesture supersedes the gesture so `Committed`
///   restores the previous route's animation without popping the newer route;
/// - An inner nested `Outlet` whose top route has `PopScope(can_pop: false)`
///   stops the search instead of falling through and scrubbing the outer shell.
#[test]
pub(crate) fn predictive_back_handles_mid_gesture_push_nested_inner_veto_and_unbalanced_events() {
    use flui_platform::{BackGestureEdge, BackGestureEvent};
    use flui_widgets::{Nested, Outlet, PopScope};

    // Part 1: Unbalanced events + mid-gesture push superseding the scrubbed route.
    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let window = host.primary_window();
    let captured: Captured<AppRoute> = Captured::default();
    let captured_p = Rc::clone(&captured);
    let anims: Rc<RefCell<Vec<flui_widgets::RouteAnimation>>> = Rc::default();
    let anims_t = Rc::clone(&anims);

    let app = Router::new(
        AppRoute::Home,
        move |_route: &AppRoute, ctx: &dyn BuildContext| {
            *captured_p.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
            SizedBox::new(10.0, 10.0).boxed()
        },
    )
    .transitions(move |_ctx, anim, _secondary, child| {
        let mut list = anims_t.borrow_mut();
        if !list.iter().any(|existing| Rc::ptr_eq(existing, anim)) {
            list.push(anim.clone());
        }
        child
    });
    host.attach(&app).expect("attach router");
    settle(&mut host);

    let handle = captured.borrow().clone().expect("router handle");
    handle.push(AppRoute::Note { id: 1 }).expect("push note 1");
    settle(&mut host);
    let anim1 = anims.borrow().last().cloned().expect("note 1 animation");

    // Unbalanced Progressed and Cancelled before Started return false.
    assert!(!host.simulate_back_gesture(
        window,
        BackGestureEvent::Progressed {
            progress: 0.4,
            edge: BackGestureEdge::Left,
            touch_x: 40.0,
            touch_y: 100.0,
        }
    ));
    assert!(!host.simulate_back_gesture(window, BackGestureEvent::Cancelled));
    assert!((anim1.value() - 1.0).abs() < 1e-6);

    // Start + scrub Note(1), then push Note(2) mid-gesture.
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Started {
            edge: BackGestureEdge::Left,
            touch_x: 0.0,
            touch_y: 100.0,
        }
    ));
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Progressed {
            progress: 0.5,
            edge: BackGestureEdge::Left,
            touch_x: 100.0,
            touch_y: 100.0,
        }
    ));
    assert!((anim1.value() - 0.5).abs() < 1e-4);

    handle.push(AppRoute::Note { id: 2 }).expect("push note 2");
    settle(&mut host);

    // An extra Progressed frame after the push must mark the gesture Superseded
    // (restoring Note(1) to 1.0) rather than dropping state to Idle.
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Progressed {
            edge: BackGestureEdge::Left,
            progress: 0.6,
            touch_x: 120.0,
            touch_y: 100.0,
        }
    ));
    // Committed must return true (no fallback pop of Note(2)), leave Note(2) on
    // top, and settle Note(1)'s animation back to 1.0.
    assert!(host.simulate_back_gesture(window, BackGestureEvent::Committed));
    settle(&mut host);
    assert_eq!(
        handle.stack(),
        vec![
            AppRoute::Home,
            AppRoute::Note { id: 1 },
            AppRoute::Note { id: 2 },
        ],
        "a superseded predictive-back commit after Progressed must not pop the newly pushed route"
    );
    assert!(
        (anim1.value() - 1.0).abs() < 1e-4,
        "superseded route animation must settle back to 1.0, got {}",
        anim1.value()
    );

    // Part 1b: Transitioning to Detached mid-gesture (without any further
    // BackGestureEvent) must synthesize Cancelled, settle the route back to
    // 1.0, and allow a fresh predictive-back gesture after returning to Running.
    let anim2 = anims.borrow().last().cloned().expect("note 2 animation");
    assert!((anim2.value() - 1.0).abs() < 1e-4);
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Started {
            edge: BackGestureEdge::Left,
            touch_x: 0.0,
            touch_y: 100.0,
        }
    ));
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Progressed {
            edge: BackGestureEdge::Left,
            progress: 0.4,
            touch_x: 80.0,
            touch_y: 100.0,
        }
    ));
    assert!((anim2.value() - 0.6).abs() < 1e-4);
    host.set_window_execution(window, flui_platform::WindowExecutionState::Detached);
    host.set_window_execution(window, flui_platform::WindowExecutionState::Running);
    settle(&mut host);
    assert!(
        (anim2.value() - 1.0).abs() < 1e-4,
        "Detached mid-gesture must synthesize Cancelled and settle animation back to 1.0, got {}",
        anim2.value()
    );
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Started {
            edge: BackGestureEdge::Left,
            touch_x: 0.0,
            touch_y: 100.0,
        }
    ));
    assert!(host.simulate_back_gesture(window, BackGestureEvent::Committed));
    settle(&mut host);
    assert_eq!(
        handle.stack(),
        vec![AppRoute::Home, AppRoute::Note { id: 1 }],
        "a fresh predictive-back gesture after Detached -> Running must work cleanly"
    );

    // Part 2: Nested Outlet with inner PopScope(can_pop: false) must not fall
    // through and scrub the outer shell page.
    #[derive(Routable, Debug, Clone, PartialEq)]
    enum Inner {
        #[route("/")]
        Index,
        #[route("/edit")]
        Edit,
    }
    #[derive(Routable, Debug, Clone, PartialEq)]
    enum Outer {
        #[route("/")]
        Home,
        #[nest("/docs")]
        Docs(Nested<Inner>),
    }

    let mut host2 = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let window2 = host2.primary_window();
    let outer_handle: Captured<Outer> = Captured::default();
    let outer_p = Rc::clone(&outer_handle);
    let shell_anim: Rc<RefCell<Option<flui_widgets::RouteAnimation>>> = Rc::default();
    let shell_anim_t = Rc::clone(&shell_anim);

    let nested_app = Router::new(Outer::Home, move |route: &Outer, ctx| {
        *outer_p.borrow_mut() = Router::<Outer>::of(ctx).ok();
        match route {
            Outer::Home => SizedBox::new(10.0, 10.0).boxed(),
            Outer::Docs(_) => Outlet::<Inner>::new(|sub: &Inner, _ctx| match sub {
                Inner::Index => SizedBox::new(10.0, 10.0).boxed(),
                Inner::Edit => PopScope::new(SizedBox::new(10.0, 10.0))
                    .can_pop(false)
                    .boxed(),
            })
            .boxed(),
        }
    })
    .transitions(move |_ctx, anim, _secondary, child| {
        *shell_anim_t.borrow_mut() = Some(anim.clone());
        child
    });
    host2.attach(&nested_app).expect("attach nested router");
    settle(&mut host2);

    let outer = outer_handle.borrow().clone().expect("outer handle");
    outer.go("/docs/edit").expect("go /docs/edit");
    settle(&mut host2);
    let outer_anim = shell_anim.borrow().clone().expect("shell animation");
    assert!((outer_anim.value() - 1.0).abs() < 1e-6);

    assert!(
        !host2.simulate_back_gesture(
            window2,
            BackGestureEvent::Started {
                edge: BackGestureEdge::Left,
                touch_x: 0.0,
                touch_y: 100.0,
            }
        ),
        "inner PopScope veto must stop predictive-back search rather than scrubbing outer shell"
    );
    assert!(
        (outer_anim.value() - 1.0).abs() < 1e-6,
        "outer shell animation must remain untouched at 1.0"
    );
}

/// Predictive-back blockers, mid-gesture vetoes, local history, panicking
/// blockers (`PopPacing` cleanup), and direct supersession without intermediate
/// `Progressed` events.
#[test]
pub(crate) fn predictive_back_respects_navigation_blocker_and_mid_gesture_vetoes() {
    use crate::navigator::local_history::HandleProbe;
    use flui_platform::{BackGestureEdge, BackGestureEvent};
    use flui_widgets::__test_access::LocalHistoryEntry;
    use flui_widgets::{BlockerCause, NavigationBlocker, PopOutcome, PopScope};

    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let window = host.primary_window();
    let captured: Captured<AppRoute> = Captured::default();
    let captured_p = Rc::clone(&captured);
    let anims: Rc<RefCell<Vec<flui_widgets::RouteAnimation>>> = Rc::default();
    let anims_t = Rc::clone(&anims);

    let block_active = Rc::new(Cell::new(true));
    let ba = Rc::clone(&block_active);
    let panic_in_blocker = Rc::new(Cell::new(false));
    let pib = Rc::clone(&panic_in_blocker);
    let blocked_causes: Rc<RefCell<Vec<BlockerCause>>> = Rc::default();
    let bc = Rc::clone(&blocked_causes);

    let veto_pop = Rc::new(Cell::new(false));
    let vp = Rc::clone(&veto_pop);
    let pop_refused = Rc::new(Cell::new(0_u32));
    let pr = Rc::clone(&pop_refused);

    let local_sink = Rc::new(RefCell::new(None));
    let ls = Rc::clone(&local_sink);
    let toggle = Rc::new(ChangeNotifier::new());
    let tog = Rc::clone(&toggle);

    let app = Router::new(
        AppRoute::Home,
        move |route: &AppRoute, ctx: &dyn BuildContext| {
            *captured_p.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
            match route {
                AppRoute::Home => SizedBox::new(10.0, 10.0).boxed(),
                AppRoute::Note { .. } => {
                    let ba = Rc::clone(&ba);
                    let pib = Rc::clone(&pib);
                    let bc = Rc::clone(&bc);
                    let vp = Rc::clone(&vp);
                    let pr = Rc::clone(&pr);
                    let ls = Rc::clone(&ls);
                    AnimatedBuilder::new(
                        Rc::clone(&tog) as Rc<dyn flui_foundation::Listenable>,
                        move || {
                            let bc = Rc::clone(&bc);
                            let pib = Rc::clone(&pib);
                            let pr = Rc::clone(&pr);
                            let inner = HandleProbe {
                                sink: Rc::clone(&ls),
                            };
                            let scoped = PopScope::new(inner).can_pop(!vp.get()).on_pop_invoked(
                                move |_ctx, pop| {
                                    if pop.outcome() == PopOutcome::Refused {
                                        pr.set(pr.get() + 1);
                                    }
                                },
                            );
                            NavigationBlocker::<AppRoute>::new(scoped)
                                .when(ba.get())
                                .on_blocked(move |_ctx, blocked| {
                                    bc.borrow_mut().push(blocked.cause());
                                    assert!(!pib.get(), "blocker callback panics on commit");
                                })
                                .boxed()
                        },
                    )
                    .boxed()
                }
            }
        },
    )
    .transition_duration(Duration::from_millis(350))
    .transitions(move |_ctx, anim, _secondary, child| {
        let mut list = anims_t.borrow_mut();
        if !list.iter().any(|existing| Rc::ptr_eq(existing, anim)) {
            list.push(anim.clone());
        }
        child
    });

    host.attach(&app).expect("attach router");
    settle(&mut host);
    let handle = captured.borrow().clone().expect("router handle");
    handle.push(AppRoute::Note { id: 1 }).expect("push note 1");
    settle(&mut host);
    let mut anim1 = anims.borrow().last().cloned().expect("note 1 animation");

    // 1. Active NavigationBlocker before Started refuses scrubbing WITHOUT calling `on_blocked`
    //    on `Started`, keeps animation at 1.0 across `Progressed`, and fires `on_blocked` once on `Committed`.
    assert!(!host.simulate_back_gesture(
        window,
        BackGestureEvent::Started {
            edge: BackGestureEdge::Left,
            touch_x: 0.0,
            touch_y: 100.0,
        }
    ));
    assert!(
        blocked_causes.borrow().is_empty(),
        "Started readiness probe must not prematurely fire on_blocked"
    );
    assert!(!host.simulate_back_gesture(
        window,
        BackGestureEvent::Progressed {
            edge: BackGestureEdge::Left,
            progress: 0.6,
            touch_x: 120.0,
            touch_y: 100.0,
        }
    ));
    assert!(
        (anim1.value() - 1.0).abs() < 1e-6,
        "blocked route must never scrub off-screen"
    );
    assert!(host.simulate_back_gesture(window, BackGestureEvent::Committed));
    settle(&mut host);
    assert_eq!(*blocked_causes.borrow(), vec![BlockerCause::Pop]);
    assert_eq!(
        handle.stack(),
        vec![AppRoute::Home, AppRoute::Note { id: 1 }]
    );

    // 2. Mid-gesture NavigationBlocker activation (normal + panicking) settles route back to 1.0
    //    and cleans up `PopPacing`.
    block_active.set(false);
    blocked_causes.borrow_mut().clear();
    toggle.notify_listeners();
    settle(&mut host);

    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Started {
            edge: BackGestureEdge::Left,
            touch_x: 0.0,
            touch_y: 100.0,
        }
    ));
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Progressed {
            edge: BackGestureEdge::Left,
            progress: 0.6,
            touch_x: 120.0,
            touch_y: 100.0,
        }
    ));
    assert!((anim1.value() - 0.4).abs() < 1e-4);

    block_active.set(true);
    toggle.notify_listeners();
    settle(&mut host);
    assert!(host.simulate_back_gesture(window, BackGestureEvent::Committed));
    settle(&mut host);
    assert_eq!(*blocked_causes.borrow(), vec![BlockerCause::Pop]);
    assert!((anim1.value() - 1.0).abs() < 1e-4);
    assert_eq!(
        handle.stack(),
        vec![AppRoute::Home, AppRoute::Note { id: 1 }]
    );

    // Panicking `on_blocked` during Committed must still restore animation and clean up `PopPacing`.
    block_active.set(false);
    toggle.notify_listeners();
    settle(&mut host);
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Started {
            edge: BackGestureEdge::Left,
            touch_x: 0.0,
            touch_y: 100.0,
        }
    ));
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Progressed {
            edge: BackGestureEdge::Left,
            progress: 0.7,
            touch_x: 140.0,
            touch_y: 100.0,
        }
    ));
    block_active.set(true);
    panic_in_blocker.set(true);
    toggle.notify_listeners();
    let _ = host.pump(FRAME);
    let unwound = flui_foundation::panic::catch(|| {
        let _ = host.simulate_back_gesture(window, BackGestureEvent::Committed);
    });
    assert!(unwound.is_err());
    panic_in_blocker.set(false);
    block_active.set(false);
    toggle.notify_listeners();
    settle(&mut host);
    assert!((anim1.value() - 1.0).abs() < 1e-4);

    // Popping Note(1) afterwards must run its 350ms reverse transition rather than a leaked
    // 200ms `PopPacing` override from the unwound `pop_paced` call: at 240ms (> 200ms),
    // `anim1.value()` must still be well above 0.0.
    assert_eq!(handle.pop(), Ok(true));
    for _ in 0..15 {
        let _ = host.pump(Duration::from_millis(16));
    }
    assert!(
        anim1.value() > 0.1,
        "unwound pop_paced must remove its 200ms PopPacing override so a subsequent pop uses the 350ms route duration, got {}",
        anim1.value()
    );
    settle(&mut host);
    handle
        .push(AppRoute::Note { id: 1 })
        .expect("re-push note 1");
    settle(&mut host);
    anim1 = anims
        .borrow()
        .last()
        .cloned()
        .expect("re-pushed note 1 animation");

    // 3. Mid-gesture `PopScope(can_pop: false)` toggle settles back to 1.0 and notifies `Refused`.
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Started {
            edge: BackGestureEdge::Left,
            touch_x: 0.0,
            touch_y: 100.0,
        }
    ));
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Progressed {
            edge: BackGestureEdge::Left,
            progress: 0.6,
            touch_x: 120.0,
            touch_y: 100.0,
        }
    ));
    veto_pop.set(true);
    toggle.notify_listeners();
    let _ = host.pump(FRAME);
    assert!(host.simulate_back_gesture(window, BackGestureEvent::Committed));
    settle(&mut host);
    assert_eq!(pop_refused.get(), 1);
    assert!((anim1.value() - 1.0).abs() < 1e-4);
    assert_eq!(
        handle.stack(),
        vec![AppRoute::Home, AppRoute::Note { id: 1 }]
    );
    veto_pop.set(false);
    toggle.notify_listeners();
    settle(&mut host);

    // 4. Mid-gesture `LocalHistoryEntry` pops internally and settles route animation to 1.0.
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Started {
            edge: BackGestureEdge::Left,
            touch_x: 0.0,
            touch_y: 100.0,
        }
    ));
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Progressed {
            edge: BackGestureEdge::Left,
            progress: 0.65,
            touch_x: 130.0,
            touch_y: 100.0,
        }
    ));
    let local = local_sink.borrow().clone().expect("local history handle");
    let local_pops = Rc::new(Cell::new(0_u32));
    let lp = Rc::clone(&local_pops);
    let _entry = local.add(LocalHistoryEntry::new().on_remove(move || {
        lp.set(lp.get() + 1);
    }));
    assert!(host.simulate_back_gesture(window, BackGestureEvent::Committed));
    settle(&mut host);
    assert_eq!(local_pops.get(), 1);
    assert!((anim1.value() - 1.0).abs() < 1e-4);
    assert_eq!(
        handle.stack(),
        vec![AppRoute::Home, AppRoute::Note { id: 1 }]
    );

    // 5. Supersession directly to `Committed` WITHOUT an intermediate `Progressed` frame.
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Started {
            edge: BackGestureEdge::Left,
            touch_x: 0.0,
            touch_y: 100.0,
        }
    ));
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Progressed {
            edge: BackGestureEdge::Left,
            progress: 0.5,
            touch_x: 100.0,
            touch_y: 100.0,
        }
    ));
    assert!((anim1.value() - 0.5).abs() < 1e-4);
    handle.push(AppRoute::Note { id: 2 }).expect("push note 2");
    let _ = host.pump(FRAME);
    // Deliver Committed immediately without any Progressed after the push.
    assert!(host.simulate_back_gesture(window, BackGestureEvent::Committed));
    settle(&mut host);
    assert_eq!(
        handle.stack(),
        vec![
            AppRoute::Home,
            AppRoute::Note { id: 1 },
            AppRoute::Note { id: 2 },
        ],
        "direct Committed after mid-gesture push must keep Note(2) and restore Note(1)"
    );
    assert!((anim1.value() - 1.0).abs() < 1e-4);
}

/// Predictive back on a 1-entry `#[nest]` shell re-checks `stands_for_single_top_entry`
/// on `Committed`: mid-gesture inner `PopScope` vetoes notify the inner scope
/// without force-popping the shell, and mid-gesture inner child pushes settle
/// the shell back to `1.0` without popping multiple entries.
#[test]
pub(crate) fn predictive_back_rechecks_nested_outlet_shell_veto_and_child_push_on_commit() {
    use flui_platform::{BackGestureEdge, BackGestureEvent};
    use flui_widgets::{Nested, Outlet, PopOutcome, PopScope, RouterHandle};

    #[derive(Routable, Debug, Clone, PartialEq)]
    enum Inner {
        #[route("/")]
        Index,
        #[route("/edit")]
        Edit,
    }
    #[derive(Routable, Debug, Clone, PartialEq)]
    enum Outer {
        #[route("/")]
        Home,
        #[nest("/docs")]
        Docs(Nested<Inner>),
    }

    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let window = host.primary_window();
    let outer_handle: Captured<Outer> = Captured::default();
    let outer_p = Rc::clone(&outer_handle);
    let inner_handle: Rc<RefCell<Option<RouterHandle<Inner>>>> = Rc::default();
    let inner_p = Rc::clone(&inner_handle);
    let shell_anims: Rc<RefCell<Vec<flui_widgets::RouteAnimation>>> = Rc::default();
    let sa = Rc::clone(&shell_anims);
    let inner_veto = Rc::new(Cell::new(false));
    let iv = Rc::clone(&inner_veto);
    let inner_refusals = Rc::new(Cell::new(0_u32));
    let ir = Rc::clone(&inner_refusals);
    let toggle = Rc::new(ChangeNotifier::new());
    let tog = Rc::clone(&toggle);

    let app = Router::new(Outer::Home, move |route: &Outer, ctx| {
        *outer_p.borrow_mut() = Router::<Outer>::of(ctx).ok();
        match route {
            Outer::Home => SizedBox::new(10.0, 10.0).boxed(),
            Outer::Docs(_) => {
                let inner_p = Rc::clone(&inner_p);
                let iv = Rc::clone(&iv);
                let ir = Rc::clone(&ir);
                let tog = Rc::clone(&tog);
                Outlet::<Inner>::new(move |sub: &Inner, ctx| {
                    *inner_p.borrow_mut() = Router::<Inner>::of(ctx).ok();
                    match sub {
                        Inner::Index => {
                            let iv = Rc::clone(&iv);
                            let ir = Rc::clone(&ir);
                            AnimatedBuilder::new(
                                Rc::clone(&tog) as Rc<dyn flui_foundation::Listenable>,
                                move || {
                                    let ir = Rc::clone(&ir);
                                    PopScope::new(SizedBox::new(10.0, 10.0))
                                        .can_pop(!iv.get())
                                        .on_pop_invoked(move |_ctx, pop| {
                                            if pop.outcome() == PopOutcome::Refused {
                                                ir.set(ir.get() + 1);
                                            }
                                        })
                                        .boxed()
                                },
                            )
                            .boxed()
                        }
                        Inner::Edit => SizedBox::new(10.0, 10.0).boxed(),
                    }
                })
                .boxed()
            }
        }
    })
    .transitions(move |_ctx, anim, _secondary, child| {
        let mut list = sa.borrow_mut();
        if !list.iter().any(|existing| Rc::ptr_eq(existing, anim)) {
            list.push(anim.clone());
        }
        child
    });

    host.attach(&app).expect("attach nested app");
    settle(&mut host);

    let outer = outer_handle.borrow().clone().expect("outer router");
    outer
        .push(Outer::Docs(Nested::new(Inner::Index)))
        .expect("push docs shell");
    settle(&mut host);
    let shell_anim = shell_anims.borrow().last().cloned().expect("shell anim");
    let inner = inner_handle.borrow().clone().expect("inner router");

    // Case A: 1-entry shell starts predictive back on outer Docs route, then
    // Inner::Index arms `PopScope(can_pop: false)` mid-gesture before `Committed`.
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Started {
            edge: BackGestureEdge::Left,
            touch_x: 0.0,
            touch_y: 100.0,
        }
    ));
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Progressed {
            edge: BackGestureEdge::Left,
            progress: 0.5,
            touch_x: 100.0,
            touch_y: 100.0,
        }
    ));
    assert!((shell_anim.value() - 0.5).abs() < 1e-4);

    inner_veto.set(true);
    toggle.notify_listeners();
    let _ = host.pump(FRAME);
    assert!(host.simulate_back_gesture(window, BackGestureEvent::Committed));
    settle(&mut host);
    assert_eq!(
        outer.stack(),
        vec![Outer::Home, Outer::Docs(Nested::new(Inner::Index))],
        "mid-gesture inner PopScope veto must not force-pop the outer shell"
    );
    assert_eq!(
        inner_refusals.get(),
        1,
        "inner PopScope must hear the refused pop on commit"
    );
    assert!((shell_anim.value() - 1.0).abs() < 1e-4);

    // Case B: Disarm inner veto, start predictive back on outer shell, then push
    // `Inner::Edit` mid-gesture so the shell now holds 2 entries.
    inner_veto.set(false);
    toggle.notify_listeners();
    settle(&mut host);

    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Started {
            edge: BackGestureEdge::Left,
            touch_x: 0.0,
            touch_y: 100.0,
        }
    ));
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Progressed {
            edge: BackGestureEdge::Left,
            progress: 0.5,
            touch_x: 100.0,
            touch_y: 100.0,
        }
    ));
    inner
        .push(Inner::Edit)
        .expect("push inner edit mid-gesture");
    let _ = host.pump(FRAME);
    assert!(host.simulate_back_gesture(window, BackGestureEvent::Committed));
    settle(&mut host);
    assert_eq!(
        outer.stack(),
        vec![
            Outer::Home,
            Outer::Docs(Nested::new(Inner::Index)),
            Outer::Docs(Nested::new(Inner::Edit)),
        ],
        "outer shell predictive-back commit must not pop multiple inner entries after a mid-gesture child push"
    );
    assert!((shell_anim.value() - 1.0).abs() < 1e-4);
}

/// Predictive-back lifecycle contracts:
/// 1. `user_gesture_in_progress` stays `true` until the post-release settle
///    animation completes (preventing `ParallaxPageTransition` mid-flight curve snaps).
/// 2. Scrubbing directly from `1.0` to `Progressed(1.0)` (`0.0`) clears
///    `OverlayEntry::opaque` so the route underneath renders immediately.
/// 3. Unmounting `BackRoot` A mid-gesture and mounting `BackRoot` B never falls
///    back to popping `BackRoot` B on `Committed`.
#[test]
pub(crate) fn predictive_back_keeps_user_gesture_until_settle_clears_opaque_at_full_scrub_and_binds_owner()
 {
    use flui_platform::{BackGestureEdge, BackGestureEvent};
    use flui_widgets::__test_access::{
        NavigatorHandle, NavigatorProbe as _, OverlayEntryProbe as _,
    };

    // --- 1 & 2: Settle curve guard + direct `Progressed(1.0)` opaque clearing ---
    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let window = host.primary_window();
    let captured: Captured<AppRoute> = Captured::default();
    let captured_p = Rc::clone(&captured);
    let nav_slot: Rc<RefCell<Option<NavigatorHandle>>> = Rc::default();
    let ns = Rc::clone(&nav_slot);

    let app = Router::new(
        AppRoute::Home,
        move |_route: &AppRoute, ctx: &dyn BuildContext| {
            *captured_p.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
            *ns.borrow_mut() = NavigatorHandle::maybe_of(ctx);
            SizedBox::new(20.0, 20.0).boxed()
        },
    );
    host.attach(&app).expect("attach router");
    settle(&mut host);

    let handle = captured.borrow().clone().expect("router handle");
    handle.push(AppRoute::Note { id: 1 }).expect("push note 1");
    settle(&mut host);
    let nav = nav_slot.borrow().clone().expect("navigator handle");
    let top_id = *nav.route_ids().last().expect("top route id");

    // Settled at 1.0: top overlay entry is opaque.
    assert!(
        nav.entry_of(top_id).expect("top entry").opaque(),
        "settled top PageRoute entry starts opaque"
    );

    // Direct `Started -> Progressed(1.0)` jumps controller straight from 1.0 to 0.0
    // (`ForwardSettled -> ReverseSettled`) and must clear `opaque` immediately.
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Started {
            edge: BackGestureEdge::Left,
            touch_x: 0.0,
            touch_y: 100.0,
        }
    ));
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Progressed {
            edge: BackGestureEdge::Left,
            progress: 1.0,
            touch_x: 380.0,
            touch_y: 100.0,
        }
    ));
    let _ = host.pump(FRAME);
    assert!(
        !nav.entry_of(top_id).expect("top entry").opaque(),
        "direct full scrub to 0.0 must clear OverlayEntry::opaque so underlying route renders"
    );

    // Scrub to 0.5 and Cancel: `user_gesture_in_progress()` must remain true while
    // `controller.forward()` is animating back to 1.0, then clear once settled.
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Progressed {
            edge: BackGestureEdge::Left,
            progress: 0.5,
            touch_x: 150.0,
            touch_y: 100.0,
        }
    ));
    assert!(nav.user_gesture_in_progress());
    assert!(host.simulate_back_gesture(window, BackGestureEvent::Cancelled));
    assert!(
        nav.user_gesture_in_progress(),
        "user_gesture_in_progress must stay true while cancel settle animation is in flight"
    );
    settle(&mut host);
    assert!(
        !nav.user_gesture_in_progress(),
        "user_gesture_in_progress must clear once cancel settle reaches 1.0"
    );

    // Scrub to 0.5 and Commit: `user_gesture_in_progress()` stays true during reverse
    // settle and clears once Note(1) completes its pop.
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Started {
            edge: BackGestureEdge::Left,
            touch_x: 0.0,
            touch_y: 100.0,
        }
    ));
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Progressed {
            edge: BackGestureEdge::Left,
            progress: 0.5,
            touch_x: 150.0,
            touch_y: 100.0,
        }
    ));
    assert!(host.simulate_back_gesture(window, BackGestureEvent::Committed));
    assert!(
        nav.user_gesture_in_progress(),
        "user_gesture_in_progress must stay true while commit pop animation settles to 0.0"
    );
    settle(&mut host);
    assert!(!nav.user_gesture_in_progress());
    assert_eq!(handle.stack(), vec![AppRoute::Home]);

    // Disposing a route while its predictive-back release animation is still settling
    // (`PredictiveBackSession::Settling`) must release `user_gesture_in_progress` via
    // `SettleGestureHold`'s `Drop` guard even when `AnimationController` drops its status callbacks.
    handle
        .push(AppRoute::Note { id: 1 })
        .expect("push note 1 for mid-settle replace");
    settle(&mut host);
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Started {
            edge: BackGestureEdge::Left,
            touch_x: 0.0,
            touch_y: 100.0,
        }
    ));
    assert!(host.simulate_back_gesture(
        window,
        BackGestureEvent::Progressed {
            edge: BackGestureEdge::Left,
            progress: 0.5,
            touch_x: 150.0,
            touch_y: 100.0,
        }
    ));
    assert!(host.simulate_back_gesture(window, BackGestureEvent::Cancelled));
    assert!(
        nav.user_gesture_in_progress(),
        "route enters Settling with user_gesture_in_progress == true"
    );
    handle
        .replace(AppRoute::Note { id: 2 })
        .expect("replace route while release animation is still settling");
    settle(&mut host);
    assert!(
        !nav.user_gesture_in_progress(),
        "disposing a settling predictive-back route must balance did_stop_user_gesture"
    );
    assert_eq!(handle.pop(), Ok(true));
    settle(&mut host);

    // --- 3: Unmounting `BackRoot` A mid-gesture never pops newly mounted `BackRoot` B ---
    #[derive(Routable, Debug, Clone, PartialEq)]
    enum RouteB {
        #[route("/")]
        Home,
        #[route("/feed")]
        Feed,
    }

    let mut host_swap = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let win_swap = host_swap.primary_window();
    let use_b = Rc::new(Cell::new(false));
    let ub = Rc::clone(&use_b);
    let swap_toggle = Rc::new(ChangeNotifier::new());
    let st = Rc::clone(&swap_toggle);
    let handle_a: Captured<AppRoute> = Captured::default();
    let ha = Rc::clone(&handle_a);
    let handle_b: Captured<RouteB> = Captured::default();
    let hb = Rc::clone(&handle_b);

    let router_a = Router::new(AppRoute::Home, move |_: &AppRoute, ctx| {
        *ha.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        SizedBox::new(10.0, 10.0).boxed()
    })
    .restore(flui_widgets::Restore::new(vec![
        AppRoute::Home,
        AppRoute::Note { id: 1 },
    ]));
    let router_b = Router::new(RouteB::Home, move |_: &RouteB, ctx| {
        *hb.borrow_mut() = Router::<RouteB>::of(ctx).ok();
        SizedBox::new(10.0, 10.0).boxed()
    })
    .restore(flui_widgets::Restore::new(vec![RouteB::Home, RouteB::Feed]));

    let root_swap = AnimatedBuilder::new(
        Rc::clone(&st) as Rc<dyn flui_foundation::Listenable>,
        move || {
            if ub.get() {
                router_b.clone().boxed()
            } else {
                router_a.clone().boxed()
            }
        },
    );
    host_swap.attach(&root_swap).expect("attach swap root");
    settle(&mut host_swap);

    assert!(host_swap.simulate_back_gesture(
        win_swap,
        BackGestureEvent::Started {
            edge: BackGestureEdge::Left,
            touch_x: 0.0,
            touch_y: 100.0,
        }
    ));
    assert!(host_swap.simulate_back_gesture(
        win_swap,
        BackGestureEvent::Progressed {
            edge: BackGestureEdge::Left,
            progress: 0.4,
            touch_x: 80.0,
            touch_y: 100.0,
        }
    ));

    // Unmount Router A and mount Router B mid-gesture.
    use_b.set(true);
    swap_toggle.notify_listeners();
    settle(&mut host_swap);
    let rb = handle_b.borrow().clone().expect("router B handle");
    assert_eq!(rb.stack(), vec![RouteB::Home, RouteB::Feed]);

    // Committed belongs to unmounted Router A and must NOT fall back to popping Router B.
    assert!(
        !host_swap.simulate_back_gesture(win_swap, BackGestureEvent::Committed),
        "Committed for an unmounted BackRoot must return false without touching the new BackRoot"
    );
    settle(&mut host_swap);
    assert_eq!(
        rb.stack(),
        vec![RouteB::Home, RouteB::Feed],
        "newly mounted Router B must keep its top route intact"
    );
}

/// Frames that go nowhere ask no route for its location; the window is told of the next edit all
/// the same.
#[test]
pub(crate) fn a_frame_that_goes_nowhere_prints_no_location() {
    let asked = || PATHS_ASKED.with(Cell::get);
    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let window = host.primary_window();
    let changed = Rc::new(ChangeNotifier::new());
    let builds = Rc::new(Cell::new(0));
    let app = {
        let (changed, builds) = (Rc::clone(&changed), Rc::clone(&builds));
        Router::new(EqRoute::Home, move |_: &EqRoute, _: &dyn BuildContext| {
            let builds = Rc::clone(&builds);
            AnimatedBuilder::new(
                Rc::clone(&changed) as Rc<dyn flui_foundation::Listenable>,
                move || {
                    builds.set(builds.get() + 1);
                    SizedBox::new(10.0, 10.0).into_view().boxed()
                },
            )
            .into_view()
            .boxed()
        })
    };
    host.attach(&app).expect("a fresh window");
    settle(&mut host);
    assert_eq!(host.navigate(window, push("/note/7")), Ok(()));
    settle(&mut host);

    let (paths, built) = (asked(), builds.get());
    for _ in 0..3 {
        changed.notify_listeners();
        let _ = host.pump(FRAME);
    }
    assert!(builds.get() >= built + 3, "each frame builds the page");
    assert_eq!(asked(), paths, "and goes nowhere");

    assert_eq!(host.navigate(window, push("/note/8")), Ok(()));
    assert_eq!(
        host.window().system_navigation_state().stack,
        ["/", "/note/7", "/note/8"]
    );
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum SearchRoute {
    #[route("/search")]
    Search {
        #[query]
        q: Option<String>,
    },
}

/// A query updated in place keeps its entry, and the window is told of the new location all the
/// same.
#[test]
pub(crate) fn a_query_updated_in_place_is_published() {
    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let window = host.primary_window();
    let captured: Captured<SearchRoute> = Captured::default();
    host.attach(&router(SearchRoute::Search { q: None }, &captured))
        .expect("a fresh window");
    settle(&mut host);
    for (location, stack) in [
        ("/search?q=a", ["/search?q=a"]),
        ("/search?q=b", ["/search?q=b"]),
        ("/search", ["/search"]),
    ] {
        assert_eq!(host.navigate(window, go(location)), Ok(()));
        settle(&mut host);
        assert_eq!(host.window().system_navigation_state().stack, stack);
    }
}
