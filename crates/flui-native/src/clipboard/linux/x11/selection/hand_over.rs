//! The clipboard's text outlives its application: as the thread ends it
//! goes to the session's clipboard manager, where one runs.
//!
//! A selection ends with the window that owns it, so a copy would be gone
//! with the application it was made in. A clipboard manager owns the
//! `CLIPBOARD_MANAGER` selection; asked to convert it to `SAVE_TARGETS` it
//! reads the clipboard from this window, as any requestor does (GNOME's and
//! Cinnamon's ask for every target in one `MULTIPLE`), and answers once it
//! holds the text itself. A write still waiting for its timestamp is the
//! newest copy, made as the application ends: it takes the clipboard first.
//! A concealed text, an expiring one included, is never handed over, since
//! the manager would keep what the application wants forgotten.
//!
//! The thread goes on answering every client meanwhile, but only the
//! manager still gets a text that takes a transfer: any other one's would be
//! cut as the connection closes.

use std::time::Duration;

use flui_foundation::panic::FirstPanic;
use web_time::Instant;
use x11rb::NONE;
use x11rb::errors::ReplyOrIdError;
use x11rb::protocol::xproto::{self, AtomEnum, ConnectionExt as _, PropMode};
use x11rb::wrapper::ConnectionExt as _;

use super::super::connection::{ReplyOutcome, reply_within};
use super::close::CLOSE_TIMEOUT;
use super::own::{Content, SelectionOwnership};
use super::request::MAX_CONVERSIONS;
use super::{Phase, Selections};

/// How long the clipboard manager may do nothing: a manager that hangs holds
/// up the application's exit no longer than this, and one across a slow link
/// still has the few round trips each step of its reading needs. Each target
/// and each chunk of text it reads gives it as long again.
const MANAGER_SILENCE: Duration = Duration::from_secs(1);

/// How long the manager gets in all, however steadily it reads. The answers
/// owed to other clients have their own time after it ([`CLOSE_TIMEOUT`]).
const HAND_OVER_TIMEOUT: Duration = Duration::from_secs(5);

/// The text on its way to the clipboard manager.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct HandOver {
    /// The manager's window.
    pub(super) manager: xproto::Window,
    /// Whether the manager answered `SAVE_TARGETS`: it holds the text, or
    /// will not take it.
    answered: bool,
    /// When the manager, if it does nothing, has had its time.
    until: Instant,
    /// When it has however it reads.
    last: Instant,
}

impl HandOver {
    /// The text goes to `manager` from `now` on.
    fn starting(manager: xproto::Window, now: Instant) -> Self {
        Self {
            manager,
            answered: false,
            until: now + MANAGER_SILENCE,
            last: now + HAND_OVER_TIMEOUT,
        }
    }

    /// The manager took a step of its reading at `now`.
    fn read_at(self, now: Instant) -> Self {
        Self {
            until: (now + MANAGER_SILENCE).min(self.last),
            ..self
        }
    }
}

impl Selections {
    /// The loop ended: hand the clipboard's text to the clipboard manager,
    /// if there is a text to keep and a manager to keep it. A connection
    /// that fails here fails the close that follows, which reports it. The
    /// last write is answered once it owns the clipboard, which runs the
    /// application's code: a panic of it costs the text nothing, and goes on
    /// once the text is handed over.
    pub(super) fn hand_over(&mut self) {
        let Ok(Some(manager)) = self.manager_of_text() else {
            return;
        };
        self.phase = Phase::HandingOver(HandOver::starting(manager, Instant::now()));
        self.end_waits_after_hand_over();
        self.refuse_asks(|_| true);
        let mut failure = FirstPanic::new();
        failure.contain(|| {
            let _ = self.handle_until(Self::hand_over_ends, |thread| {
                thread.clipboard.pending.is_none()
            });
        });
        failure.contain(|| {
            let _ = self.save_with_manager();
        });
        failure.resume();
    }

    /// Ask the clipboard manager to save the text the window owns, and answer
    /// it until it has.
    fn save_with_manager(&mut self) -> Result<(), ReplyOrIdError> {
        // Another client's copy is newer, the last write failed, or the server
        // never gave it its time.
        let Some(ownership) = &self.clipboard.ownership else {
            return Ok(());
        };
        if self.clipboard.pending.is_some() {
            return Ok(());
        }
        let targets = self.saved_targets();
        self.connection.change_property32(
            PropMode::REPLACE,
            self.window,
            self.atoms.save_targets,
            AtomEnum::ATOM,
            &targets,
        )?;
        // At the time of the copy, which the manager takes the clipboard at:
        // the server refuses it the clipboard if another client's copy is
        // newer.
        self.connection.convert_selection(
            self.window,
            self.atoms.clipboard_manager,
            self.atoms.save_targets,
            self.atoms.save_targets,
            ownership.time,
        )?;
        self.handle_until(
            Self::hand_over_ends,
            |thread| matches!(thread.phase, Phase::HandingOver(hand_over) if hand_over.answered),
        )?;
        Ok(())
    }

