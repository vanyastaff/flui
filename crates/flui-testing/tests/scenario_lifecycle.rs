//! Lifecycle, persistence, expectation, chord, plugin, and session-end tests
//! driven through `scenario::Tester`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_protocol::client::Connection as _;
use flui_testing::scenario::{Role, TestError, TestWindow, Tester, WindowSpec, find, matcher};
use flui_view::prelude::*;
use flui_view::{Signal, StatefulView};
use flui_widgets::{Center, Column, RawButton, SizedBox, Text};

#[derive(Clone, StatefulView)]
struct Counter;

struct CounterState {
    count: Signal<u32>,
}

impl StatefulView for Counter {
    type State = CounterState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        CounterState {
            count: ctx.signal(0),
        }
    }
}

impl ViewState<Counter> for CounterState {
    fn build(&self, _view: &Counter, ctx: &dyn BuildContext) -> impl IntoView {
        let count = self.count;
        Center::new().child(Column::new((
            Text::new(count.get(ctx).to_string()),
            SizedBox::height(16.0),
            RawButton::new(Text::new("Increment"))
                .on_pressed(move |ctx| count.update(ctx, |n| *n += 1)),
        )))
    }
}

fn panic_text(run: impl FnOnce()) -> String {
    let payload = flui_foundation::panic::catch(run).expect_err("the expectation fails");
    payload
        .payload()
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| {
            payload
                .payload()
                .downcast_ref::<&str>()
                .map(|text| (*text).to_owned())
        })
        .unwrap_or_default()
}

#[test]
fn an_expectation_on_an_idle_application_fails_at_once_with_what_the_window_shows() {
    let mut t = Tester::mount(Counter);
    let before = t.connection().now().time;
    let message = panic_text(|| t.expect(&find::text("7"), matcher::exists()));
    assert!(message.contains("idle"), "{message}");
    assert!(
        message.contains("Increment"),
        "the outline lists the button: {message}"
    );
    assert_eq!(
        t.connection().now().time,
        before,
        "an idle application's clock does not move inside an expectation"
    );
}

#[test]
fn an_element_disabled_through_an_ancestor_is_not_enabled() {
    use flui_protocol::act::ActionabilityCheck;

    let mut t = Tester::mount(
        flui_widgets::Semantics::new()
            .container(true)
            .enabled(false)
            .label("Group")
            .child(RawButton::new(Text::new("Inside")).on_pressed(|_| {})),
    );
    let err = t
        .try_tap(&find::button("Inside"))
        .expect_err("a button under a disabled ancestor is not enabled");
    assert!(
        matches!(
            err,
            TestError::NotActionable {
                check: Some(ActionabilityCheck::Enabled),
                ..
            }
        ),
        "{err:?}"
    );
    drop(err);
    t.finish();
}

/// A `FutureBuilder` that shows "waiting" until the returned call wakes it
/// with 7.
fn pending_future() -> (Tester, impl FnOnce()) {
    use std::task::{Context, Poll, Waker};

    use flui_widgets::{FutureBuilder, FutureFactory, SnapshotBuilder};

    let waker: Rc<RefCell<Option<Waker>>> = Rc::default();
    let ready: Rc<RefCell<bool>> = Rc::default();
    let factory: FutureFactory<u32, ()> = {
        let waker = Rc::clone(&waker);
        let ready = Rc::clone(&ready);
        Rc::new(move || {
            let waker = Rc::clone(&waker);
            let ready = Rc::clone(&ready);
            Box::pin(std::future::poll_fn(move |ctx: &mut Context<'_>| {
                if *ready.borrow() {
                    return Poll::Ready(Ok(7));
                }
                *waker.borrow_mut() = Some(ctx.waker().clone());
                Poll::Pending
            }))
        })
    };
    let builder: SnapshotBuilder<u32, ()> = Rc::new(|_ctx, snapshot| {
        let text = snapshot
            .data()
            .map_or_else(|| "waiting".to_owned(), |value| format!("got {value}"));
        Text::new(text).into_view().boxed()
    });
    let mut t = Tester::mount(FutureBuilder::keyed(Some(1_u32), factory, builder));
    t.expect(&find::text("waiting"), matcher::exists());
    let wake = move || {
        *ready.borrow_mut() = true;
        waker
            .borrow_mut()
            .take()
            .expect("the first poll stored its waker")
            .wake();
    };
    (t, wake)
}

/// A completion the test wakes between frames is polled by a frame the
/// expectation runs before it reads; the expectation reads the tree that
/// frame committed before it calls the application idle.
#[test]
fn an_expectation_reads_the_tree_a_ready_completion_committed() {
    let (mut t, wake) = pending_future();
    wake();
    t.expect(&find::text("got 7"), matcher::exists());
    t.finish();
}

