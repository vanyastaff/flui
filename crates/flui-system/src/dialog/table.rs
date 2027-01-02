//! The dialogs of one UI runtime's windows, one a window: what each asks, who shows it, and which
//! answer its caller hears (ADR-0344, ADR-0558).

use std::cell::{Cell, OnceCell, RefCell};
use std::num::NonZeroU32;
use std::rc::{Rc, Weak};
use std::sync::Arc;

use flui_foundation::IdMint;
use flui_foundation::panic::FirstPanic;
use flui_platform::capability::questions::{
    Asks, PendingQuestion, Question, QuestionChange, QuestionNumber, Questions, Reply,
    ReplyOutcome, ReplyRefused, SavedContents,
};
use flui_platform::capability::{
    Capability, CompletionSource, ProviderContext, Resolver, WindowCloseWatch, WindowRef,
};
use flui_platform::{Unsupported, UnsupportedReason, WindowId};
use rustc_hash::FxHashMap;
use sha2::{Digest, Sha256};

use super::question::Read;
use super::{Dialog, DialogError, DialogGuard, DialogHold, FileDialogCapability, MalformedRequest};
use crate::off_owner::OffOwner;

/// Ends a dialog's caller, once: with an error, or unanswered as one whose provider has gone.
type Refusal = Box<dyn FnOnce(Option<DialogError>)>;

/// Has the system show a dialog.
type Showing = Box<dyn FnOnce() -> DialogHold>;

/// Reads a client's reply as the caller's answer: what hands it over, and what the client hears.
type Reading = Box<dyn Fn(Reply) -> Result<Given, ReplyRefused>>;

/// A reply that was read: what hands it to the caller, and the contents of a save written nowhere.
type Given = (Box<dyn FnOnce()>, Option<Arc<[u8]>>);

/// Tells a client what came of its reply.
type Heard = Resolver<Result<ReplyOutcome, ReplyRefused>>;

/// The most bytes of a save digested on the owner thread, in under a millisecond.
#[cfg(not(target_arch = "wasm32"))]
const DIGESTED_BY_OWNER: usize = 256 * 1024;

/// One dialog a window asks: what ends it and how its caller hears.
pub(super) struct OpenDialog {
    window: WindowId,
    number: QuestionNumber,
    question: Question,
    /// Has the system show it; `None` once it was asked to.
    unshown: RefCell<Option<Showing>>,
    /// Whether the system shows one only from a person's gesture.
    needs_gesture: bool,
    /// What keeps the backend's dialog up; `None` until the backend returns.
    hold: Cell<Option<DialogHold>>,
    /// Whether only the person answers it from now on, as the backend's hold says.
    persons: RefCell<Rc<Cell<bool>>>,
    /// How many of a client's replies are on their way.
    replies: Cell<u32>,
    /// Ends the caller; taken by whichever end comes first.
    refuse: Cell<Option<Refusal>>,
    read: Reading,
    /// Ends the dialog when its window closes.
    watch: Cell<Option<WindowCloseWatch>>,
}

impl OpenDialog {
    fn is_shown(&self) -> bool {
        self.unshown.borrow().is_none()
    }

    /// Whether only the person answers it: the system cannot close its dialog, or they have.
    fn is_the_persons(&self) -> bool {
        self.persons.borrow().get()
    }

    fn pending_question(&self) -> PendingQuestion {
        PendingQuestion {
            number: self.number,
            question: self.question.clone(),
            shown: self.is_shown(),
            answerable: !self.is_the_persons(),
        }
    }
}

/// How a dialog ended, when the table ends it.
#[derive(Clone, Copy)]
pub(super) enum Ending {
    /// It was answered; the caller hears the answer.
    Answered,
    /// Nobody waits for the answer any more.
    Dismissed,
    /// The caller hears the error.
    Refused(DialogError),
    /// The backend panicked as it was asked: the caller hears that its provider has gone.
    Lost,
}

/// Has the backend show a dialog modal to a window, its answer for the resolver.
type Ask<T> = Box<dyn FnOnce(&WindowRef, Resolver<Result<T, DialogError>>) -> DialogHold>;

