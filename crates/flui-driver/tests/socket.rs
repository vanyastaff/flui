//! The socket transport and process ownership: an app that closes mid-call, an app that
//! exits before it answers, and a lane worker that keeps serving past a cancelled or panicking job.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use flui_driver::lane::LaneWorker;
use flui_driver::os_input::OsInputLock;
use flui_driver::protocol::act::EffectKind;
use flui_driver::protocol::error::{ErrorCode, ErrorObject, HandleKind, Retry};
use flui_driver::protocol::events::Event;
use flui_driver::protocol::geometry::LogicalPoint;
use flui_driver::protocol::input::{ActionSequence, InputSource, TapParams};
use flui_driver::protocol::method::{self, Method};
use flui_driver::protocol::tree::{ElementRef, WindowId};
use flui_driver::protocol::window::{CaptureSource, Pixels, Screenshot, ScreenshotParams};
use flui_driver::steps::OsEvent;
use flui_driver::testing::{AfterLines, Reply, ScriptedAgent, ScriptedLane};
use flui_driver::{Driver, Error, InputPath, InputPolicy, Isolation, Launch};
use flui_foundation::sync::CrossThreadMutex;
use serde_json::json;

#[test]
fn a_driver_moves_to_the_thread_that_runs_it() {
    let agent = ScriptedAgent::start(
        &[method::WindowList::NAME],
        Box::new(|_, _| Reply::Result(json!({ "windows": ["w1"] }))),
    )
    .expect("the stand-in binds its endpoint");
    let driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
        .expect("the driver attaches");
    let windows = std::thread::spawn(move || {
        let mut driver = driver;
        driver.windows()
    })
    .join()
    .expect("the thread runs the driver");
    assert_eq!(windows.expect("the windows").len(), 1);
}

#[test]
fn an_app_that_closes_mid_call_answers_its_process_gone_then_and_after() {
    let agent = ScriptedAgent::start(
        &[method::WindowList::NAME, method::WindowSnapshot::NAME],
        Box::new(|name, _| match name {
            "window.list" => Reply::Result(json!({ "windows": ["w1"] })),
            _ => Reply::Close,
        }),
    )
    .expect("the stand-in binds its endpoint");
    let mut driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
        .expect("the driver attaches");
    assert_eq!(driver.app().map(|app| app.name.as_str()), Some("scripted"));
    let mut window = driver.main_window().expect("one window");
    let started = Instant::now();
    let read = window.read();
    assert!(
        matches!(
            read,
            Err(Error::Gone {
                kind: Some(HandleKind::Process),
                ..
            })
        ),
        "{read:?}"
    );
    let later = driver.windows();
    assert!(
        matches!(
            later,
            Err(Error::Gone {
                kind: Some(HandleKind::Process),
                ..
            })
        ),
        "every later call fails the same way: {later:?}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "neither waited out its budget"
    );
    agent
        .join(Duration::from_secs(5))
        .expect("the stand-in served its connection");
}

/// A stand-in that answers `window.list` with one window.
fn one_window_agent() -> ScriptedAgent {
    ScriptedAgent::start(
        &[method::WindowList::NAME],
        Box::new(|_, _| Reply::Result(json!({ "windows": ["w1"] }))),
    )
    .expect("the stand-in binds its endpoint")
}

fn attach(agent: &ScriptedAgent) -> Driver {
    Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
        .expect("the driver attaches")
}

/// An observer reads beside whoever drives the app, and what would act is refused to it: the
/// role reaches the app in the hello, and `attach` keeps asking for the driver's.
#[test]
fn an_observer_reads_and_is_refused_what_acts() {
    let methods = [method::WindowList::NAME, method::ElementTap::NAME];
    let agent = || {
        ScriptedAgent::start(
            &methods,
            Box::new(|name, _| match name {
                "window.list" => Reply::Result(json!({ "windows": ["w1"] })),
                _ => Reply::Result(json!({ "via": "semantic", "effect": { "kind": "ran" } })),
            }),
        )
        .expect("the stand-in binds its endpoint")
    };
    let tap = json!({ "target": { "point": { "window": "w1", "at": { "x": 1.0, "y": 1.0 } } } });

    let watched = agent();
    let mut observer = Driver::observe(
        &watched.endpoint(),
        watched.token(),
        Duration::from_secs(10),
    )
    .expect("the observer attaches");
    assert_eq!(observer.windows().expect("the windows").len(), 1);
    let refused = observer.call_value(method::ElementTap::NAME, tap.clone());
    assert!(
        matches!(refused, Err(Error::NotDriver { .. })),
        "{refused:?}"
    );

    let driven = agent();
    let mut driver = attach(&driven);
    driver
        .call_value(method::ElementTap::NAME, tap)
        .expect("the driver acts");
}

