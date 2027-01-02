//! A driver injects input into a window through its driver lease (ADR-0421): the input enters
//! the window's own input path one tick per frame boundary, what it leaves held is the lease's
//! until it is released or the lease is dropped, and the answer comes once a frame has passed
//! since its last tick.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use flui_foundation::geometry::Offset;
use flui_foundation::sync::CrossThreadMutex;
use flui_interaction::events::{
    Code, InputValueError, PointerEvent, PointerKind, make_down_event, make_move_event,
    make_up_event,
};
use flui_interaction::focus::FocusNode;
use flui_interaction::pointer::HitTestBehavior;
use flui_interaction::testing::input::KeyEventBuilder;
use flui_platform::input::keyboard::{
    ImeComposition, Key, KeyEvent, KeyPress, KeyState, Modifiers, NamedKey,
};
use flui_platform::text::store::{
    LockGrant, LockTiming, TextStoreEdit,
    utf16::{Utf16Offset, Utf16Range},
};
use flui_platform::{EventTime, ImeEvent, PlatformInput};
use flui_protocol::method::{self, InputInject, InputReleaseActions};
use flui_protocol::{
    act::ActOutcome, act::EffectKind, act::EffectUnit, act::JournalSpan, error::ErrorCode,
    error::ErrorObject, events::Event, events::EventFilter, events::EventName,
    geometry::LogicalPoint, input::ActionSequence, input::DeviceClass, input::InputCount,
    input::InputKind, input::InputParams, input::InputPath, input::InputPolicy, input::InputSource,
    input::Journal, input::JournalEntry, input::JournalParams, input::KeyAction,
    input::PointerAction, input::PointerButton, input::PointerDevice, input::ReleasedInput,
    input::TrackpadAction, session::ClientRole, session::WindowParams, wait::Condition,
    wait::WaitEnd, wait::WaitParams,
};
use flui_testing::host::{HeadlessDevAgent, HeadlessHost, HeadlessWindow};
use flui_view::dev_agent::{AgentAnswer, AgentWindow, DevAgentHook, WindowLease};
use flui_widgets::{EditableText, Listener, SizedBox, TextEditingController};

/// What the window's listener saw, in order.
type Seen = Rc<RefCell<Vec<&'static str>>>;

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

/// A window filled by `view`, with its first frame shown and its agent window handed out.
fn opened<V>(view: &V) -> (HeadlessHost, HeadlessDevAgent, AgentWindow)
where
    V: flui_view::View + Clone + 'static,
{
    opened_in(HeadlessWindow::new(200, 200), view)
}

/// `shown`, filled by `view`, as [`opened`] opens a window.
fn opened_in<V>(shown: HeadlessWindow, view: &V) -> (HeadlessHost, HeadlessDevAgent, AgentWindow)
where
    V: flui_view::View + Clone + 'static,
{
    let (mut host, agent, window) = handed_over(HeadlessHost::new(shown));
    host.attach(view).expect("mount");
    let _ = host.pump(Duration::from_millis(16));
    (host, agent, window)
}

/// `host`, whose window an agent is handed now.
fn handed_over(host: HeadlessHost) -> (HeadlessHost, HeadlessDevAgent, AgentWindow) {
    let windows = Arc::new(CrossThreadMutex::new(Vec::new()));
    let mut agent = HeadlessDevAgent::attach(Windows(Arc::clone(&windows)));
    let host = host.with_dev_agent(&mut agent);
    let window = windows
        .lock()
        .pop()
        .expect("the host handed the agent its window");
    (host, agent, window)
}

/// A window filled by a listener that records the pointer events it is handed, with its first
/// frame shown and its agent window handed out.
fn shown() -> (HeadlessHost, HeadlessDevAgent, AgentWindow, Seen) {
    let seen: Seen = Rc::default();
    let log = |name: &'static str| {
        let seen = Rc::clone(&seen);
        move |_: &mut flui_view::EventContext<'_>,
              _: flui_interaction::pointer::PointerDispatch<'_>| {
            seen.borrow_mut().push(name);
        }
    };
    let (host, agent, window) = opened(
        &Listener::new()
            .behavior(HitTestBehavior::Opaque)
            .on_pointer_down(log("down"))
            .on_pointer_move(log("move"))
            .on_pointer_up(log("up"))
            .on_pointer_cancel(log("cancel"))
            .child(SizedBox::new(200.0, 200.0)),
    );
    (host, agent, window, seen)
}

fn pointer(actions: Vec<PointerAction>) -> InputSource {
    InputSource::Pointer {
        id: "finger".to_owned(),
        device: PointerDevice::Touch,
        actions,
    }
}

fn to(x: f64, y: f64) -> PointerAction {
    PointerAction::Move {
        to: LogicalPoint::new(x, y),
        duration_ms: 0,
        pressure: None,
    }
}

fn down() -> PointerAction {
    PointerAction::Down {
        button: PointerButton::Primary,
        pressure: None,
    }
}

fn up() -> PointerAction {
    PointerAction::Up {
        button: PointerButton::Primary,
    }
}

fn pause(duration_ms: u64) -> PointerAction {
    PointerAction::Pause { duration_ms }
}

fn inject(lease: &WindowLease, sources: Vec<InputSource>) -> AgentAnswer<ActOutcome> {
    lease
        .call::<InputInject>(InputParams::new(
            lease.window(),
            ActionSequence::new(sources),
        ))
        .expect("the inbox has room")
}

fn release(lease: &WindowLease) -> AgentAnswer<ReleasedInput> {
    lease
        .call::<InputReleaseActions>(WindowParams::new(lease.window()))
        .expect("the inbox has room")
}

/// The contacts, gestures and keys a release let go.
fn counts(released_input: &ReleasedInput) -> (u32, u32, u32) {
    (
        released_input.pointers,
        released_input.gestures,
        released_input.keys,
    )
}

/// Pumps 16 ms frames until `answer` is answered, at most `frames` of them; the frames it took.
fn answered<T>(
    host: &mut HeadlessHost,
    answer: &mut AgentAnswer<T>,
    frames: u32,
) -> (Result<T, ErrorObject>, u32) {
    for frame in 1..=frames {
        let _ = host.pump(Duration::from_millis(16));
        if let Some(answer) = answer.try_take() {
            return (answer, frame);
        }
    }
    panic!("no answer within {frames} frames");
}

/// A tap goes in a tick per frame boundary, through the window's own input path, and is
/// answered `ran`, by the synthetic path, once a frame has passed since its last tick.
#[test]
fn an_injected_tap_reaches_the_app_one_tick_per_frame_and_answers_after_a_frame() {
    let (mut host, _agent, window, seen) = shown();
    let lease = host
        .lease(&window, ClientRole::Driver)
        .expect("an open window leases its input");
    let mut tap = inject(&lease, vec![pointer(vec![to(50.0, 50.0), down(), up()])]);

    let (outcome, frames) = answered(&mut host, &mut tap, 10);
    let outcome = outcome.expect("the tap plays");
    assert_eq!(outcome.via, InputPath::Synthetic);
    assert_eq!(outcome.effect.kind, EffectKind::Ran);
    assert_eq!(
        *seen.borrow(),
        ["down", "up"],
        "a contact moved, pressed and lifted"
    );
    assert_eq!(
        frames, 4,
        "three ticks at three boundaries, then a frame before the answer"
    );
}

/// A pause holds its tick for its duration, and the answer waits for it.
#[test]
fn a_pause_holds_the_injection_for_its_duration() {
    let (mut host, _agent, window, seen) = shown();
    let lease = host
        .lease(&window, ClientRole::Driver)
        .expect("an open window leases its input");
    let mut press = inject(
        &lease,
        vec![pointer(vec![to(50.0, 50.0), down(), pause(160), up()])],
    );

    let (outcome, frames) = answered(&mut host, &mut press, 40);
    outcome.expect("the press plays");
    assert_eq!(*seen.borrow(), ["down", "up"]);
    assert_eq!(
        frames, 14,
        "a move and a press, the press held ten 16 ms frames, the lift, then a frame before the answer"
    );
}

/// What a lease leaves held stays down until it is released: `input.release_actions` lets it go, says
/// what it let go, and a second release lets go nothing.
#[test]
fn held_input_stays_down_until_the_lease_releases_it() {
    let (mut host, _agent, window, seen) = shown();
    let lease = host
        .lease(&window, ClientRole::Driver)
        .expect("an open window leases its input");
    let mut press = inject(
        &lease,
        vec![
            pointer(vec![to(50.0, 50.0), down()]),
            InputSource::Keys {
                id: "keyboard".to_owned(),
                actions: vec![KeyAction::Down {
                    key: "Shift".to_owned(),
                }],
            },
        ],
    );
    answered(&mut host, &mut press, 10)
        .0
        .expect("the press plays");
    for _ in 0..5 {
        let _ = host.pump(Duration::from_millis(16));
    }
    assert_eq!(
        *seen.borrow(),
        ["down"],
        "the contact stays down between calls"
    );

    let mut released_input = release(&lease);
    let released_input = answered(&mut host, &mut released_input, 4)
        .0
        .expect("the release runs");
    assert_eq!(counts(&released_input), (1, 0, 1), "{released_input:?}");
    assert_eq!(
        *seen.borrow(),
        ["down", "cancel"],
        "a held contact is cancelled, as a platform takes a contact away"
    );

    let mut again = release(&lease);
    let again = answered(&mut host, &mut again, 4)
        .0
        .expect("a release with nothing held");
    assert_eq!(counts(&again), (0, 0, 0), "{again:?}");
}

