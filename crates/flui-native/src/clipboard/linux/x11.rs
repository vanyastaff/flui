//! The X11 host's clipboard and primary selection: the `CLIPBOARD` and
//! `PRIMARY` selections, on a connection and a thread of its own.
//!
//! An X11 selection is owned by a window, and its owner answers every
//! client that asks for it, whenever it asks: the owner has to be reading
//! its connection all the time it holds the selection, and a reader waits
//! for the owner's answer across several events. The clipboard therefore
//! keeps a connection of its own with an unmapped window on it, read by a
//! thread of its own, as the display source keeps its own for RandR. The
//! loop's connection and its windows never see a selection event, and an
//! owner that answers slowly never holds up a frame.
//!
//! The thread is [`selection::Selections`]: what it owns, the transfers it
//! writes and the read it waits for. The handle here sends it commands and
//! rings its bell; a read answers its resolver from the thread, as Wayland's
//! pipe reads do.
//!
//! The application's primary selection is a closure the owner thread alone
//! may call (ADR-0152), so the handle keeps it on that thread and the
//! thread holds only the offer's number. When another client asks for its
//! text, the thread tells the owner through a [`command::Notice`], which
//! rings the loop; the loop's turn calls [`LoopClipboard::deliver`], which
//! asks the closure with nothing held and sends the text back.

#![forbid(unsafe_code)]

mod command;
mod connection;
mod selection;

use std::cell::RefCell;
use std::os::fd::OwnedFd;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

use flui_platform::{
    ClipboardAsk, ClipboardFormat, ClipboardPayloadRead, ClipboardRead, ClipboardWrite,
    ClipboardWritten, Concealment, ExpiryClearing, capability::Resolver,
};
use rustix::event::{EventfdFlags, eventfd};

use self::command::{Command, Generation, Name, Notice, Owed, OwedClear, Reader};
use self::selection::Selections;
use crate::clipboard::linux::offered::{SelectionText, answer_with, ask, drop_retired};
use crate::error::PlatformError;
use crate::host;
use crate::host::{ExpiredClear, ExpiredEntry};
use crate::owner::linux::x11::LoopClipboard;

/// The X11 clipboard: a handle on the thread that owns and reads the
/// `CLIPBOARD` and `PRIMARY` selections.
pub(crate) struct X11Clipboard {
    commands: Sender<Command>,
    bell: Arc<OwnedFd>,
    notice: Arc<Notice>,
    /// The application's primary selection, on the owner thread.
    offer: RefCell<Offer>,
    thread: Option<JoinHandle<()>>,
}

/// The application's primary selection, as the owner thread holds it.
#[derive(Default)]
struct Offer {
    /// The offer that is the application's selection, and its closure.
    current: Option<(Generation, SelectionText)>,
    /// The last offer made.
    made: Generation,
    /// The closures of offers another client took the selection from,
    /// dropped at the next turn with nothing held.
    retired: Vec<SelectionText>,
}

impl std::fmt::Debug for X11Clipboard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("X11Clipboard").finish_non_exhaustive()
    }
}

impl X11Clipboard {
    /// Connect to the X server `DISPLAY` names, make the selection window
    /// and start the thread that reads the connection. `wake` rings the
    /// owner's loop when another client asks for the application's primary
    /// selection or takes it; the calling thread is the owner, which alone
    /// offers the primary selection and answers for it.
    ///
    /// # Errors
    /// [`PlatformError::Init`] when no X server answers, the window or its
    /// atoms cannot be made, or the thread cannot start.
    pub(crate) fn start(wake: Box<dyn Fn() + Send + Sync>) -> Result<Self, PlatformError> {
        Self::start_on(None, wake)
    }