#[test]
fn a_driver_that_goes_closes_its_connection_on_every_exit() {
    let dropped = one_window_agent();
    let mut driver = attach(&dropped);
    driver.windows().expect("the windows");
    drop(driver);
    dropped
        .join(Duration::from_secs(5))
        .expect("the app sees a dropped driver leave");

    let closed = one_window_agent();
    let mut driver = attach(&closed);
    driver.windows().expect("the windows");
    let _ = driver.close();
    closed
        .join(Duration::from_secs(5))
        .expect("the app sees a closed session leave");

    let unwound = one_window_agent();
    let driver = attach(&unwound);
    let panicked = std::thread::spawn(move || {
        let mut driver = driver;
        let _ = driver.windows();
        panic!("the caller panics while it holds the driver");
    })
    .join();
    assert!(panicked.is_err(), "the caller panicked");
    unwound
        .join(Duration::from_secs(5))
        .expect("the app sees the driver leave when a panic unwinds past it");
}

#[test]
fn a_connection_the_app_closed_between_calls_answers_gone_at_once() {
    let agent = ScriptedAgent::start(
        &[method::WindowList::NAME],
        Box::new(|_, _| Reply::ResultThenClose(json!({ "windows": ["w1"] }))),
    )
    .expect("the stand-in binds its endpoint");
    let mut driver = attach(&agent);
    driver
        .windows()
        .expect("the last answer before the app closed");
    agent
        .join(Duration::from_secs(5))
        .expect("the stand-in closed its end");
    // The close reaches the connection between calls, and taking events hears it first.
    std::thread::sleep(Duration::from_millis(200));
    let (events, dropped) = driver.take_events();
    assert_eq!(
        (events.len(), dropped),
        (0, 0),
        "the stand-in sends no events"
    );
    let started = Instant::now();
    let later = driver.windows();
    match later {
        // Why the connection ended is what taking events heard, kept for every later call.
        Err(Error::Gone {
            kind: Some(HandleKind::Process),
            ref message,
            ..
        }) => assert!(
            message.contains("the app closed the connection"),
            "the first failure is the one reported: {message}"
        ),
        other => panic!("{other:?}"),
    }
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "it did not wait out its budget"
    );
}

/// A frame event numbered `frame`, a short line.
fn frame_event(frame: u64) -> serde_json::Value {
    json!({
        "event": "window.frame",
        "params": { "window": "w1", "frame": frame, "presented": true },
    })
}

/// A frame event numbered `frame`, padded to about 16 KiB so a few of them fill a socket's
/// buffers.
fn padded_frame(frame: u64) -> serde_json::Value {
    json!({
        "event": "window.frame",
        "params": { "window": "w1", "frame": frame, "presented": true, "padding": "x".repeat(16 << 10) },
    })
}

/// The frame numbers of `events`, in order.
fn frames(events: &[Event]) -> Vec<u64> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::WindowFrame(frame) => Some(frame.frame),
            _ => None,
        })
        .collect()
}

