//! A window's dialog as a question a development client answers in the system's place (ADR-0558):
//! who is asked, whose answer the caller hears, and what a client that goes leaves.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::panic::catch;
use flui_platform::capability::questions::{
    Asks, Client, FileGiven, MessageButton, PendingQuestion, Question, QuestionChange,
    QuestionNumber, Questions, Reply, ReplyOutcome, ReplyRefused,
};
use flui_platform::capability::{
    AbandonedReason, CapabilityRegistrar, CompletionSource, Plugin, ProviderContext, Resolver,
    WindowRef,
};
use flui_platform::{PlatformWindow, WindowId};
use flui_sdk::view::CloseReason;
use flui_system::dialog::{
    Dialog, DialogError, DialogHold, FileDialogBackend, FileDialogCapability, FileDialogs,
    FileFilter, MessageAnswer, MessageBoxCapability, MessageBoxRequest, MessageBoxes,
    MessageButtons, OpenRequest, OpenResult, PickedFile, PickedForm, Picks, SaveRequest,
    SaveResult,
};
use flui_system::testing::{ScriptedFileDialogs, ScriptedMessageBoxes};
use flui_testing::host::{HeadlessHost, HeadlessWindow};

use crate::{acquire, acquire_in, outcome_slot, turn};

type Slot<T> = Rc<RefCell<Option<T>>>;

fn land<T: 'static>(dialog: Dialog<T>) -> Slot<Result<T, AbandonedReason>> {
    let slot = outcome_slot();
    let into = Rc::clone(&slot);
    dialog.on_complete(move |outcome| *into.borrow_mut() = Some(outcome));
    slot
}

/// A client that answers every window's questions while `takes` is set, and hears of each.
#[derive(Default)]
struct Agent {
    takes: Cell<bool>,
    heard: RefCell<Vec<(WindowId, QuestionChange)>>,
}

impl Client for Agent {
    fn answers(&self, _: WindowId) -> bool {
        self.takes.get()
    }

    fn changed(&self, window: WindowId, change: QuestionChange) {
        self.heard.borrow_mut().push((window, change));
    }
}

/// What a client reaches of the runtime, caught as a handle is acquired.
#[derive(Clone, Default)]
struct Reached(Rc<RefCell<Option<Parts>>>);

/// The slot of the questions, and what resolves a reply.
type Parts = (Rc<Questions>, CompletionSource);

/// `backend`'s dialogs, and a scripted message box, in a runtime whose client `reached` finds.
struct Answered<B> {
    backend: B,
    boxes: ScriptedMessageBoxes,
    reached: Reached,
}

impl<B: FileDialogBackend + Clone> Plugin for Answered<B> {
    fn register(&self, registrar: &mut CapabilityRegistrar) {
        let (backend, reached) = (self.backend.clone(), self.reached.clone());
        registrar.provide::<FileDialogCapability>(move |ctx: &ProviderContext<'_>| {
            *reached.0.borrow_mut() = Some((ctx.runtime_local(), ctx.completions().clone()));
            FileDialogs::try_new(backend.clone(), ctx)
        });
        let boxes = self.boxes.clone();
        registrar.provide::<MessageBoxCapability>(move |ctx: &ProviderContext<'_>| {
            MessageBoxes::try_new(boxes.clone(), ctx)
        });
    }
}

/// A window whose questions `agent` answers.
struct Desk {
    host: HeadlessHost,
    files: FileDialogs,
    agent: Rc<Agent>,
    reached: Reached,
    /// The window whose question the client reads and answers.
    window: WindowId,
}

impl Desk {
    fn over<B: FileDialogBackend + Clone>(backend: B) -> Self {
        let reached = Reached::default();
        let (host, files) = acquire::<FileDialogCapability>(&Answered {
            backend,
            boxes: ScriptedMessageBoxes::on(&flui_platform::capability::scripted::Scenario::new()),
            reached: reached.clone(),
        });
        let agent = Rc::new(Agent::default());
        agent.takes.set(true);
        let window = host.window().id();
        let desk = Self {
            host,
            files: files.expect("the plugin provides dialogs"),
            agent,
            reached,
            window,
        };
        let client: Rc<dyn Client> = Rc::clone(&desk.agent) as Rc<dyn Client>;
        desk.questions().answered_by(&client);
        // The slot keeps no client alive; the desk's own clone does.
        drop(client);
        desk
    }

