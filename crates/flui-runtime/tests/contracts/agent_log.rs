//! A view whose build panics while an agent drives the window reaches the agent as an entry of
//! the window's log: `window.log` returns it and a subscriber is sent it as
//! `window.log_entry_added`.
//! The journal's numbering, bound and paging, and the reports a host makes of the panics it
//! contains, are pinned beside the journal (`ui_runtime::agent_log`'s tests).

use flui_protocol::session::ClientRole;
use std::cell::RefCell;
use std::sync::Arc;
use std::time::Duration;

use flui_foundation::sync::CrossThreadMutex;
use flui_protocol::events::{Event, EventFilter, EventName};
use flui_protocol::log::{LogEntryKind, LogJournal, LogParams};
use flui_protocol::method::{self, ElementPerformAction};
use flui_protocol::{
    act::ActParams, error::ErrorObject, locator::Locator, locator::Target, wire::ActionName,
};
use flui_testing::host::{HeadlessDevAgent, HeadlessHost, HeadlessWindow};
use flui_view::Signal;
use flui_view::dev_agent::{AgentAnswer, AgentWindow, DevAgentHook};
use flui_view::prelude::*;
use flui_widgets::{Column, RawButton, Text};

/// A button "Break" after which one view's build panics, and a button "Break both" after which
/// two views' builds panic with one text on two lines, and a button "Throw" whose press panics.
#[derive(Clone, StatefulView)]
struct Faulty;

struct FaultyState {
    broken: Signal<bool>,
    both: Signal<bool>,
}

impl StatefulView for Faulty {
    type State = FaultyState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        FaultyState {
            broken: ctx.signal(false),
            both: ctx.signal(false),
        }
    }
}

thread_local! {
    /// The views whose builds panicked and the lines of their panics, in the order raised.
    static BUILD_PANIC_LINES: RefCell<Vec<(&'static str, u32)>> = const { RefCell::new(Vec::new()) };
}

impl ViewState<Faulty> for FaultyState {
    fn build(&self, _view: &Faulty, _ctx: &dyn BuildContext) -> impl IntoView {
        let (broken, both) = (self.broken, self.both);
        Column::new((
            RawButton::new(Text::new("Break")).on_pressed(move |ctx| broken.set(ctx, true)),
            RawButton::new(Text::new("Break both")).on_pressed(move |ctx| both.set(ctx, true)),
            RawButton::new(Text::new("Throw")).on_pressed(|_| fail_press()),
            Breaking { broken, both },
            BreakingToo { both },
        ))
    }
}

/// Panics with the builds' one text, located at the line that calls it, when `broken` holds, and
/// records `view` with that line.
#[track_caller]
fn fail_build_if(view: &'static str, broken: bool) {
    if broken {
        let line = std::panic::Location::caller().line();
        BUILD_PANIC_LINES.with(|lines| lines.borrow_mut().push((view, line)));
        panic!("the build failed");
    }
}

thread_local! {
    /// The line of the last press's panic.
    static PRESS_PANIC_LINE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Panics with the press's text, located at the line that calls it, and records that line.
#[track_caller]
fn fail_press() {
    let line = std::panic::Location::caller().line();
    PRESS_PANIC_LINE.with(|raised| raised.set(line));
    panic!("the press failed");
}

/// Panics in its build while `broken` or `both` holds.
#[derive(Clone, StatelessView)]
struct Breaking {
    broken: Signal<bool>,
    both: Signal<bool>,
}

impl PartialEq for Breaking {
    fn eq(&self, _: &Self) -> bool {
        false
    }
}

impl StatelessView for Breaking {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        fail_build_if("Breaking", self.broken.get(ctx) || self.both.get(ctx));
        Text::new("Whole")
    }
}

/// Panics in its build while `both` holds, on another line than [`Breaking`].
#[derive(Clone, StatelessView)]
struct BreakingToo {
    both: Signal<bool>,
}

impl PartialEq for BreakingToo {
    fn eq(&self, _: &Self) -> bool {
        false
    }
}

impl StatelessView for BreakingToo {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        fail_build_if("BreakingToo", self.both.get(ctx));
        Text::new("Whole too")
    }
}

/// Keeps every window the host hands it, as a tool serving agents does.
struct Windows(Arc<CrossThreadMutex<Vec<AgentWindow>>>);

impl DevAgentHook for Windows {
    fn attach(&mut self) -> bool {
        true
    }

