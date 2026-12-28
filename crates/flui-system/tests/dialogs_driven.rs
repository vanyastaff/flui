//! A window's dialog as the window's driver meets it (ADR-0558): read and answered through the
//! development agent, and in the way of every other act.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use flui_foundation::sync::CrossThreadMutex;
use flui_protocol::dialog::{
    Answerer, AnswererParams, DialogAnswer, DialogAnswerParams, DialogAnswerPathParams,
    DialogEvent, DialogFilter, DialogId, FileGiven, MAX_ANSWER_BYTES, MAX_QUESTION_TEXT,
    OpenDialog, OpenQuestion, Question,
};
use flui_protocol::error::{ErrorCode, ErrorObject, Retry};
use flui_protocol::events::{Event, EventFilter, EventName, SubscribeParams};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::{
    ActionSequence, InputParams, InputSource, PointerAction, PointerButton, PointerDevice,
    PressKeysParams, TapParams,
};
use flui_protocol::locator::{LocateParams, Locator};
use flui_protocol::method::{self, WindowMethod};
use flui_protocol::session::{ClientRole, WindowParams};
use flui_protocol::wait::{Condition, WaitEnd, WaitParams};
use flui_sdk::rendering::HitTestBehavior;
use flui_sdk::view::CloseReason;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{Column, Listener, RawButton, Text};
use flui_system::dialog::{FileDialogCapability, FileDialogs, FileFilter, OpenRequest};
use flui_system::testing::{DialogRequest, ScriptedFileDialogs, ScriptedLauncher, ScriptedSystem};
use flui_testing::host::{HeadlessDevAgent, HeadlessHost, HeadlessWindow};
use flui_view::dev_agent::{AgentAnswer, AgentWindow, DevAgentHook, WindowLease};

use crate::dialogs::Picker;

/// Keeps every window the host hands it.
struct Windows(Arc<CrossThreadMutex<Vec<AgentWindow>>>);

impl DevAgentHook for Windows {
    fn attach(&mut self) -> bool {
        true
    }

    fn window_opened(&mut self, window: AgentWindow) {
        self.0.lock().push(window);
    }
}

/// A window with a button "Open" that asks for a file, driven through its lease.
struct Driven {
    host: HeadlessHost,
    system: ScriptedFileDialogs,
    windows: Arc<CrossThreadMutex<Vec<AgentWindow>>>,
    window: AgentWindow,
    driver: WindowLease,
    agent: HeadlessDevAgent,
}

impl Driven {
    fn showing(asks: OpenRequest) -> Self {
        let system = ScriptedFileDialogs::new();
        let plugin = ScriptedSystem::new(ScriptedLauncher::new(), system.clone());
        let windows = Arc::new(CrossThreadMutex::new(Vec::new()));
        let mut agent = HeadlessDevAgent::attach(Windows(Arc::clone(&windows)));
        let mut host = HeadlessHost::with_plugin(HeadlessWindow::new(200, 200), &plugin)
            .with_dev_agent(&mut agent);
        host.attach(&Picker { asks }).expect("the root attaches");
        let _ = host.pump(Duration::from_millis(16));
        let window = windows.lock().pop().expect("the agent has the window");
        let driver = host.lease(&window, ClientRole::Driver).expect("the seat");
        Self {
            host,
            system,
            windows,
            window,
            driver,
            agent,
        }
    }

    fn send<M: WindowMethod>(&self, params: M::Params) -> AgentAnswer<M::Output> {
        (self.driver.call::<M>(params)).expect("the inbox has room")
    }