    fn questions(&self) -> Rc<Questions> {
        let reached = self.reached.0.borrow();
        Rc::clone(&reached.as_ref().expect("a handle was acquired").0)
    }

    fn asks(&self) -> Rc<dyn Asks> {
        self.questions()
            .asks()
            .expect("the dialogs keep their questions")
    }

    fn pending_question(&self) -> Option<PendingQuestion> {
        self.asks().open_in(self.window)
    }

    fn number(&self) -> QuestionNumber {
        self.pending_question().expect("a question is open").number
    }

    /// Sends `reply` without giving the owner a turn.
    fn send(
        &self,
        number: QuestionNumber,
        reply: Reply,
    ) -> Slot<Result<ReplyOutcome, ReplyRefused>> {
        let completions = {
            let reached = self.reached.0.borrow();
            reached.as_ref().expect("a handle was acquired").1.clone()
        };
        let (heard, hears) = completions.pending();
        let slot = outcome_slot();
        let into = Rc::clone(&slot);
        heard.on_complete(move |outcome| *into.borrow_mut() = outcome.ok());
        (self.asks()).answer(self.window, number, reply, hears);
        slot
    }

    /// Sends `reply` to the open question, and what the client hears of it.
    fn reply(&mut self, reply: Reply) -> Result<ReplyOutcome, ReplyRefused> {
        let heard = self.send(self.number(), reply);
        // A named path is looked at on another thread.
        let answer = self.turn_until("the reply is heard", || heard.borrow_mut().take());
        // What the caller is given settles at the next turn.
        turn(&mut self.host);
        answer
    }

    /// Turns the owner until `answer` has one, for what another thread gives.
    fn turn_until<T>(&mut self, what: &str, mut answer: impl FnMut() -> Option<T>) -> T {
        flui_testing::eventually(what, std::time::Duration::from_secs(10), || {
            turn(&mut self.host);
            answer()
        })
    }
}

fn given(name: &str, contents: &[u8]) -> FileGiven {
    FileGiven {
        name: name.to_owned(),
        contents: Arc::from(contents),
    }
}

fn png() -> OpenRequest {
    OpenRequest::files()
        .title("Choose a picture")
        .filter(FileFilter::new("Pictures").extension("png"))
}

fn picked(outcome: &Slot<Result<OpenResult, AbandonedReason>>) -> Picks {
    match outcome.borrow().clone() {
        Some(Ok(Ok(Some(picks)))) => picks,
        other => panic!("files were picked: {other:?}"),
    }
}

/// The system is not asked, the client reads the whole question, and the caller hears its answer.
#[test]
fn a_client_answers_a_question_the_system_is_not_asked() {
    let system = ScriptedFileDialogs::new();
    let mut desk = Desk::over(system.clone());
    let outcome = land(desk.files.open(png()));
    let pending_question = desk.pending_question().expect("the window asks");
    assert!(
        !pending_question.shown && pending_question.answerable,
        "{pending_question:?}"
    );
    let Question::Open(question) = &pending_question.question else {
        panic!("an open question: {pending_question:?}");
    };
    assert_eq!(question.title.as_deref(), Some("Choose a picture"));
    assert_eq!(question.filters[0].extensions, ["png"]);

    let heard = desk.reply(Reply::Files(vec![given("a.png", b"bytes")]));
    assert_eq!(heard, Ok(ReplyOutcome::default()));
    assert_eq!(picked(&outcome).first().contents(), Some(&b"bytes"[..]));
    assert_eq!(system.requests(), [], "the system was not asked");
    let window = desk.host.window().id();
    assert_eq!(desk.pending_question(), None);
    assert_eq!(
        *desk.agent.heard.borrow(),
        [
            (window, QuestionChange::Asked(pending_question.number)),
            (window, QuestionChange::Ended(pending_question.number))
        ]
    );
}