/// Judges what a backend answered.
type Check<T> = Box<dyn FnOnce(Result<T, DialogError>) -> Result<T, DialogError>>;

/// What one dialog asks and how each side answers it.
pub(super) struct Asking<T> {
    /// The question for a client, of a request that is well formed.
    pub(super) asked: Result<Question, MalformedRequest>,
    pub(super) needs_gesture: bool,
    /// Has the backend show it modal to the window.
    pub(super) ask: Ask<T>,
    /// Refuses a backend's answer the request cannot have.
    pub(super) check: Check<T>,
    /// A client's reply as the answer.
    pub(super) read: Box<dyn Fn(Reply) -> Read<T>>,
}

/// What the table reaches of its UI runtime.
struct Runtime {
    completions: CompletionSource,
    #[cfg_attr(
        target_arch = "wasm32",
        expect(dead_code, reason = "a page has no thread to run work on")
    )]
    off_owner: Rc<OffOwner>,
    /// Places for the digests of long saves, apart from those stalled work may hold for good: a
    /// digest waits on nothing, so its place comes back.
    #[cfg(not(target_arch = "wasm32"))]
    digests: OffOwner,
    questions: Rc<Questions>,
    itself: Weak<OpenDialogs>,
}

/// The dialogs a UI runtime's windows ask, one per window, so every handle
/// in one window (file dialogs and message boxes alike) shares the
/// one-dialog rule.
#[derive(Default)]
pub(super) struct OpenDialogs {
    table: RefCell<FxHashMap<WindowId, Rc<OpenDialog>>>,
    /// Numbers the questions, from 1.
    numbers: IdMint<NonZeroU32>,
    /// Set as the first handle is acquired, before anything is asked.
    runtime: OnceCell<Runtime>,
}

impl OpenDialogs {
    /// The table of the UI runtime acquiring in `ctx`, which its client reaches from now on.
    fn of(ctx: &ProviderContext<'_>) -> Rc<Self> {
        let table = ctx.runtime_local::<Self>();
        table.runtime.get_or_init(|| {
            let questions = ctx.runtime_local::<Questions>();
            let asks: Rc<dyn Asks> = Rc::clone(&table) as Rc<dyn Asks>;
            questions.kept_by(&asks);
            Runtime {
                completions: ctx.completions().clone(),
                off_owner: OffOwner::of(ctx),
                #[cfg(not(target_arch = "wasm32"))]
                digests: OffOwner::default(),
                questions,
                itself: Rc::downgrade(&table),
            }
        });
        table
    }

    fn current(&self, window: WindowId) -> Option<Rc<OpenDialog>> {
        self.table.borrow().get(&window).map(Rc::clone)
    }

    fn is_current(&self, open_dialog: &Rc<OpenDialog>) -> bool {
        (self.table.borrow().get(&open_dialog.window))
            .is_some_and(|entry| Rc::ptr_eq(entry, open_dialog))
    }

    /// The question `number` of `window`, while it is open.
    fn numbered(&self, window: WindowId, number: QuestionNumber) -> Option<Rc<OpenDialog>> {
        self.current(window)
            .filter(|open_dialog| open_dialog.number == number)
    }

    fn changed(&self, window: WindowId, change: QuestionChange) {
        if let Some(client) = self
            .runtime
            .get()
            .and_then(|runtime| runtime.questions.client())
        {
            client.changed(window, change);
        }
    }

    /// End `open_dialog` if it is still its window's dialog, as `ending` says.
    /// Returns whether it was.
    ///
    /// What it ends runs provider and caller code (the hold's drop, the
    /// refusal, the watch's drop), each after the table's borrow ends.
    pub(super) fn end(&self, open_dialog: &Rc<OpenDialog>, ending: Ending) -> bool {
        self.end_with(open_dialog, ending, || {})
    }

