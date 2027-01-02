//! An application that shows what its host tells it: the lifecycle states and the notices it
//! heard, the surface it was given, what pressed it, the last key and the clipboard.
//!
//! The live device scenario of `flui-cli` (`cli_live_device`) has the operating system act on it
//! and reads the answer from its semantics tree. Each fact is one line of text, `name: value`,
//! and the lines that keep a journal hold everything since the application started, so an entry
//! gone from one means that the process started over.

use flui::interaction::{
    ClipboardCapability, ClipboardHandle, Key, KeyEventResult, KeyState, PointerEvent,
};
use flui::platform::HostNotice;
use flui::prelude::*;
use flui::view::{HostNoticeSubscription, LifecycleHandle, LifecycleSubscription, WriterSource};
use flui::widgets::{Focus, Listener, SafeArea};

/// The text Copy puts on the clipboard.
pub const COPIED: &str = "from the host events application";

/// The application's locations. A link of its scheme opens one: `hostevents:///item/7`.
#[derive(Routable, Clone, Debug, PartialEq)]
pub enum Route {
    #[route("/")]
    Events,
    #[route("/item/:id")]
    Item { id: u32 },
}

/// The application: the events page, and an item page a link opens over it.
#[must_use]
pub fn host_events_app() -> Router<Route> {
    Router::new(Route::Events, |route: &Route, _ctx| match route {
        Route::Events => EventsPage.boxed(),
        Route::Item { id } => ItemPage { id: *id }.boxed(),
    })
}

/// Starts the application, on the device it was built for.
///
/// # Errors
///
/// What the platform refused of the launch.
pub fn run() -> Result<(), flui::LaunchError> {
    flui::run_app(host_events_app())
}

#[derive(Clone, StatefulView)]
struct EventsPage;

/// What the page heard, one signal for each line.
#[derive(Clone, Copy)]
struct EventLog {
    states: Signal<Vec<String>>,
    notices: Signal<Vec<String>>,
    presses: Signal<Vec<String>>,
    key: Signal<String>,
    clipboard: Signal<String>,
}

struct EventsState {
    event_log: EventLog,
    writer: WriterSource,
    clipboard: Option<ClipboardHandle>,
    /// Held for the life of the page: dropping either ends its line.
    subscriptions: Option<(LifecycleSubscription, HostNoticeSubscription)>,
}

impl StatefulView for EventsPage {
    type State = EventsState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let event_log = EventLog {
            states: ctx.signal(Vec::new()),
            notices: ctx.signal(Vec::new()),
            presses: ctx.signal(Vec::new()),
            key: ctx.signal("none".to_owned()),
            clipboard: ctx.signal("not read".to_owned()),
        };
        EventsState {
            event_log,
            writer: ctx.writer_source(),
            clipboard: ctx.capability::<ClipboardCapability>().ok(),
            subscriptions: None,
        }
    }
}

impl ViewState<EventsPage> for EventsState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        let lifecycle = ctx
            .lifecycle_handle()
            .expect("BUG: a mounted page has a presentation");
        self.subscriptions = Some(subscribe(&lifecycle, self.event_log, &self.writer));
    }

    fn build(&self, _view: &EventsPage, ctx: &dyn BuildContext) -> impl IntoView {
        let event_log = self.event_log;
        let surface = MediaQuery::of(ctx);
        let journal = |signal: Signal<Vec<String>>| signal.with(ctx, |entries| entries.join(", "));
        let lines = Column::new((
            Text::new(format!("states: {}", journal(event_log.states))),
            Text::new(format!("notices: {}", journal(event_log.notices))),
            Text::new(format!(
                "surface: {}x{}",
                surface.size.width.round(),
                surface.size.height.round()
            )),
            Text::new(format!("brightness: {:?}", surface.platform_brightness)),
            Text::new(format!("presses: {}", journal(event_log.presses))),
            Text::new(format!("key: {}", event_log.key.get(ctx))),
            Text::new(format!("clipboard: {}", event_log.clipboard.get(ctx))),
            target(event_log),
            self.copy_button(),
            self.paste_button(),
        ));
        Focus::new(SafeArea::new(lines))
            .autofocus(true)
            // A focusable node takes the lines' text as its own name.
            .include_semantics(false)
            .on_key_event(move |ctx, event| {
                if matches!(event.state, KeyState::Down(_)) {
                    event_log.key.set(ctx, typed(&event.key)).report();
                }
                KeyEventResult::Ignored
            })
    }
}

