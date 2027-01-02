//! What a window asks a person, read and answered by its driver (ADR-0558).
//!
//! The question lives with the capability that asks it, which the runtime reaches through
//! [`Questions`], a slot of its locals. This module keeps no copy of it: [`AgentDialogs`] is the
//! runtime's side of the slot, and says who answers from the window's leases, the one record of
//! what a client holds. It notes each change until the owner's next turn or frame tells it
//! ([`UiRuntime::tell_dialogs`]), since a dialog is asked from the application's code, which may
//! run in the middle of an agent's own act.
//!
//! While a question is open the window takes no act but those that answer it or let go of what is
//! held ([`Serve::UNDER_A_DIALOG`]). An act held for its target and input that has not started are
//! answered so as the question opens; input under way plays on, so what it pressed comes up.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::Arc;

use flui_foundation::panic::FirstPanic;
use flui_platform::WindowId;
use flui_platform::capability::questions::{
    self as asked, Asks, Client, PendingQuestion, QuestionChange, QuestionNumber, Questions, Reply,
    ReplyOutcome, ReplyRefused,
};
use flui_protocol::dialog::{
    Answerer, AnswererParams, ButtonOffered, DialogAnswer, DialogAnswerParams,
    DialogAnswerPathParams, DialogAnswered, DialogButton, DialogEvent, DialogFilter, DialogId,
    DialogReading, FileGiven, MAX_ANSWER_BYTES, MAX_QUESTION_TEXT, MessageLevel, MessageQuestion,
    OpenDialog, OpenQuestion, Question, SaveQuestion, SavedContents,
};
use flui_protocol::events::Event;
use flui_protocol::method;
use flui_protocol::session::{Empty, WindowParams};

use super::UiRuntime;
use super::agent::{AgentError, send_reply, window_of};
use super::agent_lease::{Leases, hold};
use super::agent_serve::{Answer, Serve, ServeContext};
use crate::presentation::PresentationState;

/// The runtime's side of [`Questions`]: which windows a development client drives, and the changes
/// not told yet. Made with the runtime's first agent window. Owner thread only.
#[derive(Default)]
pub(super) struct AgentDialogs {
    windows: RefCell<Vec<(WindowId, Weak<RefCell<Leases>>)>>,
    changes: RefCell<Vec<(WindowId, QuestionChange)>>,
}

impl AgentDialogs {
    /// `leases` are those of `window`, which an agent is handed.
    pub(super) fn serve(&self, window: WindowId, leases: &Rc<RefCell<Leases>>) {
        let mut windows = self.windows.borrow_mut();
        windows.retain(|(served, leases)| *served != window && leases.strong_count() > 0);
        windows.push((window, Rc::downgrade(leases)));
    }

    fn leases_of(&self, window: WindowId) -> Option<Rc<RefCell<Leases>>> {
        let windows = self.windows.borrow();
        let (_, leases) = windows.iter().find(|(served, _)| *served == window)?;
        leases.upgrade()
    }
}

impl Client for AgentDialogs {
    fn answers(&self, window: WindowId) -> bool {
        self.leases_of(window)
            .is_some_and(|leases| leases.borrow().answers_dialogs())
    }

    fn changed(&self, window: WindowId, change: QuestionChange) {
        if self.leases_of(window).is_some() {
            self.changes.borrow_mut().push((window, change));
        }
    }
}

fn id(number: QuestionNumber) -> DialogId {
    DialogId::new(number.get())
}

fn number(dialog: DialogId) -> QuestionNumber {
    QuestionNumber::new(dialog.get())
}

impl UiRuntime {
    /// Who keeps this runtime's questions; `None` while no window acquired a dialog.
    fn asks(&self) -> Option<Rc<dyn Asks>> {
        self.owner_jobs
            .locals()
            .get_or_default::<Questions>()
            .asks()
    }

    fn asked_in(&self, state: &PresentationState) -> Option<PendingQuestion> {
        self.asks()?.open_in(state.window_id())
    }

    /// The dialog open over `state`'s window, which takes no other act while it is.
    pub(super) fn dialog_over(&self, state: &PresentationState) -> Option<DialogId> {
        self.asks()?.number_in(state.window_id()).map(id)
    }

    /// The runtime's side of the slot, installed the first time it is asked for.
    pub(super) fn serve_dialogs(&self, state: &PresentationState, leases: &Rc<RefCell<Leases>>) {
        let dialogs = self.agent_dialogs.get_or_init(|| {
            let dialogs = Rc::new(AgentDialogs::default());
            let client: Rc<dyn Client> = Rc::clone(&dialogs) as Rc<dyn Client>;
            self.owner_jobs
                .locals()
                .get_or_default::<Questions>()
                .answered_by(&client);
            dialogs
        });
        dialogs.serve(state.window_id(), leases);
    }