    fn heard<T>(&mut self, answer: &mut AgentAnswer<T>) -> Result<T, ErrorObject> {
        for _ in 0..500 {
            let _ = self.host.pump(Duration::from_millis(16));
            if let Some(answer) = answer.try_take() {
                return answer;
            }
            // A named path is looked at on another thread.
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("the call is answered");
    }

    fn call<M: WindowMethod>(&mut self, params: M::Params) -> Result<M::Output, ErrorObject> {
        let mut answer = self.send::<M>(params);
        self.heard(&mut answer)
    }

    fn set_answerer(&mut self, answerer: Answerer) {
        let params = AnswererParams::new(self.window.id(), answerer);
        (self.call::<method::DialogSetAnswerer>(params)).expect("the driver sets it");
    }

    fn open(&mut self) -> Option<OpenDialog> {
        let params = WindowParams::new(self.window.id());
        (self.call::<method::WindowDialog>(params))
            .expect("a read")
            .open
    }

    /// Taps "Open", which asks: the dialog's number.
    fn ask(&mut self) -> DialogId {
        (self.call::<method::ElementTap>(tap("Open"))).expect("the tap that opens it is played");
        self.open().expect("the tap opened a dialog").dialog
    }

    fn answer(&mut self, dialog: DialogId, answer: DialogAnswer) -> Result<(), ErrorObject> {
        let params = DialogAnswerParams::new(self.window.id(), dialog, answer);
        self.call::<method::DialogAnswer>(params).map(|_| ())
    }

    fn shows(&mut self, text: &str) -> bool {
        let _ = self.host.pump(Duration::from_millis(16));
        let _ = self.host.pump(Duration::from_millis(16));
        let params = LocateParams::new(Locator::named(text));
        let found = (self.call::<method::ElementLocate>(params)).expect("a read");
        !found.matches.is_empty()
    }
}

fn tap(name: &str) -> TapParams {
    TapParams::new(Locator::named(name))
}

fn file(name: &str, bytes: usize) -> DialogAnswer {
    DialogAnswer::Files(vec![FileGiven::new(name.to_owned(), vec![0; bytes])])
}

fn assert_under_a_dialog(refused: &ErrorObject) {
    assert_eq!(refused.code, ErrorCode::NotActionable, "{refused:?}");
    assert_eq!(refused.retry, Retry::Never, "{refused:?}");
    assert!(refused.message.contains("window.dialog"), "{refused:?}");
    assert_eq!(refused.handle.as_deref(), Some("d1"), "{refused:?}");
}

/// The driver reads what the application asks, with all the system would show of it, and the
/// application takes its answer as a person's.
#[test]
fn a_driver_reads_and_answers_what_the_window_asks() {
    let filter = FileFilter::new("Pictures").extension("png");
    let mut app = Driven::showing(OpenRequest::files().title("Choose").filter(filter));
    app.set_answerer(Answerer::Client);
    assert_eq!(app.open(), None);

    let dialog = app.ask();
    let open = app.open().expect("it waits for its answer");
    let Question::Open(OpenQuestion {
        title,
        filters,
        folders,
        ..
    }) = &open.question
    else {
        panic!("a file to open: {open:?}");
    };
    assert_eq!(title.as_deref(), Some("Choose"));
    let pictures = DialogFilter::new("Pictures".to_owned());
    let pictures = pictures.takes(vec!["png".to_owned()], Vec::new(), Vec::new());
    assert_eq!(*filters, [pictures]);
    assert!(!folders);
    assert_eq!(
        (open.shown, open.answerable, open.text_omitted),
        (false, true, 0)
    );

    app.answer(dialog, file("a.png", 3))
        .expect("a file answers");
    assert_eq!(app.open(), None);
    assert!(app.shows("picked 1"));
    assert_eq!(app.system.requests(), [], "the system was never asked");

    let late = app.answer(dialog, DialogAnswer::Cancelled);
    let late = late.expect_err("the dialog has ended");
    assert_eq!(late.code, ErrorCode::Gone);
    assert_eq!(late.handle, Some(dialog.to_string()));
}

/// Without being asked to, the agent leaves the system its dialogs; the driver answers one that is on
/// screen all the same.
#[test]
fn a_dialog_the_system_shows_is_answered_by_the_driver() {
    let mut app = Driven::showing(OpenRequest::files());
    let _held = app.system.hold();
    let dialog = app.ask();
    assert!(app.open().expect("it is open").shown);
    assert!(matches!(
        app.system.requests()[..],
        [DialogRequest::Open { .. }]
    ));
    app.answer(dialog, DialogAnswer::Cancelled)
        .expect("cancelled");
    assert!(app.shows("cancelled"));
}

/// What a person could not do under a dialog, an agent is refused at once: input and actions, but no
/// read, and no release of what it holds.
#[test]
fn an_act_under_a_dialog_is_refused_at_once() {
    let mut app = Driven::showing(OpenRequest::files());
    app.set_answerer(Answerer::Client);
    let dialog = app.ask();
    let window = app.window.id();

    let tapped = app.call::<method::ElementTap>(tap("Open"));
    assert_under_a_dialog(&tapped.expect_err("a tap"));
    let keys = PressKeysParams::new(window, vec!["Enter".to_owned()]);
    let pressed = app.call::<method::ElementPressKeys>(keys);
    assert_under_a_dialog(&pressed.expect_err("a key"));
    let injected =
        app.call::<method::InputInject>(InputParams::new(window, ActionSequence::new(Vec::new())));
    assert_under_a_dialog(&injected.expect_err("raw input"));

    let released = app.call::<method::InputReleaseActions>(WindowParams::new(window));
    let _ = released.expect("what is held can be let go");
    assert_eq!(app.open().map(|open| open.dialog), Some(dialog));

    app.answer(dialog, DialogAnswer::Cancelled)
        .expect("cancelled");
    let _ = app
        .call::<method::ElementTap>(tap("Open"))
        .expect("the window takes acts again");
}

/// An act waiting for its target when the dialog opens is answered then, not at its timeout, and so is
/// one whose input is queued behind the press that opened it.
#[test]
fn an_act_held_for_its_target_ends_as_a_dialog_opens() {
    let mut app = Driven::showing(OpenRequest::files());
    app.set_answerer(Answerer::Client);
    let mut waiting = app.send::<method::ElementTap>(tap("Nothing of the kind"));
    let _ = app.host.pump(Duration::from_millis(16));
    assert!(waiting.try_take().is_none(), "it holds out for its target");

    let mut opens = app.send::<method::ElementTap>(tap("Open"));
    let mut behind = app.send::<method::ElementTap>(tap("Open"));
    let mut frames = 0;
    let refused = loop {
        let _ = app.host.pump(Duration::from_millis(16));
        frames += 1;
        assert!(frames < 30, "answered long before its timeout of 5 seconds");
        if let Some(answer) = waiting.try_take() {
            break answer.expect_err("its window is under a dialog");
        }
    };
    assert_under_a_dialog(&refused);
    // Two acts asked for side by side have no order: one of them is played, and opens it.
    let answers = [app.heard(&mut opens), app.heard(&mut behind)];
    let under: Vec<&ErrorObject> = answers.iter().filter_map(|a| a.as_ref().err()).collect();
    assert_eq!(under.len(), 1, "{answers:?}");
    assert_under_a_dialog(under[0]);
    assert_eq!(
        app.open().map(|open| open.dialog.to_string()),
        Some("d1".to_owned()),
        "one was asked"
    );
}

/// An observer sees the dialog and has no say in it.
#[test]
fn an_observer_reads_a_question_and_cannot_answer() {
    let mut app = Driven::showing(OpenRequest::files());
    app.set_answerer(Answerer::Client);
    let dialog = app.ask();
    let window = app.window.id();
    let observer = (app.host)
        .lease(&app.window, ClientRole::Observer)
        .expect("a window admits observers");

    let mut read = (observer.call::<method::WindowDialog>(WindowParams::new(window)))
        .expect("the inbox has room");
    let reading = app.heard(&mut read).expect("a read");
    assert_eq!(reading.answerer, Answerer::Client);
    assert_eq!(reading.open.map(|open| open.dialog), Some(dialog));

    let answer = DialogAnswerParams::new(window, dialog, DialogAnswer::Cancelled);
    let mut answered = observer.call::<method::DialogAnswer>(answer).expect("sent");
    let take = AnswererParams::new(window, Answerer::System);
    let mut taken = observer
        .call::<method::DialogSetAnswerer>(take)
        .expect("sent");
    let answered = app
        .heard(&mut answered)
        .expect_err("an observer does not act");
    assert_eq!(answered.code, ErrorCode::NotDriver);
    let taken = app.heard(&mut taken).expect_err("an observer does not act");
    assert_eq!(taken.code, ErrorCode::NotDriver);
    assert_eq!(app.open().map(|open| open.dialog), Some(dialog));
}

/// A driver that goes, or gives the dialogs back, leaves the person the question it did not answer.
#[test]
fn a_lease_that_ends_hands_its_question_to_the_system() {
    let mut app = Driven::showing(OpenRequest::files());
    app.set_answerer(Answerer::Client);
    let dialog = app.ask();
    assert_eq!(app.system.requests(), []);
    let _held = app.system.hold();

    let next = app.host.lease(&app.window, ClientRole::Driver);
    let _ = next.expect_err("the seat is taken");
    let window = app.window.id();
    let observer = app
        .host
        .lease(&app.window, ClientRole::Observer)
        .expect("a seat");
    std::mem::replace(&mut app.driver, observer).end();
    let _ = app.host.pump(Duration::from_millis(16));
    assert_eq!(app.system.requests().len(), 1, "the system asks the person");

    app.driver = (app.host.lease(&app.window, ClientRole::Driver)).expect("the seat is free");
    let reading = app
        .call::<method::WindowDialog>(WindowParams::new(window))
        .expect("a read");
    assert_eq!(reading.answerer, Answerer::System);
    let open = reading.open.expect("the same dialog");
    assert_eq!((open.dialog, open.shown), (dialog, true));

    app.answer(dialog, DialogAnswer::Cancelled)
        .expect("cancelled");
    app.set_answerer(Answerer::Client);
    let _ = app.ask();
    app.set_answerer(Answerer::System);
    assert_eq!(app.system.requests().len(), 2, "given back, it is shown");
    let last = app.open().expect("it waits for the person").dialog;
    app.answer(last, DialogAnswer::Cancelled)
        .expect("cancelled");
}

/// An answer past its bytes is refused whole, and the dialog still waits.
#[test]
fn an_answer_past_its_bytes_is_refused_and_the_question_stays() {
    let mut app = Driven::showing(OpenRequest::files());
    app.set_answerer(Answerer::Client);
    let dialog = app.ask();
    let refused = app.answer(dialog, file("a.bin", MAX_ANSWER_BYTES + 1));
    let refused = refused.expect_err("too large");
    assert_eq!(refused.code, ErrorCode::InvalidArgument);
    assert_eq!(app.open().map(|open| open.dialog), Some(dialog));
    app.answer(dialog, file("a.bin", MAX_ANSWER_BYTES))
        .expect("the largest there is");
    assert!(app.shows("picked 1"));
}

/// A path answers with a file of the application's machine; one that is not there is refused, and
/// the dialog stays.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_path_is_opened_as_a_person_would_pick_it() {
    let folder = tempfile::tempdir().expect("a folder");
    let there = folder.path().join("there.txt");
    std::fs::write(&there, "here").expect("a file");
    let mut app = Driven::showing(OpenRequest::files());
    app.set_answerer(Answerer::Client);
    let dialog = app.ask();
    let window = app.window.id();
    let naming = |path: std::path::PathBuf| {
        let paths = vec![path.to_string_lossy().into_owned()];
        DialogAnswerPathParams::new(window, dialog, paths)
    };
    let missing = naming(folder.path().join("missing.txt"));
    let refused = app.call::<method::DialogAnswerPath>(missing);
    let refused = refused.expect_err("nothing is there");
    assert_eq!(refused.code, ErrorCode::InvalidArgument);
    assert_eq!(app.open().map(|open| open.dialog), Some(dialog));
    let _ = app
        .call::<method::DialogAnswerPath>(naming(there))
        .expect("a file is there");
    assert!(app.shows("picked 1"));
}