/// A reply the question cannot have is told to the client, and the question stays for a right one.
#[test]
fn a_reply_the_question_cannot_have_leaves_it_open() {
    let bytes = OpenRequest::files().max_bytes(4);
    let open = |request: OpenRequest, reply: Reply| {
        let mut desk = Desk::over(ScriptedFileDialogs::new());
        let outcome = land(desk.files.open(request));
        let number = desk.number();
        let heard = desk.reply(reply);
        assert!(
            matches!(heard, Err(ReplyRefused::CannotHave(_))),
            "{heard:?}"
        );
        assert_eq!(desk.number(), number, "the question stays");
        assert!(outcome.borrow().is_none(), "the caller hears nothing");
        assert_eq!(desk.reply(Reply::Cancelled), Ok(ReplyOutcome::default()));
        assert_eq!(*outcome.borrow(), Some(Ok(Ok(None))));
    };
    open(png(), Reply::Files(vec![given("a.txt", b"")]));
    open(png(), Reply::Files(vec![]));
    open(
        png(),
        Reply::Files(vec![given("a.png", b""), given("b.png", b"")]),
    );
    open(png(), Reply::Files(vec![given("../a.png", b"")]));
    open(png(), Reply::Button(MessageButton::Ok));
    open(png(), Reply::Paths(vec![PathBuf::from("a.png")]));
    open(png(), Reply::Paths(vec![std::env::temp_dir()]));
    open(bytes, Reply::Files(vec![given("a", b"12345")]));
    let climbs = Reply::Folder {
        name: "pictures".to_owned(),
        files: vec![given("../a.png", b"")],
    };
    open(OpenRequest::folders(), climbs);
}

/// A reply the question cannot have whatever is at its paths is refused for that, with no look at the
/// disk: none of these paths is there, and no refusal says so.
#[test]
fn a_reply_the_question_cannot_have_is_refused_without_a_look() {
    let gone = |name: &str| std::env::temp_dir().join("flui-not-there").join(name);
    let refused = |heard: Result<ReplyOutcome, ReplyRefused>, why: &str| {
        let Err(ReplyRefused::CannotHave(said)) = &heard else {
            panic!("{heard:?}");
        };
        assert!(said.contains(why), "{said}");
    };
    let mut desk = Desk::over(ScriptedFileDialogs::new());
    let _open = land(desk.files.open(png()));
    let two = Reply::Paths(vec![gone("a.png"), gone("b.png")]);
    refused(desk.reply(two), "takes one");
    refused(
        desk.reply(Reply::Paths(vec![PathBuf::from("a.png")])),
        "is not an absolute path",
    );
    let mut desk = Desk::over(ScriptedFileDialogs::new());
    let _save = land(desk.files.save(SaveRequest::new()));
    let filter = Some(3);
    let path = gone("a.png");
    refused(
        desk.reply(Reply::SaveTo { path, filter }),
        "offers 0 filters",
    );
}

#[test]
fn a_folder_is_handed_over_with_its_files() {
    let mut desk = Desk::over(ScriptedFileDialogs::new());
    let outcome = land(desk.files.open(OpenRequest::folders()));
    let heard = desk.reply(Reply::Folder {
        name: "pictures".to_owned(),
        files: vec![given("holiday/a.png", b"a")],
    });
    assert_eq!(heard, Ok(ReplyOutcome::default()));
    let picks = picked(&outcome);
    assert!(
        matches!(picks.first().form(), PickedForm::Folder { name: "pictures", files } if files.len() == 1)
    );
}

/// A path is looked at before the application is given it.
#[test]
fn a_path_answers_with_a_file_that_is_there() {
    let folder = tempfile::tempdir().expect("a folder");
    let there = folder.path().join("a.png");
    std::fs::write(&there, b"bytes").expect("written");
    let mut desk = Desk::over(ScriptedFileDialogs::new());
    let outcome = land(desk.files.open(png()));
    let missing = desk.reply(Reply::Paths(vec![folder.path().join("b.png")]));
    assert!(
        matches!(missing, Err(ReplyRefused::CannotHave(_))),
        "{missing:?}"
    );
    assert_eq!(
        desk.reply(Reply::Paths(vec![there.clone()])),
        Ok(ReplyOutcome::default())
    );
    assert_eq!(picked(&outcome).first().path(), Some(there.as_path()));
}

