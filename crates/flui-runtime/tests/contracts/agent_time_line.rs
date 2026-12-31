//! The time line of a window over the agent's wire (ADR-0603): a perf span asks for it at
//! `perf.start`, `perf.read` answers its three journals, and it lives while a span that asked
//! does.

use std::task::Waker;
use std::time::Duration;

use flui_foundation::testing::CountingWaker;
use flui_protocol::method::{self, Method};
use flui_protocol::{act::ActParams, locator::Locator, locator::Target, wire::ActionName};
use flui_runtime::agent::{Limits, Session};
use flui_testing::host::HeadlessHost;
use serde_json::{Value, json};
use web_time::Instant;

use crate::agent_wire::{greeted, greeted_as, line, service, shown, shown_in, transmitted};

/// How many pumps a call is given to be answered.
const PUMPS: usize = 200;

/// One client's conversation and the window handle it was issued.
struct Client {
    session: Session,
    window: Value,
    next_id: u64,
}

impl Client {
    /// A conversation admitted as `role` (the driver when `None`) that has listed the window.
    fn connect(
        service: &flui_runtime::agent::Service,
        host: &mut HeadlessHost,
        waker: &Waker,
        role: Option<&str>,
    ) -> Self {
        let now = Instant::now();
        let session = match role {
            None => greeted(service, now, waker),
            Some(role) => greeted_as(service, now, waker, Some(role)).0,
        };
        let mut client = Self {
            session,
            window: Value::Null,
            next_id: 0,
        };
        let listed = client.call(host, waker, "window.list", json!({}));
        client.window = listed["result"]["windows"][0].clone();
        assert!(client.window.is_string(), "a window is listed: {listed}");
        client
    }

    /// Asks `method` with `params` and pumps the host until the answer comes.
    fn call(
        &mut self,
        host: &mut HeadlessHost,
        waker: &Waker,
        method: &str,
        params: Value,
    ) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        let now = Instant::now();
        self.session.receive(
            &line(&json!({ "id": id, "method": method, "params": params })),
            now,
        );
        self.session.poll(now, waker);
        for _ in 0..PUMPS {
            if let Some(answer) = transmitted(&mut self.session)
                .into_iter()
                .find(|line| line["id"] == json!(id))
            {
                return answer;
            }
            let _ = host.pump(Duration::ZERO);
            self.session.poll(now, waker);
        }
        panic!("{method} is answered");
    }

    /// Starts a span; one that asks for the window's time line with `timeline`.
    fn start(&mut self, host: &mut HeadlessHost, waker: &Waker, timeline: bool) {
        let mut params = json!({ "window": self.window });
        if timeline {
            params["timeline"] = json!(true);
        }
        let started = self.call(host, waker, method::PerfStart::NAME, params);
        assert!(started.get("result").is_some(), "{started}");
    }

    fn stop(&mut self, host: &mut HeadlessHost, waker: &Waker) {
        let window = self.window.clone();
        let stopped = self.call(
            host,
            waker,
            method::PerfStop::NAME,
            json!({ "window": window }),
        );
        assert!(stopped.get("result").is_some(), "{stopped}");
    }

    /// The whole answer to a read of `journal` with `more` beside the window and the journal.
    fn read_with(
        &mut self,
        host: &mut HeadlessHost,
        waker: &Waker,
        journal: &str,
        more: Value,
    ) -> Value {
        let mut params = json!({ "window": self.window, "journal": journal });
        for (key, value) in more.as_object().into_iter().flatten() {
            params[key] = value.clone();
        }
        self.call(host, waker, method::PerfRead::NAME, params)
    }

    /// What a read of all `journal` holds answers.
    fn read(&mut self, host: &mut HeadlessHost, waker: &Waker, journal: &str) -> Value {
        let answer = self.read_with(host, waker, journal, json!({ "max_entries": 256 }));
        assert!(
            answer.get("result").is_some(),
            "{journal} is read: {answer}"
        );
        answer["result"].clone()
    }
}

/// Presents `count` frames: `driver` presses "Go" for each, which changes the count shown, and
/// the next pump repaints it.
fn present(driver: &mut Client, host: &mut HeadlessHost, waker: &Waker, count: usize) {
    for _ in 0..count {
        let params = ActParams::new(Target::Locator(Locator::named("Go")), ActionName::Invoke);
        let pressed = driver.call(host, waker, "element.perform_action", json!(params));
        assert!(pressed.get("result").is_some(), "{pressed}");
        let _ = host.pump(Duration::from_millis(16));
    }
}