/// A trackpad gesture an injection leaves begun stays under way in the agent's device: the
/// next injection goes on with it, its pinch reported as the scale so far, and `input.release_actions`
/// of the lease that began it takes it back with a cancel, counts it in `gestures`, and leaves
/// nothing for a
/// second release.
///
/// Fails if the device forgets the gesture between two injections (the second pinch is then refused
/// as outside a gesture, or starts again from 1), if a release leaves the gesture begun or ends
/// it as a lift would, or if the gesture is not counted in what was let go.
#[test]
fn a_trackpad_gesture_left_begun_stays_under_way_until_its_lease_releases() {
    use flui_widgets::{GestureDetector, TransformSlot};

    let seen: Rc<RefCell<Vec<String>>> = Rc::default();
    let log = |seen: &Rc<RefCell<Vec<String>>>| Rc::clone(seen);
    let (started, updated, ended, cancelled) = (log(&seen), log(&seen), log(&seen), log(&seen));
    let (mut host, _agent, window) = opened(
        &GestureDetector::new()
            .transform(
                TransformSlot::new()
                    .on_start(move |_ctx, _details| started.borrow_mut().push("start".to_owned()))
                    .on_update(move |_ctx, details| {
                        updated
                            .borrow_mut()
                            .push(format!("scale {}", details.scale));
                    })
                    .on_end(move |_ctx, _details| ended.borrow_mut().push("end".to_owned()))
                    .on_cancel(move |_ctx| cancelled.borrow_mut().push("cancel".to_owned())),
            )
            .behavior(HitTestBehavior::Opaque)
            .child(SizedBox::new(200.0, 200.0)),
    );
    let lease = host
        .lease(&window, ClientRole::Driver)
        .expect("an open window leases its input");
    let pad = |actions: Vec<TrackpadAction>| {
        vec![InputSource::Trackpad {
            id: "pad".to_owned(),
            actions,
        }]
    };
    let mut begun = inject(
        &lease,
        pad(vec![
            TrackpadAction::Begin {
                at: LogicalPoint::new(100.0, 100.0),
            },
            TrackpadAction::Pinch { scale: 2.0 },
        ]),
    );
    answered(&mut host, &mut begun, 10)
        .0
        .expect("the gesture begins");
    let mut more = inject(&lease, pad(vec![TrackpadAction::Pinch { scale: 1.5 }]));
    answered(&mut host, &mut more, 10)
        .0
        .expect("the lease keeps the gesture for the next injection");
    assert_eq!(
        *seen.borrow(),
        ["start", "scale 2", "scale 3"],
        "the second injection goes on from the scale the first reached"
    );

    let mut released_input = release(&lease);
    let released_input = answered(&mut host, &mut released_input, 4)
        .0
        .expect("the release runs");
    assert_eq!(counts(&released_input), (0, 1, 0), "{released_input:?}");
    let heard = seen.borrow_mut().clone();
    assert_eq!(
        heard.last().map(String::as_str),
        Some("cancel"),
        "a gesture left begun is taken back, not ended: {heard:?}"
    );

    let mut again = release(&lease);
    let again = answered(&mut host, &mut again, 4)
        .0
        .expect("a release with nothing held");
    assert_eq!(counts(&again), (0, 0, 0), "{again:?}");
}

/// Dropping the lease lets go what it holds, and answers the work still queued through it that
/// the lease was released: a holder that goes leaves nothing pressed.
#[test]
fn dropping_the_lease_lets_go_what_it_holds_and_answers_its_queued_work() {
    let (mut host, _agent, window, seen) = shown();
    let lease = host
        .lease(&window, ClientRole::Driver)
        .expect("an open window leases its input");
    let mut press = inject(&lease, vec![pointer(vec![to(50.0, 50.0), down()])]);
    answered(&mut host, &mut press, 10)
        .0
        .expect("the press plays");

    let mut queued = inject(&lease, vec![pointer(vec![pause(1_000), up()])]);
    drop(lease);
    let (dropped, _) = answered(&mut host, &mut queued, 4);
    let dropped = dropped.expect_err("the lease went before its work ran");
    assert_eq!(dropped.code, ErrorCode::Gone, "{dropped:?}");
    assert_eq!(*seen.borrow(), ["down", "cancel"], "the contact is let go");

    // A new lease starts with nothing held, and its pointer is a new one.
    let lease = host
        .lease(&window, ClientRole::Driver)
        .expect("leased again");
    let mut tap = inject(&lease, vec![pointer(vec![to(60.0, 60.0), down(), up()])]);
    answered(&mut host, &mut tap, 10).0.expect("the tap plays");
    assert_eq!(*seen.borrow(), ["down", "cancel", "down", "up"]);
}

/// A waker whose wake panics.
struct PanicsWhenWoken;

impl std::task::Wake for PanicsWhenWoken {
    fn wake(self: Arc<Self>) {
        panic!("the asker's waker panicked");
    }
}

/// A lease's end lets go of every hold even when code it does not own panics on the way: two held
/// contacts whose cancel handler panics both times are both cancelled, a parked wait whose
/// asker's waker panics is still answered `gone`, the first panic is the one the owner's turn
/// raises, and the kinds released after them are released too: the recordings give back their
/// places in the runtime's count of eight, so two observers then find room for six, the clock
/// runs at its own rate again and the seat is free.
///
/// Fails if a panic stops the release (the second contact stays down, the wait stays parked, the
/// recordings keep their places, the rate stays leased), or if a later panic is the one raised.
#[test]
fn a_panic_in_a_release_still_releases_the_rest() {
    let cancels = Rc::new(std::cell::Cell::new(0_u32));
    let (mut host, _agent, window) = {
        let cancels = Rc::clone(&cancels);
        opened(
            &Listener::new()
                .behavior(HitTestBehavior::Opaque)
                .on_pointer_cancel(move |_, _| {
                    let count = cancels.get() + 1;
                    cancels.set(count);
                    // Every cancel panics; an assertion gives the handler its `()` outcome.
                    assert!(count == 0, "cancel {count}");
                })
                .child(SizedBox::new(200.0, 200.0)),
        )
    };
    let start = |lease: &WindowLease| {
        lease
            .call::<method::RecordingStart>(flui_protocol::record::RecordParams::input(Some(
                lease.window(),
            )))
            .expect("the inbox has room")
    };
    let lease = host
        .lease(&window, ClientRole::Driver)
        .expect("an open window leases its input");
    let mut press = inject(
        &lease,
        vec![
            pointer(vec![to(50.0, 50.0), down()]),
            InputSource::Pointer {
                id: "thumb".to_owned(),
                device: PointerDevice::Touch,
                actions: vec![to(120.0, 120.0), down()],
            },
        ],
    );
    answered(&mut host, &mut press, 10)
        .0
        .expect("the press plays");
    for _ in 0..4 {
        let mut started = start(&lease);
        answered(&mut host, &mut started, 4)
            .0
            .expect("a driver holds four recordings");
    }

    let mut slowed = lease
        .call::<method::ClockSet>(flui_protocol::clock::ClockParams::new(
            lease.window(),
            flui_protocol::clock::ClockRequest::new().rate(0.5),
        ))
        .expect("the inbox has room");
    assert_eq!(
        answered(&mut host, &mut slowed, 4)
            .0
            .expect("the driver sets the rate")
            .rate,
        0.5
    );
    let mut wait = lease
        .call::<method::WaitFrames>(
            serde_json::from_value(serde_json::json!({
                "window": lease.window(),
                "frames": 1_000_000,
                "timeout_ms": 60_000,
            }))
            .expect("the parameters a client writes"),
        )
        .expect("the inbox has room");
    let _ = host.pump(Duration::from_millis(16));
    wait.register(&std::task::Waker::from(Arc::new(PanicsWhenWoken)));
    assert!(wait.try_take().is_none(), "the wait is parked");

    lease.end();
    let caught = flui_foundation::panic::catch(|| host.pump(Duration::from_millis(16)))
        .expect_err("the cancel handler's panic reaches the owner's turn");
    assert_eq!(caught.text(), Some("cancel 1"), "the first panic is kept");
    assert_eq!(cancels.get(), 2, "the second contact is let go too");
    let gone = wait
        .try_take()
        .expect("the wait is answered")
        .expect_err("the lease ended");
    assert_eq!(gone.code, ErrorCode::Gone, "{gone:?}");
    assert!(
        !host.input_taps().is_recording(),
        "the recordings were let go after the panics"
    );
    let next = host
        .lease(&window, ClientRole::Driver)
        .expect("the seat is free");
    let mut read = next
        .call::<method::ClockSet>(flui_protocol::clock::ClockParams::new(
            next.window(),
            flui_protocol::clock::ClockRequest::new(),
        ))
        .expect("the inbox has room");
    assert_eq!(
        answered(&mut host, &mut read, 4)
            .0
            .expect("the clock is read")
            .rate,
        1.0,
        "the clock runs at its own rate"
    );
    next.end();

    let watchers = [(); 2].map(|()| {
        host.lease(&window, ClientRole::Observer)
            .expect("an observer leases the window")
    });
    for (watcher, starts) in watchers.iter().zip([4, 2]) {
        for nth in 1..=starts {
            let mut started = start(watcher);
            answered(&mut host, &mut started, 4)
                .0
                .unwrap_or_else(|refused| panic!("recording {nth} finds a place: {refused:?}"));
        }
    }
}

/// An observer's lease holds no input and lets go of none: its release is refused `not_driver`,
/// and its end leaves the driver's contact down (ADR-0421 §1).
#[test]
fn an_observers_lease_lets_go_of_no_input() {
    let (mut host, _agent, window, seen) = shown();
    let driver = host.lease(&window, ClientRole::Driver).expect("leased");
    let observer = host.lease(&window, ClientRole::Observer).expect("leased");
    let mut press = inject(&driver, vec![pointer(vec![to(50.0, 50.0), down()])]);
    answered(&mut host, &mut press, 10)
        .0
        .expect("the press plays");

    let mut released_input = release(&observer);
    let refused = answered(&mut host, &mut released_input, 4)
        .0
        .expect_err("an observer releases nothing");
    assert_eq!(refused.code, ErrorCode::NotDriver, "{refused:?}");
    drop(observer);
    for _ in 0..3 {
        let _ = host.pump(Duration::from_millis(16));
    }
    assert_eq!(*seen.borrow(), ["down"], "the driver's contact stays down");
}