/// A save that carries its contents is taken under a name and nothing is written; to a path the
/// contents are written as for any dialog. One that carries none takes a path alone.
#[test]
fn a_save_is_taken_under_a_name_or_written_to_a_path() {
    let folder = tempfile::tempdir().expect("a folder");
    let as_name = || Reply::SaveAs {
        name: "notes.txt".to_owned(),
        filter: None,
    };
    let mut desk = Desk::over(ScriptedFileDialogs::new());
    let outcome = land(desk.files.save(SaveRequest::new().contents(*b"words")));
    let heard = desk.reply(as_name()).expect("taken");
    let saved = heard
        .saved
        .expect("nothing is written, so the client is told");
    assert_eq!(
        (saved.bytes, saved.sha256[..4].to_vec()),
        (5, vec![0xdb, 0xa3, 0x6b, 0xff])
    );
    let saved = outcome.borrow_mut().take();
    let Some(Ok(Ok(Some(location)))) = saved else {
        panic!("the save is answered: {saved:?}");
    };
    assert_eq!(location.file().file_name(), Some("notes.txt".as_ref()));

    let to = folder.path().join("notes.txt");
    let outcome = land(desk.files.save(SaveRequest::new().contents(*b"words")));
    let to_path = Reply::SaveTo {
        path: to.clone(),
        filter: None,
    };
    assert_eq!(desk.reply(to_path), Ok(ReplyOutcome::default()));
    desk.turn_until("the save answers", || {
        outcome.borrow().is_some().then_some(())
    });
    assert!(matches!(*outcome.borrow(), Some(Ok(Ok(Some(_))))));
    assert_eq!(std::fs::read(&to).expect("written"), b"words");

    let outcome = land(desk.files.save(SaveRequest::new()));
    let refused = desk.reply(as_name());
    assert!(
        matches!(refused, Err(ReplyRefused::CannotHave(_))),
        "{refused:?}"
    );
    assert!(outcome.borrow().is_none());
}

#[test]
fn a_message_is_answered_by_one_of_its_buttons() {
    let mut desk = Desk::over(ScriptedFileDialogs::new());
    let opened = desk.host.open_window(HeadlessWindow::new(10, 10));
    let boxes = acquire_in::<MessageBoxCapability>(&mut desk.host, opened).expect("provided");
    let ask = |buttons| land(boxes.show(MessageBoxRequest::new("Save changes?").buttons(buttons)));

    let outcome = ask(MessageButtons::YesNo);
    desk.window = desk.agent.heard.borrow()[0].0;
    for refused in [Reply::Cancelled, Reply::Button(MessageButton::Ok)] {
        let heard = desk.reply(refused);
        assert!(
            matches!(heard, Err(ReplyRefused::CannotHave(_))),
            "{heard:?}"
        );
    }
    assert_eq!(
        desk.reply(Reply::Button(MessageButton::No)),
        Ok(ReplyOutcome::default())
    );
    assert_eq!(*outcome.borrow(), Some(Ok(Ok(MessageAnswer::No))));

    let outcome = ask(MessageButtons::YesNoCancel);
    assert_eq!(desk.reply(Reply::Cancelled), Ok(ReplyOutcome::default()));
    assert_eq!(*outcome.borrow(), Some(Ok(Ok(MessageAnswer::Cancel))));
}

/// The client takes the dialog on screen down by answering it.
#[test]
fn a_question_the_system_shows_is_answered_and_taken_down() {
    let system = ScriptedFileDialogs::new();
    let _held = system.hold();
    let mut desk = Desk::over(system.clone());
    desk.agent.takes.set(false);
    let outcome = land(desk.files.open(png()));
    assert!(
        desk.pending_question()
            .is_some_and(|pending_question| pending_question.shown && pending_question.answerable)
    );
    assert_eq!(system.requests().len(), 1);
    assert_eq!(
        desk.reply(Reply::Files(vec![given("a.png", b"")])),
        Ok(ReplyOutcome::default())
    );
    assert_eq!(picked(&outcome).len(), 1);
    assert_eq!(system.dismissed(), 1);
}