fn entries<'a>(read: &'a Value, journal: &str) -> &'a [Value] {
    read[journal].as_array().map_or(&[], Vec::as_slice)
}

fn number(entry: &Value, field: &str) -> u64 {
    entry[field]
        .as_u64()
        .unwrap_or_else(|| panic!("`{field}` is a number: {entry}"))
}

fn refusal(answer: &Value) -> &str {
    answer["error"]["message"]
        .as_str()
        .unwrap_or_else(|| panic!("the call is refused: {answer}"))
}

/// Each frame the window presents leaves one closed segment of work, whose events name their
/// subjects, and two facts: the epoch its segment was handed over under, then the number that
/// epoch was counted as, which is the one `window.frame` tells the frame by.
#[test]
fn a_frames_facts_are_entries_in_the_order_they_were_learned() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, _presses) = shown(&service);
    let waker = Waker::from(CountingWaker::new().shared());
    let mut driver = Client::connect(&service, &mut host, &waker, None);

    driver.start(&mut host, &waker, true);
    present(&mut driver, &mut host, &waker, 3);

    let work = driver.read(&mut host, &waker, "work");
    let segments = entries(&work, "work");
    assert!(segments.len() >= 3, "a segment for each frame: {work}");
    let subjects = driver.read(&mut host, &waker, "subjects");
    let subjects = entries(&subjects, "subjects");
    let named = |seq: u64| {
        subjects
            .iter()
            .find(|subject| number(subject, "seq") == seq)
            .and_then(|subject| subject["name"].as_str())
            .unwrap_or_else(|| panic!("an event names a subject that is read: {seq}"))
    };
    for (at, entry) in segments.iter().enumerate() {
        assert_eq!(number(entry, "seq"), at as u64 + 1, "{entry}");
        assert_eq!(number(entry, "segment"), at as u64 + 1, "{entry}");
        assert_eq!(entry["last"], json!(true), "{entry}");
        let kinds = entry["kind"].as_array().expect("an entry lists its kinds");
        for list in ["began_us", "spent_us", "depth", "subject"] {
            assert_eq!(
                entry[list].as_array().map(Vec::len),
                Some(kinds.len()),
                "the lists of an entry have one length: {entry}"
            );
        }
        // The segment's own event is written as it ends, after everything it holds.
        assert_eq!(kinds.last(), Some(&json!("phase")), "{entry}");
        let subject = entry["subject"].as_array().expect("subjects")[kinds.len() - 1]
            .as_u64()
            .expect("a subject's number");
        assert_eq!(named(subject), "frame");
        for kind in ["build", "layout", "paint", "semantics", "scene"] {
            assert!(
                kinds.contains(&json!(kind)),
                "a pressed counter is built, laid out, painted, told and shown again; no `{kind}` in {entry}"
            );
        }
    }

    let frames = driver.read(&mut host, &waker, "frames");
    let facts = entries(&frames, "frames");
    let submitted: Vec<&Value> = facts
        .iter()
        .filter(|fact| fact["kind"] == json!("submitted"))
        .collect();
    assert!(submitted.len() >= 3, "each frame was handed over: {frames}");
    for fact in &submitted {
        let epoch = number(fact, "epoch");
        let settled = facts
            .iter()
            .find(|other| other["kind"] == json!("settled") && number(other, "epoch") == epoch)
            .unwrap_or_else(|| panic!("the frame of epoch {epoch} was counted: {frames}"));
        assert!(
            number(settled, "seq") > number(fact, "seq"),
            "a frame is counted after it is handed over: {frames}"
        );
        assert!(number(settled, "frame") >= 1, "{settled}");
        let segment = number(fact, "segment");
        assert!(
            segments
                .iter()
                .any(|entry| number(entry, "segment") == segment),
            "a handed over frame names a segment that is read: {fact}"
        );
    }
    let numbers: Vec<u64> = facts
        .iter()
        .filter(|fact| fact["kind"] == json!("settled"))
        .map(|fact| number(fact, "frame"))
        .collect();
    assert!(
        numbers.windows(2).all(|pair| pair[1] == pair[0] + 1),
        "the frames counted follow one another: {numbers:?}"
    );
}