/// Input asked through an observer's lease, or that asks for another path, is refused before
/// anything plays; a sequence the window cannot play as asked is refused whole.
#[test]
fn input_the_window_cannot_play_as_asked_is_refused_whole() {
    let (mut host, _agent, window, seen) = shown();
    let tap = || ActionSequence::new(vec![pointer(vec![to(50.0, 50.0), down(), up()])]);

    let mut unleased = host
        .lease(&window, ClientRole::Observer)
        .expect("an observer's lease")
        .call::<InputInject>(InputParams::new(window.id(), tap()))
        .expect("the inbox has room");
    let refused = answered(&mut host, &mut unleased, 2)
        .0
        .expect_err("asked through an observer's lease");
    assert_eq!(refused.code, ErrorCode::NotDriver, "{refused:?}");
    let mut unleased = host
        .lease(&window, ClientRole::Observer)
        .expect("an observer's lease")
        .call::<InputReleaseActions>(WindowParams::new(window.id()))
        .expect("the inbox has room");
    let refused = answered(&mut host, &mut unleased, 2)
        .0
        .expect_err("asked through an observer's lease");
    assert_eq!(refused.code, ErrorCode::NotDriver, "{refused:?}");

    let lease = host.lease(&window, ClientRole::Driver).expect("leased");
    let mut native = InputParams::new(window.id(), tap());
    native.via = Some(InputPolicy::require(InputPath::Os));
    let mut native = lease
        .call::<InputInject>(native)
        .expect("the inbox has room");
    let refused = answered(&mut host, &mut native, 2)
        .0
        .expect_err("injected input is synthetic");
    assert_eq!(refused.code, ErrorCode::InvalidArgument, "{refused:?}");

    let key_down = |key: &str| {
        vec![InputSource::Keys {
            id: "keyboard".to_owned(),
            actions: vec![KeyAction::Down {
                key: key.to_owned(),
            }],
        }]
    };
    let cases: [(&str, Vec<InputSource>, ErrorCode); 9] = [
        (
            "two sources of one name",
            vec![pointer(vec![to(1.0, 1.0)]), pointer(vec![to(2.0, 2.0)])],
            ErrorCode::InvalidArgument,
        ),
        (
            "a key that is neither a key name nor the text of one",
            key_down("NoSuchKey"),
            ErrorCode::InvalidArgument,
        ),
        (
            "a mistyped key name with a hyphen",
            key_down("Ctrl-a"),
            ErrorCode::InvalidArgument,
        ),
        (
            "a mistyped modifier name with a hyphen",
            key_down("Control-a"),
            ErrorCode::InvalidArgument,
        ),
        (
            "a key name with a space inside",
            key_down("Arrow Down"),
            ErrorCode::InvalidArgument,
        ),
        (
            "a key name with an underscore",
            key_down("Page_Down"),
            ErrorCode::InvalidArgument,
        ),
        (
            "a non-finite point",
            vec![pointer(vec![to(f64::NAN, 1.0)])],
            ErrorCode::InvalidArgument,
        ),
        (
            "a point past any window, where a move between two would overflow",
            vec![pointer(vec![
                to(-f64::MAX, 1.0),
                PointerAction::Move {
                    to: LogicalPoint::new(f64::MAX, 1.0),
                    duration_ms: 32,
                    pressure: None,
                },
            ])],
            ErrorCode::InvalidArgument,
        ),
        (
            "longer than ten minutes",
            vec![pointer(vec![pause(600_000), pause(1)])],
            ErrorCode::InvalidArgument,
        ),
    ];
    for (case, sources, code) in cases {
        let mut refused = inject(&lease, sources);
        let refused = answered(&mut host, &mut refused, 2).0.expect_err(case);
        assert_eq!(refused.code, code, "{case}: {refused:?}");
        assert_eq!(refused.effect, None, "{case} is refused whole: {refused:?}");
    }
    assert!(
        seen.borrow().is_empty(),
        "nothing played: {:?}",
        seen.borrow_mut()
    );
}

/// A sequence that fails part of the way through stops there: the error says how many of its
/// ticks went out in full, and says so even when none did but an input of the failing tick had
/// already reached the window, which the window then has. A contact that goes down before it has
/// moved fails so, and so does a trackpad step with no gesture begun, which only the held input
/// knows as the step is played. A failure with nothing of the sequence sent carries no effect,
/// a step of the failing tick that made no event included.
///
/// Fails if a step the window cannot play is refused before the ticks ahead of it play, answers
/// without the count of the ticks that went out, answers as if nothing had happened after a key
/// of the same tick went down, drops that key before the window has it, or claims an effect when
/// nothing was sent.
#[test]
fn an_injection_that_fails_part_of_the_way_says_how_far_it_got() {
    let (mut host, _agent, window, _seen) = shown();
    let lease = host.lease(&window, ClientRole::Driver).expect("leased");
    let lone_pinch = |ahead: Vec<TrackpadAction>| {
        let mut actions = ahead;
        actions.push(TrackpadAction::Pinch { scale: 2.0 });
        InputSource::Trackpad {
            id: "pad".to_owned(),
            actions,
        }
    };
    // Each case: its sources, the ticks sent of the ticks it has, or none for no effect, and
    // what the window was delivered.
    let cases = [
        (
            "a contact that presses before it has moved anywhere, at the second tick",
            vec![pointer(vec![pause(0), down(), up()])],
            Some((1, 3)),
            vec![],
        ),
        (
            "a pinch with no gesture begun, at the second tick",
            vec![lone_pinch(vec![TrackpadAction::Pause { duration_ms: 0 }])],
            Some((1, 2)),
            vec![],
        ),
        (
            "a pinch with no gesture begun, at the first tick with nothing ahead of it",
            vec![lone_pinch(Vec::new())],
            None,
            vec![],
        ),
        (
            "a pinch with no gesture begun, in the first tick after a finger lifted a button that \
             was up, which sends nothing",
            vec![
                InputSource::Pointer {
                    id: "lifted".to_owned(),
                    device: PointerDevice::Touch,
                    actions: vec![up()],
                },
                lone_pinch(Vec::new()),
            ],
            None,
            vec![],
        ),
        (
            "a pinch with no gesture begun, in the first tick after a key of that tick went down",
            vec![
                InputSource::Keys {
                    id: "keyboard".to_owned(),
                    actions: vec![KeyAction::Down {
                        key: "Shift".to_owned(),
                    }],
                },
                lone_pinch(Vec::new()),
            ],
            Some((0, 1)),
            vec![InputKind::KeyDown],
        ),
    ];
    for (case, sources, partial, delivered) in cases {
        let from = read_journal(&mut host, &window, None, None)
            .span
            .map(|span| span.to);
        let mut failing = inject(&lease, sources);
        let failed = answered(&mut host, &mut failing, 10).0.expect_err(case);
        assert_eq!(
            failed.code,
            ErrorCode::InvalidArgument,
            "{case}: {failed:?}"
        );
        let effect = failed
            .effect
            .as_ref()
            .map(|effect| (effect.kind, effect.sent, effect.total, effect.unit));
        let expected = partial.map(|(sent, total)| {
            (
                EffectKind::Partial,
                Some(sent),
                Some(total),
                Some(EffectUnit::Tick),
            )
        });
        assert_eq!(effect, expected, "{case}: {failed:?}");
        let journal = read_journal(&mut host, &window, from, None);
        assert_eq!(
            journal
                .entries
                .iter()
                .map(|entry| entry.kind)
                .collect::<Vec<InputKind>>(),
            delivered,
            "{case}: {journal:?}"
        );
    }
    // The key the last case sent is held, which its partial effect is there to say.
    let mut released_input = release(&lease);
    let released_input = answered(&mut host, &mut released_input, 4)
        .0
        .expect("the release runs");
    assert_eq!(counts(&released_input), (0, 0, 1), "{released_input:?}");
}

/// An input the held input refuses leaves it as it was, the name of a source that input named
/// for the first time included: a pinch with no gesture begun does not make its source a
/// trackpad's, and a press before any move does not make its source a contact's, so each name
/// is free for a later sequence to use as another kind of pointer.
///
/// Fails if a refused first step keeps its source's name and kind: the later sequence is then
/// refused, since a source keeps the kind of pointer it was first used as.
#[test]
fn an_input_that_is_refused_does_not_keep_the_name_of_its_source() {
    let (mut host, _agent, window, seen) = shown();
    let lease = host.lease(&window, ClientRole::Driver).expect("leased");
    let trackpad = |id: &str, actions: Vec<TrackpadAction>| InputSource::Trackpad {
        id: id.to_owned(),
        actions,
    };
    let touch = |id: &str, actions: Vec<PointerAction>| InputSource::Pointer {
        id: id.to_owned(),
        device: PointerDevice::Touch,
        actions,
    };

    let mut pinch = inject(
        &lease,
        vec![trackpad("one", vec![TrackpadAction::Pinch { scale: 2.0 }])],
    );
    answered(&mut host, &mut pinch, 10)
        .0
        .expect_err("a pinch with no gesture begun");
    let mut tap = inject(
        &lease,
        vec![touch("one", vec![to(50.0, 50.0), down(), up()])],
    );
    answered(&mut host, &mut tap, 10)
        .0
        .expect("`one` never became a trackpad, so a touch contact may take the name");
    assert_eq!(*seen.borrow(), ["down", "up"]);

    let mut press = inject(&lease, vec![touch("two", vec![down()])]);
    answered(&mut host, &mut press, 10)
        .0
        .expect_err("a contact that presses before it has moved");
    let mut gesture = inject(
        &lease,
        vec![trackpad(
            "two",
            vec![
                TrackpadAction::Begin {
                    at: LogicalPoint::new(50.0, 50.0),
                },
                TrackpadAction::End,
            ],
        )],
    );
    answered(&mut host, &mut gesture, 10)
        .0
        .expect("`two` never became a contact, so a trackpad may take the name");
}

/// A source keeps the kind of pointer it was first used as, across the injections of a lease:
/// a trackpad gesture named as a contact the lease holds is refused, and the contact stays held.
///
/// Fails if the gesture plays on the contact's pointer, or the refusal takes the contact away.
#[test]
fn a_trackpad_source_named_as_a_held_contact_is_refused() {
    let (mut host, _agent, window, seen) = shown();
    let lease = host.lease(&window, ClientRole::Driver).expect("leased");
    let mut press = inject(&lease, vec![pointer(vec![to(50.0, 50.0), down()])]);
    answered(&mut host, &mut press, 10)
        .0
        .expect("the press plays");
    let mut gesture = inject(
        &lease,
        vec![InputSource::Trackpad {
            id: "finger".to_owned(),
            actions: vec![
                TrackpadAction::Begin {
                    at: LogicalPoint::new(50.0, 50.0),
                },
                TrackpadAction::End,
            ],
        }],
    );
    let refused = answered(&mut host, &mut gesture, 10)
        .0
        .expect_err("`finger` is a touch contact");
    assert_eq!(refused.code, ErrorCode::InvalidArgument, "{refused:?}");
    assert!(
        refused.message.contains("keeps the kind of pointer"),
        "{refused:?}"
    );
    assert_eq!(*seen.borrow(), ["down"], "the contact is still the lease's");
    let mut released_input = release(&lease);
    let released_input = answered(&mut host, &mut released_input, 4)
        .0
        .expect("the release runs");
    assert_eq!(counts(&released_input), (1, 0, 0), "{released_input:?}");
}