/// The dialog's opening and end are told to the subscriber that asked, and a wait reads the state: one
/// that arrives after the dialog opened is met.
#[test]
fn a_dialog_is_told_and_waited_for() {
    let mut app = Driven::showing(OpenRequest::files());
    app.set_answerer(Answerer::Client);
    let window = app.window.id();
    let names = [EventName::WindowDialogOpened, EventName::WindowDialogClosed];
    let filters = names.into_iter().map(EventFilter::new).collect();
    let _ = (app.call::<method::EventsSubscribe>(SubscribeParams::new(filters))).expect("told");
    let dialog = app.ask();
    let opened = app.call::<method::WaitUntil>(WaitParams::new(window, Condition::Dialog(true)));
    assert_eq!(opened.expect("a wait").end, WaitEnd::Satisfied);

    let mut closes =
        app.send::<method::WaitUntil>(WaitParams::new(window, Condition::Dialog(false)));
    let _ = app.host.pump(Duration::from_millis(16));
    assert!(closes.try_take().is_none(), "a dialog is open");
    app.answer(dialog, DialogAnswer::Cancelled)
        .expect("cancelled");
    assert_eq!(
        app.heard(&mut closes).expect("a wait").end,
        WaitEnd::Satisfied
    );

    let told: Vec<Event> = std::iter::from_fn(|| app.driver.stream().try_next()).collect();
    let event = DialogEvent::new(window, dialog);
    let expected = [
        Event::WindowDialogOpened(event),
        Event::WindowDialogClosed(event),
    ];
    assert_eq!(told, expected);
}