/// A read takes nothing: asked again with the same `since` it answers the same, so a reader
/// whose answer was lost asks again. A journal is read in parts by `since` and `max_entries`,
/// and the parts are the whole.
#[test]
fn a_read_asked_twice_answers_the_same() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, _presses) = shown(&service);
    let waker = Waker::from(CountingWaker::new().shared());
    let mut driver = Client::connect(&service, &mut host, &waker, None);
    driver.start(&mut host, &waker, true);
    present(&mut driver, &mut host, &waker, 4);

    for journal in ["work", "frames", "subjects"] {
        let whole = driver.read(&mut host, &waker, journal);
        let again = driver.read(&mut host, &waker, journal);
        assert_eq!(whole, again, "{journal}");
        assert_eq!(number(&whole, "dropped"), 0, "{whole}");

        let mut parts = Vec::new();
        let mut since = 0;
        loop {
            let part = driver.read_with(
                &mut host,
                &waker,
                journal,
                json!({ "since": since, "max_entries": 1 }),
            );
            let read = entries(&part["result"], journal);
            assert!(read.len() <= 1, "{part}");
            let Some(entry) = read.first() else { break };
            since = number(entry, "seq");
            parts.push(entry.clone());
        }
        assert_eq!(parts.as_slice(), entries(&whole, journal), "{journal}");
        assert!(parts.len() >= 2, "{journal} has entries to page: {whole}");
    }
}

/// A read is of the time line the lease's own span asked for: a lease with no span, and one
/// whose span asked for none, are refused, though the window keeps a time line for another.
#[test]
fn a_lease_that_asked_for_no_time_line_is_refused_a_read() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, _presses) = shown(&service);
    let waker = Waker::from(CountingWaker::new().shared());
    let mut driver = Client::connect(&service, &mut host, &waker, None);
    let mut observer = Client::connect(&service, &mut host, &waker, Some("observer"));

    let unasked = driver.read_with(&mut host, &waker, "work", json!({}));
    assert!(refusal(&unasked).contains("no perf span"), "{unasked}");

    observer.start(&mut host, &waker, true);
    driver.start(&mut host, &waker, false);
    present(&mut driver, &mut host, &waker, 1);
    let unasked = driver.read_with(&mut host, &waker, "work", json!({}));
    assert!(
        refusal(&unasked).contains("asked for no time line"),
        "{unasked}"
    );
    let asked = observer.read(&mut host, &waker, "work");
    assert!(!entries(&asked, "work").is_empty(), "{asked}");

    let unknown = observer.read_with(&mut host, &waker, "passes", json!({}));
    assert!(unknown.get("error").is_some(), "{unknown}");
}

/// A window keeps one time line: a second span that asks joins the one there is and reads what
/// was written before it began. It goes with the last span that held it, and the next span to
/// ask begins a new one.
#[test]
fn a_second_span_joins_the_time_line_there_is_and_it_goes_with_the_last() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, _presses) = shown(&service);
    let waker = Waker::from(CountingWaker::new().shared());
    let mut driver = Client::connect(&service, &mut host, &waker, None);
    let mut observer = Client::connect(&service, &mut host, &waker, Some("observer"));

    driver.start(&mut host, &waker, true);
    present(&mut driver, &mut host, &waker, 2);
    observer.start(&mut host, &waker, true);
    let of_driver = driver.read(&mut host, &waker, "work");
    let of_observer = observer.read(&mut host, &waker, "work");
    assert_eq!(of_driver, of_observer, "both read one time line");
    let before = entries(&of_observer, "work").len();
    assert!(before >= 2, "{of_observer}");

    // The driver's span ends; the observer's holds the time line on.
    driver.stop(&mut host, &waker);
    present(&mut driver, &mut host, &waker, 2);
    let held = observer.read(&mut host, &waker, "work");
    assert!(entries(&held, "work").len() >= before + 2, "{held}");
    assert_eq!(held["origin_us"], of_observer["origin_us"]);

    // The last span ends, and nothing is written for nobody: a new span begins a new time line.
    observer.stop(&mut host, &waker);
    present(&mut driver, &mut host, &waker, 2);
    driver.start(&mut host, &waker, true);
    let fresh = driver.read(&mut host, &waker, "work");
    assert_eq!(entries(&fresh, "work").len(), 0, "{fresh}");
    present(&mut driver, &mut host, &waker, 1);
    let fresh = driver.read(&mut host, &waker, "work");
    assert_eq!(
        number(&entries(&fresh, "work")[0], "segment"),
        1,
        "a new time line counts its segments from 1: {fresh}"
    );
    assert!(
        number(&fresh, "origin_us") > number(&held, "origin_us"),
        "and has its own origin"
    );
}