#[test]
fn a_caller_that_stops_reading_stops_the_connection_reading_and_loses_nothing() {
    const SENT: u64 = 256;
    let agent = ScriptedAgent::start(
        &[method::WindowList::NAME],
        Box::new(|_, _| Reply::ResultThenLines {
            result: json!({ "windows": ["w1"] }),
            lines: (1..=SENT).map(padded_frame).collect(),
            then: AfterLines::Serve,
        }),
    )
    .expect("the stand-in binds its endpoint");
    let mut driver = attach(&agent);
    driver.windows().expect("the answer before the lines");
    // The caller reads nothing for a while: the connection holds its 16 lines, stops reading, and
    // the app's writes back up behind the socket's buffers. Wait until the app's writing stalls.
    let mut written = agent.lines_written();
    let stalled_by = Instant::now() + Duration::from_secs(20);
    loop {
        std::thread::sleep(Duration::from_millis(300));
        let now = agent.lines_written();
        if now == written || Instant::now() >= stalled_by {
            break;
        }
        written = now;
    }
    let all = usize::try_from(SENT).expect("a small count") + 2;
    assert!(
        written < all,
        "the connection stopped reading: the app wrote {written} of {all} lines"
    );
    // Once the caller reads again, every line arrives, in order, none dropped.
    let mut seen = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    while seen.len() < usize::try_from(SENT).expect("a small count") {
        assert!(
            Instant::now() < deadline,
            "only {} lines arrived",
            seen.len()
        );
        let (events, dropped) = driver.take_events();
        assert_eq!(dropped, 0, "no event was dropped");
        seen.extend(frames(&events));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(seen, (1..=SENT).collect::<Vec<_>>());
}

#[test]
fn lines_the_app_sent_before_it_closed_still_reach_the_caller_after_a_failed_send() {
    let agent = ScriptedAgent::start(
        &[method::WindowList::NAME],
        Box::new(|_, _| Reply::ResultThenLines {
            result: json!({ "windows": ["w1"] }),
            lines: vec![padded_frame(7)],
            then: AfterLines::Close,
        }),
    )
    .expect("the stand-in binds its endpoint");
    let mut driver = attach(&agent);
    driver
        .windows()
        .expect("the answer before the event and the close");
    agent
        .join(Duration::from_secs(5))
        .expect("the stand-in closed its end");
    // Let the connection's thread take the event and the end, and stop.
    std::thread::sleep(Duration::from_millis(300));
    match driver.windows() {
        Err(Error::Gone {
            kind: Some(HandleKind::Process),
            ref message,
            ..
        }) => assert!(
            message.contains("the app closed the connection"),
            "the first failure is the one reported: {message}"
        ),
        other => panic!("{other:?}"),
    }
    let (events, dropped) = driver.take_events();
    assert_eq!(
        (frames(&events), dropped),
        (vec![7], 0),
        "the event sent before the close is kept"
    );
}

#[test]
fn lines_waiting_for_the_caller_still_reach_it_when_a_write_to_the_app_fails() {
    // More than wait for a caller that is not reading, and few enough that the stand-in's own
    // buffer takes the rest, so it reaches its stop.
    const SENT: u64 = 20;
    let agent = ScriptedAgent::start(
        &[method::WindowList::NAME, method::InputInject::NAME],
        Box::new(|_, _| Reply::ResultThenLines {
            result: json!({ "windows": ["w1"] }),
            lines: (1..=SENT).map(frame_event).collect(),
            then: AfterLines::StopReading(Duration::from_secs(20)),
        }),
    )
    .expect("the stand-in binds its endpoint");
    let mut driver = attach(&agent);
    let mut window = driver.main_window().expect("the answer before the events");
    // Let the connection's thread fill the caller's room and stop reading.
    std::thread::sleep(Duration::from_millis(300));
    // A request larger than the stream's buffers, to an app that reads nothing: the write fails.
    let text = ActionSequence::new(vec![InputSource::Text {
        text: "x".repeat(900 << 10),
    }]);
    match window.perform(text) {
        Err(Error::Gone {
            kind: Some(HandleKind::Process),
            ref message,
            ..
        }) => assert!(
            message.contains("the app stopped reading"),
            "the write's failure is the one reported: {message}"
        ),
        other => panic!("{other:?}"),
    }
    let (events, dropped) = driver.take_events();
    assert_eq!(
        (frames(&events), dropped),
        ((1..=SENT).collect::<Vec<u64>>(), 0),
        "every event sent before the write failed is kept, in order"
    );
}

#[test]
fn an_unfinished_last_line_is_named_when_the_app_closes() {
    let unfinished = br#"{"event": "window.frame""#;
    let agent = ScriptedAgent::start(
        &[method::WindowList::NAME],
        Box::new(move |_, _| Reply::ResultThenBytes {
            result: json!({ "windows": ["w1"] }),
            bytes: unfinished.to_vec(),
        }),
    )
    .expect("the stand-in binds its endpoint");
    let mut driver = attach(&agent);
    driver
        .windows()
        .expect("the answer before the unfinished line");
    agent
        .join(Duration::from_secs(5))
        .expect("the stand-in closed its end");
    // Let the connection's thread read the unfinished line and the end, and stop.
    std::thread::sleep(Duration::from_millis(300));
    match driver.windows() {
        Err(Error::Gone {
            kind: Some(HandleKind::Process),
            ref message,
            ..
        }) => assert!(
            message.contains("the app closed the connection")
                && message.contains(&format!(
                    "an unfinished line of {} bytes is not handed over",
                    unfinished.len()
                )),
            "why it ended names what was not handed over: {message}"
        ),
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_element_that_turns_actionable_on_the_last_frame_is_acted_on() {
    let readings = Arc::new(AtomicUsize::new(0));
    let read = Arc::clone(&readings);
    let agent = ScriptedAgent::start(
        &[
            method::WindowList::NAME,
            method::ElementActionability::NAME,
            method::WaitUntil::NAME,
            method::InputInject::NAME,
        ],
        Box::new(move |name, params| match name {
            "element.actionability" => {
                // Disabled until the frame that ends the wait.
                let enabled = read.fetch_add(1, Ordering::SeqCst) > 0;
                Reply::Result(json!({
                    "attached": true,
                    "rect": { "x": 0.0, "y": 0.0, "width": 10.0, "height": 10.0 },
                    "visible": true,
                    "stable": true,
                    "enabled": enabled,
                    "receives": true,
                    "point": { "x": 5.0, "y": 5.0 },
                    "revision": 1,
                }))
            }
            "wait.until" => {
                // The frame presents at the end of the wait's timeout, and the answer arrives a
                // millisecond past it: `timeout_ms` is the time left cut to whole milliseconds, so
                // only then is the driver's clock surely past its deadline.
                let timeout_ms = params["timeout_ms"].as_u64().unwrap_or(5_000).min(2_000);
                std::thread::sleep(Duration::from_millis(timeout_ms + 1));
                Reply::Result(json!({
                    "end": "satisfied",
                    "frames": 1,
                    "observation": { "revision": 2, "count": 0 },
                }))
            }
            "input.inject" => Reply::Result(json!({
                "via": "synthetic",
                "effect": { "kind": "ran" },
            })),
            _ => Reply::Result(json!({ "windows": ["w1"] })),
        }),
    )
    .expect("the stand-in binds its endpoint");
    let mut driver = attach(&agent);
    let element: ElementRef = "w1/e1".parse().expect("an element handle");
    let tapped = driver
        .window(element.window)
        .element(element)
        .timeout(Duration::from_millis(150))
        .tap()
        .expect("the element turned actionable on the frame the wait ended on");
    assert_eq!(tapped.effect.kind, EffectKind::Ran);
    assert_eq!(
        readings.load(Ordering::SeqCst),
        2,
        "the facts were read again after the last frame"
    );
}

/// A gesture that names a timeout past a day is composed within a day: its actionability waits
/// are asked for at most that long, and its failure names the bound.
#[test]
fn a_composed_gesture_waits_no_longer_than_a_day_whatever_its_timeout() {
    let asked = Arc::new(flui_foundation::sync::CrossThreadMutex::new(
        Vec::<u64>::new(),
    ));
    let log = Arc::clone(&asked);
    let agent = ScriptedAgent::start(
        &[
            method::WindowList::NAME,
            method::ElementActionability::NAME,
            method::WaitUntil::NAME,
        ],
        Box::new(move |name, params| match name {
            "element.actionability" => Reply::Result(json!({
                "attached": true,
                "rect": { "x": 0.0, "y": 0.0, "width": 10.0, "height": 10.0 },
                "visible": true,
                "stable": true,
                "enabled": false,
                "receives": true,
                "point": { "x": 5.0, "y": 5.0 },
                "revision": 1,
            })),
            "wait.until" => {
                log.lock()
                    .push(params["timeout_ms"].as_u64().unwrap_or(u64::MAX));
                Reply::Result(json!({
                    "end": "unsatisfied",
                    "frames": 0,
                    "observation": { "revision": 1, "count": 0 },
                }))
            }
            _ => Reply::Result(json!({ "windows": ["w1"] })),
        }),
    )
    .expect("the stand-in binds its endpoint");
    let mut driver = attach(&agent);
    let element: ElementRef = "w1/e1".parse().expect("an element handle");
    let mut tap = TapParams::new(element);
    tap.options.timeout_ms = Some(u64::MAX);
    let refused = driver
        .call::<method::ElementTap>(tap)
        .expect_err("the element never turns enabled");
    let day = Duration::from_hours(24).as_millis();
    assert!(
        matches!(&refused, Error::NotActionable { message, .. }
            if message.contains(&format!("within {day} ms"))),
        "{refused:?}"
    );
    let asked = asked.lock();
    assert!(
        !asked.is_empty()
            && asked
                .iter()
                .all(|&timeout_ms| u128::from(timeout_ms) <= day),
        "each wait is asked for at most a day: {asked:?}"
    );
}

#[test]
fn actionability_is_waited_for_by_the_clock_on_a_window_that_draws_nothing() {
    let agent = ScriptedAgent::start(
        &[
            method::WindowList::NAME,
            method::ElementActionability::NAME,
            method::WaitUntil::NAME,
            method::InputInject::NAME,
        ],
        Box::new(|name, params| match name {
            "element.actionability" => Reply::Result(json!({
                "attached": true,
                "rect": { "x": 0.0, "y": 0.0, "width": 10.0, "height": 10.0 },
                "visible": true,
                "stable": true,
                "enabled": false,
                "receives": true,
                "point": { "x": 5.0, "y": 5.0 },
                "revision": 1,
            })),
            "wait.until" => {
                // A window that presents no frame holds a wait for all of its timeout.
                let timeout_ms = params["timeout_ms"].as_u64().unwrap_or(5_000).min(2_000);
                std::thread::sleep(Duration::from_millis(timeout_ms));
                Reply::Result(json!({
                    "end": "unsatisfied",
                    "frames": 0,
                    "observation": { "revision": 1, "count": 0 },
                }))
            }
            _ => Reply::Result(json!({ "windows": ["w1"] })),
        }),
    )
    .expect("the stand-in binds its endpoint");
    let mut driver = attach(&agent);
    let element: ElementRef = "w1/e1".parse().expect("an element handle");
    let started = Instant::now();
    let tapped = driver
        .window(element.window)
        .element(element)
        .timeout(Duration::from_millis(300))
        .tap();
    assert!(
        matches!(
            tapped,
            Err(Error::NotActionable {
                failed: Some(flui_driver::protocol::act::ActionabilityCheck::Enabled),
                ..
            })
        ),
        "{tapped:?}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "a 300 ms timeout lasted {:?}",
        started.elapsed()
    );
}

#[test]
fn os_input_whose_effect_cannot_be_read_back_may_have_run() {
    let journal_reads = Arc::new(AtomicUsize::new(0));
    let reads = Arc::clone(&journal_reads);
    let agent = ScriptedAgent::start(
        &[
            method::WindowList::NAME,
            method::WindowPlacement::NAME,
            method::InputJournal::NAME,
        ],
        Box::new(move |name, _| match name {
            "window.placement" => Reply::Result(json!({
                "window": "w1",
                "size": { "width": 800.0, "height": 600.0 },
                "scale": 1.0,
                "visible": true,
                "focused": true,
            })),
            "input.journal" if reads.fetch_add(1, Ordering::SeqCst) == 0 => {
                Reply::Result(json!({ "entries": [] }))
            }
            "input.journal" => Reply::Error(
                ErrorObject::new(ErrorCode::Timeout, "the window did not answer")
                    .retry(Retry::Soon),
            ),
            _ => Reply::Result(json!({ "windows": ["w1"] })),
        }),
    )
    .expect("the stand-in binds its endpoint");
    let dir = tempfile::tempdir().expect("a temporary directory");
    let (lane, log) = ScriptedLane::new(Isolation::Xvfb);
    let mut driver = attach(&agent)
        .with_os_input_lock(dir.path().join("os-input.lock"))
        .with_input_policy(InputPolicy::require(InputPath::Os))
        .with_lane(lane)
        .expect("the lane starts");
    let window: WindowId = "w1".parse().expect("a window handle");
    let outcome = driver
        .window(window)
        .tap_at(LogicalPoint::new(10.0, 10.0))
        .expect("the input went out, so the tap answers its effect");
    assert_eq!(outcome.via, InputPath::Os);
    assert_eq!(outcome.effect.kind, EffectKind::MayHaveRun, "{outcome:?}");
    assert!(
        matches!(log.sent().first(), Some(OsEvent::PointerMove { .. })),
        "the lane sent the tap"
    );
    assert_eq!(journal_reads.load(Ordering::SeqCst), 2);
}

#[test]
fn the_desktop_lock_is_busy_only_while_another_session_holds_it() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let path = dir.path().join("os-input.lock");
    let held = OsInputLock::acquire(&path).expect("the first session takes the lock");
    let refused = OsInputLock::acquire(&path);
    assert!(
        matches!(
            refused,
            Err(Error::Busy {
                retry: Retry::Soon,
                ..
            })
        ),
        "a held lock is busy, worth asking again soon: {refused:?}"
    );
    drop(held);
    drop(OsInputLock::acquire(&path).expect("free once the first session ends"));

    // What cannot be a lock file at all (here a directory) is refused as what it is, with no
    // retry: no session holds it, so waiting never makes it open.
    let refused = OsInputLock::acquire(dir.path());
    match refused {
        Err(ref error @ Error::Io(_)) => assert_eq!(error.retry(), Retry::Never),
        other => panic!("a lock file that cannot open is not busy: {other:?}"),
    }
}

/// Set or clear `path`'s read-only permission.
fn set_read_only(path: &std::path::Path, read_only: bool) {
    let mut permissions = std::fs::metadata(path)
        .expect("the lock file")
        .permissions();
    permissions.set_readonly(read_only);
    std::fs::set_permissions(path, permissions).expect("the lock file's permissions");
}

#[test]
fn a_lock_file_this_user_may_only_read_still_takes_the_lock() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let path = dir.path().join("os-input.lock");
    std::fs::write(&path, b"").expect("the lock file an earlier session left");
    set_read_only(&path, true);
    // Under root no mode bit refuses an open, so the file opens for writing: the read-only path
    // is not taken there, and what is checked still holds, that such a file never makes the lock
    // busy.
    let held = OsInputLock::acquire(&path);
    let second = held.as_ref().ok().map(|_| OsInputLock::acquire(&path));
    let taken: std::result::Result<(), String> =
        held.as_ref().map(|_| ()).map_err(ToString::to_string);
    drop(held);
    let after = OsInputLock::acquire(&path).map(drop);
    // Restored before any assertion, so the temporary directory can be removed on Windows.
    set_read_only(&path, false);
    assert_eq!(
        taken,
        Ok(()),
        "a lock file this user may only read still takes the lock"
    );
    assert!(
        matches!(
            second,
            Some(Err(Error::Busy {
                retry: Retry::Soon,
                ..
            }))
        ),
        "the lock taken through a read-only file is held: {second:?}"
    );
    assert!(after.is_ok(), "free again once released: {after:?}");
}

#[test]
fn this_users_lock_is_in_a_directory_only_this_user_can_write() {
    // A base every user may write, as `/tmp` is, owned by the test: the user's real lock is never
    // touched.
    let base = tempfile::tempdir().expect("a temporary directory");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(base.path(), std::fs::Permissions::from_mode(0o1777))
            .expect("the base shared as /tmp is");
    }
    let held = OsInputLock::acquire_in_private_dir(base.path()).expect("this user's lock");
    let refused = OsInputLock::acquire_in_private_dir(base.path());
    assert!(
        matches!(refused, Err(Error::Busy { .. })),
        "this user's second session is busy: {refused:?}"
    );
    let dir = held.path().parent().expect("the lock's directory");
    assert!(dir.starts_with(base.path()), "{dir:?}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let lock = std::fs::metadata(held.path()).expect("the lock file");
        let dir = std::fs::metadata(dir).expect("the lock's directory");
        assert_eq!(
            dir.mode() & 0o777,
            0o700,
            "only this user may enter the lock's directory, so no other can hold or replace the \
             lock"
        );
        assert_eq!(dir.uid(), lock.uid(), "the directory is this user's own");
    }
}