/// A window closed under its dialog ends it, and says so before its driver's stream ends.
#[test]
fn a_window_closed_under_its_dialog_tells_that_it_closed() {
    let mut app = Driven::showing(OpenRequest::files());
    // The host's first window stays: with its last one the runtime ends.
    let second = app.host.open_window(HeadlessWindow::new(200, 200));
    let asks = OpenRequest::files();
    (app.host.attach_to(second, &Picker { asks })).expect("the root attaches");
    app.host.serve_window(second, &mut app.agent);
    let _ = app.host.pump(Duration::from_millis(16));
    app.window = (app.windows.lock().pop()).expect("the agent has the window");
    app.driver = (app.host.lease(&app.window, ClientRole::Driver)).expect("the seat");
    app.set_answerer(Answerer::Client);
    let closed = EventFilter::new(EventName::WindowDialogClosed);
    let params = SubscribeParams::new(vec![closed]);
    let _ = (app.call::<method::EventsSubscribe>(params)).expect("told");
    let dialog = app.ask();

    assert!(app.host.request_close(second, CloseReason::User));
    let told: Vec<Event> = std::iter::from_fn(|| app.driver.stream().try_next()).collect();
    let event = DialogEvent::new(app.window.id(), dialog);
    assert!(told.contains(&Event::WindowDialogClosed(event)), "{told:?}");
    assert_eq!(app.system.requests(), [], "nobody is asked for it");
}