/// A view a layout asks for (the child of a `LayoutBuilder`, built once its constraints are
/// known) is built between the layouts of its segment, not inside one: its build stands after
/// the layout that asked and before the layout of what it made, all in one segment. The segment's
/// own event holds them all on one clock.
#[test]
fn a_build_a_layout_asked_for_stands_between_the_layouts_of_its_segment() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, _presses) = shown_in(&service, |counter| {
        flui_widgets::LayoutBuilder::new(move |_, _| counter.clone())
    });
    let waker = Waker::from(CountingWaker::new().shared());
    let mut driver = Client::connect(&service, &mut host, &waker, None);
    driver.start(&mut host, &waker, true);
    // A new size asks the builder for its child again.
    host.set_logical_size(
        host.primary_window(),
        flui_platform::WindowExtent::try_new(flui_foundation::geometry::Size::new(240.0, 200.0))
            .expect("a size"),
    );
    let _ = host.pump(Duration::from_millis(16));

    let work = driver.read(&mut host, &waker, "work");
    let subjects = driver.read(&mut host, &waker, "subjects");
    let counter = entries(&subjects, "subjects")
        .iter()
        .find(|subject| {
            subject["name"]
                .as_str()
                .is_some_and(|name| name.ends_with("Counter"))
        })
        .map_or_else(
            || panic!("the counter was built: {subjects}"),
            |subject| number(subject, "seq"),
        );
    let entry = entries(&work, "work")
        .iter()
        .find(|entry| {
            entry["subject"]
                .as_array()
                .is_some_and(|subjects| subjects.contains(&json!(counter)))
        })
        .unwrap_or_else(|| panic!("a segment built the counter: {work}"));
    let list = |name: &str| entry[name].as_array().expect("an entry's list").clone();
    let (kinds, began, spent) = (list("kind"), list("began_us"), list("spent_us"));
    let built = list("subject")
        .iter()
        .position(|subject| *subject == json!(counter))
        .expect("the counter's build");
    assert_eq!(kinds[built], json!("build"));
    assert!(kinds[..built].contains(&json!("layout")), "{entry}");
    assert!(kinds[built..].contains(&json!("layout")), "{entry}");

    let us = |value: &Value| value.as_f64().expect("a time");
    let whole = kinds.len() - 1;
    assert_eq!(kinds[whole], json!("phase"));
    for at in 0..whole {
        assert!(
            us(&began[whole]) <= us(&began[at])
                && us(&began[at]) + us(&spent[at]) <= us(&began[whole]) + us(&spent[whole]) + 1.0,
            "the segment's event holds event {at}: {entry}"
        );
    }
}

/// A span of more than half a minute of frames still tells what became of its first one, whose work
/// it holds.
#[test]
fn a_long_span_keeps_the_facts_of_its_first_frame() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, _presses) = shown(&service);
    let waker = Waker::from(CountingWaker::new().shared());
    let mut driver = Client::connect(&service, &mut host, &waker, None);
    driver.start(&mut host, &waker, true);
    present(&mut driver, &mut host, &waker, 2100);

    let last = driver.read_with(&mut host, &waker, "frames", json!({ "since": 4096 }));
    assert!(!entries(&last["result"], "frames").is_empty(), "{last}");
    let work = driver.read(&mut host, &waker, "work");
    let frames = driver.read(&mut host, &waker, "frames");
    for read in [&work, &frames] {
        assert_eq!(number(read, "dropped"), 0);
    }
    let first = number(&entries(&work, "work")[0], "segment");
    let is_of_it = |fact: &Value| fact["segment"] == json!(first);
    assert!(entries(&frames, "frames").iter().any(is_of_it), "{frames}");
}