#[test]
fn an_app_that_exits_before_its_agent_answers_reports_its_exit_code() {
    #[cfg(windows)]
    let launch = Launch::executable("cmd.exe").arg("/C").arg("exit 3");
    #[cfg(unix)]
    let launch = Launch::executable("/bin/sh").arg("-c").arg("exit 3");
    let started = Instant::now();
    let launched = Driver::launch(launch.connect_wait(Duration::from_secs(30)));
    match launched {
        Err(Error::Gone {
            kind: Some(HandleKind::Process),
            exit,
            ..
        }) => assert_eq!(exit, Some(3)),
        other => panic!("{other:?}"),
    }
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "the driver stopped waiting once the app had exited"
    );
}

/// What a launched app started dies with its session on Linux, even after the app itself exited:
/// the session kills the app's whole process group before it reaps the app.
#[cfg(target_os = "linux")]
#[test]
fn what_an_app_started_ends_with_its_session_after_the_app_exited() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let pid_file = dir.path().join("grandchild");
    // The app starts a long sleep in its own group and exits before any agent answers.
    let launch = Launch::executable("/bin/sh")
        .arg("-c")
        .arg("sleep 60 & echo $! > \"$0\"; exit 0")
        .arg(&pid_file)
        .connect_wait(Duration::from_secs(30));
    let launched = Driver::launch(launch);
    assert!(
        matches!(
            launched,
            Err(Error::Gone {
                kind: Some(HandleKind::Process),
                ..
            })
        ),
        "{launched:?}"
    );
    let grandchild: u32 = std::fs::read_to_string(&pid_file)
        .expect("the app wrote its child's id")
        .trim()
        .parse::<u32>()
        .expect("a process id");
    let alive = |pid: u32| {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
            stat.rsplit_once(')')
                .and_then(|(_, rest)| rest.split_whitespace().next())
                .is_some_and(|state| state != "Z")
        })
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while alive(grandchild) {
        assert!(
            Instant::now() < deadline,
            "process {grandchild}, which the app started, outlived the session"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn an_artifact_without_its_lane_is_named_as_the_capability_missing() {
    // An app bundle names no simulator or bundle identifier: the iOS Simulator lane starts it by
    // them.
    let launched = Driver::launch(Launch::artifact(flui_driver::Artifact::AppBundle(
        "App.app".into(),
    )));
    match launched {
        Err(Error::NotSupported {
            capability: Some(capability),
            message,
            ..
        }) => {
            assert_eq!(capability, "app_bundle_launch");
            assert!(message.contains("lane::ios_simulator::launch"), "{message}");
        }
        other => panic!("{other:?}"),
    }
    // An APK names no package or activity: the Android lane starts it by them.
    let launched = Driver::launch(Launch::artifact(flui_driver::Artifact::Apk(
        "app.apk".into(),
    )));
    match launched {
        Err(Error::NotSupported {
            capability: Some(capability),
            message,
            ..
        }) => {
            assert_eq!(capability, "android_launch");
            assert!(message.contains("lane::android::launch"), "{message}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_lane_worker_cancels_a_queued_job_and_serves_past_a_panicking_one() {
    let (lane, log) = ScriptedLane::new(Isolation::Xvfb);
    let worker = LaneWorker::start(lane).expect("the worker starts");
    let gate = Arc::new(Barrier::new(2));
    let held = Arc::clone(&gate);
    let running = worker
        .submit(move |_| {
            held.wait();
        })
        .expect("the first job is queued");
    let queued = worker.submit(|_| ()).expect("the second job is queued");
    assert!(queued.cancel(), "a job that has not started is cancelled");
    gate.wait();
    running.wait().expect("the first job ran");
    let cancelled = queued.wait();
    assert!(
        matches!(cancelled, Err(Error::Lane { .. })),
        "{cancelled:?}"
    );

    let releases = log.releases();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test catches the job's panic, resumed on this thread, to assert on it"
    )]
    let resumed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        worker.run(|_| -> () { panic!("a lane's code panics") })
    }));
    assert!(
        resumed.is_err(),
        "the job's panic is resumed on the waiting thread"
    );
    assert_eq!(
        log.releases(),
        releases + 1,
        "the lane released what it held"
    );
    assert_eq!(worker.run(|_| 7).expect("the worker serves on"), 7);
}