impl EventsState {
    fn copy_button(&self) -> RawButton {
        let clipboard = self.clipboard.clone();
        let (writer, shown) = (self.writer.clone(), self.event_log.clipboard);
        RawButton::new(Text::new("Copy")).on_pressed(move |_ctx| {
            let Some(clipboard) = &clipboard else { return };
            let writer = writer.clone();
            clipboard.write_text(COPIED).on_complete(move |written| {
                let line = match written {
                    Ok(Ok(())) => "written".to_owned(),
                    refused => format!("{refused:?}"),
                };
                writer.write(|ctx| shown.set(ctx, line).report());
            });
        })
    }

    fn paste_button(&self) -> RawButton {
        let clipboard = self.clipboard.clone();
        let (writer, shown) = (self.writer.clone(), self.event_log.clipboard);
        RawButton::new(Text::new("Paste")).on_pressed(move |_ctx| {
            let Some(clipboard) = &clipboard else { return };
            let writer = writer.clone();
            clipboard.read_text().on_complete(move |read| {
                let line = match read {
                    Ok(Ok(Some(text))) => format!("pasted {text}"),
                    other => format!("{other:?}"),
                };
                writer.write(|ctx| shown.set(ctx, line).report());
            });
        })
    }
}

/// Journals every state and notice from here on, after the state the
/// application is in.
fn subscribe(
    lifecycle: &LifecycleHandle,
    event_log: EventLog,
    writer: &WriterSource,
) -> (LifecycleSubscription, HostNoticeSubscription) {
    let note = |signal: Signal<Vec<String>>| {
        let writer = writer.clone();
        move |entry: String| {
            writer.write(|ctx| {
                signal
                    .update(ctx, |entries| entries.push(entry.clone()))
                    .report();
            });
        }
    };
    let (state, notice) = (note(event_log.states), note(event_log.notices));
    let (current, states) = lifecycle
        .subscribe({
            let state = state.clone();
            move |changed| state(format!("{changed:?}"))
        })
        .expect("BUG: a page is mounted in an open presentation");
    if let Some(current) = current {
        state(format!("{current:?}"));
    }
    let notices = lifecycle
        .subscribe_notices(move |heard| {
            // A session end carries its request, whose address changes from run to run.
            let entry = match heard {
                HostNotice::SessionEnding(_) => "SessionEnding".to_owned(),
                heard => format!("{heard:?}"),
            };
            notice(entry);
        })
        .expect("BUG: a page is mounted in an open presentation");
    (states, notices)
}

/// The text a key types, or its name.
fn typed(key: &Key) -> String {
    match key {
        Key::Character(text) => text.as_str().to_owned(),
        key => format!("{key:?}"),
    }
}

/// Where the scenario presses: it journals what each press was made with.
fn target(event_log: EventLog) -> Listener {
    Listener::new()
        .on_pointer_down(move |ctx, event| {
            let PointerEvent::Down(press) = event.global else {
                return Ok(());
            };
            let with = format!("{:?}", press.pointer.kind);
            event_log
                .presses
                .update(ctx, |presses| presses.push(with.clone()))
        })
        .child(SizedBox::new(200.0, 80.0).child(Center::new().child(Text::new("Press here"))))
}

/// What a link opens: its number, and nothing else to find.
#[derive(Clone, StatelessView)]
struct ItemPage {
    id: u32,
}

impl StatelessView for ItemPage {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        SafeArea::new(Center::new().child(Text::new(format!("item: {}", self.id))))
    }
}