/// What an application puts in a dialog does not decide how much a reading holds: the rest is
/// counted.
#[test]
fn a_question_past_its_bound_is_cut_and_says_so() {
    let pattern = |n: usize| format!("{n:0>250}");
    let pictures = |nth: usize| {
        (0..FileFilter::MAX_PATTERNS)
            .fold(FileFilter::new(format!("Pictures {nth}")), |filter, n| {
                filter.file_name(pattern(n))
            })
    };
    let weighs = "Pictures 0".len() + FileFilter::MAX_PATTERNS * pattern(0).len();
    let filters = 8;
    let asks = (0..filters).fold(OpenRequest::files().title("Choose"), |asks, nth| {
        asks.filter(pictures(nth))
    });
    let mut app = Driven::showing(asks);
    app.set_answerer(Answerer::Client);
    let _ = app.ask();
    let open = app.open().expect("a dialog");
    let Question::Open(question) = &open.question else {
        panic!("a file to open");
    };
    assert_eq!(question.title.as_deref(), Some("Choose"));
    let kept = question.filters.len();
    assert!(kept > 0 && kept * weighs < MAX_QUESTION_TEXT, "{kept}");
    assert_eq!(
        open.text_omitted,
        ((filters - kept) * weighs) as u64,
        "each filter is there whole or counted"
    );
}

/// A window's button that opens a dialog of another window, which lends its own.
#[derive(Clone, StatefulView)]
struct Shared {
    lends: bool,
    dialogs: Rc<RefCell<Option<FileDialogs>>>,
    /// What reached the application, in order.
    came: Rc<RefCell<Vec<&'static str>>>,
}