    /// Tells each change of a window's dialog since the last call to the window's subscribers and
    /// waits, and answers what waited to act in a window that asks something now.
    pub(super) fn tell_dialogs(&self) {
        let Some(dialogs) = self.agent_dialogs.get() else {
            return;
        };
        let changes = std::mem::take(&mut *dialogs.changes.borrow_mut());
        let mut first = FirstPanic::new();
        for (window, change) in changes {
            let Some(state) = (self.presentations.iter()).find(|state| state.window_id() == window)
            else {
                continue;
            };
            let at = window_of(state.id());
            // A reader's waker runs as the event is sent.
            first.contain(|| {
                state.emit_agent_event(match change {
                    QuestionChange::Ended(ended) => {
                        Event::WindowDialogClosed(DialogEvent::new(at, id(ended)))
                    }
                    QuestionChange::Asked(asked) => {
                        Event::WindowDialogOpened(DialogEvent::new(at, id(asked)))
                    }
                    _ => return,
                });
            });
            if matches!(change, QuestionChange::Asked(_))
                && let Some(dialog) = self.dialog_over(state)
            {
                first.absorb(Self::refuse_waiting_acts(state, dialog));
            }
        }
        first.resume();
    }

    /// Answers every act held in `state`'s window and all input there that has not started: the
    /// window asks a person something. Every one is taken off the window before the first answer.
    fn refuse_waiting_acts(state: &PresentationState, dialog: DialogId) -> FirstPanic {
        let held = state.agent_acts.borrow_mut().abandon();
        let mut first = super::deliver_each(held, |act| act.under_a_dialog(dialog));
        first.absorb(Self::refuse_unstarted_input(state, dialog));
        first
    }

    /// Answers the input queued in `state`'s window that has not begun: `dialog` is open over it.
    pub(super) fn refuse_unstarted_input(
        state: &PresentationState,
        dialog: DialogId,
    ) -> FirstPanic {
        let queued = state.agent_input.borrow_mut().take_unstarted();
        super::deliver_each(queued, |reply| {
            send_reply(&reply, None, Err(AgentError::UnderADialog { dialog }));
        })
    }

    /// Has the system show the question of `state`'s window that waited for a client, if one does.
    pub(super) fn hand_dialog_to_system(&self, state: &PresentationState) {
        if let Some(asks) = self.asks() {
            asks.show(state.window_id());
        }
    }
}

/// What a client hears of a reply that was not taken.
fn refusal(refused: ReplyRefused, dialog: DialogId) -> AgentError {
    match refused {
        ReplyRefused::Ended => AgentError::DialogEnded { dialog },
        ReplyRefused::TheSystems => AgentError::NotSupported {
            capability: <method::DialogAnswer as method::Method>::NAME,
            reason: "only a person answers this dialog now: the system cannot close it, or they have \
                     chosen",
        },
        ReplyRefused::NoPaths => AgentError::NotSupported {
            capability: <method::DialogAnswerPath as method::Method>::NAME,
            reason: "an application on this platform is given no paths",
        },
        ReplyRefused::Busy => AgentError::DialogBusy,
        refused => AgentError::WrongAnswer(refused.to_string()),
    }
}

fn answered(reply_outcome: ReplyOutcome) -> DialogAnswered {
    DialogAnswered::new(reply_outcome.saved.map(|saved| {
        use std::fmt::Write as _;

        let mut digest = String::with_capacity(64);
        for byte in saved.sha256 {
            write!(digest, "{byte:02x}").expect("BUG: a String takes every write");
        }
        SavedContents::new(saved.bytes, digest)
    }))
}

/// Sends `reply` to dialog `dialog` of `ctx`'s window; the call is answered once it was taken or
/// refused, at a later turn of the owner.
fn answer(
    ctx: &ServeContext<'_, DialogAnswered>,
    dialog: DialogId,
    reply: Reply,
) -> Answer<DialogAnswered> {
    let Some(asks) = ctx.runtime.asks() else {
        return Answer::Now(Err(AgentError::DialogEnded { dialog }));
    };
    let (heard, hears) = ctx.runtime.owner_jobs.completions().pending();
    let caller = ctx.park();
    heard.on_complete(
        move |outcome: Result<Result<ReplyOutcome, ReplyRefused>, _>| {
            let answer = match outcome {
                Ok(Ok(reply_outcome)) => Ok(answered(reply_outcome)),
                Ok(Err(refused)) => Err(refusal(refused, dialog)),
                // Whoever looked at the reply panicked.
                Err(_) => Err(AgentError::Panicked),
            };
            send_reply(&caller, None, answer);
        },
    );
    let asked = number(dialog);
    asks.answer(ctx.state.window_id(), asked, reply, hears);
    Answer::Later
}