    /// As [`end`](Self::end), running `deliver` once the window is free and before the system's
    /// dialog is dismissed.
    fn end_with(
        &self,
        open_dialog: &Rc<OpenDialog>,
        ending: Ending,
        deliver: impl FnOnce(),
    ) -> bool {
        let current = {
            let mut table = self.table.borrow_mut();
            match table.get(&open_dialog.window) {
                Some(entry) if Rc::ptr_eq(entry, open_dialog) => table.remove(&open_dialog.window),
                _ => None,
            }
        };
        let Some(current) = current else {
            return false;
        };
        let refuse = current.refuse.take();
        let watch = current.watch.take();
        let hold = current.hold.take();
        // Its resolver is dropped here, never inside the completion that waits for it.
        let unshown = current.unshown.borrow_mut().take();
        deliver();
        match (ending, refuse) {
            (Ending::Refused(error), Some(refuse)) => refuse(Some(error)),
            (Ending::Lost, Some(refuse)) => refuse(None),
            // The answer reaches the caller through its own path, or nobody
            // waits for one.
            (Ending::Answered | Ending::Dismissed, refuse) => drop(refuse),
            (Ending::Refused(_) | Ending::Lost, None) => {}
        }
        self.changed(current.window, QuestionChange::Ended(current.number));
        drop(watch);
        drop(unshown);
        drop(hold);
        true
    }

    /// Has the system show `open_dialog`, if it was not asked to yet.
    fn put_to_system(&self, open_dialog: &Rc<OpenDialog>) {
        let unshown = open_dialog.unshown.borrow_mut().take();
        let Some(ask) = unshown else {
            return;
        };
        let hold = ask();
        if self.is_current(open_dialog) {
            *open_dialog.persons.borrow_mut() = hold.persons();
            open_dialog.hold.set(Some(hold));
        } else {
            // The dialog ended while the backend showed it.
            drop(hold);
        }
    }