/// What a focused element heard: each key event as `down`/`up`/`repeat`, its
/// key, and `^` for each of Control and Shift held.
fn key_log() -> (Tester, Rc<RefCell<Vec<String>>>) {
    use flui_interaction::focus::KeyEventResult;
    use flui_platform::input::keyboard::{Key, KeyPress, KeyState, Modifiers};

    let log = Rc::new(RefCell::new(Vec::new()));
    let heard = Rc::clone(&log);
    let t = Tester::mount(
        flui_widgets::Focus::new(SizedBox::new(40.0, 40.0))
            .autofocus(true)
            .on_key_event(move |_ctx, event| {
                let state = match event.state {
                    KeyState::Down(KeyPress::AutoRepeat) => "repeat",
                    KeyState::Down(_) => "down",
                    KeyState::Up => "up",
                };
                let key = match &event.key {
                    Key::Named(named) => named.as_str().to_owned(),
                    Key::Character(text) => text.as_str().to_owned(),
                    other => format!("{other:?}"),
                };
                let held = [Modifiers::CONTROL, Modifiers::SHIFT]
                    .into_iter()
                    .filter(|modifier| event.modifiers.contains(*modifier))
                    .count();
                heard
                    .borrow_mut()
                    .push(format!("{state} {key}{}", "^".repeat(held)));
                KeyEventResult::Handled
            }),
    );
    (t, log)
}

#[test]
fn press_keys_presses_each_chord_in_turn_and_releases_it_in_reverse() {
    let (mut t, log) = key_log();
    t.press_keys(&["Control+a", "Enter", "Shift++"]);
    assert_eq!(
        *log.borrow(),
        [
            "down Control^",
            "down a^",
            "up a^",
            "up Control",
            "down Enter",
            "up Enter",
            "down Shift^",
            "down +^",
            "up +^",
            "up Shift",
        ]
    );
    t.finish();
}

/// A chord is read as the protocol reads it: one that does not read (a `+` with no key after it,
/// a key after a `+` key with no `+` between, a key name with space around it, no key at all) is
/// refused `invalid_argument`, and nothing of the call is pressed, the chords before it included.
#[test]
fn a_chord_that_does_not_read_presses_nothing() {
    for chord in ["Control+", "Shift+", "+a", "a++b", "Control + a", ""] {
        let (mut t, log) = key_log();
        let error = t
            .try_press_keys(&["Enter", chord])
            .expect_err("a chord that does not read is refused");
        let TestError::Agent { error: refused, .. } = &error else {
            panic!("{chord:?}: {error:?}");
        };
        assert_eq!(
            refused.code,
            flui_protocol::error::ErrorCode::InvalidArgument,
            "{chord:?}: {error:?}"
        );
        assert!(log.borrow().is_empty(), "{chord:?}: {:?}", log.borrow());
        drop(error);
        t.finish();
    }
}

/// A `+` where a key stands is the plus key, alone or after modifiers; a space is the space key.
#[test]
fn the_plus_key_and_the_space_key_are_pressed_as_keys() {
    let cases: [(&str, &[&str]); 4] = [
        ("+", &["down +", "up +"]),
        (
            "Control++",
            &["down Control^", "down +^", "up +^", "up Control"],
        ),
        (
            "Shift+Control++",
            &[
                "down Shift^",
                "down Control^^",
                "down +^^",
                "up +^^",
                "up Control^",
                "up Shift",
            ],
        ),
        (" ", &["down  ", "up  "]),
    ];
    for (chord, heard) in cases {
        let (mut t, log) = key_log();
        t.press_keys(&[chord]);
        assert_eq!(*log.borrow(), heard, "{chord:?}");
        t.finish();
    }
}

/// One line of text, kept in the window's storage.
#[derive(Debug, PartialEq)]
struct Note(String);

impl flui_view::persist::Document for Note {
    const NAME: flui_platform::StorageName = flui_platform::StorageName::from_static("note");
    const VERSION: u32 = 1;
    const MAX_BYTES: u64 = 64;

    fn initial() -> Self {
        Self(String::new())
    }

    fn encode(&self) -> Vec<u8> {
        self.0.clone().into_bytes()
    }

    fn decode(_version: u32, body: &[u8]) -> Result<Self, flui_view::persist::DecodeError> {
        String::from_utf8(body.to_vec())
            .map(Self)
            .map_err(|error| flui_view::persist::DecodeError::new(error.to_string()))
    }
}

/// What a [`Notebook`] took in `init_state`: its document, its window's close
/// guard and a hold over the close when it was asked to take one.
#[derive(Default)]
struct Opened {
    note: Option<flui_view::persist::Persisted<Note>>,
    #[expect(dead_code, reason = "held to keep the close guard active until drop")]
    hold: Option<flui_view::CloseHold>,
    lifecycle: Vec<flui_view::AppLifecycleState>,
    /// How many session-ended notices reached the window.
    session_ended: usize,
    _observation: Option<flui_view::LifecycleSubscription>,
    _notices: Option<flui_view::HostNoticeSubscription>,
}

/// Opens [`Note`] and the window's close guard, and records the window's
/// lifecycle; each mount, a restart's included, refills `opened`.
#[derive(Clone, StatefulView)]
struct Notebook {
    hold_close: bool,
    /// Written into the note when the window detaches.
    save_on_detach: Option<&'static str>,
    /// Panics when the session-ended notice arrives and when the window
    /// detaches.
    panic_at_session_end: bool,
    opened: Rc<RefCell<Opened>>,
    /// A write hold each state of the tree takes on this storage and drops
    /// with the state.
    state_hold: Option<flui_platform::testing::MemoryStorage>,
    /// The storage whose note the state reads as it is disposed, and where it
    /// records whether the note was stored by then.
    stored_at_dispose: Option<(
        flui_platform::testing::MemoryStorage,
        Rc<Cell<Option<bool>>>,
    )>,
}