/// A source keeps the kind of pointer it was first used as for every input that names it: a
/// touch contact the lease holds, named again as a mouse, is refused whether the mouse would
/// press, lift, move or cancel, and so is a wheel of that name, and the contact stays held.
///
/// Fails if any of those inputs plays on the contact's pointer, or takes the contact away.
#[test]
fn a_contact_named_again_as_another_kind_of_pointer_is_refused() {
    let (mut host, _agent, window, seen) = shown();
    let lease = host.lease(&window, ClientRole::Driver).expect("leased");
    let mut press = inject(&lease, vec![pointer(vec![to(50.0, 50.0), down()])]);
    answered(&mut host, &mut press, 10)
        .0
        .expect("the press plays");
    let mouse = |actions: Vec<PointerAction>| InputSource::Pointer {
        id: "finger".to_owned(),
        device: PointerDevice::Mouse,
        actions,
    };
    let cases = [
        ("a press", mouse(vec![down()])),
        ("a lift", mouse(vec![up()])),
        ("a move", mouse(vec![to(60.0, 60.0)])),
        ("a cancel", mouse(vec![PointerAction::Cancel])),
        ("a scroll", wheel("finger", vec![scroll(4.0, None)])),
    ];
    for (case, source) in cases {
        let mut refused = inject(&lease, vec![source]);
        let refused = answered(&mut host, &mut refused, 10).0.expect_err(case);
        assert!(
            refused.message.contains("keeps the kind of pointer"),
            "{case}: {refused:?}"
        );
    }
    assert_eq!(
        *seen.borrow(),
        ["down"],
        "nothing reached the contact's pointer"
    );
    let mut released_input = release(&lease);
    let released_input = answered(&mut host, &mut released_input, 4)
        .0
        .expect("the release runs");
    assert_eq!(
        counts(&released_input),
        (1, 0, 0),
        "the contact is still held: {released_input:?}"
    );
}

/// A refused input hands out no pointer id: the source a refused press named for the first time
/// takes none, so the next new source's contact has the id after the last one the window saw.
///
/// Fails if the refused source keeps the id it was handed.
#[test]
fn an_input_that_is_refused_takes_no_pointer_id() {
    use flui_interaction::events::PointerEventExt;

    let ids: Rc<RefCell<Vec<u64>>> = Rc::default();
    let heard = Rc::clone(&ids);
    let (mut host, _agent, window) = opened(
        &Listener::new()
            .behavior(HitTestBehavior::Opaque)
            .on_pointer_down(
                move |_: &mut flui_view::EventContext<'_>,
                      dispatch: flui_interaction::pointer::PointerDispatch<'_>| {
                    heard
                        .borrow_mut()
                        .extend(dispatch.global.pointer_id().map(|id| u64::from(id.get())));
                },
            )
            .child(SizedBox::new(200.0, 200.0)),
    );
    let lease = host.lease(&window, ClientRole::Driver).expect("leased");
    let touch = |id: &str, actions: Vec<PointerAction>| InputSource::Pointer {
        id: id.to_owned(),
        device: PointerDevice::Touch,
        actions,
    };
    let mut first = inject(
        &lease,
        vec![touch("one", vec![to(50.0, 50.0), down(), up()])],
    );
    answered(&mut host, &mut first, 10)
        .0
        .expect("the first contact plays");
    let mut refused = inject(&lease, vec![touch("two", vec![down()])]);
    answered(&mut host, &mut refused, 10)
        .0
        .expect_err("a press before any move");
    let mut next = inject(
        &lease,
        vec![touch("three", vec![to(50.0, 50.0), down(), up()])],
    );
    answered(&mut host, &mut next, 10)
        .0
        .expect("the next contact plays");
    let ids = ids.borrow_mut().clone();
    let [one, three] = ids[..] else {
        panic!("two presses heard, not {ids:?}");
    };
    assert_eq!(three, one + 1, "the refused source took no id");
}

/// A second button on a pointer already down changes its buttons: the window hears a button
/// change, which a listener takes as a move of that pointer, not a second press. The pointer did
/// not go down again, so a release still lets go first the pointer that went down last.
///
/// Fails if a second button is sent as a press, or moves its pointer to the end of the order a
/// release walks back.
#[test]
fn a_second_button_changes_the_buttons_of_a_pressed_pointer_and_keeps_its_place() {
    use flui_widgets::Row;

    let seen: Rc<RefCell<Vec<String>>> = Rc::default();
    let listening = |name: &'static str| {
        let log = |what: &'static str| {
            let seen = Rc::clone(&seen);
            move |_: &mut flui_view::EventContext<'_>,
                  _: flui_interaction::pointer::PointerDispatch<'_>| {
                seen.borrow_mut().push(format!("{name} {what}"));
            }
        };
        Listener::new()
            .behavior(HitTestBehavior::Opaque)
            .on_pointer_down(log("down"))
            .on_pointer_move(log("move"))
            .on_pointer_cancel(log("cancel"))
            .child(SizedBox::new(100.0, 200.0))
    };
    let (mut host, _agent, window) = opened(&Row::new((listening("left"), listening("right"))));
    let lease = host.lease(&window, ClientRole::Driver).expect("leased");
    let take = || -> Vec<String> { seen.borrow_mut().drain(..).collect() };
    let mouse = |id: &str, actions: Vec<PointerAction>| InputSource::Pointer {
        id: id.to_owned(),
        device: PointerDevice::Mouse,
        actions,
    };
    let mut pressed = inject(
        &lease,
        vec![
            mouse("left", vec![to(50.0, 100.0), down()]),
            mouse("right", vec![to(150.0, 100.0), pause(0), down()]),
        ],
    );
    answered(&mut host, &mut pressed, 10)
        .0
        .expect("both pointers go down, the left one first");
    take();
    let mut second = inject(
        &lease,
        vec![mouse(
            "left",
            vec![PointerAction::Down {
                button: PointerButton::Secondary,
                pressure: None,
            }],
        )],
    );
    answered(&mut host, &mut second, 10)
        .0
        .expect("a second button on the left pointer");
    assert_eq!(take(), ["left move"], "a button change, not a press");
    let mut released_input = release(&lease);
    let released_input = answered(&mut host, &mut released_input, 4)
        .0
        .expect("the release runs");
    assert_eq!(counts(&released_input), (2, 0, 0), "{released_input:?}");
    assert_eq!(
        take(),
        ["right cancel", "left cancel"],
        "the pointer that went down last is let go first"
    );
}

/// A release takes back the scroll or trackpad gesture under way, then lets go the latest
/// contact first. Of a gesture it takes back only the streams that began, each with a cancel:
/// a trackpad gesture that only panned, and a scroll gesture a wheel's phase left open, end in a
/// scroll of the `cancelled` phase that scrolls nothing, at the precision the gesture had, and
/// no gesture step; a gesture that only pinched ends in a cancelled gesture step and no scroll.
/// A gesture is counted apart from the pointers let go, and a second release finds nothing.
///
/// Fails if a release cancels the contacts in the order they went down or in the order their
/// sources were first named, ends a gesture as a
/// lift would or with a scroll that moves, cancels a pan-zoom that never started, or leaves a
/// scroll gesture a wheel opened for the window to time out.
#[test]
fn a_release_takes_back_the_gesture_under_way_and_lets_go_the_latest_contact_first() {
    use flui_protocol::input::{ScrollPhase, ScrollPrecision, ScrollUnit, WheelAction};
    use flui_widgets::Row;

    let seen: Rc<RefCell<Vec<String>>> = Rc::default();
    let listening = |name: &'static str| {
        let (cancelled, scrolled) = (Rc::clone(&seen), Rc::clone(&seen));
        Listener::new()
            .behavior(HitTestBehavior::Opaque)
            .on_pointer_cancel(
                move |_: &mut flui_view::EventContext<'_>,
                      _: flui_interaction::pointer::PointerDispatch<'_>| {
                    cancelled.borrow_mut().push(format!("{name} cancel"));
                },
            )
            .on_pointer_signal(
                move |_: &mut flui_view::EventContext<'_>,
                      dispatch: flui_interaction::pointer::PointerDispatch<'_>| {
                    if let PointerEvent::Scroll(scroll) = dispatch.global {
                        scrolled.borrow_mut().push(format!(
                            "{name} scroll {:?} {:?} by ({}, {})",
                            scroll.phase,
                            scroll.precision,
                            scroll.delta.x(),
                            scroll.delta.y()
                        ));
                    }
                },
            )
            .child(SizedBox::new(100.0, 200.0))
    };
    let (mut host, _agent, window) = opened(&Row::new((listening("left"), listening("right"))));
    let lease = host.lease(&window, ClientRole::Driver).expect("leased");
    let take = || -> Vec<String> { seen.borrow_mut().drain(..).collect() };
    let finger = |id: &str, x: f64, then: Vec<PointerAction>| {
        let mut actions = vec![to(x, 100.0)];
        actions.extend(then);
        InputSource::Pointer {
            id: id.to_owned(),
            device: PointerDevice::Touch,
            actions,
        }
    };
    // The left contact is named first and goes down last: a release walks back the presses,
    // not the names.
    let mut press = inject(
        &lease,
        vec![
            finger("first", 50.0, vec![pause(0), down()]),
            finger("second", 150.0, vec![down()]),
        ],
    );
    answered(&mut host, &mut press, 10)
        .0
        .expect("both contacts go down");
    let mut released_input = release(&lease);
    let released_input = answered(&mut host, &mut released_input, 4)
        .0
        .expect("the release runs");
    assert_eq!(counts(&released_input), (2, 0, 0), "{released_input:?}");
    assert_eq!(
        take(),
        ["left cancel", "right cancel"],
        "the contact that went down last is let go first"
    );

    let over_left = LogicalPoint::new(50.0, 100.0);
    let pad = |step: TrackpadAction| InputSource::Trackpad {
        id: "pad".to_owned(),
        actions: vec![TrackpadAction::Begin { at: over_left }, step],
    };
    let wheel = |delta_y: f64, phase: ScrollPhase| WheelAction::Scroll {
        at: over_left,
        delta_x: 0.0,
        delta_y,
        unit: ScrollUnit::Pixel,
        precision: ScrollPrecision::Notched,
        phase: Some(phase),
    };
    let rows = [
        (
            "a trackpad gesture that only panned",
            pad(TrackpadAction::Pan { dx: 0.0, dy: 8.0 }),
            vec![InputKind::Scroll, InputKind::Scroll, InputKind::Scroll],
            vec![
                "left scroll Some(Began) Precise by (0, 0)",
                "left scroll Some(Changed) Precise by (0, 8)",
                "left scroll Some(Cancelled) Precise by (0, 0)",
            ],
        ),
        (
            "a trackpad gesture that only pinched",
            pad(TrackpadAction::Pinch { scale: 2.0 }),
            vec![InputKind::Gesture, InputKind::Gesture, InputKind::Gesture],
            vec![],
        ),
        (
            "a scroll gesture a wheel's phase left open",
            InputSource::Wheel {
                id: "wheel".to_owned(),
                actions: vec![
                    wheel(0.0, ScrollPhase::Began),
                    wheel(8.0, ScrollPhase::Changed),
                ],
            },
            vec![InputKind::Scroll, InputKind::Scroll, InputKind::Scroll],
            vec![
                "left scroll Some(Began) Notched by (0, 0)",
                "left scroll Some(Changed) Notched by (0, 8)",
                "left scroll Some(Cancelled) Notched by (0, 0)",
            ],
        ),
    ];
    for (case, source, kinds, scrolls) in rows {
        let from = read_journal(&mut host, &window, None, None)
            .span
            .map(|span| span.to);
        let mut begun = inject(&lease, vec![source]);
        answered(&mut host, &mut begun, 10)
            .0
            .expect("the gesture is left under way");
        let mut released_input = release(&lease);
        let released_input = answered(&mut host, &mut released_input, 4)
            .0
            .expect("the release runs");
        assert_eq!(counts(&released_input), (0, 1, 0), "{case}");
        let journal = read_journal(&mut host, &window, from, None);
        assert_eq!(
            journal
                .entries
                .iter()
                .map(|entry| entry.kind)
                .collect::<Vec<InputKind>>(),
            kinds,
            "{case}: the stream's start, its step and its cancel: {journal:?}"
        );
        assert_eq!(take(), scrolls, "{case}: what the scroll stream was told");
        let mut again = release(&lease);
        let again = answered(&mut host, &mut again, 4)
            .0
            .expect("a release with nothing held");
        assert_eq!(counts(&again), (0, 0, 0), "{case}: {again:?}");
    }
}

