//! A caller that stops waiting for the driver's calls (ADR-0421 §4): what becomes of the call under
//! way, of the ones after it and of the session.

use std::net::TcpListener;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use flui_driver::protocol::act::{Effect, EffectKind};
use flui_driver::protocol::client::{CallError, Connection};
use flui_driver::protocol::error::{ErrorCode, ErrorObject, Retry};
use flui_driver::protocol::events::{EventFilter, EventName};
use flui_driver::protocol::input::{ActionSequence, InputSource, KeyAction, TapParams};
use flui_driver::protocol::locator::{Locator, Target};
use flui_driver::protocol::method::{ElementTap, SessionHolds, WaitUntil};
use flui_driver::protocol::report::Report;
use flui_driver::protocol::session::{ClientRole, Empty};
use flui_driver::protocol::tree::WindowId;
use flui_driver::protocol::wait::{Condition, WaitParams};
use flui_driver::testing::{BrowserReply, Reply, ScriptedAgent, ScriptedBrowser};
use flui_driver::trace::TraceOptions;
use flui_driver::{Driver, Endpoint, Error, Interrupt, Launch, Result};
use flui_foundation::panic::catch;
use flui_view::background::{BackgroundCapability, BackgroundTask};
use flui_view::prelude::*;
use serde_json::json;

use crate::fixtures::{Counter, Probe};

/// Longer than an app that serves takes to answer a withdrawal, and less than any budget here.
const SOON: Duration = Duration::from_secs(5);

fn window() -> WindowId {
    "w1".parse().expect("a window's handle")
}

/// A wait of an hour for `window` to close.
fn hour_in(window: WindowId) -> WaitParams {
    let closed = Condition::Event(EventFilter::new(EventName::WindowClosed));
    WaitParams::new(window, closed).timeout_ms(3_600_000)
}

/// Raises an interrupt once `begun` says that the app has the call.
fn raised_once(begun: Receiver<()>) -> Interrupt {
    let interrupt = Interrupt::new();
    let raised = interrupt.clone();
    std::thread::spawn(move || {
        begun.recv().expect("the call reaches the app");
        raised.raise();
    });
    interrupt
}

/// What an app answers for a request it had not begun.
fn let_go() -> ErrorObject {
    let mut answer = ErrorObject::new(ErrorCode::Timeout, "let go");
    answer.retry = Retry::Soon;
    answer
}

/// An app that holds a wait and an act until they are withdrawn, says which method it was asked, and
/// answers `window.list` with its one window.
fn app(answer: ErrorObject) -> (ScriptedAgent, Receiver<()>, Receiver<String>) {
    let (begins, begun) = mpsc::channel();
    let (asks, asked) = mpsc::channel();
    let script = move |method: &str, _: &serde_json::Value| {
        let _ = asks.send(method.to_owned());
        if method == "window.list" {
            return Reply::Result(json!({ "windows": ["w1"] }));
        }
        let _ = begins.send(());
        Reply::ErrorOnceWithdrawn(answer.clone())
    };
    let methods = ["wait.until", "element.tap", "window.list"];
    let agent = ScriptedAgent::start(&methods, Box::new(script)).expect("the agent starts");
    (agent, begun, asked)
}

fn attach(agent: &ScriptedAgent) -> Driver {
    Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10)).expect("attach")
}

/// Whether `error` says that the call changed nothing and may be sent again.
fn is_unrun(error: &Error) -> bool {
    matches!(error, Error::Timeout { effect: None, .. }) && error.retry() == Retry::Soon
}

