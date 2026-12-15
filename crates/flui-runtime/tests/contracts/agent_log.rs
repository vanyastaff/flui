//! A view whose build panics while an agent drives the window reaches the agent as an entry of
//! the window's log: `window.log` returns it and a subscriber is sent it as
//! `window.log_entry_added`.
//! The journal's numbering, bound and paging, and the reports a host makes of the panics it
//! contains, are pinned beside the journal (`ui_runtime::agent_log`'s tests).

use flui_protocol::session::ClientRole;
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

/// A button "Break" after which the view's build panics.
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
    fn build(&self, _view: &Faulty, _ctx: &dyn BuildContext) -> impl IntoView {
        let broken = self.broken;
        Column::new((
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
#[allow(
    clippy::result_large_err,
    reason = "the error object is the answer under test; the lint fires only where pointers are 64 bits wide"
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