fn file(given: FileGiven) -> asked::FileGiven {
    asked::FileGiven {
        name: given.name,
        contents: Arc::from(given.contents.into_vec()),
    }
}

fn index(filter: Option<u32>) -> Option<usize> {
    filter.map(|filter| usize::try_from(filter).unwrap_or(usize::MAX))
}

impl Serve for method::DialogAnswer {
    type Hold = hold::Nothing;

    const UNDER_A_DIALOG: bool = true;

    fn serve(
        ctx: &mut ServeContext<'_, DialogAnswered>,
        params: DialogAnswerParams,
    ) -> Answer<DialogAnswered> {
        // On the wire the bound holds as the answer is read; one given in this process is typed already.
        if params.answer.contents_bytes() > MAX_ANSWER_BYTES {
            return Answer::Now(Err(AgentError::InvalidArgument {
                reason: "the files of one answer hold at most 512 KiB together; a larger one is \
                         given by its path (dialog.answer_path)",
            }));
        }
        let reply = match params.answer {
            DialogAnswer::Cancelled => Reply::Cancelled,
            DialogAnswer::Button(DialogButton::Ok) => Reply::Button(asked::MessageButton::Ok),
            DialogAnswer::Button(DialogButton::Cancel) => {
                Reply::Button(asked::MessageButton::Cancel)
            }
            DialogAnswer::Button(DialogButton::Yes) => Reply::Button(asked::MessageButton::Yes),
            DialogAnswer::Button(DialogButton::No) => Reply::Button(asked::MessageButton::No),
            DialogAnswer::Files(files) => Reply::Files(files.into_iter().map(file).collect()),
            DialogAnswer::Folder(folder) => Reply::Folder {
                name: folder.name,
                files: folder.files.into_iter().map(file).collect(),
            },
            DialogAnswer::SaveAs(save) => Reply::SaveAs {
                name: save.name,
                filter: index(save.filter),
            },
            _ => {
                return Answer::Now(Err(AgentError::InvalidArgument {
                    reason: "this app's windows do not know that kind of answer",
                }));
            }
        };
        answer(ctx, params.dialog, reply)
    }
}

impl Serve for method::DialogAnswerPath {
    type Hold = hold::Nothing;

    const UNDER_A_DIALOG: bool = true;

    fn serve(
        ctx: &mut ServeContext<'_, DialogAnswered>,
        params: DialogAnswerPathParams,
    ) -> Answer<DialogAnswered> {
        let asked = (ctx.runtime.asked_in(ctx.state))
            .filter(|pending_question| id(pending_question.number) == params.dialog)
            .map(|pending_question| pending_question.question);
        let paths = params.paths.into_iter().map(PathBuf::from);
        let reply = match asked {
            Some(asked::Question::Save(_)) => {
                let mut paths = paths;
                let (Some(path), None) = (paths.next(), paths.next()) else {
                    return Answer::Now(Err(AgentError::InvalidArgument {
                        reason: "a save takes one path",
                    }));
                };
                Reply::SaveTo {
                    path,
                    filter: index(params.filter),
                }
            }
            Some(_) if params.filter.is_some() => {
                return Answer::Now(Err(AgentError::InvalidArgument {
                    reason: "only a save's answer selects a filter",
                }));
            }
            Some(_) => Reply::Paths(paths.collect()),
            None => {
                return Answer::Now(Err(AgentError::DialogEnded {
                    dialog: params.dialog,
                }));
            }
        };
        answer(ctx, params.dialog, reply)
    }
}

impl Serve for method::DialogSetAnswerer {
    type Hold = hold::Dialog;

    /// The hold is written before the system is asked, which runs its provider.
    fn serve(
        ctx: &mut ServeContext<'_, Empty, hold::Dialog>,
        params: AnswererParams,
    ) -> Answer<Empty> {
        let by_client = params.answerer == Answerer::Client;
        if let Err(ended) = ctx.held.answer_dialogs(by_client) {
            return Answer::Now(Err(ended));
        }
        if !by_client {
            ctx.runtime.hand_dialog_to_system(ctx.state);
        }
        Answer::Now(Ok(Empty::default()))
    }
}