/// The wait an app holds is let go as its caller stops, with the app's own word on it. Every later
/// call of the caller is refused without a line to the app, and the session serves the next one.
#[test]
fn an_interrupt_withdraws_the_call_under_way_and_refuses_the_ones_after_it() {
    let (agent, begun, asked) = app(let_go());
    let mut driver = attach(&agent);
    let interrupt = raised_once(begun);
    let started = Instant::now();
    let (waited, tapped) = driver.interruptible(&interrupt, |driver| {
        let tap = TapParams::new(Target::Locator(Locator::named("Go")));
        (
            driver.call::<WaitUntil>(hour_in(window())),
            driver.call::<ElementTap>(tap),
        )
    });
    assert!(started.elapsed() < SOON, "{:?}", started.elapsed());
    let waited = waited.expect_err("nobody waits for it");
    assert!(is_unrun(&waited), "{waited}");
    assert!(waited.to_string().contains("let go"), "{waited}");
    let tapped = tapped.expect_err("the caller had stopped");
    assert!(is_unrun(&tapped), "{tapped}");
    assert!(tapped.to_string().contains("was not sent"), "{tapped}");

    let windows = driver.windows().expect("the session goes on");
    assert_eq!(windows, [window()]);
    let asked: Vec<String> = asked.try_iter().collect();
    assert_eq!(asked, ["wait.until", "window.list"]);
}

/// A page's agent is asked the same, through the browser that holds the page.
#[test]
fn a_call_over_a_page_is_withdrawn() {
    let (begins, begun) = mpsc::channel();
    let browser = ScriptedBrowser::start(
        &["wait.until", "window.list"],
        Box::new(move |method, _| {
            if method == "window.list" {
                return Reply::Result(json!({ "windows": ["w1"] }));
            }
            let _ = begins.send(());
            Reply::ErrorOnceWithdrawn(let_go())
        }),
        Box::new(|_, _| BrowserReply::Played),
    )
    .expect("the stand-in binds");
    let mut driver = Driver::attach_page(browser.url(), browser.token(), SOON).expect("attach");
    let interrupt = raised_once(begun);
    let started = Instant::now();
    let waited = driver.interruptible(&interrupt, |driver| {
        driver.call::<WaitUntil>(hour_in(window()))
    });
    assert!(started.elapsed() < SOON, "{:?}", started.elapsed());
    let waited = waited.expect_err("nobody waits for it");
    assert!(waited.to_string().contains("let go"), "{waited}");
    let windows = driver.windows().expect("the session goes on");
    assert_eq!(windows, [window()]);
}

/// An act the app had begun is reported as it says: it may have run, and is not to be sent again.
#[test]
fn an_act_the_app_had_begun_may_have_run() {
    let mut answer = ErrorObject::new(ErrorCode::Timeout, "it had begun");
    answer.retry = Retry::Never;
    answer.effect = Some(Effect::new(EffectKind::MayHaveRun));
    let (agent, begun, _asked) = app(answer);
    let mut driver = attach(&agent);
    let interrupt = raised_once(begun);
    let tapped: Result<_> = driver.interruptible(&interrupt, |driver| {
        driver.call::<ElementTap>(TapParams::new(Target::Locator(Locator::named("Go"))))
    });
    let tapped = tapped.expect_err("nobody waits for it");
    assert!(tapped.may_have_run(), "{tapped}");
    assert_eq!(tapped.retry(), Retry::Never, "{tapped}");
}

/// The counter in an app that waits for a reply which never comes, so no wait ends with it idle.
#[derive(Clone, StatefulView)]
struct Awaiting {
    probe: Probe,
}

struct AwaitingState {
    _reply: BackgroundTask<()>,
}

impl StatefulView for Awaiting {
    type State = AwaitingState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let background = ctx
            .capability::<BackgroundCapability>()
            .expect("the headless host runs background work");
        AwaitingState {
            _reply: background.io(std::future::pending()),
        }
    }
}

impl ViewState<Awaiting> for AwaitingState {
    fn build(&self, view: &Awaiting, _ctx: &dyn BuildContext) -> impl IntoView {
        Counter {
            probe: view.probe.clone(),
        }
    }
}