/// The person's answer was on its way as the client replied: the caller hears the first of the two.
#[test]
fn the_first_answer_of_two_is_the_callers() {
    let place =
        |name: &str| PickedFile::try_new(std::env::temp_dir().join(name)).expect("absolute");
    for person_first in [true, false] {
        let system = ScriptedFileDialogs::new();
        let _held = system.hold();
        let mut desk = Desk::over(system.clone());
        desk.agent.takes.set(false);
        let outcome = land(desk.files.open(png()));
        let number = desk.number();
        let persons = Picks::try_new(vec![place("persons.png")]);
        let clients = Reply::Files(vec![given("clients.png", b"")]);
        let heard = if person_first {
            assert!(system.release_open(Ok(persons)));
            desk.send(number, clients)
        } else {
            let heard = desk.send(number, clients);
            assert!(system.release_open(Ok(persons)));
            heard
        };
        for _ in 0..3 {
            turn(&mut desk.host);
        }
        let expected = if person_first {
            ("persons.png", Some(Err(ReplyRefused::Ended)))
        } else {
            ("clients.png", Some(Ok(ReplyOutcome::default())))
        };
        assert_eq!(
            picked(&outcome).first().file_name(),
            Some(expected.0.as_ref())
        );
        assert_eq!(*heard.borrow(), expected.1);
    }
}

/// A client that goes leaves its question to the person, who is asked once however often it is shown.
#[test]
fn a_question_is_put_to_the_system_once() {
    let system = ScriptedFileDialogs::new();
    let mut desk = Desk::over(system.clone());
    let outcome = land(desk.files.open(png()));
    turn(&mut desk.host);
    assert_eq!(system.requests(), []);
    let _held = system.hold();
    let window = desk.host.window().id();
    desk.asks().show(window);
    desk.asks().show(window);
    assert_eq!(system.requests().len(), 1);
    assert!(system.release_open(Ok(None)));
    turn(&mut desk.host);
    turn(&mut desk.host);
    assert_eq!(*outcome.borrow(), Some(Ok(Ok(None))));
}

#[test]
fn a_window_that_closes_ends_a_question_held_back() {
    let system = ScriptedFileDialogs::new();
    let mut desk = Desk::over(system.clone());
    let window = desk.host.open_window(HeadlessWindow::new(10, 10));
    let files = acquire_in::<FileDialogCapability>(&mut desk.host, window).expect("provided");
    let outcome = land(files.open(png()));
    let asked = match desk.agent.heard.borrow().as_slice() {
        [(asked, QuestionChange::Asked(_))] => *asked,
        heard => panic!("one question was asked: {heard:?}"),
    };
    assert!(desk.asks().open_in(asked).is_some());
    assert!(desk.host.request_close(window, CloseReason::User));
    turn(&mut desk.host);
    assert_eq!(*outcome.borrow(), Some(Ok(Err(DialogError::WindowClosed))));
    assert_eq!(desk.asks().open_in(asked), None);
    desk.asks().show(asked);
    assert_eq!(system.requests(), []);
}

/// A caller that lets its dialog go ends the question, and a reply on its way finds it ended.
#[test]
fn a_reply_to_a_question_its_caller_dropped_is_refused() {
    let mut desk = Desk::over(ScriptedFileDialogs::new());
    let dialog = desk.files.open(png());
    let heard = desk.send(desk.number(), Reply::Cancelled);
    drop(dialog);
    turn(&mut desk.host);
    turn(&mut desk.host);
    assert_eq!(*heard.borrow(), Some(Err(ReplyRefused::Ended)));
}

/// Dialogs of a system that cannot close them, or shows them only from a gesture, or fails to.
#[derive(Clone, Default)]
struct Peculiar {
    needs_gesture: bool,
    panics: bool,
    /// The person has chosen while this is set.
    chosen: Option<Rc<Cell<bool>>>,
    kept: Rc<RefCell<Vec<Resolver<OpenResult>>>>,
}

impl FileDialogBackend for Peculiar {
    fn open(&self, _: &WindowRef, _: OpenRequest, answer: Resolver<OpenResult>) -> DialogHold {
        self.kept.borrow_mut().push(answer);
        assert!(!self.panics, "the backend");
        match &self.chosen {
            Some(chosen) => DialogHold::new(()).answered_once(Rc::clone(chosen)),
            None => DialogHold::standing(()),
        }
    }

    fn save(&self, _: &WindowRef, _: SaveRequest, answer: Resolver<SaveResult>) -> DialogHold {
        drop(answer);
        DialogHold::new(())
    }