impl StatefulView for Shared {
    type State = Self;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self {
        if self.lends {
            let own = ctx.capability::<FileDialogCapability>();
            *self.dialogs.borrow_mut() = Some(own.expect("the system provides dialogs"));
        }
        self.clone()
    }
}

impl ViewState<Shared> for Shared {
    fn build(&self, _view: &Shared, _ctx: &dyn BuildContext) -> impl IntoView {
        let Self {
            lends,
            dialogs,
            came,
        } = self.clone();
        let opened = Rc::clone(&came);
        let open = RawButton::new(Text::new("Open")).on_pressed(move |_| {
            opened.borrow_mut().push("opened");
            let dialogs = dialogs
                .borrow()
                .clone()
                .expect("the other window lent them");
            dialogs.open(OpenRequest::files()).on_complete(drop);
        });
        Listener::new()
            .behavior(HitTestBehavior::Opaque)
            .on_pointer_down(move |_, _| {
                if lends {
                    came.borrow_mut().push("pressed");
                }
            })
            .child(Column::new((open,)))
    }
}

/// A dialog another window's press opens at a frame refuses the input this window was to start at the
/// same frame. An act of one instant is sent at each frame of that press, so one of them meets it.
#[test]
fn input_does_not_start_under_a_dialog_opened_at_the_same_frame() {
    let mut met = 0;
    for frames_after in 0..12 {
        let system = ScriptedFileDialogs::new();
        let _held = system.hold();
        let plugin = ScriptedSystem::new(ScriptedLauncher::new(), system.clone());
        let windows = Arc::new(CrossThreadMutex::new(Vec::new()));
        let mut agent = HeadlessDevAgent::attach(Windows(Arc::clone(&windows)));
        let mut host = HeadlessHost::with_plugin(HeadlessWindow::new(200, 200), &plugin)
            .with_dev_agent(&mut agent);
        let mut shared = Shared {
            lends: false,
            dialogs: Rc::default(),
            came: Rc::default(),
        };
        host.attach(&shared).expect("the root attaches");
        let _ = host.pump(Duration::from_millis(16));
        // The host's first window has its turn first, so the dialog is the second's.
        shared.lends = true;
        let second = host.open_window(HeadlessWindow::new(200, 200));
        host.attach_to(second, &shared).expect("the root attaches");
        host.serve_window(second, &mut agent);
        let _ = host.pump(Duration::from_millis(16));
        let mut windows = std::mem::take(&mut *windows.lock());
        windows.sort_by_key(AgentWindow::id);
        let leases: Vec<WindowLease> = (windows.iter())
            .map(|window| host.lease(window, ClientRole::Driver).expect("the seat"))
            .collect();

        let inject = |action: PointerAction| {
            let mouse = InputSource::Pointer {
                id: "mouse".to_owned(),
                device: PointerDevice::Mouse,
                actions: vec![action],
            };
            let params = InputParams::new(windows[1].id(), ActionSequence::new(vec![mouse]));
            (leases[1].call::<method::InputInject>(params)).expect("room")
        };
        let mut moved = inject(PointerAction::Move {
            to: LogicalPoint::new(100.0, 100.0),
            pressure: None,
            duration_ms: 0,
        });
        while moved.try_take().is_none() {
            let _ = host.pump(Duration::from_millis(16));
        }
        let _opens = (leases[0].call::<method::ElementTap>(tap("Open"))).expect("room");
        for _ in 0..frames_after {
            let _ = host.pump(Duration::from_millis(16));
        }
        let mut pressed = inject(PointerAction::Down {
            button: PointerButton::default(),
            pressure: None,
        });
        let mut answer = None;
        for _ in 0..30 {
            let _ = host.pump(Duration::from_millis(16));
            answer = answer.or_else(|| pressed.try_take());
        }
        let came = shared.came.borrow().clone();
        match answer.expect("answered") {
            Ok(_) => assert_eq!(came, ["pressed", "opened"], "{frames_after} frames on"),
            Err(refused) => {
                assert_under_a_dialog(&refused);
                assert_eq!(came, ["opened"], "{frames_after} frames on");
                met += 1;
            }
        }
        assert!(system.release_open(Ok(None)), "the person backs out");
    }
    assert!(met > 0, "the dialog opened");
}