    fn window_opened(&mut self, window: AgentWindow) {
        self.0.lock().push(window);
    }
}

/// The answer the next frame's drain gives.
fn answer<T>(host: &mut HeadlessHost, mut answer: AgentAnswer<T>) -> Result<T, ErrorObject> {
    for _ in 0..10 {
        let _ = host.pump(Duration::from_millis(16));
        if let Some(answered) = answer.try_take() {
            return answered;
        }
    }
    panic!("the call is not answered within 10 frames");
}

/// Presses the button named `name`.
fn press(host: &mut HeadlessHost, window: &AgentWindow, name: &str) {
    let call = host
        .lease(window, ClientRole::Driver)
        .expect("the driver's lease")
        .call::<ElementPerformAction>(ActParams::new(
            Target::Locator(Locator::named(name)),
            ActionName::Invoke,
        ))
        .expect("the inbox has room");
    answer(host, call).expect("the press is delivered");
    let _ = host.pump(Duration::from_millis(16));
}

/// The window's log after `since`, at most `max_entries`.
fn log(
    host: &mut HeadlessHost,
    window: &AgentWindow,
    since: Option<u64>,
    max_entries: Option<u32>,
) -> LogJournal {
    let mut params = LogParams::new(window.id());
    params.since = since;
    params.max_entries = max_entries;
    let call = host
        .lease(window, ClientRole::Observer)
        .expect("an observer's lease")
        .call::<method::WindowLog>(params)
        .expect("the inbox has room");
    answer(host, call).expect("the journal is read")
}

/// The view shown in a host whose development agent holds its window.
fn shown() -> (HeadlessHost, HeadlessDevAgent, AgentWindow) {
    let windows = Arc::new(CrossThreadMutex::new(Vec::new()));
    let mut agent = HeadlessDevAgent::attach(Windows(Arc::clone(&windows)));
    let mut host = HeadlessHost::new(HeadlessWindow::new(200, 200)).with_dev_agent(&mut agent);
    host.attach(&Faulty).expect("mount");
    let _ = host.pump(Duration::from_millis(16));
    let window = windows
        .lock()
        .pop()
        .expect("the host handed the agent its window");
    (host, agent, window)
}

/// A build that panics is replaced by an error view. The log holds the panic with its text, the
/// line that raised it, the
/// hook and the element path, which ends at the view that failed, and a subscriber is sent the
/// same entry; the window still answers.
#[test]
fn a_view_whose_build_panics_reaches_the_log_and_the_stream() {
    let (mut host, _agent, window) = shown();
    let subscriber = host
        .lease(&window, ClientRole::Observer)
        .expect("an observer's lease");
    let subscribed = subscriber
        .call::<method::EventsSubscribe>(flui_protocol::events::SubscribeParams::new(vec![
            EventFilter::new(EventName::WindowLogEntryAdded),
        ]))
        .expect("the inbox has room");
    answer(&mut host, subscribed).expect("subscribed");
    let events = subscriber.stream();
    assert_eq!(log(&mut host, &window, None, None), LogJournal::default());

    press(&mut host, &window, "Break");

    let journal = log(&mut host, &window, None, None);
    assert_eq!(journal.dropped, 0, "{journal:?}");
    let [entry] = journal.entries.as_slice() else {
        panic!("one entry: {journal:?}");
    };
    assert_eq!(
        (entry.seq, entry.kind, entry.frame_dropped),
        (1, LogEntryKind::ViewPanic, false)
    );
    assert_eq!(entry.message.as_deref(), Some("the build failed"));
    assert_eq!(entry.site.as_deref(), Some("build"));
    let path = entry.path.as_deref().expect("the entry names its path");
    assert!(path.contains("Breaking"), "{path}");
    // A build without `debug_assertions` records no location (ADR-0537 §3).
    assert_eq!(
        entry
            .panic_location
            .as_ref()
            .map(|raised| (failed_view(path), raised.file.as_str(), raised.line))
            .into_iter()
            .collect::<Vec<(&str, &str, u32)>>(),
        raised_lines()
            .into_iter()
            .filter(|_| cfg!(debug_assertions))
            .map(|(view, line)| (view, file!(), line))
            .collect::<Vec<(&str, &str, u32)>>(),
        "the entry names the line it was raised at, in a debug build"
    );

    let streamed: Vec<Event> = std::iter::from_fn(|| events.try_next()).collect();
    let [Event::WindowLogEntryAdded(event)] = streamed.as_slice() else {
        panic!("one window.log_entry_added event: {streamed:?}");
    };
    assert_eq!(event.window, window.id());
    assert_eq!(&event.entry, entry);

    let after = log(&mut host, &window, Some(entry.seq), None);
    assert_eq!(
        after,
        LogJournal::default(),
        "nothing after the last one read"
    );
}