    /// Ask `asking` in `window` when its request is well formed, the window is open and asks
    /// nothing else; answer the error at once otherwise. The system is asked at once unless a
    /// client answers the window's questions. The backend's answer reaches the caller through
    /// `check`, which refuses an answer the request cannot have.
    ///
    /// The window is marked busy until the dialog ends: the backend's answer
    /// settles (a backend that drops its resolver unanswered ends it too,
    /// and the caller's completion ends as `ProviderDropped`), a client's reply is taken, the
    /// backend panics while it shows the dialog, the caller drops its [`Dialog`], or
    /// the window closes.
    fn show<T: 'static>(
        self: &Rc<Self>,
        completions: &CompletionSource,
        window: &WindowRef,
        asking: Asking<T>,
    ) -> Dialog<Result<T, DialogError>> {
        let Asking {
            asked,
            needs_gesture,
            ask,
            check,
            read,
        } = asking;
        let (completion, answer) = completions.pending();
        let id = window.id();
        let question = match asked {
            Err(malformed) => Err(DialogError::InvalidRequest(malformed)),
            Ok(_) if window.lifetime().is_closed() => Err(DialogError::WindowClosed),
            Ok(_) if self.table.borrow().contains_key(&id) => Err(DialogError::Busy),
            Ok(question) => Ok(question),
        };
        let question = match question {
            Ok(question) => question,
            Err(error) => {
                // The owner retiring first leaves nothing waiting for the answer.
                let _ = answer.resolve(Err(error));
                return Dialog {
                    completion,
                    guard: DialogGuard::default(),
                };
            }
        };

        // The caller's resolver, taken by whichever end answers it.
        let answer = Rc::new(Cell::new(Some(answer)));
        let refused = Rc::clone(&answer);
        let replied = Rc::clone(&answer);
        let (backend_answered, backend_answer) = completions.pending();
        let modal_to = window.clone();
        let open_dialog = Rc::new(OpenDialog {
            window: id,
            number: self.next_number(),
            question,
            unshown: RefCell::new(Some(Box::new(move || ask(&modal_to, backend_answer)))),
            needs_gesture,
            hold: Cell::new(None),
            persons: RefCell::default(),
            replies: Cell::new(0),
            refuse: Cell::new(Some(Box::new(move |error| {
                let answer = refused.take();
                if let (Some(answer), Some(error)) = (answer, error) {
                    let _ = answer.resolve(Err(error));
                }
            }))),
            read: Box::new(move |reply| {
                let (value, unwritten) = read(reply)?;
                let caller = Rc::clone(&replied);
                let deliver = move || {
                    if let Some(caller) = caller.take() {
                        // A retired owner has nobody left to answer.
                        let _ = caller.resolve(Ok(value));
                    }
                };
                Ok((Box::new(deliver) as Box<dyn FnOnce()>, unwritten))
            }),
            watch: Cell::new(None),
        });
        self.table.borrow_mut().insert(id, Rc::clone(&open_dialog));
        let open = Rc::downgrade(self);
        let closing = Rc::downgrade(&open_dialog);
        open_dialog
            .watch
            .set(Some(window.lifetime().on_close(move || {
                if let (Some(open), Some(open_dialog)) = (open.upgrade(), closing.upgrade()) {
                    open.end(&open_dialog, Ending::Refused(DialogError::WindowClosed));
                }
            })));

        let open = Rc::downgrade(self);
        // Weak: the question holds the resolver this waits for until the system is asked.
        let answered = Rc::downgrade(&open_dialog);
        let mut check = Some(check);
        backend_answered.on_complete(move |outcome| {
            // Runs once. A dialog that ended first (dismissed, answered by a client, its window
            // closed, the runtime retiring) drops the answer: its caller has
            // heard already or waits no more.
            let ended_here = match (open.upgrade(), answered.upgrade()) {
                (Some(open), Some(answered)) => open.end(&answered, Ending::Answered),
                _ => false,
            };
            let caller = answer.take();
            if let (true, Ok(result), Some(caller), Some(check)) =
                (ended_here, outcome, caller, check.take())
            {
                let _ = caller.resolve(check(result));
            }
            // An abandoned outcome drops the caller's resolver unanswered, so
            // the caller's completion ends as the backend's did.
        });

        // Built before the backend runs: a backend that panics while it shows
        // the dialog leaves no handle, so the guard ends the dialog on the way
        // out and the window is not left busy.
        let guard = DialogGuard {
            open: Rc::downgrade(self),
            open_dialog: Rc::downgrade(&open_dialog),
        };
        // The question is told of before the system is asked, whose code may panic or end it.
        let client = (self.runtime.get()).and_then(|runtime| runtime.questions.client());
        let is_kept = (client.as_ref()).is_some_and(|client| client.answers(id));
        if let Some(client) = client {
            client.changed(id, QuestionChange::Asked(open_dialog.number));
        }
        if !is_kept {
            self.put_to_system(&open_dialog);
        }
        Dialog { completion, guard }
    }

    fn next_number(&self) -> QuestionNumber {
        let number = (self.numbers.next()).expect("BUG: a UI runtime asks fewer than 2^32 dialogs");
        QuestionNumber::new(number)
    }

    /// The question of `asked`, if a client may answer it.
    fn answerable(&self, asked: &Weak<OpenDialog>) -> Result<Rc<OpenDialog>, ReplyRefused> {
        let open_dialog = (asked.upgrade())
            .filter(|open_dialog| self.is_current(open_dialog))
            .ok_or(ReplyRefused::Ended)?;
        if open_dialog.is_the_persons() {
            return Err(ReplyRefused::TheSystems);
        }
        Ok(open_dialog)
    }

    /// Takes `reply` to `asked`, whose turn in the order of answers has come.
    fn take_reply(&self, asked: &Weak<OpenDialog>, reply: Reply, heard: Heard) {
        let taken = self.answerable(asked).and_then(|open_dialog| {
            let (deliver, unwritten) = (open_dialog.read)(reply)?;
            if self.end_with(&open_dialog, Ending::Answered, deliver) {
                Ok(unwritten)
            } else {
                Err(ReplyRefused::Ended)
            }
        });
        match taken {
            // A client that has gone hears nothing.
            Ok(None) => drop(heard.resolve(Ok(ReplyOutcome::default()))),
            Ok(Some(contents)) => self.tell_digest(contents, heard),
            Err(refused) => self.refuse_reply(asked, refused, heard),
        }
    }

    /// Tells the client that its reply to `asked` was not taken, which leaves the question to the
    /// system where no client answers it any more.
    fn refuse_reply(&self, asked: &Weak<OpenDialog>, refused: ReplyRefused, heard: Heard) {
        let mut first = FirstPanic::new();
        first.contain(|| {
            let _ = heard.resolve(Err(refused));
        });
        first.contain(|| self.leave_to_system(asked));
        first.resume();
    }

    /// Puts `asked` to the system if its client has gone and no reply of it is on its way.
    fn leave_to_system(&self, asked: &Weak<OpenDialog>) {
        let Some(open_dialog) = asked
            .upgrade()
            .filter(|open_dialog| self.is_current(open_dialog))
        else {
            return;
        };
        let client = (self.runtime.get()).and_then(|runtime| runtime.questions.client());
        if !client.is_some_and(|client| client.answers(open_dialog.window)) {
            Asks::show(self, open_dialog.window);
        }
    }

    /// Tells the client of a save that was taken and written nowhere what its `contents` were. Long
    /// ones are read off the owner thread while a place is free, on a target that has threads.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            clippy::unused_self,
            reason = "the threads that read a long one are its"
        )
    )]
    fn tell_digest(&self, contents: Arc<[u8]>, heard: Heard) {
        let digest = |contents: &[u8]| {
            Ok(ReplyOutcome::saving(SavedContents {
                bytes: contents.len() as u64,
                sha256: Sha256::digest(contents).into(),
            }))
        };
        #[cfg(not(target_arch = "wasm32"))]
        if contents.len() > DIGESTED_BY_OWNER
            && let Some(runtime) = self.runtime.get()
        {
            use flui_foundation::sync::CrossThreadMutex;

            let slot = Arc::new(CrossThreadMutex::new(Some(heard)));
            let (theirs, read) = (Arc::clone(&slot), Arc::clone(&contents));
            let spawned = runtime.digests.spawn("flui-system-digest", move || {
                let reply_outcome = digest(&read);
                let heard = theirs.lock().take();
                if let Some(heard) = heard {
                    let _ = heard.resolve(reply_outcome);
                }
            });
            // The save is taken already, so a digest too many at once, or a thread the system does not
            // give, is no reason to refuse it.
            let heard = if spawned.is_err() {
                slot.lock().take()
            } else {
                None
            };
            if let Some(heard) = heard {
                let _ = heard.resolve(digest(&contents));
            }
            return;
        }
        let _ = heard.resolve(digest(&contents));
    }

    /// The turn of `reply` in the order of answers has come: looks at what it names on this machine,
    /// and takes it once that was found.
    ///
    /// A look may wait on a stalled volume for good, so a question whose client went is not kept from
    /// the person for one: it is the system's while the look runs, and the first answer is the caller's.
    fn look_then_take(self: Rc<Self>, asked: Weak<OpenDialog>, reply: Reply, heard: Heard) {
        if let Some(open_dialog) = asked.upgrade() {
            open_dialog
                .replies
                .set(open_dialog.replies.get().saturating_sub(1));
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            use super::question::NamedItem;
            use crate::off_owner::NotRun;

            // What the question cannot have is refused by what it says alone: a look takes one of a
            // few places, and a stalled volume may hold it for good.
            let named = self.answerable(&asked).and_then(|open_dialog| {
                let named = NamedItem::of(&open_dialog.question, &reply);
                if named.is_some() {
                    drop((open_dialog.read)(reply.clone())?);
                }
                Ok(named)
            });
            let named = match named {
                Ok(named) => named,
                Err(refused) => return self.refuse_reply(&asked, refused, heard),
            };
            if let (Some(named), Some(runtime)) = (named, self.runtime.get()) {
                let (looked, found) = runtime.completions.pending();
                let table = Weak::clone(&runtime.itself);
                let mut waiting = Some((Weak::clone(&asked), reply, heard));
                looked.on_complete(move |outcome: Result<Result<(), ReplyRefused>, _>| {
                    let (Some((asked, reply, heard)), Some(table)) =
                        (waiting.take(), table.upgrade())
                    else {
                        return;
                    };
                    match outcome {
                        Ok(Ok(())) => table.take_reply(&asked, reply, heard),
                        Ok(Err(refused)) => table.refuse_reply(&asked, refused, heard),
                        // The look panicked: the client hears that nobody answered.
                        Err(_) => drop(heard),
                    }
                });
                runtime.off_owner.run(
                    "flui-system-reply",
                    found,
                    |reason| match reason {
                        NotRun::Busy | NotRun::NoThread(_) => Err(ReplyRefused::Busy),
                    },
                    move || named.look(),
                );
                return self.leave_to_system(&asked);
            }
        }
        #[cfg(target_arch = "wasm32")]
        if matches!(reply, Reply::Paths(_) | Reply::SaveTo { .. }) {
            return self.refuse_reply(&asked, ReplyRefused::NoPaths, heard);
        }
        self.take_reply(&asked, reply, heard);
    }
}