    /// [`Self::start`] on the X server `display` names, `DISPLAY`'s when
    /// `None`.
    fn start_on(
        display: Option<&str>,
        wake: Box<dyn Fn() + Send + Sync>,
    ) -> Result<Self, PlatformError> {
        let init = |message: String| PlatformError::Init { message };
        let (connection, screen) = connection::connect(display)
            .map_err(|error| init(format!("the clipboard cannot reach the X server: {error}")))?;
        let notice = Arc::new(Notice::new(wake));
        let selections = Selections::try_new(connection, screen, Arc::clone(&notice))
            .map_err(|error| init(format!("the clipboard cannot make its window: {error}")))?;
        let bell = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)
            .map_err(|error| init(format!("cannot create the clipboard's bell: {error}")))?;
        let bell = Arc::new(bell);
        let (commands, received) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("flui-x11-clipboard".into())
            .spawn({
                let bell = Arc::clone(&bell);
                move || selection::run(selections, received, &bell)
            })
            .map_err(|error| init(format!("cannot start the clipboard's thread: {error}")))?;
        Ok(Self {
            commands,
            bell,
            notice,
            offer: RefCell::default(),
            thread: Some(thread),
        })
    }

    /// Send `command` and wake the thread for it. A thread that has ended
    /// takes no command: a read or write is answered
    /// [`ClipboardError::Gone`](flui_platform::ClipboardError::Gone).
    fn send(&self, command: Command) {
        match self.commands.send(command) {
            Ok(()) => ring(&self.bell),
            // The command drops here, and its read or write answers `Gone`.
            Err(mpsc::SendError(command)) => drop(command),
        }
    }

    /// The application's closure, while its offer is the primary selection.
    fn current(&self) -> Option<SelectionText> {
        match &self.offer.borrow().current {
            Some((made, text)) if self.notice.holds(*made) => Some(Rc::clone(text)),
            _ => None,
        }
    }
}

/// The loop's turn answers for the primary selection.
impl LoopClipboard for X11Clipboard {
    /// The owner's turn: drop the closures of offers another client took
    /// the selection from, then answer the thread's request for the current
    /// offer's text, asking the closure with nothing held.
    fn deliver(&self) {
        let retired = {
            let mut offer = self.offer.borrow_mut();
            if offer
                .current
                .as_ref()
                .is_some_and(|(made, _)| !self.notice.holds(*made))
                && let Some((_, text)) = offer.current.take()
            {
                offer.retired.push(text);
            }
            std::mem::take(&mut offer.retired)
        };
        drop_retired(retired);
        let Some(asked) = self.notice.take_asked() else {
            return;
        };
        let text = match &self.offer.borrow().current {
            Some((made, text)) if *made == asked => Some(Rc::clone(text)),
            _ => None,
        };
        // The requests waiting are answered whatever the closure does: a
        // closure that panics answers them with nothing as it unwinds.
        let unanswered = Unanswered {
            clipboard: self,
            offer: asked,
        };
        let text = text.and_then(ask);
        unanswered.answer(text);
    }
}

/// The thread's request for an offer's text, which is answered with nothing
/// unless [`answer`](Self::answer) answers it.
struct Unanswered<'a> {
    clipboard: &'a X11Clipboard,
    offer: Generation,
}

impl Unanswered<'_> {
    fn answer(self, text: Option<String>) {
        let this = std::mem::ManuallyDrop::new(self);
        this.clipboard.send(Command::Answer(this.offer, text));
    }
}

impl Drop for Unanswered<'_> {
    fn drop(&mut self) {
        self.clipboard.send(Command::Answer(self.offer, None));
    }
}

/// Wake the thread: add one to its bell.
fn ring(bell: &OwnedFd) {
    // A full counter is already readable, which is all a ring is for.
    let _ = rustix::io::write(bell, &1_u64.to_ne_bytes());
}

impl host::NativeClipboard for X11Clipboard {
    fn read_text(&self, answer: Resolver<ClipboardRead>) {
        self.send(Command::Read(
            Name::Clipboard,
            Reader::Text(Owed::new(answer)),
        ));
    }