    fn needs_gesture(&self) -> bool {
        self.needs_gesture
    }
}

/// A dialog that would stay over the window is the person's alone.
#[test]
fn a_question_whose_dialog_stands_is_the_persons() {
    let backend = Peculiar::default();
    let mut desk = Desk::over(backend.clone());
    desk.agent.takes.set(false);
    let outcome = land(desk.files.open(png()));
    assert!(
        desk.pending_question()
            .is_some_and(|pending_question| pending_question.shown && !pending_question.answerable)
    );
    assert_eq!(desk.reply(Reply::Cancelled), Err(ReplyRefused::TheSystems));
    assert!(outcome.borrow().is_none());
    let answer = backend
        .kept
        .borrow_mut()
        .pop()
        .expect("the system was asked");
    answer.resolve(Ok(None)).expect("the owner lives");
    turn(&mut desk.host);
    turn(&mut desk.host);
    assert_eq!(*outcome.borrow(), Some(Ok(Ok(None))));
}

/// A question handed over without the gesture its system needs ends unavailable, and is not shown.
#[test]
fn a_question_that_needs_a_gesture_ends_as_its_client_goes() {
    let backend = Peculiar {
        needs_gesture: true,
        ..Peculiar::default()
    };
    let mut desk = Desk::over(backend.clone());
    let outcome = land(desk.files.open(png()));
    desk.asks().show(desk.host.window().id());
    turn(&mut desk.host);
    assert!(backend.kept.borrow().is_empty(), "the system was not asked");
    let heard = outcome.borrow_mut().take();
    assert!(
        matches!(heard, Some(Ok(Err(DialogError::Unsupported(_))))),
        "{heard:?}"
    );
}

/// The backend panics as it is handed the question: the panic is the client's to contain, the
/// window is free, and the caller hears that its provider has gone.
#[test]
fn a_backend_that_panics_as_a_question_is_handed_over_ends_it() {
    let backend = Peculiar {
        panics: true,
        ..Peculiar::default()
    };
    let mut desk = Desk::over(backend);
    let outcome = land(desk.files.open(png()));
    let (asks, window) = (desk.asks(), desk.host.window().id());
    assert!(catch(|| asks.show(window)).is_err());
    assert_eq!(desk.pending_question(), None);
    turn(&mut desk.host);
    assert_eq!(
        *outcome.borrow(),
        Some(Err(AbandonedReason::ProviderDropped))
    );
}

/// What a dialog's answer opens is the window's next question.
#[test]
fn a_dialog_opened_as_another_is_answered_is_the_next_question() {
    let mut desk = Desk::over(ScriptedFileDialogs::new());
    let first = desk.files.open(png());
    let (files, next) = (desk.files.clone(), Rc::new(RefCell::new(None)));
    let into = Rc::clone(&next);
    first.on_complete(move |_| *into.borrow_mut() = Some(files.save(SaveRequest::new())));
    let number = desk.number();
    assert_eq!(desk.reply(Reply::Cancelled), Ok(ReplyOutcome::default()));
    let pending_question = desk.pending_question().expect("the window asks again");
    assert!(matches!(pending_question.question, Question::Save(_)));
    assert_ne!(pending_question.number, number);
}

/// A client that answers and goes has answered: neither the system nor the application hears that
/// it went.
#[test]
fn a_reply_on_its_way_outlives_its_client() {
    for needs_gesture in [false, true] {
        let backend = Peculiar {
            needs_gesture,
            ..Peculiar::default()
        };
        let mut desk = Desk::over(backend.clone());
        let outcome = land(desk.files.open(png()));
        let heard = desk.send(desk.number(), Reply::Files(vec![given("a.png", b"")]));
        desk.agent.takes.set(false);
        desk.asks().show(desk.window);
        for _ in 0..3 {
            turn(&mut desk.host);
        }
        assert_eq!(*heard.borrow(), Some(Ok(ReplyOutcome::default())));
        assert_eq!(picked(&outcome).len(), 1);
        assert!(backend.kept.borrow().is_empty(), "the system was not asked");
    }
}