/// The notebook, and the write hold the state keeps for its lifetime.
struct NotebookState(
    Notebook,
    #[expect(
        dead_code,
        reason = "held for its drop: the state releases it as it is disposed"
    )]
    Option<flui_platform::testing::WriteHold>,
);

impl StatefulView for Notebook {
    type State = NotebookState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        NotebookState(
            self.clone(),
            self.state_hold
                .as_ref()
                .map(flui_platform::testing::MemoryStorage::hold_writes),
        )
    }
}

impl ViewState<Notebook> for NotebookState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        let guard = ctx
            .close_guard()
            .expect("a hosted window has a close guard");
        let lifecycle = Rc::clone(&self.0.opened);
        let save_on_detach = self.0.save_on_detach;
        let panic_at_session_end = self.0.panic_at_session_end;
        let noticed = Rc::clone(&self.0.opened);
        let notices = ctx
            .lifecycle_handle()
            .expect("a hosted window has a lifecycle")
            .subscribe_notices(move |notice| {
                if matches!(notice, flui_platform::HostNotice::SessionEnded) {
                    noticed.borrow_mut().session_ended += 1;
                }
                assert!(
                    !(panic_at_session_end
                        && matches!(notice, flui_platform::HostNotice::SessionEnded)),
                    "a subscriber fails at the session's end"
                );
            })
            .expect("the window is open");
        let (_, observation) = ctx
            .lifecycle_handle()
            .expect("a hosted window has a lifecycle")
            .subscribe(move |state| {
                if state == flui_view::AppLifecycleState::Detached
                    && let Some(text) = save_on_detach
                {
                    let note = lifecycle.borrow().note.clone();
                    if let Some(note) = note {
                        note.set(Note(text.to_owned()))
                            .expect("a loaded note takes a value");
                    }
                }
                lifecycle.borrow_mut().lifecycle.push(state);
                assert!(
                    !(panic_at_session_end && state == flui_view::AppLifecycleState::Detached),
                    "an observer fails as the window detaches"
                );
            })
            .expect("the window is open");
        *self.0.opened.borrow_mut() = Opened {
            note: Some(flui_view::persist::Persisted::open(ctx)),
            hold: self.0.hold_close.then(|| guard.hold()),
            lifecycle: Vec::new(),
            session_ended: 0,
            _observation: Some(observation),
            _notices: Some(notices),
        };
    }

    fn dispose(&mut self) {
        if let Some((storage, stored)) = &self.0.stored_at_dispose {
            stored.set(Some(
                storage
                    .contents(&flui_platform::StorageName::from_static("note"))
                    .is_some(),
            ));
        }
    }

    fn build(&self, _view: &Notebook, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(40.0, 40.0)
    }
}

fn notebook(hold_close: bool) -> (Notebook, Rc<RefCell<Opened>>) {
    notebook_saving(hold_close, None, false)
}

fn notebook_saving(
    hold_close: bool,
    save_on_detach: Option<&'static str>,
    panic_at_session_end: bool,
) -> (Notebook, Rc<RefCell<Opened>>) {
    let opened = Rc::new(RefCell::new(Opened::default()));
    let view = Notebook {
        hold_close,
        save_on_detach,
        panic_at_session_end,
        opened: Rc::clone(&opened),
        state_hold: None,
        stored_at_dispose: None,
    };
    (view, opened)
}

/// The note the current run opened.
fn note(opened: &Rc<RefCell<Opened>>) -> flui_view::persist::Persisted<Note> {
    opened
        .borrow()
        .note
        .clone()
        .expect("init_state opened the note")
}

/// Poll `future` between frames until it completes.
fn settle<F: std::future::Future>(t: &mut Tester, future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let mut ctx = std::task::Context::from_waker(std::task::Waker::noop());
    for _ in 0..20 {
        if let std::task::Poll::Ready(output) = future.as_mut().poll(&mut ctx) {
            return output;
        }
        t.pump();
    }
    panic!("the future did not complete within 20 frames");
}

#[test]
fn a_window_without_storage_refuses_a_write() {
    let (view, opened) = notebook(false);
    let mut t = Tester::mount_in(view, TestWindow::default().without_storage());
    assert!(t.storage().is_none());
    let _ = settle(&mut t, note(&opened).load());
    assert!(
        note(&opened).set(Note("lost".to_owned())).is_err(),
        "a document with nowhere to go is read-only"
    );
    t.finish();
}