/// The app in this process lets a wait go as a caller on another thread stops waiting, long
/// before the hour of its own clock is over, and goes on serving.
#[test]
fn a_wait_in_this_process_ends_as_its_caller_stops() {
    let probe = Probe::default();
    let shown = probe.clone();
    let launch = Launch::headless(move || Awaiting { probe: shown });
    let mut driver = Driver::launch(launch).expect("the headless app starts");
    let window = driver.main_window().expect("its window").id();
    let day = hour_in(window).timeout_ms(WaitParams::MAX_TIMEOUT_MS);
    let interrupt = Interrupt::new();
    let raised = interrupt.clone();
    let waited = std::thread::scope(|scope| {
        scope.spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            raised.raise();
        });
        driver.interruptible(&interrupt, |driver| driver.call::<WaitUntil>(day))
    });
    let waited = waited.expect_err("nobody waits for it");
    assert!(is_unrun(&waited), "a wait changes nothing: {waited}");
    let tap = TapParams::new(Target::Locator(Locator::identifier("increment")));
    driver.call::<ElementTap>(tap).expect("the app goes on");
    assert_eq!(probe.presses(), 1);
}

/// A page that is busy takes no line, neither the call nor its withdrawal. The caller waits a moment
/// for it all the same, and is told that the call may have run; the page gets both once it runs again.
///
/// Fails if the caller waits for the page to take the call.
#[test]
fn a_busy_page_does_not_keep_a_caller_that_stopped_waiting() {
    let (begins, begun) = mpsc::channel();
    let (runs_again, goes_on) = mpsc::channel::<()>();
    let browser = ScriptedBrowser::start(
        &["element.tap", "window.list"],
        Box::new(move |method, _| {
            if method == "window.list" {
                return Reply::Result(json!({ "windows": ["w1"] }));
            }
            let _ = begins.send(());
            let _ = goes_on.recv();
            Reply::ErrorOnceWithdrawn(let_go())
        }),
        Box::new(|_, _| BrowserReply::Played),
    )
    .expect("the stand-in binds");
    let mut driver = Driver::attach_page(browser.url(), browser.token(), SOON).expect("attach");
    let interrupt = raised_once(begun);
    let started = Instant::now();
    let tapped = driver.interruptible(&interrupt, |driver| {
        driver.call::<ElementTap>(TapParams::new(Target::Locator(Locator::named("Go"))))
    });
    let took = started.elapsed();
    let _ = runs_again.send(());
    assert!(took < SOON, "{took:?}");
    let tapped = tapped.expect_err("nobody waits for it");
    assert!(tapped.may_have_run(), "{tapped}");
    let windows = driver.windows().expect("the session goes on");
    assert_eq!(windows, [window()]);
}

/// The headless app of [`Awaiting`], and its window.
fn awaiting(probe: &Probe) -> (Driver, WindowId) {
    let shown = probe.clone();
    let launch = Launch::headless(move || Awaiting { probe: shown });
    let mut driver = Driver::launch(launch).expect("the headless app starts");
    let window = driver.main_window().expect("its window").id();
    (driver, window)
}

fn raised() -> Interrupt {
    let interrupt = Interrupt::new();
    interrupt.raise();
    interrupt
}

/// What the connection holds pressed is let go of when a call of it is broken off, also by a caller
/// that waits for nothing any more: a key held down is not left to the calls after it. The same for
/// a call that was not sent, since the caller had stopped before it.
#[test]
fn an_interrupted_call_lets_go_of_the_input_the_connection_held() {
    let (mut driver, _) = awaiting(&Probe::default());
    let shift = ActionSequence::new(vec![InputSource::Keys {
        id: "keys".to_owned(),
        actions: vec![KeyAction::Down {
            key: "Shift".to_owned(),
        }],
    }]);
    let held = |driver: &mut Driver| {
        let holds = driver.call::<SessionHolds>(Empty {}).expect("the holds");
        holds.windows[0].keys.clone()
    };
    let closed = Condition::Event(EventFilter::new(EventName::WindowClosed));
    for is_begun in [true, false] {
        driver.perform(&shift).expect("the key goes down");
        assert_eq!(held(&mut driver), ["Shift"]);
        let interrupt = Interrupt::new();
        let waited = std::thread::scope(|scope| {
            if is_begun {
                scope.spawn(|| {
                    std::thread::sleep(Duration::from_millis(50));
                    interrupt.raise();
                });
            } else {
                interrupt.raise();
            }
            driver.interruptible(&interrupt, |driver| {
                Connection::wait(driver, &closed, Duration::from_hours(1))
            })
        });
        let let_go = CallError::Unanswered {
            may_have_run: false,
            released: true,
        };
        assert_eq!(waited, Err(let_go), "begun: {is_begun}");
        assert!(held(&mut driver).is_empty(), "begun: {is_begun}");
    }
}