/// A window filled by a listener that records each scroll it is handed, as its phase and its
/// vertical delta, and each pointer cancel.
fn scrolls_shown() -> (
    HeadlessHost,
    HeadlessDevAgent,
    AgentWindow,
    Rc<RefCell<Vec<String>>>,
) {
    let seen: Rc<RefCell<Vec<String>>> = Rc::default();
    let (cancelled, scrolled) = (Rc::clone(&seen), Rc::clone(&seen));
    let (host, agent, window) = opened(
        &Listener::new()
            .behavior(HitTestBehavior::Opaque)
            .on_pointer_cancel(
                move |_: &mut flui_view::EventContext<'_>,
                      _: flui_interaction::pointer::PointerDispatch<'_>| {
                    cancelled.borrow_mut().push("cancel".to_owned());
                },
            )
            .on_pointer_signal(
                move |_: &mut flui_view::EventContext<'_>,
                      dispatch: flui_interaction::pointer::PointerDispatch<'_>| {
                    if let PointerEvent::Scroll(scroll) = dispatch.global {
                        scrolled.borrow_mut().push(format!(
                            "scroll {:?} by {}",
                            scroll.phase,
                            scroll.delta.y()
                        ));
                    }
                },
            )
            .child(SizedBox::new(200.0, 200.0)),
    );
    (host, agent, window, seen)
}

/// A wheel source named `id` that plays `actions`.
fn wheel(id: &str, actions: Vec<flui_protocol::input::WheelAction>) -> InputSource {
    InputSource::Wheel {
        id: id.to_owned(),
        actions,
    }
}

/// A precise scroll by `delta_y` over the window's middle, with `phase`.
fn scroll(
    delta_y: f64,
    phase: Option<flui_protocol::input::ScrollPhase>,
) -> flui_protocol::input::WheelAction {
    flui_protocol::input::WheelAction::Scroll {
        at: LogicalPoint::new(100.0, 100.0),
        delta_x: 0.0,
        delta_y,
        unit: flui_protocol::input::ScrollUnit::Pixel,
        precision: flui_protocol::input::ScrollPrecision::Precise,
        phase,
    }
}

/// Asserts that `refused` is the device's refusal of a second gesture, after `sent` of `total`
/// ticks went out.
fn assert_one_gesture_at_a_time(refused: &ErrorObject, sent: u32, total: u32, case: &str) {
    assert_eq!(
        refused.code,
        ErrorCode::InvalidArgument,
        "{case}: {refused:?}"
    );
    assert!(
        refused
            .message
            .contains("one scroll or trackpad gesture at a time"),
        "{case}: {refused:?}"
    );
    let effect = refused.effect.clone().expect("a partial effect");
    assert_eq!(
        (effect.kind, effect.sent, effect.total),
        (EffectKind::Partial, Some(sent), Some(total)),
        "{case}: {refused:?}"
    );
}

/// The agent's device is one for a window, across the sources of its one driver lease and across
/// two driver leases in turn. While a scroll gesture one source opened is under way, another
/// source's scroll fails at its tick with the device's reason and the gesture goes on; a pointer
/// that only moves lets go of nothing the window withdraws, so it leaves the gesture under way.
/// The lease's end takes the gesture back, cancelled in the window, and the next driver lease
/// finds the device free: a source of its own, named as the first lease's was, opens a gesture
/// of its own, and its release counts that gesture.
///
/// Fails if each source keeps the rule for itself: the second source's scroll would replace the
/// first's latch in the window with nothing said. Fails too if a lease's end leaves its gesture
/// with the device, which would refuse the next driver's scroll, or if a pointer that only moves
/// takes the gesture back.
#[test]
fn the_agents_device_carries_one_gesture_across_the_leases_of_a_window() {
    use flui_protocol::input::{ScrollPhase, WheelAction};

    let (mut host, _agent, window, seen) = scrolls_shown();
    let first = host.lease(&window, ClientRole::Driver).expect("leased");
    let take = || -> Vec<String> { seen.borrow_mut().drain(..).collect() };
    let still = || WheelAction::Pause { duration_ms: 0 };

    let mut opened = inject(
        &first,
        vec![wheel(
            "wheel",
            vec![
                scroll(0.0, Some(ScrollPhase::Began)),
                scroll(8.0, Some(ScrollPhase::Changed)),
            ],
        )],
    );
    answered(&mut host, &mut opened, 10)
        .0
        .expect("the scroll gesture is left under way");
    assert_eq!(
        take(),
        ["scroll Some(Began) by 0", "scroll Some(Changed) by 8"]
    );

    let mut other_source = inject(
        &first,
        vec![wheel("other", vec![still(), scroll(4.0, None)])],
    );
    let refused = answered(&mut host, &mut other_source, 10)
        .0
        .expect_err("another source of the lease that holds the gesture");
    assert_one_gesture_at_a_time(&refused, 1, 2, "another source, the same lease");
    assert_eq!(take(), [] as [&str; 0], "the refused scroll did not go out");

    let mut hovered = inject(
        &first,
        vec![InputSource::Pointer {
            id: "hover".to_owned(),
            device: PointerDevice::Mouse,
            actions: vec![to(120.0, 120.0)],
        }],
    );
    answered(&mut host, &mut hovered, 10)
        .0
        .expect("a pointer that only moves");
    let mut more = inject(
        &first,
        vec![wheel(
            "wheel",
            vec![scroll(2.0, Some(ScrollPhase::Changed))],
        )],
    );
    answered(&mut host, &mut more, 10)
        .0
        .expect("the source that began the gesture goes on with it");
    assert_eq!(
        take(),
        ["scroll Some(Changed) by 2"],
        "a pointer that presses nothing leaves the device's gesture under way"
    );

    first.end();
    let _ = host.pump(Duration::from_millis(16));
    assert_eq!(
        take(),
        ["scroll Some(Cancelled) by 0"],
        "the lease's end takes its gesture back"
    );

    let second = host
        .lease(&window, ClientRole::Driver)
        .expect("the seat the first lease left");
    let mut reopened = inject(
        &second,
        vec![wheel("wheel", vec![scroll(0.0, Some(ScrollPhase::Began))])],
    );
    answered(&mut host, &mut reopened, 10)
        .0
        .expect("the device the first lease left is free");
    assert_eq!(take(), ["scroll Some(Began) by 0"]);
    let mut released_input = release(&second);
    let released_input = answered(&mut host, &mut released_input, 4)
        .0
        .expect("the second lease releases");
    assert_eq!(counts(&released_input), (0, 1, 0), "{released_input:?}");
    assert_eq!(
        take(),
        ["scroll Some(Cancelled) by 0"],
        "its own gesture, cancelled once"
    );
}

