//! One list of scenarios for every target (ADR-0400 §1): each is a function over the connection,
//! written once against the controls page, and runs headless in its `#[test]`, through the
//! driver's connection to the same page in process here, and, on a desktop, in the app's own
//! window through the driver's synthetic input and through the OS (`x11_desktop`).
//!
//! The list mounts what the scenario app shows, so [`WINDOW`] is that app's window, and
//! [`Tester::attach`] refuses a run in another.

use std::sync::mpsc;
use std::time::Duration;

use flui_driver::protocol::client::CallError;
use flui_driver::protocol::error::ErrorCode;
use flui_driver::protocol::method::{self, Method};
use flui_driver::testing::{Reply, ScriptedAgent};
use flui_driver::{Driver, Launch, call_by_name};
use flui_testing::scenario::matcher::{checked, exists, name, value};
use flui_testing::scenario::{Connection, TestError, Tester, WindowSpec, find};
use serde_json::json;

use crate::apps::Controls;

/// The window the scenario app opens (`examples/scenario_app.rs`).
pub const WINDOW: WindowSpec = WindowSpec::new(800, 600);

fn controls() -> Controls {
    Controls
}

fn a_tap_counts_a_like<C: Connection>(t: &mut Tester<C>) {
    t.expect(&find::id("likes"), name("Likes: 0"));
    t.tap(&find::id("like"));
    t.expect(&find::id("likes"), name("Likes: 1"));
    t.tap(&find::id("like"));
    t.expect(&find::id("likes"), name("Likes: 2"));
}

fn a_tap_turns_the_subscription_on<C: Connection>(t: &mut Tester<C>) {
    t.tap(&find::id("subscribe"));
    t.expect(&find::id("subscribe"), checked());
}

fn typed_text_reaches_the_comment<C: Connection>(t: &mut Tester<C>) {
    t.type_text(&find::id("comment"), "good");
    t.expect(&find::id("comment"), value("good"));
}

fn a_press_on_the_pad_counts<C: Connection>(t: &mut Tester<C>) {
    t.tap(&find::id("pad"));
    t.expect(&find::id("pad"), name("Pad: 1"));
}

/// A command is sent by its name over any connection: what a generated test does where the tester has no
/// verb. What is not of the window the connection drives is refused, and nothing is sent.
fn a_command_is_sent_by_its_name<C: Connection>(t: &mut Tester<C>) {
    let window = t.window();
    let like = json!({ "target": { "locator": { "identifier": "like" } } });
    let answer = call_by_name(t.connection_mut(), "element.tap", like).expect("a tap");
    assert_ne!(answer["effect"]["kind"], "declined", "{answer}");
    t.expect(&find::id("likes"), name("Likes: 1"));

    let typed = json!({ "sources": [{ "type": "text", "text": "good" }] });
    t.press_keys_on(&find::id("comment"), &["End"]);
    let params = json!({ "window": window, "actions": typed });
    let answer = call_by_name(t.connection_mut(), "input.perform_actions", params).expect("typing");
    assert!(answer["via"].is_string(), "{answer}");
    t.expect(&find::id("comment"), value("good"));

    let refused = [
        ("session.close", json!({}), "is not a method of a window"),
        (
            "element.tap",
            json!({ "target": 1 }),
            "not those of `element.tap`",
        ),
        (
            "input.perform_actions",
            json!({ "window": "w999", "actions": typed }),
            "the call names window w999",
        ),
        (
            "input.perform_actions",
            json!({ "window": window, "actions": typed, "via": { "prefer": "os" } }),
            "the connection chooses the path",
        ),
        (
            "input.perform_actions",
            json!({ "window": window, "actions": typed, "snapshot": "full" }),
            "the connection chooses the path",
        ),
    ];
    for (method, params, why) in refused {
        let error = call_by_name(t.connection_mut(), method, params).expect_err(why);
        let CallError::Failed(error) = error else {
            panic!("{method} is refused for what it is asked: {error:?}");
        };
        assert_eq!(error.code, ErrorCode::InvalidArgument, "{error:?}");
        assert!(error.message.contains(why), "{error:?}");
    }
    t.expect(&find::id("comment"), value("good"));
}

flui_testing::scenarios! {
    root: controls,
    window: WINDOW,
    [
        a_tap_counts_a_like,
        a_tap_turns_the_subscription_on,
        typed_text_reaches_the_comment,
        a_press_on_the_pad_counts,
        a_command_is_sent_by_its_name,
    ]
}