/// A reply that is refused after its client went leaves the question to the person.
#[test]
fn a_question_whose_last_reply_is_refused_is_the_systems() {
    let system = ScriptedFileDialogs::new();
    let _held = system.hold();
    let mut desk = Desk::over(system.clone());
    let _outcome = land(desk.files.open(png()));
    let number = desk.number();
    let replies = [
        desk.send(number, Reply::Files(vec![])),
        desk.send(number, Reply::Paths(vec![PathBuf::from("a.png")])),
    ];
    desk.agent.takes.set(false);
    desk.asks().show(desk.window);
    assert_eq!(system.requests(), []);
    desk.turn_until("both replies are heard", || {
        replies
            .iter()
            .all(|heard| heard.borrow().is_some())
            .then_some(())
    });
    for heard in &replies {
        let heard = heard.borrow();
        assert!(
            matches!(*heard, Some(Err(ReplyRefused::CannotHave(_)))),
            "{heard:?}"
        );
    }
    assert_eq!(system.requests().len(), 1);
}

/// A look at a path may never end, on a volume that stalled: the question of a client that went is the
/// person's while it runs, and a path found all the same answers it.
#[test]
fn a_question_does_not_wait_for_a_look_whose_client_went() {
    let folder = tempfile::tempdir().expect("a folder");
    let there = folder.path().join("a.png");
    std::fs::write(&there, "").expect("a file");
    let system = ScriptedFileDialogs::new();
    let _held = system.hold();
    let mut desk = Desk::over(system.clone());
    let outcome = land(desk.files.open(png()));
    let heard = desk.send(desk.number(), Reply::Paths(vec![there]));
    desk.agent.takes.set(false);
    desk.asks().show(desk.window);
    assert_eq!(system.requests(), [], "its turn has not come");
    turn(&mut desk.host);
    assert_eq!(system.requests().len(), 1, "the look has only begun");
    desk.turn_until("the reply is heard", || {
        heard.borrow().is_some().then_some(())
    });
    assert_eq!(*heard.borrow(), Some(Ok(ReplyOutcome::default())));
    assert_eq!(picked(&outcome).len(), 1);
}

/// The person has chosen and the system does what they chose: no client's answer comes between.
#[test]
fn a_question_the_person_answered_is_not_answered_again() {
    let chosen = Rc::new(Cell::new(false));
    let backend = Peculiar {
        chosen: Some(Rc::clone(&chosen)),
        ..Peculiar::default()
    };
    let mut desk = Desk::over(backend);
    desk.agent.takes.set(false);
    let _outcome = land(desk.files.open(png()));
    assert!(
        desk.pending_question()
            .is_some_and(|pending_question| pending_question.answerable)
    );
    chosen.set(true);
    assert!(
        desk.pending_question()
            .is_some_and(|pending_question| !pending_question.answerable)
    );
    assert_eq!(desk.reply(Reply::Cancelled), Err(ReplyRefused::TheSystems));
}

/// The client hears of a question before the system is asked, so its end never comes alone.
#[test]
fn a_backend_that_panics_as_it_is_asked_ends_a_question_the_client_heard_of() {
    let backend = Peculiar {
        panics: true,
        ..Peculiar::default()
    };
    let desk = Desk::over(backend);
    desk.agent.takes.set(false);
    assert!(catch(|| drop(desk.files.open(png()))).is_err());
    let heard = desk.agent.heard.borrow();
    assert!(
        matches!(
            heard.as_slice(),
            [(_, QuestionChange::Asked(asked)), (_, QuestionChange::Ended(ended))] if asked == ended
        ),
        "{heard:?}"
    );
}

/// A long save is told by its digest too, which is made on a thread of its own.
#[test]
fn a_long_save_is_told_by_its_digest() {
    let mut desk = Desk::over(ScriptedFileDialogs::new());
    let long = vec![0_u8; 1 << 20];
    let _outcome = land(desk.files.save(SaveRequest::new().contents(long)));
    let name = "a.bin".to_owned();
    let heard = desk.reply(Reply::SaveAs { name, filter: None });
    let saved = heard.expect("taken").saved.expect("told");
    // Of 1 MiB of zeros.
    assert_eq!(
        (saved.bytes, saved.sha256[..4].to_vec()),
        (1 << 20, vec![0x30, 0xe1, 0x49, 0x55])
    );
}