/// A scroll with no phase from the source whose gesture is under way moves where that gesture
/// is: the release cancels the gesture where its pointer last scrolled.
///
/// Fails if the gesture keeps the point it began at.
#[test]
fn a_gesture_taken_back_is_cancelled_where_its_pointer_last_scrolled() {
    use flui_protocol::input::{ScrollPhase, ScrollPrecision, ScrollUnit, WheelAction};

    let (mut host, _agent, window, _seen) = scrolls_shown();
    let lease = host.lease(&window, ClientRole::Driver).expect("leased");
    let at = |x: f64, y: f64, delta_y: f64, phase: Option<ScrollPhase>| WheelAction::Scroll {
        at: LogicalPoint::new(x, y),
        delta_x: 0.0,
        delta_y,
        unit: ScrollUnit::Pixel,
        precision: ScrollPrecision::Precise,
        phase,
    };
    let mut began = inject(
        &lease,
        vec![wheel(
            "wheel",
            vec![at(100.0, 100.0, 0.0, Some(ScrollPhase::Began))],
        )],
    );
    answered(&mut host, &mut began, 10)
        .0
        .expect("the gesture is left under way");
    let mut moved = inject(
        &lease,
        vec![wheel("wheel", vec![at(40.0, 60.0, 4.0, None)])],
    );
    answered(&mut host, &mut moved, 10)
        .0
        .expect("its source scrolls elsewhere with no phase");
    let from = read_journal(&mut host, &window, None, None)
        .span
        .map(|span| span.to);
    let mut released_input = release(&lease);
    let released_input = answered(&mut host, &mut released_input, 4)
        .0
        .expect("the release runs");
    assert_eq!(counts(&released_input), (0, 1, 0), "{released_input:?}");
    let journal = read_journal(&mut host, &window, from, None);
    assert_eq!(
        journal
            .entries
            .iter()
            .map(|entry| (entry.kind, entry.at.map(|at| (at.x, at.y))))
            .collect::<Vec<_>>(),
        [(InputKind::Scroll, Some((40.0, 60.0)))],
        "{journal:?}"
    );
}

/// The gesture under way is the device's side of it and outlasts the window's own record. A
/// window ends a phased scroll's latch that is idle past its time, as it does under a
/// platform's device whose fingers rest, and the device has not ended its gesture: another
/// source is still refused, the source that began it goes on, which the window takes as a
/// device's next packet, and the lease's end takes the gesture back.
///
/// Fails if the device's gesture is given an idle time of its own, or follows the window's
/// latch: the lease would then end with nothing to take back of a gesture no phase closed.
#[test]
fn a_gesture_under_way_outlasts_the_windows_idle_latch() {
    use flui_protocol::input::ScrollPhase;

    let (mut host, _agent, window, seen) = scrolls_shown();
    let lease = host.lease(&window, ClientRole::Driver).expect("leased");
    let take = || -> Vec<String> { seen.borrow_mut().drain(..).collect() };
    let mut opened = inject(
        &lease,
        vec![wheel("wheel", vec![scroll(0.0, Some(ScrollPhase::Began))])],
    );
    answered(&mut host, &mut opened, 10)
        .0
        .expect("the scroll gesture is left under way");
    // Past the three seconds a window keeps a phased latch that hears nothing.
    for _ in 0..4 {
        let _ = host.pump(Duration::from_secs(1));
    }
    assert_eq!(take(), ["scroll Some(Began) by 0"]);

    let still = flui_protocol::input::WheelAction::Pause { duration_ms: 0 };
    let mut other = inject(&lease, vec![wheel("other", vec![still, scroll(4.0, None)])]);
    let refused = answered(&mut host, &mut other, 10)
        .0
        .expect_err("the device has not ended its gesture");
    assert_one_gesture_at_a_time(&refused, 1, 2, "after the window's latch lapsed");

    let mut more = inject(
        &lease,
        vec![wheel(
            "wheel",
            vec![scroll(6.0, Some(ScrollPhase::Changed))],
        )],
    );
    answered(&mut host, &mut more, 10)
        .0
        .expect("the gesture's own source goes on");
    drop(lease);
    for _ in 0..3 {
        let _ = host.pump(Duration::from_millis(16));
    }
    assert_eq!(
        take(),
        ["scroll Some(Changed) by 6", "scroll Some(Cancelled) by 0"],
        "the lease's end takes the gesture back"
    );
}

/// A window that closes answers the input queued on it `gone`.
#[test]
fn a_closing_window_answers_its_queued_input_gone() {
    let (mut host, _agent, window, _seen) = shown();
    let lease = host.lease(&window, ClientRole::Driver).expect("leased");
    let mut press = inject(
        &lease,
        vec![pointer(vec![to(50.0, 50.0), down(), pause(5_000)])],
    );
    let _ = host.pump(Duration::from_millis(16));
    drop(host);
    let gone = press
        .try_take()
        .expect("the closing window answered")
        .expect_err("it closed first");
    assert_eq!(gone.code, ErrorCode::Gone, "{gone:?}");
}

fn read_journal(
    host: &mut HeadlessHost,
    window: &AgentWindow,
    since: Option<u64>,
    max_entries: Option<u32>,
) -> Journal {
    let mut params = JournalParams::new(window.id());
    params.since = since;
    params.max_entries = max_entries;
    let mut read = host
        .lease(window, ClientRole::Observer)
        .expect("an observer's lease")
        .call::<method::InputJournal>(params)
        .expect("the inbox has room");
    answered(host, &mut read, 2).0.expect("the journal is read")
}

fn native(event: Result<PointerEvent, InputValueError>) -> PlatformInput {
    PlatformInput::Pointer(event.expect("a valid pointer event"))
}

/// What one entry says, without its sequence number and time.
fn step(entry: &JournalEntry) -> (DeviceClass, InputKind, Option<(f64, f64)>, bool) {
    (
        entry.device,
        entry.kind,
        entry.at.map(|at| (at.x, at.y)),
        entry.injected,
    )
}

/// The counts are of what the platform delivered, one act the same on every platform: an agent's
/// own input is journaled and left out, a text counts its UTF-16 code units and not the keys that
/// typed it, and what only some keyboards add counts nothing.
#[test]
fn the_counts_are_the_platforms_input_and_the_text_it_typed() {
    let (mut host, _agent, window, _seen) = shown();
    let lease = host
        .lease(&window, ClientRole::Driver)
        .expect("an open window leases its input");
    let mut tap = inject(
        &lease,
        vec![
            pointer(vec![to(50.0, 50.0), down(), up()]),
            InputSource::Text { text: "ab".into() },
        ],
    );
    answered(&mut host, &mut tap, 10).0.expect("the act plays");
    let injected = read_journal(&mut host, &window, None, None);
    assert!(!injected.entries.is_empty() && injected.entries.iter().all(|entry| entry.injected));
    assert_eq!((&injected.counts[..], injected.typed), (&[][..], 0));

    const FIRST: KeyState = KeyState::Down(KeyPress::First);
    const NONE: Modifiers = Modifiers::NONE;
    let event = |state, key: Key, modifiers| {
        KeyEvent::new(state, key, Code::Unidentified, EventTime::from_nanos(1))
            .with_modifiers(modifiers)
    };
    let key = |state, key, modifiers| PlatformInput::Keyboard(event(state, key, modifiers));
    let char = |text: &str| Key::character(text);
    let named = Key::Named;
    let composing = event(FIRST, char("n"), NONE).with_composition(ImeComposition::Active);
    let alt_gr = Modifiers::CONTROL | Modifiers::ALT;
    let repeat = KeyState::Down(KeyPress::AutoRepeat);
    // What was delivered, the text it types and the kind it counts as.
    let rows = [
        (
            "a character",
            key(FIRST, char("É"), Modifiers::SHIFT),
            1,
            None,
        ),
        // macOS hands a window with no field a run of text as one key.
        (
            "a word as one key",
            key(FIRST, char("Hello"), NONE),
            5,
            None,
        ),
        ("held down", key(repeat, char("é"), NONE), 0, None),
        ("let go", key(KeyState::Up, char("é"), NONE), 0, None),
        ("Shift", key(FIRST, named(NamedKey::Shift), NONE), 0, None),
        (
            "Shift let go",
            key(KeyState::Up, named(NamedKey::Shift), NONE),
            0,
            None,
        ),
        (
            "a shortcut",
            key(FIRST, char("a"), Modifiers::CONTROL),
            0,
            Some(InputKind::KeyDown),
        ),
        (
            "a shortcut let go",
            key(KeyState::Up, char("a"), Modifiers::CONTROL),
            0,
            None,
        ),
        (
            "AltGr as Windows says it",
            key(FIRST, char("@"), alt_gr),
            1,
            None,
        ),
        ("Enter", key(FIRST, named(NamedKey::Enter), NONE), 1, None),
        (
            "Enter let go",
            key(KeyState::Up, named(NamedKey::Enter), NONE),
            0,
            Some(InputKind::KeyUp),
        ),
        ("Tab", key(FIRST, named(NamedKey::Tab), NONE), 1, None),
        (
            "Escape",
            key(FIRST, named(NamedKey::Escape), NONE),
            0,
            Some(InputKind::KeyDown),
        ),
        ("a space", key(FIRST, char(" "), NONE), 1, None),
        (
            "a space let go, which presses a button",
            key(KeyState::Up, char(" "), NONE),
            0,
            Some(InputKind::KeyUp),
        ),
        (
            "a key an input method composes with",
            PlatformInput::Keyboard(composing),
            0,
            None,
        ),
        (
            "a commit",
            PlatformInput::Ime(ImeEvent::Commit("日本😀".into())),
            4,
            None,
        ),
    ];
    let (mut typed, mut counts) = (0, Vec::<InputCount>::new());
    for (what, input, types, counted) in rows {
        host.dispatch(input);
        typed += types;
        if let Some(kind) = counted {
            match counts.iter_mut().find(|count| count.kind == kind) {
                Some(count) => count.count += 1,
                None => counts.push(InputCount::new(kind, 1)),
            }
        }
        let journal = read_journal(&mut host, &window, None, Some(0));
        assert_eq!(journal.typed, typed, "{what}");
        assert_eq!(journal.counts, counts, "{what}");
    }
    let mut wait = |units| {
        let params = WaitParams::new(window.id(), Condition::Typed(units)).timeout_ms(1);
        let mut reply = lease
            .call::<method::WaitUntil>(params)
            .expect("the inbox has room");
        answered(&mut host, &mut reply, 4).0.expect("an answer").end
    };
    assert_eq!(wait(typed), WaitEnd::Satisfied);
    assert_eq!(wait(typed + 1), WaitEnd::Unsatisfied);
}