impl Asks for OpenDialogs {
    fn open_in(&self, window: WindowId) -> Option<PendingQuestion> {
        self.current(window)
            .map(|open_dialog| open_dialog.pending_question())
    }

    fn number_in(&self, window: WindowId) -> Option<QuestionNumber> {
        self.table
            .borrow()
            .get(&window)
            .map(|open_dialog| open_dialog.number)
    }

    fn answer(
        &self,
        window: WindowId,
        number: QuestionNumber,
        reply: Reply,
        heard: Resolver<Result<ReplyOutcome, ReplyRefused>>,
    ) {
        let (Some(runtime), Some(open_dialog)) =
            (self.runtime.get(), self.numbered(window, number))
        else {
            let _ = heard.resolve(Err(ReplyRefused::Ended));
            return;
        };
        open_dialog
            .replies
            .set(open_dialog.replies.get().saturating_add(1));
        // Through a resolver, as a backend's answer: the owner settles both in the order they
        // arrived, so an answer of the system that is on its way stands.
        let (arrived, sent) = runtime.completions.pending::<Reply>();
        let table = Weak::clone(&runtime.itself);
        // Weak: a reply on its way keeps no caller waiting.
        let mut waiting = Some((Rc::downgrade(&open_dialog), heard));
        arrived.on_complete(move |outcome| {
            if let (Ok(reply), Some((asked, heard)), Some(table)) =
                (outcome, waiting.take(), table.upgrade())
            {
                table.look_then_take(asked, reply, heard);
            }
        });
        // A retired owner has nobody left to answer.
        let _ = sent.resolve(reply);
    }