/// A job's panic reaches the thread waiting for it even when the release after it panics too (a
/// lane's code, a log subscriber): the first panic is resumed, the later one held behind it, and
/// the worker serves on and ends without raising the release's panic.
#[test]
fn a_panicking_release_after_a_panicking_job_keeps_the_jobs_panic() {
    let (lane, log) = ScriptedLane::new(Isolation::Xvfb);
    let worker = LaneWorker::start(lane.panicking_releases()).expect("the worker starts");
    #[expect(
        clippy::disallowed_methods,
        reason = "the test catches the job's panic, resumed on this thread, to assert on it"
    )]
    let resumed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        worker.run(|_| -> () { panic!("the job panics") })
    }));
    let payload = resumed.expect_err("the job's panic is resumed on the waiting thread");
    assert_eq!(
        payload.downcast_ref::<&str>().copied(),
        Some("the job panics"),
        "the job's panic, not the release's"
    );
    assert_eq!(log.releases(), 1, "the release ran, and panicked");
    assert_eq!(worker.run(|_| 7).expect("the worker serves on"), 7);
    drop(worker);
    assert_eq!(log.releases(), 2, "the worker's last release ran too");
}

/// A lane whose release fails when its worker ends gets one more release, and the worker ends
/// either way: nothing waits on a lane that cannot let go.
#[test]
fn a_lane_worker_tries_once_more_to_release_when_it_ends() {
    for (failing, expected) in [(0, 1), (1, 2), (5, 2)] {
        let (lane, log) = ScriptedLane::new(Isolation::Xvfb);
        let worker = LaneWorker::start(lane.failing_releases(failing)).expect("the worker starts");
        drop(worker);
        assert_eq!(
            log.releases(),
            expected,
            "{failing} failing releases: one release, and one more when it failed"
        );
    }
}