/// The close handler a test registers answers the user's close as the
/// application's handler answers a runner's window: kept open, the close is
/// recorded on the window's guard and the window stays.
#[test]
fn a_close_handler_the_test_registers_keeps_the_window_open() {
    use flui_runtime::owner_turn::{CloseRequestHandler, CloseResponse};

    let asked = Rc::new(Cell::new(0));
    let counted = Rc::clone(&asked);
    let (view, _opened) = notebook(false);
    let mut t = Tester::mount_in(
        view,
        TestWindow::default().close_request_handler(CloseRequestHandler::new(move |request| {
            assert_eq!(request.reason(), flui_view::CloseReason::User);
            counted.set(counted.get() + 1);
            CloseResponse::KeepOpen
        })),
    );
    assert!(
        !t.platform().request_close(flui_view::CloseReason::User),
        "the handler keeps the window open"
    );
    t.pump();
    assert!(!t.is_closed());
    assert_eq!(asked.get(), 1);
    t.finish();
}

/// A log subscriber that fails on every event of the owner turn's steps and
/// of the headless host's turn, as a faulty one does.
struct FailsOnOwnerTurnEvents;

impl tracing::Subscriber for FailsOnOwnerTurnEvents {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        let target = event.metadata().target();
        if target.starts_with("flui_runtime::owner_turn")
            || target.starts_with("flui_testing::host::turn")
        {
            panic!("log subscriber failed");
        }
    }

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

/// A quit whose consultation panics (the host's report of the cancelled
/// quit reaching a log subscriber that fails, after the close handler saved
/// a note and panicked) costs the turn none of its later steps: the note is
/// written in that turn, the window stays open, and the panic reaches the
/// test once the turn is done. The next quit waits for the note's save,
/// which holds the window's close, and the turns its release owes carry the
/// quit out without a hand pump.
///
/// Fails against a turn that runs the consultation uncontained (the note
/// stays unwritten) and against a host that owes no turn for a hold
/// released inside a turn (the window stays open). That the quit is
/// cancelled, not left consulting, is `quit_consultation`'s.
#[test]
fn a_quit_whose_consultation_panics_still_lets_the_turn_write() {
    use flui_runtime::owner_turn::{CloseRequestHandler, CloseResponse};

    let panics = Rc::new(Cell::new(true));
    let panicking = Rc::clone(&panics);
    let storage = flui_platform::testing::MemoryStorage::new();
    let (view, opened) = notebook(false);
    let saved = Rc::clone(&opened);
    let mut t = Tester::mount_in(
        view,
        TestWindow::default()
            .storage(storage.clone())
            .close_request_handler(CloseRequestHandler::new(move |_| {
                if panicking.get() {
                    note(&saved)
                        .set(Note("draft".to_owned()))
                        .expect("a loaded note takes a value");
                    panic!("deliberate handler panic under test");
                }
                CloseResponse::Close
            })),
    );
    let _ = settle(&mut t, note(&opened).load()).expect("an empty storage loads");

    let turn = tracing::subscriber::with_default(FailsOnOwnerTurnEvents, || {
        flui_foundation::panic::catch(|| {
            t.platform().request_quit();
            t.pump();
        })
    });
    assert!(turn.is_err(), "the subscriber's panic reaches the test");
    assert!(
        storage
            .contents(&flui_platform::StorageName::from_static("note"))
            .is_some(),
        "the turn wrote the note past the panic"
    );
    assert!(!t.is_closed(), "the window stays open");

    panics.set(false);
    t.platform().request_quit();
    // WaitUntil pumps only due frames; when the owed turns close the window,
    // the agent answers `Gone` without a second manual pump.
    let _ = t.try_wait_settled();
    assert!(
        t.is_closed(),
        "the next quit was asked again and went ahead"
    );
}

/// Hiding a focused window steps the application through `Inactive` to `Hidden`,
/// and showing it again steps back through `Inactive` to `Resumed` (ADR-0345).
#[test]
fn hiding_the_window_hides_the_application_and_showing_it_resumes() {
    use flui_view::AppLifecycleState::{Hidden, Inactive, Resumed};

    let (view, opened) = notebook(false);
    let mut t = Tester::mount(view);
    opened.borrow_mut().lifecycle.clear();

    t.platform().set_window_visible(false);
    assert_eq!(opened.borrow().lifecycle, [Inactive, Hidden]);
    opened.borrow_mut().lifecycle.clear();

    t.platform().set_window_visible(true);
    assert_eq!(opened.borrow().lifecycle, [Inactive, Resumed]);
    t.finish();
}

/// A phone's trip to the background with a write still in flight answers
/// `Block`, so the platform keeps the process running for it (ADR-0350 §2).
///
/// Fails against a host that answers `Proceed` to every session end.
#[test]
fn a_trip_to_the_background_with_a_write_in_flight_holds_the_process() {
    use flui_platform::{SessionEndAnswer, TargetPlatform};

    let (view, opened) = notebook(false);
    let mut t = Tester::mount_in(
        view,
        TestWindow::new(WindowSpec::default().platform(TargetPlatform::Android)),
    );
    let _ = settle(&mut t, note(&opened).load()).expect("an empty storage loads");
    let storage = t
        .storage()
        .cloned()
        .expect("a mounted window has a storage");
    let hold = storage.hold_writes();
    note(&opened)
        .set(Note("in flight".to_owned()))
        .expect("a loaded note takes a value");
    assert_eq!(t.platform().background(), SessionEndAnswer::Block);
    drop(hold);
    t.finish();
}