/// Run every scenario listed, each over a session of its own that `session` opens on the controls
/// page.
pub fn run_each(mut session: impl FnMut() -> Driver) {
    each::<Driver>(|name, scenario| {
        eprintln!("scenario {name}");
        let mut t = Tester::attach(session(), WINDOW);
        scenario(&mut t);
        t.finish();
    });
}

fn hosted(width: u32, height: u32) -> Driver {
    Driver::launch(Launch::headless(controls).window_size(width, height))
        .expect("the headless app starts")
}

/// The scenarios its headless tests run pass unchanged over the driver's connection, and the end
/// of each is clean: it asks a device no check a device cannot make.
#[test]
fn every_scenario_runs_over_the_drivers_connection() {
    run_each(|| hosted(800, 600));
}

/// An app whose window is not the one the scenario is written for is refused by both windows'
/// sizes, before a step runs.
#[test]
fn an_app_in_another_window_is_refused() {
    let refused = Tester::try_attach(hosted(640, 480), WINDOW).expect_err("another window");
    let shown = refused.to_string();
    assert!(
        matches!(refused, TestError::WindowMismatch { .. }),
        "{shown}"
    );
    assert!(
        shown.contains("its size is 640 x 480, not 800 x 600"),
        "{shown}"
    );
}

/// An agent of an app that shows its first window at the `shown`-th time it is asked, and never
/// when `shown` is `None`.
fn starting(shown: Option<u32>) -> ScriptedAgent {
    let mut asked = 0_u32;
    ScriptedAgent::start(
        &[method::WindowList::NAME, method::WindowPlacement::NAME],
        Box::new(move |name, _| match name {
            "window.list" => {
                asked += 1;
                Reply::Result(if shown.is_some_and(|shown| asked >= shown) {
                    json!({ "windows": ["w1"] })
                } else {
                    json!({ "windows": [], "starting": true })
                })
            }
            _ => Reply::Result(json!({
                "window": "w1",
                "size": { "width": 800.0, "height": 600.0 },
                "scale": 1.0,
                "visible": true,
                "focused": true,
            })),
        }),
    )
    .expect("the stand-in binds its endpoint")
}

/// An app launched a moment ago has no window yet: the session holds out for its first, as long
/// as it waited for the app, and then says there is none.
#[test]
fn a_starting_app_is_asked_until_it_shows_a_window() {
    let attach = |agent: &ScriptedAgent, wait| {
        let driver = Driver::attach(&agent.endpoint(), agent.token(), wait).expect("a session");
        Tester::try_attach(driver, WINDOW)
    };
    let shows = starting(Some(3));
    let t = attach(&shows, Duration::from_secs(10)).expect("the third answer names the window");
    t.finish_unchecked("the stand-in serves no input to release");

    let blank = starting(None);
    let refused = attach(&blank, Duration::from_millis(300)).expect_err("it never shows one");
    assert!(
        matches!(&refused, TestError::Agent { error, .. } if error.code == ErrorCode::NotFound),
        "{refused}"
    );
}

/// A driver lent to a tester goes on once the tester ends: the next one drives the same window.
#[test]
fn a_lent_driver_goes_on_after_the_tester() {
    let mut driver = hosted(333, 777);
    for likes in ["Likes: 1", "Likes: 2"] {
        let mut t = Tester::attach_any(&mut driver);
        t.tap(&find::id("like"));
        t.expect(&find::id("likes"), name(likes));
        t.finish();
    }
    driver.main_window().expect("the driver still has its app");
}

/// What a tester expects holds out as long as its session was told.
#[test]
fn an_expectation_waits_as_long_as_the_session_was_told() {
    let (told, asked) = mpsc::channel();
    let agent = ScriptedAgent::start(
        &[method::WindowList::NAME, method::WaitUntil::NAME],
        Box::new(move |name, params| {
            if name == "window.list" {
                return Reply::Result(json!({ "windows": ["w1"] }));
            }
            let _ = told.send(params["timeout_ms"].clone());
            Reply::Result(json!({
                "end": "satisfied",
                "frames": 0,
                "observation": { "count": 1, "matched": [], "revision": 1 },
                "scope": "complete",
            }))
        }),
    )
    .expect("the stand-in binds its endpoint");
    let mut driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
        .expect("a session");
    for told in [None, Some(15)] {
        if let Some(seconds) = told {
            driver.set_timeout(Duration::from_secs(seconds));
        }
        let mut t = Tester::attach_any(&mut driver);
        t.expect(&find::id("like"), exists());
        t.finish_unchecked("the stand-in serves no input to release");
    }
    assert_eq!(asked.try_iter().collect::<Vec<_>>(), [5_000, 15_000]);
}