/// A text the platform writes into the focused field itself, as Windows, macOS and the mobile
/// systems do, is typed text though no input of the window carries it: a wait for it ends once it is
/// there. What was written before the agent was handed the window is not counted.
#[test]
fn a_text_the_platform_writes_into_a_field_is_typed() {
    let node = FocusNode::new();
    let controller = TextEditingController::new();
    let field = EditableText::new(controller.clone(), Rc::clone(&node));
    let shown = HeadlessWindow::new(200, 200).with_text_store_host();
    let mut host = HeadlessHost::new(shown);
    host.attach(&field).expect("mount");
    let _ = host.pump(Duration::from_millis(16));
    let _ = node.request_focus();
    let _ = host.pump(Duration::from_millis(16));
    let write = |host: &HeadlessHost, at: usize, text: &'static str| {
        let store = host
            .text_store_host()
            .and_then(|host| host.focused_store())
            .expect("the field's store is focused");
        let at = Utf16Offset::new(at);
        let range = Utf16Range::try_new(at, at).expect("a caret");
        let _ = store
            .request_lock(
                LockGrant::read_write(move |session: &mut dyn TextStoreEdit| {
                    session
                        .replace(range, text)
                        .expect("the caret is in the text");
                }),
                LockTiming::Sync,
            )
            .expect("nothing else holds the store");
    };
    write(&host, 0, "earlier ");
    let (mut host, _agent, window) = handed_over(host);
    let typed = |host: &mut HeadlessHost| read_journal(host, &window, None, Some(0)).typed;
    assert_eq!(typed(&mut host), 0);

    let lease = host
        .lease(&window, ClientRole::Driver)
        .expect("an open window leases its input");
    let params = WaitParams::new(window.id(), Condition::Typed(4)).timeout_ms(1_000);
    let mut wait = lease
        .call::<method::WaitUntil>(params)
        .expect("the inbox has room");
    write(&host, 8, "日本");
    let _ = host.pump(Duration::from_millis(16));
    assert_eq!(typed(&mut host), 2);
    write(&host, 10, "😀");
    let ended = answered(&mut host, &mut wait, 4).0.expect("an answer").end;
    assert_eq!(ended, WaitEnd::Satisfied);
    assert_eq!(controller.text(), "earlier 日本😀");
    let journal = read_journal(&mut host, &window, None, None);
    assert_eq!(
        (journal.typed, journal.entries.len()),
        (4, 0),
        "{journal:?}"
    );
}

/// The journal lists the input the window was delivered, the platform's and the agent's alike,
/// in order, each with the next sequence number; the agent's are marked injected, and an
/// injection's answer names the entries it made.
#[test]
fn the_journal_lists_what_the_window_was_delivered_and_an_injection_names_its_entries() {
    let (mut host, _agent, window, _seen) = shown();
    let at = Offset::new(20.0, 30.0);
    host.dispatch(native(make_down_event(at, PointerKind::Mouse)));
    host.dispatch(native(make_up_event(at, PointerKind::Mouse)));
    host.dispatch(PlatformInput::Keyboard(
        KeyEventBuilder::new(Code::KeyA).build(),
    ));
    let lease = host
        .lease(&window, ClientRole::Driver)
        .expect("an open window leases its input");
    let mut tap = inject(&lease, vec![pointer(vec![to(50.0, 50.0), down(), up()])]);
    let outcome = answered(&mut host, &mut tap, 10).0.expect("the tap plays");

    let journal = read_journal(&mut host, &window, None, None);
    let mouse = Some((20.0, 30.0));
    let finger = Some((50.0, 50.0));
    assert_eq!(
        journal.entries.iter().map(step).collect::<Vec<_>>(),
        [
            (DeviceClass::Mouse, InputKind::PointerDown, mouse, false),
            (DeviceClass::Mouse, InputKind::PointerUp, mouse, false),
            (DeviceClass::Keyboard, InputKind::KeyDown, None, false),
            (DeviceClass::Touch, InputKind::PointerDown, finger, true),
            (DeviceClass::Touch, InputKind::PointerUp, finger, true),
        ],
        "{journal:?}"
    );
    assert_eq!(
        journal
            .entries
            .iter()
            .map(|entry| entry.seq)
            .collect::<Vec<u64>>(),
        [1, 2, 3, 4, 5]
    );
    assert_eq!(journal.span, Some(JournalSpan { from: 1, to: 5 }));
    assert_eq!(journal.dropped, 0);
    assert_eq!(
        outcome.observed,
        Some(JournalSpan { from: 4, to: 5 }),
        "the injection names the entries its ticks made"
    );
}

/// What a client that sends input by another road asks: how much the window was delivered so
/// far, with no entry listed, and an answer held until it was delivered more.
#[test]
fn a_wait_for_input_ends_with_the_input_that_makes_its_count() {
    let (mut host, _agent, window, _seen) = shown();
    let at = Offset::new(20.0, 30.0);
    host.dispatch(native(make_down_event(at, PointerKind::Mouse)));
    host.dispatch(native(make_up_event(at, PointerKind::Mouse)));
    let before = read_journal(&mut host, &window, None, Some(0));
    assert!(before.entries.is_empty() && before.span.is_none());
    assert_eq!(before.last, 2);
    assert_eq!(
        before.counts,
        [
            InputCount::new(InputKind::PointerDown, 1),
            InputCount::new(InputKind::PointerUp, 1),
        ]
    );
    assert_eq!(before.count(InputKind::KeyDown), 0);

    let lease = host
        .lease(&window, ClientRole::Observer)
        .expect("an observer's lease");
    let presses = |count| {
        let condition = Condition::Input(InputCount::new(InputKind::PointerDown, count));
        lease
            .call::<method::WaitUntil>(WaitParams::new(window.id(), condition).timeout_ms(60_000))
            .expect("the inbox has room")
    };
    let mut already = presses(1);
    let ended = answered(&mut host, &mut already, 1).0.expect("an answer");
    assert_eq!(
        ended.end,
        WaitEnd::Satisfied,
        "it was delivered before the wait began"
    );

    let mut second = presses(3);
    let _ = host.pump(Duration::from_millis(16));
    host.dispatch(native(make_down_event(at, PointerKind::Mouse)));
    let _ = host.pump(Duration::from_millis(16));
    assert!(second.try_take().is_none(), "two presses of three");
    host.dispatch(native(make_up_event(at, PointerKind::Mouse)));
    host.dispatch(native(make_down_event(at, PointerKind::Mouse)));
    let ended = answered(&mut host, &mut second, 2).0.expect("an answer");
    assert_eq!(ended.end, WaitEnd::Satisfied);
}

/// A virtual pointer is injected as a pointer of no physical device: the window sees a contact
/// that is neither a mouse, a finger nor a pen, and the journal names each of its steps as other.
#[test]
fn a_virtual_pointer_is_delivered_as_no_physical_device() {
    let (mut host, _agent, window, seen) = shown();
    let lease = host
        .lease(&window, ClientRole::Driver)
        .expect("an open window leases its input");
    let virtual_pointer = InputSource::Pointer {
        id: "v".to_owned(),
        device: PointerDevice::Virtual,
        actions: vec![to(50.0, 50.0), down(), up()],
    };
    let mut tap = inject(&lease, vec![virtual_pointer]);
    answered(&mut host, &mut tap, 10).0.expect("the tap plays");
    assert_eq!(seen.borrow().as_slice(), ["down", "up"]);

    let journal = read_journal(&mut host, &window, None, None);
    let at = Some((50.0, 50.0));
    assert_eq!(
        journal.entries.iter().map(step).collect::<Vec<_>>(),
        [
            (DeviceClass::Other, InputKind::PointerMove, at, true),
            (DeviceClass::Other, InputKind::PointerDown, at, true),
            (DeviceClass::Other, InputKind::PointerUp, at, true),
        ],
        "{journal:?}"
    );
}

/// Each entry goes out to a subscriber as an `input.entry_added` event as the journal takes it.
#[test]
fn each_journal_entry_goes_out_as_an_input_event() {
    let (mut host, _agent, window, _seen) = shown();
    let subscriber = host
        .lease(&window, ClientRole::Observer)
        .expect("an observer's lease");
    let mut subscribed = subscriber
        .call::<method::EventsSubscribe>(flui_protocol::events::SubscribeParams::new(vec![
            EventFilter::new(EventName::InputEntryAdded),
        ]))
        .expect("the inbox has room");
    answered(&mut host, &mut subscribed, 2)
        .0
        .expect("subscribed");
    let events = subscriber.stream();
    let lease = host
        .lease(&window, ClientRole::Driver)
        .expect("an open window leases its input");
    let mut tap = inject(&lease, vec![pointer(vec![to(50.0, 50.0), down(), up()])]);
    answered(&mut host, &mut tap, 10).0.expect("the tap plays");
    host.dispatch(PlatformInput::Keyboard(
        KeyEventBuilder::new(Code::KeyA).build(),
    ));

    let streamed: Vec<JournalEntry> = std::iter::from_fn(|| events.try_next())
        .map(|event| match event {
            Event::InputEntryAdded(input) => {
                assert_eq!(input.window, window.id());
                input.entry
            }
            other => panic!("only input was asked for: {other:?}"),
        })
        .collect();
    let journal = read_journal(&mut host, &window, None, None);
    assert_eq!(streamed, journal.entries);
    assert_eq!(streamed.len(), 3, "{streamed:?}");
}

/// The journal holds its latest 4096 entries; a read after `since` counts the ones after it the
/// journal let go, and takes at most `max_entries`, oldest first.
#[test]
fn the_journal_keeps_its_latest_entries_and_counts_the_ones_it_let_go() {
    let (mut host, _agent, window, _seen) = shown();
    for step in 0..4099_u32 {
        let at = Offset::new(f64::from(step % 100), 10.0);
        host.dispatch(native(make_move_event(at, PointerKind::Mouse)));
    }

    // (since, max_entries) → the entries' span, how many, dropped
    let span = |from, to| Some(JournalSpan { from, to });
    let cases = [
        ((None, None), (span(4, 4099), 4096, 3)),
        ((Some(0), Some(2)), (span(4, 5), 2, 3)),
        ((Some(2), None), (span(4, 4099), 4096, 1)),
        ((Some(3), Some(1)), (span(4, 4), 1, 0)),
        ((Some(4000), Some(10)), (span(4001, 4010), 10, 0)),
        ((Some(4099), None), (None, 0, 0)),
    ];
    for ((since, max_entries), expected) in cases {
        let journal = read_journal(&mut host, &window, since, max_entries);
        assert_eq!(
            (journal.span, journal.entries.len(), journal.dropped),
            expected,
            "since {since:?}, at most {max_entries:?}"
        );
    }
}