impl Serve for method::WindowDialog {
    type Hold = hold::Nothing;

    fn serve(ctx: &mut ServeContext<'_, DialogReading>, _: WindowParams) -> Answer<DialogReading> {
        let by_client = UiRuntime::with_leases(ctx.state, |leases| leases.answers_dialogs());
        let answerer = if by_client.unwrap_or(false) {
            Answerer::Client
        } else {
            Answerer::System
        };
        let open = ctx.runtime.asked_in(ctx.state).map(read);
        Answer::Now(Ok(DialogReading::new(answerer, open)))
    }
}

/// What a filter weighs in a reading beside its text.
const FILTER_COST: usize = 64;

/// The text one reading carries: what fits is taken in the order asked for, the rest is counted.
struct Text {
    left: usize,
    omitted: u64,
}

impl Text {
    fn take(&mut self, mut text: String) -> String {
        let kept = text.floor_char_boundary(self.left);
        self.omitted += (text.len() - kept) as u64;
        self.left -= kept;
        text.truncate(kept);
        text
    }

    fn take_some(&mut self, text: Option<String>) -> Option<String> {
        text.map(|text| self.take(text))
    }

    /// The filters that fit whole, from the first, so that each keeps its place.
    fn filters(&mut self, filters: Vec<asked::FilterOffered>) -> Vec<DialogFilter> {
        let mut kept = Vec::new();
        let mut full = false;
        for filter in filters {
            let bytes = [&filter.extensions, &filter.file_names, &filter.mime_types]
                .into_iter()
                .flatten()
                .fold(filter.name.len(), |sum, text| sum + text.len());
            // Empty names count too: no list of them is endless.
            let texts = filter.extensions.len() + filter.file_names.len() + filter.mime_types.len();
            let costs = bytes + FILTER_COST + texts;
            full |= costs > self.left;
            if full {
                self.omitted += bytes as u64;
                continue;
            }
            self.left -= costs;
            kept.push(
                DialogFilter::new(filter.name)
                    .takes(filter.extensions, filter.file_names, filter.mime_types)
                    .all_files(filter.all_files),
            );
        }
        kept
    }
}

fn read(pending_question: PendingQuestion) -> OpenDialog {
    let mut text = Text {
        left: MAX_QUESTION_TEXT,
        omitted: 0,
    };
    let folder = |folder: Option<PathBuf>| folder.map(|at| at.to_string_lossy().into_owned());
    let question = match pending_question.question {
        asked::Question::Open(open) => {
            let max_entries = open.max_entries as u64;
            Question::Open(
                OpenQuestion::new(open.max_bytes, max_entries)
                    .title(text.take_some(open.title))
                    .directory(text.take_some(folder(open.directory)))
                    .accept_label(text.take_some(open.accept_label))
                    .takes(open.folders, open.multiple)
                    .filters(text.filters(open.filters)),
            )
        }
        asked::Question::Save(save) => Question::Save(
            SaveQuestion::new(save.contents_len.map(|bytes| bytes as u64))
                .title(text.take_some(save.title))
                .directory(text.take_some(folder(save.directory)))
                .suggested_name(text.take_some(save.suggested_name))
                .accept_label(text.take_some(save.accept_label))
                .filters(text.filters(save.filters)),
        ),
        asked::Question::Message(message) => {
            let level = match message.level {
                asked::MessageSeverity::Error => MessageLevel::Error,
                asked::MessageSeverity::Warning => MessageLevel::Warning,
                _ => MessageLevel::Info,
            };
            // The buttons first: an answer names one.
            let buttons = (message.buttons.into_iter())
                .map(|(which, label)| ButtonOffered::new(button(which), text.take_some(label)))
                .collect();
            let title = text.take_some(message.title);
            let said = text.take(message.message);
            Question::Message(
                MessageQuestion::new(level, said, buttons, button(message.default))
                    .title(title)
                    .detail(text.take_some(message.detail)),
            )
        }
        _ => Question::Unknown,
    };
    OpenDialog::new(id(pending_question.number), question)
        .shown(pending_question.shown)
        .answerable(pending_question.answerable)
        .text_omitted(text.omitted)
}

fn button(button: asked::MessageButton) -> DialogButton {
    match button {
        asked::MessageButton::Cancel => DialogButton::Cancel,
        asked::MessageButton::Yes => DialogButton::Yes,
        asked::MessageButton::No => DialogButton::No,
        _ => DialogButton::Ok,
    }
}