/// A value whose destructor panics, as what a job captures or answers may.
struct PanicsOnDrop;

impl Drop for PanicsOnDrop {
    fn drop(&mut self) {
        panic!("a job's value panics as it drops");
    }
}

/// A cancelled job's capture, and an answer nobody receives, are dropped on the lane's thread
/// under containment: their destructors' panics end nothing, the worker serves on, and its
/// release at its end still runs.
#[test]
fn a_lane_worker_serves_past_job_values_that_panic_as_they_drop() {
    let (lane, log) = ScriptedLane::new(Isolation::Xvfb);
    let worker = LaneWorker::start(lane).expect("the worker starts");
    let gate = Arc::new(Barrier::new(2));
    let held = Arc::clone(&gate);
    let running = worker
        .submit(move |_| {
            held.wait();
        })
        .expect("the first job is queued");
    let bomb = PanicsOnDrop;
    let cancelled = worker
        .submit(move |_| {
            let _kept = &bomb;
        })
        .expect("the second job is queued");
    assert!(
        cancelled.cancel(),
        "a job that has not started is cancelled"
    );
    drop(cancelled);
    drop(
        worker
            .submit(|_| PanicsOnDrop)
            .expect("the third job is queued"),
    );
    gate.wait();
    running.wait().expect("the first job ran");
    assert_eq!(worker.run(|_| 7).expect("the worker serves on"), 7);
    drop(worker);
    assert_eq!(log.releases(), 1, "the worker's release at its end ran");
}