/// The views whose builds panicked so far, each with the line its panic was raised at.
fn raised_lines() -> Vec<(&'static str, u32)> {
    BUILD_PANIC_LINES.with(|lines| lines.borrow().clone())
}

/// The view an entry's path names first: the view that failed.
fn failed_view(path: &str) -> &'static str {
    let first = path
        .strip_prefix("at ")
        .and_then(|path| path.split(" < ").next())
        .unwrap_or_else(|| panic!("a path that starts at the failed view: {path}"));
    if first.starts_with("BreakingToo") {
        "BreakingToo"
    } else if first.starts_with("Breaking") {
        "Breaking"
    } else {
        panic!("a path that starts at one of the failing views: {path}")
    }
}

/// Two views whose builds panic with one text each reach the log as their own entry, naming the
/// line that raised it: a text names no line, so the second view does not take the first one's,
/// and neither entry takes the other's.
#[test]
fn two_panics_with_one_text_name_their_own_lines() {
    let (mut host, _agent, window) = shown();

    press(&mut host, &window, "Break both");

    let journal = log(&mut host, &window, None, None);
    let mut reported: Vec<(&'static str, Option<(String, u32)>)> = journal
        .entries
        .iter()
        .map(|entry| {
            assert_eq!(
                (entry.kind, entry.message.as_deref()),
                (LogEntryKind::ViewPanic, Some("the build failed")),
                "{journal:?}"
            );
            let location = entry
                .panic_location
                .as_ref()
                .map(|location| (location.file.clone(), location.line));
            let path = entry.path.as_deref().expect("each entry names its path");
            (failed_view(path), location)
        })
        .collect();
    let raised = raised_lines();
    assert_eq!(raised.len(), 2, "both builds panicked: {raised:?}");
    assert_ne!(
        raised[0].1, raised[1].1,
        "the two builds raise on two lines"
    );
    let mut expected: Vec<(&'static str, Option<(String, u32)>)> = raised
        .into_iter()
        // A build without `debug_assertions` records no location (ADR-0537 §3).
        .map(|(view, line)| {
            (
                view,
                cfg!(debug_assertions).then(|| (file!().to_owned(), line)),
            )
        })
        .collect();
    reported.sort_unstable();
    expected.sort_unstable();
    assert_eq!(reported, expected, "each entry names its own view's line");
}

/// A press whose callback panics reaches the log as the callback's entry, naming the line of the
/// callback's panic: the catch of the owner's turn keeps where it was raised through the catches
/// of the dispatch it ran inside, which resume it to the turn.
#[test]
fn a_callback_panic_names_the_line_of_its_callback() {
    let (mut host, _agent, window) = shown();

    let mut call = host
        .lease(&window, ClientRole::Driver)
        .expect("the driver's lease")
        .call::<ElementPerformAction>(ActParams::new(
            Target::Locator(Locator::named("Throw")),
            ActionName::Invoke,
        ))
        .expect("the inbox has room");
    for _ in 0..10 {
        let _ = host.pump_past_failures(Duration::from_millis(16));
        if call.try_take().is_some() {
            break;
        }
    }
    let _ = host.pump_past_failures(Duration::from_millis(16));

    let journal = log(&mut host, &window, None, None);
    let entry = journal
        .entries
        .iter()
        .find(|entry| entry.message.as_deref() == Some("the press failed"))
        .unwrap_or_else(|| panic!("the press's panic is an entry: {journal:?}"));
    let pressed = PRESS_PANIC_LINE.with(std::cell::Cell::get);
    assert_ne!(pressed, 0, "the press's callback ran: {entry:?}");
    // A build without `debug_assertions` records no location (ADR-0537 §3).
    assert_eq!(
        entry
            .panic_location
            .as_ref()
            .map(|raised| (raised.file.as_str(), raised.line)),
        cfg!(debug_assertions).then_some((file!(), pressed)),
        "the entry names the line of its callback, in a debug build: {entry:?}"
    );
}