/// A move of its own duration goes out a step per frame boundary and its tick ends with its last
/// step, so the lift has a boundary of its own; a move to where the contact already is sends
/// nothing; a cancel takes a pressed contact away. Each played as the window counts its frames.
#[test]
fn each_pointer_action_plays_as_planned_one_boundary_at_a_time() {
    type Case = (
        &'static str,
        Vec<PointerAction>,
        &'static [&'static str],
        u32,
    );
    let cases: [Case; 5] = [
        (
            "a pause of no time",
            vec![to(50.0, 50.0), down(), pause(0), up()],
            &["down", "up"],
            5,
        ),
        (
            "a move lasting 20 ms",
            vec![
                to(50.0, 50.0),
                down(),
                PointerAction::Move {
                    to: LogicalPoint::new(70.0, 50.0),
                    duration_ms: 20,
                    pressure: None,
                },
                up(),
            ],
            &["down", "move", "move", "up"],
            6,
        ),
        (
            "a move lasting three frames",
            vec![
                to(50.0, 50.0),
                down(),
                PointerAction::Move {
                    to: LogicalPoint::new(98.0, 50.0),
                    duration_ms: 48,
                    pressure: None,
                },
                up(),
            ],
            &["down", "move", "move", "move", "up"],
            7,
        ),
        (
            "a move to where the contact is",
            vec![to(50.0, 50.0), down(), to(50.0, 50.0), up()],
            &["down", "up"],
            5,
        ),
        (
            "a cancel",
            vec![to(50.0, 50.0), down(), PointerAction::Cancel],
            &["down", "cancel"],
            4,
        ),
    ];
    for (case, actions, expected, expected_frames) in cases {
        let (mut host, _agent, window, seen) = shown();
        let lease = host
            .lease(&window, ClientRole::Driver)
            .expect("an open window leases its input");
        let mut played = inject(&lease, vec![pointer(actions)]);
        let (outcome, frames) = answered(&mut host, &mut played, 20);
        outcome.unwrap_or_else(|error| panic!("{case}: {error:?}"));
        assert_eq!(*seen.borrow(), expected, "{case}");
        assert_eq!(
            frames, expected_frames,
            "{case}: the frame it was answered at"
        );
    }
}

/// Whether `host`'s list names a cause only a frame clears.
fn owes_a_frame(host: &mut HeadlessHost) -> bool {
    host.unsettled_causes()
        .causes()
        .any(|cause| cause.cleared_by == flui_protocol::wait::ClearedBy::NextFrame)
}

/// A window at a slower cadence than the plan's step plays a timed move's steps due by each
/// boundary at once, and the tick that ends at a boundary where it delivered keeps that boundary:
/// the lift goes out at the next one. At 30 ms frames a 20 ms move's two steps go out at the
/// boundary after it starts, which it ends at, and the lift at the one after.
#[test]
fn a_tick_that_delivers_at_its_last_boundary_keeps_it() {
    let (mut host, _agent, window, seen) = shown();
    let lease = host
        .lease(&window, ClientRole::Driver)
        .expect("an open window leases its input");
    let mut played = inject(
        &lease,
        vec![pointer(vec![
            to(50.0, 50.0),
            down(),
            PointerAction::Move {
                to: LogicalPoint::new(70.0, 50.0),
                duration_ms: 20,
                pressure: None,
            },
            up(),
        ])],
    );
    let mut frames = 0;
    let outcome = loop {
        frames += 1;
        assert!(frames <= 20, "answered within 20 frames");
        let _ = host.pump(Duration::from_millis(30));
        if let Some(answer) = played.try_take() {
            break answer;
        }
    };
    outcome.expect("the move plays");
    assert_eq!(*seen.borrow(), ["down", "move", "move", "up"]);
    assert_eq!(frames, 6, "the frame it was answered at");
}

/// A window keeps at most 64 jobs of injected input: past them an injection and a release are
/// refused `busy`, answered at once.
#[test]
fn a_full_input_queue_refuses_an_injection_and_a_release() {
    let (mut host, _agent, window, _seen) = shown();
    let lease = host
        .lease(&window, ClientRole::Driver)
        .expect("an open window leases its input");
    let _queued: Vec<AgentAnswer<ActOutcome>> = (0..64)
        .map(|_| inject(&lease, vec![pointer(vec![pause(60_000)])]))
        .collect();
    let mut injection = inject(&lease, vec![pointer(vec![pause(1)])]);
    let mut released_input = release(&lease);
    let _ = host.pump(Duration::ZERO);
    let refused = injection
        .try_take()
        .expect("answered at the drain")
        .expect_err("the queue is full");
    assert_eq!(refused.code, ErrorCode::Busy, "{refused:?}");
    let refused = released_input
        .try_take()
        .expect("answered at the drain")
        .expect_err("the queue is full");
    assert_eq!(refused.code, ErrorCode::Busy, "{refused:?}");
}

/// A window keeps at most twice one plan's bound of planned inputs queued, a move's steps each
/// counted: with two injections of `MAX_INPUTS` move steps each queued, one more input is refused
/// `busy`, answered at once, however few jobs are queued.
#[test]
fn a_window_refuses_input_past_the_inputs_its_queue_holds() {
    let (mut host, _agent, window, _seen) = shown();
    let lease = host
        .lease(&window, ClientRole::Driver)
        .expect("an open window leases its input");
    // 32 moves of 1024 steps on each of two sources: `MAX_INPUTS` inputs, within the span.
    let full = || {
        ["a", "b"]
            .iter()
            .map(|id| InputSource::Pointer {
                id: (*id).to_owned(),
                device: PointerDevice::Mouse,
                actions: vec![
                    PointerAction::Move {
                        to: LogicalPoint::new(10.0, 10.0),
                        duration_ms: 16_384,
                        pressure: None,
                    };
                    flui_protocol::input::MAX_INPUTS / 2 / 1024
                ],
            })
            .collect::<Vec<InputSource>>()
    };
    let mut first = inject(&lease, full());
    let mut second = inject(&lease, full());
    let mut third = inject(&lease, vec![pointer(vec![to(5.0, 5.0)])]);
    let _ = host.pump(Duration::ZERO);
    assert!(first.try_take().is_none(), "the first plan is queued");
    assert!(second.try_take().is_none(), "the second plan is queued");
    let refused = third
        .try_take()
        .expect("answered at the drain")
        .expect_err("the queue holds its inputs' bound");
    assert_eq!(refused.code, ErrorCode::Busy, "{refused:?}");
}

/// The window asks for the frame its queued input needs: a release, played by the turn that
/// queues it, and an
/// injection between its ticks, until the answer comes.
#[test]
fn queued_input_asks_for_the_frames_it_needs() {
    let (mut host, _agent, window, _seen) = shown();
    let lease = host
        .lease(&window, ClientRole::Driver)
        .expect("an open window leases its input");
    for _ in 0..3 {
        let _ = host.pump(Duration::from_millis(16));
    }
    let mut released_input = release(&lease);
    // The frame the release asks for is drawn by the turn that queues it.
    let _ = host.pump(Duration::ZERO);
    released_input
        .try_take()
        .expect("the release asked for the frame that plays it")
        .expect("the release runs");
    let mut press = inject(
        &lease,
        vec![pointer(vec![to(50.0, 50.0), down(), pause(100), up()])],
    );
    let _ = host.pump(Duration::ZERO);
    for frame in 1..=20 {
        if press.try_take().is_some() {
            return;
        }
        assert!(
            owes_a_frame(&mut host),
            "frame {frame}: the injection asks for the next"
        );
        let _ = host.pump(Duration::from_millis(16));
    }
    panic!("the press is answered within 20 frames");
}

/// A queued release asks for the frame that plays it: once served on a turn without a frame, the
/// runtime owes its window a frame.
#[test]
fn a_queued_release_asks_for_the_frame_that_plays_it() {
    let mut rig = crate::agent_rig::Rig::showing(&flui_widgets::Text::new("Still"));
    let owes_a_frame = |rig: &crate::agent_rig::Rig| {
        let now = flui_foundation::MonotonicClock::now(&rig.clock);
        let mut unsettled_causes = flui_runtime::settledness::UnsettledCauses::new(now);
        rig.runtime.unsettled(&mut unsettled_causes);
        unsettled_causes
            .causes()
            .any(|cause| cause.cleared_by == flui_protocol::wait::ClearedBy::NextFrame)
    };
    assert!(!owes_a_frame(&rig), "a still window owes no frame");
    let mut released_input = rig
        .lease
        .call::<InputReleaseActions>(WindowParams::new(rig.window.id()))
        .expect("the inbox has room");
    rig.runtime.pump_background();
    assert!(owes_a_frame(&rig), "the queued release asks for its frame");
    rig.frame();
    released_input
        .try_take()
        .expect("played at the frame it asked for")
        .expect("the release runs");
}

/// A key the driver's lease holds down goes up when the lease ends: the window's journal reads
/// the key's down, then its up.
///
/// Fails if the end lets go of the lease's contacts and leaves its keys down.
#[test]
fn a_held_key_goes_up_at_its_leases_end() {
    let (mut host, _agent, window, _seen) = shown();
    let from = read_journal(&mut host, &window, None, None)
        .span
        .map(|span| span.to);
    let lease = host.lease(&window, ClientRole::Driver).expect("leased");
    let mut press = inject(
        &lease,
        vec![InputSource::Keys {
            id: "keyboard".to_owned(),
            actions: vec![KeyAction::Down {
                key: "Shift".to_owned(),
            }],
        }],
    );
    answered(&mut host, &mut press, 10)
        .0
        .expect("the key goes down");
    lease.end();
    for _ in 0..3 {
        let _ = host.pump(Duration::from_millis(16));
    }
    let kinds: Vec<InputKind> = read_journal(&mut host, &window, from, None)
        .entries
        .iter()
        .map(|entry| entry.kind)
        .filter(|kind| matches!(kind, InputKind::KeyDown | InputKind::KeyUp))
        .collect();
    assert_eq!(kinds, [InputKind::KeyDown, InputKind::KeyUp]);
}