/// A value that counts its drop, then panics.
struct CountsThenPanics(Arc<AtomicUsize>);

impl Drop for CountsThenPanics {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
        panic!("a job's value panics as it drops");
    }
}

/// A ticket dropped after its job answered destroys the buffered answer on the caller's thread
/// under containment: a value whose destructor panics, and a panic the job raised whose payload
/// panics as it drops, are destroyed once each, end nothing, and the worker serves on.
#[test]
fn a_ticket_dropped_after_its_answer_destroys_it_quietly() {
    let (lane, _log) = ScriptedLane::new(Isolation::Xvfb);
    let worker = LaneWorker::start(lane).expect("the worker starts");
    let dropped = Arc::new(AtomicUsize::new(0));
    let value = Arc::clone(&dropped);
    let answered = worker
        .submit(move |_| CountsThenPanics(value))
        .expect("the job is queued");
    let payload = Arc::clone(&dropped);
    let raised = worker
        .submit(move |_| -> () { std::panic::panic_any(CountsThenPanics(payload)) })
        .expect("the panicking job is queued");
    // The lane runs its jobs in order: once this one answers, both answers above are buffered.
    assert_eq!(worker.run(|_| 7).expect("the worker serves"), 7);
    assert_eq!(
        dropped.load(Ordering::SeqCst),
        0,
        "both answers wait in their tickets"
    );
    drop(answered);
    drop(raised);
    assert_eq!(
        dropped.load(Ordering::SeqCst),
        2,
        "each answer is destroyed once"
    );
    assert_eq!(worker.run(|_| 8).expect("the worker serves on"), 8);
}