/// A trace that is ended by a caller who waits for nothing any more is whole: the recording it made of
/// the app's input is stopped, and its rows are the trace's.
#[test]
fn a_trace_ended_under_an_interrupt_stops_its_recording() {
    let (mut driver, window) = awaiting(&Probe::default());
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = root.path().join("cut.flui-trace");
    driver
        .start_trace(TraceOptions::new(&dir))
        .expect("the trace starts");
    let summary = driver
        .interruptible(&raised(), |driver| driver.finish_trace(&mut Report::new()))
        .expect("the trace ends");
    assert!(summary.recording.is_some(), "{summary:?}");
    let holds = driver.call::<SessionHolds>(Empty {}).expect("the holds");
    assert!(
        holds.windows.iter().all(|held| held.recordings.is_empty()),
        "{window}: {holds:?}"
    );
}

/// The interrupts nest: a call ends when either of two around it is raised, the outer one goes on
/// holding once the inner work is over, and neither stays past the work it was for, a panic of it
/// included.
#[test]
fn an_interrupt_ends_with_the_work_it_is_for() {
    let (agent, _begun, asked) = app(let_go());
    let mut driver = attach(&agent);
    let outer = Interrupt::new();
    driver.interruptible(&outer, |driver| {
        let inner = driver.interruptible(&raised(), Driver::windows);
        assert!(is_unrun(&inner.expect_err("the inner one is raised")));
        driver.windows().expect("the outer one is not");
        outer.raise();
        let within = driver.interruptible(&Interrupt::new(), Driver::windows);
        assert!(is_unrun(&within.expect_err("the outer one is raised")));
    });
    let ran = catch(|| driver.interruptible(&raised(), |_| panic!("the work panicked")));
    let ran: std::result::Result<(), _> = ran;
    assert_eq!(
        ran.expect_err("it panicked").text(),
        Some("the work panicked")
    );
    driver.windows().expect("nobody stopped waiting for this");
    let asked: Vec<String> = asked.try_iter().collect();
    assert_eq!(asked, ["window.list", "window.list"]);
}

/// A connection nobody waits for any more is given up at once, where what listens says nothing at the
/// hello and where nothing listens.
#[test]
fn an_interrupt_ends_the_wait_for_a_connection() {
    let silent = TcpListener::bind("127.0.0.1:0").expect("a port");
    let silent_at = silent.local_addr().expect("its address");
    let endpoints = [
        Endpoint::Forwarded(silent_at),
        Endpoint::Local("no-app-listens-here.sock".into()),
    ];
    for endpoint in endpoints {
        let (tries, tried) = mpsc::channel();
        let interrupt = raised_once(tried);
        let since = Instant::now();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            tries.send(()).expect("the interrupt waits");
        });
        let connected = Driver::connect(
            &endpoint,
            &"0".repeat(32),
            ClientRole::Driver,
            Duration::from_secs(60),
            &interrupt,
        );
        let gone = connected.expect_err("nobody says hello");
        assert!(
            matches!(gone, Error::Timeout { effect: None, .. }),
            "{gone}"
        );
        let took = since.elapsed();
        assert!(took < Duration::from_secs(1), "given up after {took:?}");
    }
}