/// The capability a widget acquires.
struct GreetingCapability;

impl flui_platform::capability::Capability for GreetingCapability {
    type Handle = &'static str;
    const NAME: &'static str = "test-greeting";
}

/// A plugin that provides [`GreetingCapability`] with its greeting.
struct Greets(&'static str);

impl flui_platform::capability::Plugin for Greets {
    fn register(&self, registrar: &mut flui_platform::capability::CapabilityRegistrar) {
        let greeting = self.0;
        registrar.provide::<GreetingCapability>(
            move |_: &flui_platform::capability::ProviderContext<'_>| Ok(greeting),
        );
    }
}

/// Shows the greeting [`GreetingCapability`] answers, or the refusal's
/// reason.
#[derive(Clone, StatefulView)]
struct Greeter;

struct GreeterState {
    shown: String,
}

impl StatefulView for Greeter {
    type State = GreeterState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        GreeterState {
            shown: match ctx.capability::<GreetingCapability>() {
                Ok(greeting) => greeting.to_owned(),
                Err(refusal) => format!("{:?}", refusal.reason),
            },
        }
    }
}

impl ViewState<Greeter> for GreeterState {
    fn build(&self, _view: &Greeter, _ctx: &dyn BuildContext) -> impl IntoView {
        Center::new().child(Text::new(self.shown.clone()))
    }
}

/// A plugin the test registers answers the application's widget, an
/// override answers in its place, and a relaunch registers both again;
/// without either the widget is refused, as in a run without them.
#[test]
fn a_plugin_the_test_registers_answers_and_an_override_replaces_it() {
    let mut t = Tester::mount(Greeter);
    t.expect(&find::text("NotRegistered"), matcher::exists());
    t.finish();

    let mut t = Tester::mount_in(Greeter, TestWindow::default().plugin(Greets("hello")));
    t.expect(&find::text("hello"), matcher::exists());
    t.finish();

    let window = TestWindow::default()
        .plugin(Greets("hello"))
        .capability::<GreetingCapability>(|_: &flui_platform::capability::ProviderContext<'_>| {
            Ok("overridden")
        });
    let mut t = Tester::mount_in(Greeter, window.clone());
    t.expect(&find::text("overridden"), matcher::exists());
    let storage = t.storage().expect("storage").clone();
    t.platform().request_quit();
    t.pump();
    t.finish();

    let mut t = Tester::mount_in(Greeter, window.storage(storage));
    t.expect(&find::text("overridden"), matcher::exists());
    t.finish();
}

/// A restart is the user quitting and opening the application again: a write
/// the run accepted and had not yet carried out still reaches the storage.
#[test]
fn a_restart_writes_what_the_run_accepted_before_it_stops() {
    let (view, opened) = notebook(false);
    let mut t = Tester::mount(view.clone());
    let _ = settle(&mut t, note(&opened).load()).expect("an empty storage loads");
    note(&opened)
        .set(Note("unsaved".to_owned()))
        .expect("a loaded note takes a value");

    let storage = t.storage().expect("storage").clone();
    t.platform().request_quit();
    t.pump();
    t.finish();

    let mut t = Tester::mount_in(view, TestWindow::default().storage(storage));
    let loaded = settle(&mut t, note(&opened).load()).expect("the stored note loads");
    assert_eq!(*loaded, Note("unsaved".to_owned()));
    t.finish();
}

/// A write the storage accepted but held, unstarted at a write hold or
/// uncommitted at a commit barrier, dies with the killed run: releasing the
/// hold after the relaunch stores nothing of it. Without the kill the same
/// release stores it, so each case did hold a write.
#[test]
fn a_relaunch_after_a_kill_loses_a_write_the_storage_held() {
    type Hold = fn(&flui_platform::testing::MemoryStorage) -> Box<dyn FnOnce()>;
    let holds: [(&str, Hold); 2] = [
        ("unstarted", |storage| {
            let hold = storage.hold_writes();
            Box::new(move || drop(hold))
        }),
        ("uncommitted", |storage| {
            let barrier = storage.hold_commits();
            Box::new(move || barrier.commit())
        }),
    ];
    for (case, hold) in holds {
        for kill in [false, true] {
            let (view, opened) = notebook(false);
            let mut t = Tester::mount(view.clone());
            let _ = settle(&mut t, note(&opened).load()).expect("an empty storage loads");
            let storage = t
                .storage()
                .cloned()
                .expect("a mounted window has a storage");
            let release = hold(&storage);
            note(&opened)
                .set(Note("held".to_owned()))
                .expect("a loaded note takes a value");
            t.pump_for(Duration::from_secs(1));
            if kill {
                let storage = t.kill().expect("storage");
                t = Tester::mount_in(view, TestWindow::default().storage(storage));
            }
            release();
            t.pump_for(Duration::from_secs(1));
            let stored = storage
                .contents(&<Note as flui_view::persist::Document>::NAME)
                .is_some_and(|bytes| String::from_utf8_lossy(&bytes).contains("held"));
            assert_eq!(stored, !kill, "{case}, killed: {kill}");
            t.finish();
        }
    }
}

