//! The failures a window contained reach its development agent as its log (`log.journal`, the
//! `log.entry_added` event): a callback that panics while an agent acts, a view whose build
//! panics, the journal's cursor and its bound.

use std::sync::Arc;
use std::time::Duration;

use flui_protocol::events::{Event, EventFilter, EventKind};
use flui_protocol::log::{LogEntry, LogEntryKind, LogJournal, LogParams};
use flui_protocol::method::{self, SemanticsAct};
use flui_protocol::{
    act::ActParams, error::ErrorObject, locator::Locator, locator::Target, wire::ActionName,
};
use flui_testing::host::{HeadlessDevAgent, HeadlessHost, HeadlessWindow};
use flui_view::Signal;
use flui_view::dev_agent::{AgentAnswer, AgentWindow, DevAgentHook};
use flui_view::prelude::*;
use flui_widgets::{Column, RawButton, Text};
use parking_lot::Mutex;

/// The most entries a window's log holds (`agent_log::ENTRIES_HELD`).
const ENTRIES_HELD: usize = 256;

/// A button "Boom" whose press panics, and a button "Break" after which the view's build
/// panics until "Mend" is pressed.
#[derive(Clone, StatefulView)]
struct Faulty;

struct FaultyState {
    broken: Signal<bool>,
}

impl StatefulView for Faulty {
    type State = FaultyState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        FaultyState {
            broken: ctx.signal(false),
        }
    }
}

impl ViewState<Faulty> for FaultyState {
    fn build(&self, _view: &Faulty, ctx: &dyn BuildContext) -> impl IntoView {
        let broken = self.broken;
        Column::new((
            RawButton::new(Text::new("Boom"))
                .on_pressed(|_| std::panic::panic_any("the press failed".to_owned())),
            RawButton::new(Text::new("Break")).on_pressed(move |ctx| broken.set(ctx, true)),
            Breaking { broken },
        ))
    }
}

/// Panics in its build while `broken` holds.
#[derive(Clone, StatelessView)]
struct Breaking {
    broken: Signal<bool>,
}

impl PartialEq for Breaking {
    fn eq(&self, _: &Self) -> bool {
        false
    }
}

impl StatelessView for Breaking {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        assert!(!self.broken.get(ctx), "the build failed");
        Text::new("Whole")
    }
}

/// Keeps every window the host hands it, as a tool serving agents does.
struct Windows(Arc<Mutex<Vec<AgentWindow>>>);

impl DevAgentHook for Windows {
    fn attach(&mut self) -> bool {
        true
    }

    fn window_opened(&mut self, window: AgentWindow) {
        self.0.lock().push(window);
    }
}

/// The answer the next frame's drain gives.
#[expect(
    clippy::result_large_err,
    reason = "the error object is the answer under test"
)]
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
    let call = window
        .call::<SemanticsAct>(ActParams::new(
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
    let call = window
        .call::<method::LogJournal>(params)
        .expect("the inbox has room");
    answer(host, call).expect("the journal is read")
}

/// The view shown in a host whose development agent holds its window.
fn shown() -> (HeadlessHost, HeadlessDevAgent, AgentWindow) {
    let windows = Arc::new(Mutex::new(Vec::new()));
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

/// What one failure says, without its number.
fn said(failure: &LogEntry) -> (LogEntryKind, bool, Option<&str>, Option<&str>) {
    (
        failure.kind,
        failure.frame_dropped,
        failure.message.as_deref(),
        failure.site.as_deref(),
    )
}

/// A press an agent runs panics: the runtime contains it, the journal holds it with the
/// panic's text, and a subscriber is sent it as a `log.entry_added` event; the window goes on.
#[test]
fn a_callback_that_panics_while_an_agent_acts_reaches_the_journal_and_the_stream() {
    let (mut host, _agent, window) = shown();
    let subscribed = window
        .subscribe(vec![EventFilter::new(EventKind::LogEntryAdded)])
        .expect("the inbox has room");
    let mut events = answer(&mut host, subscribed).expect("subscribed");
    assert_eq!(log(&mut host, &window, None, None), LogJournal::default());

    press(&mut host, &window, "Boom");

    let journal = log(&mut host, &window, None, None);
    assert_eq!(journal.dropped, 0, "{journal:?}");
    assert_eq!(journal.entries.len(), 1, "{journal:?}");
    let failure = &journal.entries[0];
    assert_eq!(failure.seq, 1);
    assert_eq!(
        said(failure),
        (
            LogEntryKind::CallbackPanic,
            false,
            Some("the press failed"),
            None
        )
    );
    assert!(!failure.internal_invariant);

    let streamed: Vec<Event> = std::iter::from_fn(|| events.try_next()).collect();
    assert_eq!(streamed.len(), 1, "{streamed:?}");
    let Event::LogEntryAdded(event) = &streamed[0] else {
        panic!("a log.entry_added event: {streamed:?}");
    };
    assert_eq!(event.window, window.id());
    assert_eq!(&event.entry, failure);

    // The window still answers, and a second press is the next failure.
    press(&mut host, &window, "Boom");
    let journal = log(&mut host, &window, Some(1), None);
    assert_eq!(
        journal.entries.iter().map(|f| f.seq).collect::<Vec<_>>(),
        [2]
    );
}

/// A build that panics is replaced by an error view; the journal names the hook and the
/// element path, which ends at the view that failed.
#[test]
fn a_view_whose_build_panics_is_journaled_with_its_hook_and_path() {
    let (mut host, _agent, window) = shown();

    press(&mut host, &window, "Break");

    let journal = log(&mut host, &window, None, None);
    let failure = journal
        .failures
        .iter()
        .find(|failure| failure.kind == LogEntryKind::ViewPanic)
        .unwrap_or_else(|| panic!("a view panic: {journal:?}"));
    assert_eq!(
        said(failure),
        (
            LogEntryKind::ViewPanic,
            false,
            Some("the build failed"),
            Some("build")
        )
    );
    let path = failure.path.as_deref().expect("the failure names its path");
    assert!(path.contains("Breaking"), "{path}");
}

/// The journal keeps the latest failures and counts the ones it let go; `since` and
/// `max_entries` page through what it holds.
#[test]
fn the_journal_holds_the_latest_failures_and_counts_the_rest() {
    let (mut host, _agent, window) = shown();
    let pressed = ENTRIES_HELD + 2;
    for _ in 0..pressed {
        press(&mut host, &window, "Boom");
    }
    let last = u64::try_from(pressed).expect("a small count");

    let journal = log(&mut host, &window, None, None);
    assert_eq!(journal.entries.last().map(|e| e.seq), Some(last));
    assert_eq!(journal.dropped, 2, "the two oldest went");
    assert_eq!(journal.entries.len(), ENTRIES_HELD);
    assert_eq!(journal.entries[0].seq, 3);
    assert_eq!(journal.entries[ENTRIES_HELD - 1].seq, last);

    let page = log(&mut host, &window, Some(last - 3), Some(2));
    assert_eq!(page.dropped, 0);
    assert_eq!(
        page.entries.iter().map(|f| f.seq).collect::<Vec<_>>(),
        [last - 2, last - 1]
    );
    let caught_up = log(&mut host, &window, Some(last), None);
    assert_eq!(caught_up.entries, Vec::new());
}