    fn show(&self, window: WindowId) {
        let Some(open_dialog) = self.current(window) else {
            return;
        };
        // A reply on its way is the client's answer: it is taken, or the question comes back here.
        if open_dialog.is_shown() || open_dialog.replies.get() > 0 {
            return;
        }
        if open_dialog.needs_gesture {
            let gone = Unsupported::of::<FileDialogCapability>(UnsupportedReason::Unavailable);
            self.end(
                &open_dialog,
                Ending::Refused(DialogError::Unsupported(gone)),
            );
            return;
        }
        let mut first = FirstPanic::new();
        first.contain(|| self.put_to_system(&open_dialog));
        if first.is_held() {
            first.contain(|| self.end(&open_dialog, Ending::Lost));
        }
        first.resume();
    }
}

/// The window a dialog handle is bound to, and where its dialogs are kept:
/// what every dialog handle of the crate is made of.
#[derive(Clone)]
pub(super) struct DialogScope {
    pub(super) completions: CompletionSource,
    pub(super) window: WindowRef,
    open: Rc<OpenDialogs>,
}

impl DialogScope {
    /// The scope of the acquisition `ctx`, refused for a widget in no window
    /// as `C`: a dialog is modal to one.
    pub(super) fn try_new<C: Capability>(ctx: &ProviderContext<'_>) -> Result<Self, Unsupported> {
        let window = ctx
            .window()
            .ok_or(Unsupported::of::<C>(UnsupportedReason::NoWindow))?;
        Ok(Self {
            completions: ctx.completions().clone(),
            window,
            open: OpenDialogs::of(ctx),
        })
    }

    pub(super) fn show<T: 'static>(&self, asking: Asking<T>) -> Dialog<Result<T, DialogError>> {
        self.open.show(&self.completions, &self.window, asking)
    }
}