/// A kill loses only the killed run's held writes: a write the test itself
/// published, and a write another run over the same storage published under
/// the same name before the killed run's, still start when the hold ends.
#[test]
fn a_relaunch_after_a_kill_keeps_a_held_write_the_run_did_not_publish() {
    use flui_platform::{Storage as _, StorageName, WriteMode};

    const OTHER: StorageName = StorageName::from_static("other");
    let (view, opened) = notebook(false);
    let mut killed = Tester::mount(view.clone());
    let _ = settle(&mut killed, note(&opened).load()).expect("an empty storage loads");
    let storage = killed
        .storage()
        .cloned()
        .expect("a mounted window has a storage");
    let (other_view, other_opened) = notebook(false);
    let mut other = Tester::mount_in(other_view, TestWindow::default().storage(storage.clone()));
    let _ = settle(&mut other, note(&other_opened).load()).expect("an empty storage loads");

    let hold = storage.hold_writes();
    let own = storage.publish(&OTHER, b"kept".to_vec(), WriteMode::Replace);
    note(&other_opened)
        .set(Note("other run".to_owned()))
        .expect("a loaded note takes a value");
    other.pump_for(Duration::from_secs(1));
    note(&opened)
        .set(Note("killed run".to_owned()))
        .expect("a loaded note takes a value");
    killed.pump_for(Duration::from_secs(1));
    let returned = killed.kill().expect("storage");
    let mut killed = Tester::mount_in(view, TestWindow::default().storage(returned));
    drop(hold);
    killed.pump();
    other.pump();

    assert_eq!(storage.contents(&OTHER).as_deref(), Some(&b"kept"[..]));
    let stored = storage
        .contents(&<Note as flui_view::persist::Document>::NAME)
        .expect("the other run's note was written");
    assert!(
        String::from_utf8_lossy(&stored).contains("other run"),
        "{}",
        String::from_utf8_lossy(&stored)
    );
    drop(own);
    killed.finish();
    other.finish();
}

/// A kill whose teardown panics still loses the run's held write: the
/// observer that fails as the window detaches does not let it through.
#[test]
fn a_relaunch_after_a_kill_whose_teardown_panics_loses_the_held_write() {
    let (view, opened) = notebook_saving(false, None, true);
    let mut t = Tester::mount(view);
    let _ = settle(&mut t, note(&opened).load()).expect("an empty storage loads");
    let storage = t
        .storage()
        .cloned()
        .expect("a mounted window has a storage");
    let hold = storage.hold_writes();
    note(&opened)
        .set(Note("held".to_owned()))
        .expect("a loaded note takes a value");
    t.pump_for(Duration::from_secs(1));
    let killed = flui_foundation::panic::catch(|| t.kill());
    assert!(killed.is_err(), "the detach observer fails the teardown");
    drop(hold);
    assert_eq!(
        storage.contents(&<Note as flui_view::persist::Document>::NAME),
        None
    );
}

/// A run's newer value does not replace a value the test published that is
/// still waiting at a hold: the run never read it, so the test's value lands
/// first and the run's, based on the storage without it, conflicts.
#[test]
fn a_runs_value_does_not_replace_the_tests_held_write() {
    use flui_platform::{Storage as _, WriteMode};

    let (view, opened) = notebook(false);
    let mut t = Tester::mount(view);
    let _ = settle(&mut t, note(&opened).load()).expect("an empty storage loads");
    let storage = t
        .storage()
        .cloned()
        .expect("a mounted window has a storage");
    let name = <Note as flui_view::persist::Document>::NAME;
    let hold = storage.hold_writes();
    let own = storage.publish(&name, b"the test's".to_vec(), WriteMode::Replace);
    note(&opened)
        .set(Note("the run's".to_owned()))
        .expect("a loaded note takes a value");
    t.pump_for(Duration::from_secs(1));
    drop(hold);
    t.pump_for(Duration::from_secs(1));
    assert_eq!(storage.contents(&name).as_deref(), Some(&b"the test's"[..]));
    drop(own);
    t.finish();
}

/// A kill loses the run's held write even when the hold belongs to the run's
/// own state and is released by its teardown: the run is dead before its
/// states are disposed. Without the kill, the state's release lands it.
#[test]
fn a_relaunch_after_a_kill_loses_a_write_its_own_state_held() {
    for kill in [false, true] {
        let storage = flui_platform::testing::MemoryStorage::new();
        let (mut view, opened) = notebook(false);
        view.state_hold = Some(storage.clone());
        let mut t = Tester::mount_in(view, TestWindow::default().storage(storage.clone()));
        let _ = settle(&mut t, note(&opened).load()).expect("an empty storage loads");
        note(&opened)
            .set(Note("held".to_owned()))
            .expect("a loaded note takes a value");
        t.pump_for(Duration::from_secs(1));
        assert_eq!(
            storage.contents(&<Note as flui_view::persist::Document>::NAME),
            None
        );
        if kill {
            drop(t.kill());
        } else {
            drop(t);
        }
        let stored = storage.contents(&<Note as flui_view::persist::Document>::NAME);
        assert_eq!(stored.is_some(), !kill, "killed: {kill}");
    }
}