    /// The targets the clipboard manager is asked to save: the text's first,
    /// `TEXT` among them, then the types beside it, no more than the one
    /// `MULTIPLE` it reads them all with may name.
    pub(super) fn saved_targets(&self) -> Vec<xproto::Atom> {
        let mut targets = match &self.clipboard.ownership {
            Some(SelectionOwnership {
                content: Content::Text(encodings),
                ..
            }) => encodings.targets(&self.atoms),
            _ => self.atoms.forms.to_vec(),
        };
        targets.insert(self.atoms.forms.len(), self.atoms.text);
        targets.truncate(MAX_CONVERSIONS as usize);
        targets
    }

    /// The window of the clipboard manager that is to keep the clipboard's
    /// text; `None` when there is no text to keep, no manager runs, or the
    /// server does not say within [`CLOSE_TIMEOUT`]. The question is a step
    /// of its own, asked whatever the last step found of the server.
    fn manager_of_text(&self) -> Result<Option<xproto::Window>, ReplyOrIdError> {
        let clipboard = &self.clipboard;
        let newest = clipboard.pending.as_ref().or(clipboard
            .ownership
            .as_ref()
            .map(|ownership| &ownership.content));
        if !matches!(newest, Some(Content::Text(text)) if !text.concealed) {
            return Ok(None);
        }
        let stream = self.connection.stream();
        stream.end_by(Instant::now() + CLOSE_TIMEOUT);
        stream.begin_step();
        let owner = self
            .connection
            .get_selection_owner(self.atoms.clipboard_manager)?;
        Ok(match reply_within(&self.connection, owner)? {
            ReplyOutcome::Reply(reply) => Some(reply.owner).filter(|owner| *owner != NONE),
            ReplyOutcome::Late | ReplyOutcome::Stopping => None,
        })
    }

    /// The clipboard manager answered `SAVE_TARGETS`.
    pub(super) fn manager_answered(&mut self) {
        if let Phase::HandingOver(hand_over) = &mut self.phase {
            hand_over.answered = true;
        }
    }

    /// `requestor` read a target or a chunk of text: when it is the clipboard
    /// manager the text goes to, it has [`MANAGER_SILENCE`] for its next step.
    pub(super) fn read_by(&mut self, requestor: xproto::Window) {
        let Phase::HandingOver(hand_over) = self.phase else {
            return;
        };
        if self.is_client_of(requestor, hand_over.manager) {
            self.phase = Phase::HandingOver(hand_over.read_at(Instant::now()));
            self.end_waits_after_hand_over();
        }
    }

    /// When the hand-over ends; at once out of one.
    fn hand_over_ends(&self) -> Instant {
        match self.phase {
            Phase::HandingOver(hand_over) => hand_over.until,
            Phase::Serving | Phase::Closing => Instant::now(),
        }
    }

    /// Bound the waits on the server by the hand-over's end and
    /// [`CLOSE_TIMEOUT`]: a write that ran out of time breaks the connection,
    /// and the answers owed after the hand-over with it, so one under way as
    /// the manager's time ends still gets the close's.
    fn end_waits_after_hand_over(&self) {
        self.connection
            .stream()
            .end_by(self.hand_over_ends() + CLOSE_TIMEOUT);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use web_time::Instant;

    use super::{HAND_OVER_TIMEOUT, HandOver, MANAGER_SILENCE};

    /// Each step of the manager's reading gives it the time of a silent one
    /// again, up to the end every hand-over has.
    #[test]
    fn a_manager_that_reads_has_time_up_to_the_last_moment() {
        let start = Instant::now();
        let hand_over = HandOver::starting(1, start);
        assert_eq!(hand_over.until, start + MANAGER_SILENCE);
        let step = MANAGER_SILENCE.saturating_sub(Duration::from_millis(1));
        let mut now = start;
        let mut reading = hand_over;
        for _ in 0..20 {
            now += step;
            reading = reading.read_at(now);
            let expected = (now + MANAGER_SILENCE).min(start + HAND_OVER_TIMEOUT);
            assert_eq!(reading.until, expected);
        }
        assert_eq!(reading.until, start + HAND_OVER_TIMEOUT);
    }
}