    /// The thread reads text alone: an ask that lists no text format is
    /// answered `Ok(None)` without a word to the selection's owner.
    fn read(&self, ask: ClipboardAsk, answer: Resolver<ClipboardPayloadRead>) {
        if !ask.formats().contains(&ClipboardFormat::Text) {
            // A retired owner has nobody left to answer.
            let _ = answer.resolve(Ok(None));
            return;
        }
        self.send(Command::Read(
            Name::Clipboard,
            Reader::Payload(Owed::new(answer), ask.limits()),
        ));
    }

    /// Answered once the clipboard thread owns the selection with the write,
    /// or another client took it first; [`Gone`] once the thread has ended.
    ///
    /// [`Gone`]: flui_platform::ClipboardError::Gone
    fn write(&self, write: ClipboardWrite, answer: Resolver<ClipboardWritten>) {
        self.send(Command::Write(write, Owed::new(answer)));
    }

    /// A concealed write is offered with KDE's password-manager hint, which
    /// only a clipboard manager that reads it honours.
    fn concealment(&self) -> Concealment {
        Concealment::HintOnly
    }

    /// The selection is given up at the time the window took it, which the
    /// server ignores once another client took it later; logind says when
    /// the session locks.
    fn expiry_clearing(&self) -> ExpiryClearing {
        ExpiryClearing::AtTimeAndLock
    }

    /// Answered from the clipboard thread once the write asked before it
    /// owned or failed; [`ExpiredClear::Failed`] with
    /// [`Gone`](flui_platform::ClipboardError::Gone) once the thread ended.
    fn clear_expired(&self, entry: ExpiredEntry, answer: Resolver<ExpiredClear>) {
        self.send(Command::ClearExpired(entry, OwedClear::new(answer)));
    }

    /// The selection ends with the clipboard's connection, which closes as
    /// the loop drops the clipboard: no client can read the entry after the
    /// process, unless a clipboard manager copied it while it was offered.
    fn clear_expired_before_exit(&self, _within: Duration) -> ExpiredClear {
        ExpiredClear::NotHeld
    }
}

impl host::NativePrimarySelection for X11Clipboard {
    fn offer(&self, text: SelectionText) {
        let (made, replaced) = {
            let mut offer = self.offer.borrow_mut();
            offer.made = offer.made.next();
            let made = offer.made;
            (made, offer.current.replace((made, text)))
        };
        self.send(Command::Offer(made));
        // The closure replaced is dropped with nothing held.
        drop(replaced);
    }

    fn withdraw(&self) {
        let withdrawn = self.offer.borrow_mut().current.take();
        if let Some((made, text)) = withdrawn {
            self.send(Command::Withdraw(made));
            drop(text);
        }
    }

    fn owns(&self) -> bool {
        self.current().is_some()
    }

    fn read_text(&self, answer: Resolver<ClipboardRead>) {
        match self.current() {
            // Asked with nothing held: the closure may call back in.
            Some(text) => answer_with(text, answer),
            None => self.send(Command::Read(
                Name::Primary,
                Reader::Text(Owed::new(answer)),
            )),
        }
    }
}

impl Drop for X11Clipboard {
    /// Stops the thread and waits for it: its connection closes, and with it
    /// the selections the application owned. The application's closures
    /// drop after, in one contained sequence (ADR-0281).
    fn drop(&mut self) {
        self.send(Command::Stop);
        if let Some(thread) = self.thread.take()
            && let Err(payload) = thread.join()
        {
            // The thread contains its own panics; one that escaped anyway
            // is discarded under containment (ADR-0281).
            tracing::error!("the X11 clipboard's thread panicked");
            flui_foundation::panic::discard_payload(payload);
        }
        let held = {
            let offer = self.offer.get_mut();
            let current = offer.current.take().map(|(_, text)| text);
            current
                .into_iter()
                .chain(std::mem::take(&mut offer.retired))
                .collect::<Vec<SelectionText>>()
        };
        drop_retired(held);
    }
}

#[cfg(test)]
mod tests;