/// A value the test publishes while a run's write of the same name waits at
/// a hold does not replace it: the test never read the run's value, so the
/// run's write lands first and the test's, based on the empty storage,
/// conflicts.
#[test]
fn the_tests_value_does_not_replace_a_runs_held_write() {
    use flui_platform::{Storage as _, StoredVersion, WriteMode};

    let (view, opened) = notebook(false);
    let mut t = Tester::mount(view);
    let _ = settle(&mut t, note(&opened).load()).expect("an empty storage loads");
    let storage = t
        .storage()
        .cloned()
        .expect("a mounted window has a storage");
    let name = <Note as flui_view::persist::Document>::NAME;
    let hold = storage.hold_writes();
    note(&opened)
        .set(Note("the run's".to_owned()))
        .expect("a loaded note takes a value");
    t.pump_for(Duration::from_secs(1));
    let own = storage.publish(
        &name,
        b"the test's".to_vec(),
        WriteMode::IfUnchanged(StoredVersion::ABSENT),
    );
    drop(hold);
    t.pump_for(Duration::from_secs(1));
    let stored = storage.contents(&name).expect("the run's write landed");
    assert!(
        String::from_utf8_lossy(&stored).contains("the run's"),
        "{}",
        String::from_utf8_lossy(&stored)
    );
    drop(own);
    t.finish();
}

/// A quit write the storage holds lands when the hold ends, ahead of the next
/// run's newer value, which was based on the storage without it and so
/// conflicts: what a disk that had not finished the quit write gives, and
/// the same whether the next run publishes before or after the release.
#[test]
fn a_restart_under_a_write_hold_lands_the_quit_write_first() {
    for set_before_release in [true, false] {
        let (view, opened) = notebook(false);
        let mut t = Tester::mount(view.clone());
        let _ = settle(&mut t, note(&opened).load()).expect("an empty storage loads");
        let storage = t
            .storage()
            .cloned()
            .expect("a mounted window has a storage");
        let mut hold = Some(storage.hold_writes());
        note(&opened)
            .set(Note("quit".to_owned()))
            .expect("a loaded note takes a value");
        t.platform().request_quit();
        t.pump();
        drop(t);

        let mut t = Tester::mount_in(view, TestWindow::default().storage(storage.clone()));
        let _ = settle(&mut t, note(&opened).load()).expect("the storage loads");
        if !set_before_release {
            hold = None;
            t.pump_for(Duration::from_secs(1));
        }
        note(&opened)
            .set(Note("next run".to_owned()))
            .expect("a loaded note takes a value");
        t.pump_for(Duration::from_secs(1));
        drop(hold);
        t.pump_for(Duration::from_secs(1));
        let stored = storage
            .contents(&<Note as flui_view::persist::Document>::NAME)
            .expect("the quit write landed");
        assert!(
            String::from_utf8_lossy(&stored).contains("quit"),
            "set before the release: {set_before_release}: {}",
            String::from_utf8_lossy(&stored)
        );
        t.finish();
    }
}

/// A value set twice before the restart is written as its latest: the first
/// write finishes as the run stops and the second, queued behind it, runs too.
#[test]
fn a_restart_writes_the_latest_of_two_values_set_before_it() {
    let (view, opened) = notebook(false);
    let mut t = Tester::mount(view.clone());
    let _ = settle(&mut t, note(&opened).load()).expect("an empty storage loads");
    note(&opened)
        .set(Note("first".to_owned()))
        .expect("a loaded note takes a value");
    note(&opened)
        .set(Note("second".to_owned()))
        .expect("a loaded note takes a value");

    let storage = t.storage().expect("storage").clone();
    t.platform().request_quit();
    t.pump();
    t.finish();

    let mut t = Tester::mount_in(view, TestWindow::default().storage(storage));
    let loaded = settle(&mut t, note(&opened).load()).expect("the stored note loads");
    assert_eq!(*loaded, Note("second".to_owned()));
    t.finish();
}

/// At a session's end the window detaches before the documents are written,
/// so what a Detached observer publishes is in the storage the run leaves.
#[test]
fn a_session_end_writes_what_the_window_publishes_as_it_detaches() {
    let (view, opened) = notebook_saving(false, Some("draft"), false);
    let mut t = Tester::mount(view);
    let _ = settle(&mut t, note(&opened).load()).expect("an empty storage loads");
    t.platform().end_session();
    assert!(
        opened
            .borrow()
            .lifecycle
            .contains(&flui_view::AppLifecycleState::Detached),
        "the window detached"
    );
    let storage = t.storage().expect("a window keeps a storage").clone();
    t.finish();

    let (view, opened) = notebook(false);
    let mut t = Tester::mount_in(view, TestWindow::default().storage(storage));
    let loaded = settle(&mut t, note(&opened).load()).expect("the stored note loads");
    assert_eq!(*loaded, Note("draft".to_owned()));
    t.finish();
}