/// A lane whose destructor panics, with a payload whose own destructor panics too, ends its
/// worker quietly: the worker destroys the lane under containment, and nothing is raised from
/// the worker's own destructor.
#[test]
fn a_lane_that_panics_as_it_drops_ends_its_worker_quietly() {
    let (lane, log) = ScriptedLane::new(Isolation::Xvfb);
    let worker = LaneWorker::start(lane.panicking_on_drop()).expect("the worker starts");
    assert_eq!(worker.run(|_| 7).expect("the worker serves"), 7);
    drop(worker);
    assert_eq!(log.releases(), 1, "the worker's release at its end ran");
}

/// A request larger than the connection's buffers reaches an app that is still sending and reads
/// nothing until it is done: the driver takes what comes while it writes. Fails if the write waits
/// for room alone, when each side waits for the other to read.
#[test]
fn a_request_reaches_an_app_that_is_still_sending() {
    // More than a socket or a pipe buffers in each direction.
    const LATE: usize = 256;
    const TEXT: usize = 4 << 20;
    let late = json!({ "id": 9999, "result": { "text": "x".repeat(32 << 10) } });
    let agent = ScriptedAgent::start(
        &[method::WindowList::NAME, method::ElementPerformAction::NAME],
        Box::new(move |name, params| {
            if name == "window.list" {
                return Reply::ResultThenLines {
                    result: json!({ "windows": ["w1"] }),
                    lines: vec![late.clone(); LATE],
                    then: AfterLines::Serve,
                };
            }
            let sent = params["value"].as_str().map(str::len);
            Reply::Result(json!({ "ran": sent == Some(TEXT) }))
        }),
    )
    .expect("the stand-in binds its endpoint");
    let mut driver = attach(&agent);
    driver.windows().expect("the windows");
    let answer = driver
        .call_value(
            method::ElementPerformAction::NAME,
            json!({
                "target": { "element": "w1/e1" }, "action": "set_value",
                "value": "y".repeat(TEXT),
            }),
        )
        .expect("the request goes through");
    assert_eq!(answer["ran"], json!(true), "whole");
}

/// Captures one after another are each taken off what waits for the caller: two that together
/// pass the most the connection keeps both arrive. Fails if a taken frame still counts, when the
/// connection stops reading for good.
#[test]
fn captures_in_a_row_are_not_held_to_the_bytes_of_one() {
    // 48 MiB each; a connection keeps 80.
    let (width, height) = (4096, 3072);
    let agent = ScriptedAgent::start(
        &[method::WindowScreenshot::NAME],
        Box::new(move |_, _| {
            Reply::Screenshot(Screenshot::new(
                CaptureSource::Presented,
                width,
                height,
                1.0,
                Pixels::rgba8(vec![7; 48 << 20]),
            ))
        }),
    )
    .expect("the stand-in binds its endpoint");
    let mut driver = attach(&agent);
    let window = "w1".parse::<WindowId>().expect("a window handle");
    for _ in 0..2 {
        let shot = driver
            .call::<method::WindowScreenshot>(ScreenshotParams::new(window))
            .expect("a capture");
        assert_eq!(shot.pixels.as_rgba8().len(), 48 << 20);
    }
}

/// A drive session's hello lists what its own driver composes, and is asked for it whole. The answer
/// has as long as the call itself holds past the budget that was set, and no longer: a gesture is
/// not called unanswered while it plays.
#[test]
fn a_method_the_other_end_composes_is_sent_to_it_and_waited_for_as_long_as_it_plays() {
    let asked = Arc::new(CrossThreadMutex::new(Vec::new()));
    let heard = Arc::clone(&asked);
    let agent = ScriptedAgent::start(
        &[method::InputPerformActions::NAME, method::WindowList::NAME],
        Box::new(move |name, _| {
            heard.lock().push(name.to_owned());
            std::thread::sleep(Duration::from_millis(400));
            Reply::Result(json!({ "via": "synthetic", "effect": { "kind": "ran" } }))
        }),
    )
    .expect("the stand-in binds its endpoint");
    let mut driver = attach(&agent);
    driver.set_reply_budget(Duration::from_millis(100));
    let pause = json!({ "window": "w1", "actions": { "sources": [
        { "type": "keys", "id": "keys", "actions": [{ "type": "pause", "duration_ms": 5000 }] },
    ] } });
    driver
        .call_value(method::InputPerformActions::NAME, pause)
        .expect("the other end plays it");
    let late = driver.call_value(method::WindowList::NAME, json!({}));
    assert!(matches!(late, Err(Error::Timeout { .. })), "{late:?}");
    assert_eq!(*asked.lock(), ["input.perform_actions", "window.list"]);
}