/// A window that plays the browser's page ends its session as `pagehide`,
/// on whatever target the test is built for: the notice reaches the
/// application and nothing else happens, no write within the end and no
/// close, while the same window on its platform's window system writes the
/// note and closes. The page's registry writes the note at its next turn.
///
/// Fails against a session end that keys on the build target: on a native
/// build the page writes and closes as a desktop does.
#[test]
fn a_page_ends_its_session_with_the_notice_alone() {
    for in_browser in [false, true] {
        let storage = flui_platform::testing::MemoryStorage::new();
        let (view, opened) = notebook(false);
        let mut window = TestWindow::default().storage(storage.clone());
        if in_browser {
            window = window.in_browser();
        }
        let mut t = Tester::mount_in(view, window);
        let _ = settle(&mut t, note(&opened).load()).expect("an empty storage loads");
        note(&opened)
            .set(Note("draft".to_owned()))
            .expect("a loaded note takes a value");

        assert_eq!(
            t.platform().end_session(),
            flui_platform::SessionEndAnswer::Proceed,
            "in_browser={in_browser}"
        );
        assert_eq!(
            opened.borrow().session_ended,
            1,
            "in_browser={in_browser}: the notice reached the application"
        );
        let stored = || {
            storage
                .contents(&flui_platform::StorageName::from_static("note"))
                .is_some()
        };
        assert_eq!(
            stored(),
            !in_browser,
            "in_browser={in_browser}: only a desktop writes within its end"
        );
        assert_eq!(
            t.is_closed(),
            !in_browser,
            "in_browser={in_browser}: only a desktop closes"
        );
        if in_browser {
            t.pump();
            assert!(stored(), "the page's registry writes at its next turn");
        }
        t.finish();
    }
}

/// At a session's end the documents are written before the runtime is torn
/// down, as a runner orders it (ADR-0260 §4, §5): the state being disposed
/// already finds the note stored, so a destructor the system may never let
/// run costs nothing.
///
/// Fails against a host that tears the windows down first and writes after:
/// the state is disposed before the note is stored.
#[test]
fn a_session_end_writes_before_the_runtime_is_torn_down() {
    let storage = flui_platform::testing::MemoryStorage::new();
    let stored = Rc::new(Cell::new(None));
    let (mut view, opened) = notebook_saving(false, Some("draft"), false);
    view.stored_at_dispose = Some((storage.clone(), Rc::clone(&stored)));
    let mut t = Tester::mount_in(view, TestWindow::default().storage(storage));
    let _ = settle(&mut t, note(&opened).load()).expect("an empty storage loads");
    t.platform().end_session();
    assert_eq!(
        stored.get(),
        Some(true),
        "the note was stored before the state was disposed"
    );
    t.finish();
}

/// A subscriber and an observer that panic at the session's end do not cost the session
/// its close or its write: the window still detaches and publishes, the
/// documents are written, and the panic reaches the test afterwards.
#[test]
fn a_session_end_writes_even_when_a_subscriber_panics() {
    let (view, opened) = notebook_saving(false, Some("draft"), true);
    let mut t = Tester::mount(view);
    let _ = settle(&mut t, note(&opened).load()).expect("an empty storage loads");
    let storage = t.storage().expect("a window keeps a storage").clone();
    let ended = flui_foundation::panic::catch(|| t.platform().end_session());
    assert!(ended.is_err(), "the subscriber's panic reaches the test");
    drop(t);

    let (view, opened) = notebook(false);
    let mut t = Tester::mount_in(view, TestWindow::default().storage(storage));
    let loaded = settle(&mut t, note(&opened).load()).expect("the stored note loads");
    assert_eq!(*loaded, Note("draft".to_owned()));
    t.finish();
}

/// A listener that panics as the window's composition is committed at the
/// session's end does not cost the session its close or its write.
#[test]
fn a_session_end_writes_even_when_committing_the_composition_panics() {
    use flui_foundation::Listenable as _;

    let (book, opened) = notebook_saving(false, Some("draft"), false);
    let controller = flui_widgets::TextEditingController::with_text("Trip ");
    let field = flui_widgets::EditableText::new(
        controller.clone(),
        flui_interaction::focus::FocusNode::with_debug_label("title"),
    );
    let mut t = Tester::mount(Column::new((book, SizedBox::new(300.0, 40.0).child(field))));
    let _ = settle(&mut t, note(&opened).load()).expect("an empty storage loads");
    t.tap(&find::role(Role::TextInput));
    t.compose("とう", Some(1));
    let _listening = controller.listen(Rc::new({
        let controller = controller.clone();
        move || {
            assert!(
                controller.is_composing(),
                "a listener fails as the composition is committed"
            );
        }
    }));
    let storage = t.storage().expect("a window keeps a storage").clone();
    let ended = flui_foundation::panic::catch(|| t.platform().end_session());
    assert!(ended.is_err(), "the listener's panic reaches the test");
    assert!(
        opened
            .borrow()
            .lifecycle
            .contains(&flui_view::AppLifecycleState::Detached),
        "the window detached past the panic"
    );
    drop(t);

    let (view, opened) = notebook(false);
    let mut t = Tester::mount_in(view, TestWindow::default().storage(storage));
    let loaded = settle(&mut t, note(&opened).load()).expect("the stored note loads");
    assert_eq!(*loaded, Note("draft".to_owned()));
    t.finish();
}
