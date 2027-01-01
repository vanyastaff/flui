//! What the input method composes, from its first preedit to the `done` that closes
//! it.
//!
//! The input method and the field each hold the word being composed, and learn of
//! each other's changes late: a `done` is on its way while the application ends the
//! composition, and a store may hold an edit back until its frame ends, past other
//! edits and past the focus. A [`CompositionSlot`] is shared by all that is about one such
//! word: the edits of the `done`s sent toward it and the completion that ends it. So
//! each edit knows, whenever it runs and whatever has the focus by then, whether the
//! word stands in the field already.

use std::cell::Cell;
use std::rc::{Rc, Weak};
use std::time::Duration;

use flui_platform::text::store::{TextStore, TextStoreEdit, TextStoreRead};
use web_time::Instant;

use super::Pending;

/// One word the input method composes, or the gap before the next one.
#[derive(Debug, Default)]
pub(super) struct CompositionSlot(Cell<Fate>);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Fate {
    /// Nothing: the input method sent no preedit yet, or the field took none.
    #[default]
    Nothing,
    /// A preedit the store holds back.
    Sent,
    /// The field composes it.
    InField,
    /// It was committed where it stood: what the input method sends toward it still,
    /// up to the text it closes it with, would write it a second time.
    Ended,
}

impl CompositionSlot {
    /// Whether the field composes it, or is about to.
    pub(super) fn is_open(&self) -> bool {
        matches!(self.0.get(), Fate::Sent | Fate::InField)
    }

    /// Whether it was committed where it stood.
    pub(super) fn is_ended(&self) -> bool {
        self.0.get() == Fate::Ended
    }

    /// A `done` with a preedit of it arrived.
    pub(super) fn on_sent(&self) {
        if self.0.get() == Fate::Nothing {
            self.0.set(Fate::Sent);
        }
    }

    /// The `field` took the last preedit sent of it, or none of it.
    pub(super) fn on_applied(&self, field: &dyn TextStoreRead) {
        if self.is_ended() {
            return;
        }
        self.0.set(if field.composition().is_some() {
            Fate::InField
        } else {
            Fate::Nothing
        });
    }

    /// The store refused a preedit of it.
    pub(super) fn on_refused(&self) {
        if self.0.get() == Fate::Sent {
            self.0.set(Fate::Nothing);
        }
    }

    /// Look for it in the `field`: one the field composed and composes no longer was
    /// committed there by the application, or replaced by what it wrote. Whether it is
    /// ended.
    pub(super) fn has_ended_in(&self, field: &dyn TextStoreRead) -> bool {
        if self.0.get() == Fate::InField && field.composition().is_none() {
            self.0.set(Fate::Ended);
        }
        self.is_ended()
    }

    /// Commit what the `field` composes where it stands. Whether the word is ended: a
    /// field that refuses goes on with it, and so does the input method, and one that
    /// composed nothing leaves the input method the word it sends next.
    pub(super) fn commit_in(&self, field: &mut dyn TextStoreEdit) -> bool {
        if field.composition().is_some()
            && let Err(error) = field.set_composition(None)
        {
            tracing::debug!(?error, "a completed composition could not be ended");
        }
        self.has_ended_in(field)
    }

    /// It comes after an ended word that the input method let go of without a text: the
    /// text it closes that word with may be yet to come, and would write it a second
    /// time still.
    pub(super) fn mark_ended(&self) {
        self.0.set(Fate::Ended);
    }

    /// The word the `done` that closes this one goes on with, and this one for a
    /// `done` that only changes it.
    pub(super) fn after(self: &Rc<Self>, pending: &Pending) -> Rc<Self> {
        if pending.closes() {
            Rc::default()
        } else {
            Rc::clone(self)
        }
    }
}

/// When the input method sent a `done`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SentAs {
    /// It composed for a field that has lost the focus since.
    OfFieldBefore,
    /// It has not heard yet of the `enable` that resets it.
    BeforeReset,
    /// It heard of the last `enable`.
    Current,
}

/// The preedit an input method told last, whatever became of it. Its text input keeps
/// it, which goes from window to window.
///
/// An input method that is reset may commit what it composed, and the word stands in
/// the field that ended it by then. The compositor hands the text on with its answer to
/// the reset (Mutter), or on its own after it, with nothing in the answer (KWin). So the
/// text that would write the word a second time is known by the word alone.
#[derive(Debug, Default)]
pub(crate) enum LastWord {
    /// None, or one the input method closed itself.
    #[default]
    None,
    Composed(String),
    /// The text input left the window as the word was composed, which took it out of
    /// the `field`: the input method has the only copy.
    Left {
        text: String,
        field: Option<Weak<dyn TextStore>>,
    },
    /// The input method was reset since: the word stands in the field that ended it, or
    /// was composed for one that lost the focus. `answered` is when it was first heard
    /// after the reset.
    Ended {
        text: String,
        answered: Option<Instant>,
    },
}

impl LastWord {
    /// How long after its answer to the reset an input method may still commit the
    /// word. Text that is typed directly has no preedit before it, and may be the same.
    const LATE: Duration = Duration::from_secs(1);

    /// The input method is reset, or loses its field.
    pub(super) fn on_reset(&mut self) {
        if let Self::Composed(text) = self {
            *self = Self::ended(std::mem::take(text));
        }
    }

    fn ended(text: String) -> Self {
        Self::Ended {
            text,
            answered: None,
        }
    }

    /// The text input leaves the window, whose `field` lets go of the word.
    pub(super) fn on_left(&mut self, field: Option<&Rc<dyn TextStore>>) {
        if let Self::Composed(text) = self {
            *self = Self::Left {
                text: std::mem::take(text),
                field: field.map(Rc::downgrade),
            };
        }
    }

    /// The text input is in a window again, whose `field` has the focus: a word left in
    /// another field is not this one's.
    pub(super) fn on_entered(&mut self, field: Option<&Rc<dyn TextStore>>) {
        if let Self::Left { text, field: left } = self {
            let same = match (left, field) {
                (Some(left), Some(field)) => std::ptr::addr_eq(left.as_ptr(), Rc::as_ptr(field)),
                _ => false,
            };
            *self = if same {
                Self::None
            } else {
                Self::ended(std::mem::take(text))
            };
        }
    }

    /// Hear what is `pending`, `sent` so. Whether its commit is the ended word's, which
    /// is not to be written again.
    pub(super) fn hears(&mut self, pending: &Pending, sent: SentAs, now: Instant) -> bool {
        if let Self::Ended { answered, .. } = self
            && sent == SentAs::Current
        {
            answered.get_or_insert(now);
        }
        let ended = match self {
            Self::Ended { text, answered } => answered
                .is_none_or(|answered| now.saturating_duration_since(answered) <= Self::LATE)
                .then_some(&*text),
            _ => None,
        };
        let written_again = sent == SentAs::Current
            && (pending.commit.as_ref()).is_some_and(|commit| ended == Some(commit));
        let Some(preedit) = pending.composed() else {
            // Nothing at all may stand before the text of an ended word.
            if pending.commit.is_some() || matches!(self, Self::Composed(_)) {
                *self = Self::None;
            }
            return written_again;
        };
        let text = preedit.to_owned();
        *self = match sent {
            SentAs::Current => Self::Composed(text),
            SentAs::OfFieldBefore => Self::ended(text),
            // It goes on with the ended word.
            SentAs::BeforeReset if ended.is_some() && !pending.closes() => Self::ended(text),
            // A word that no field holds: its text is the only one there will be.
            SentAs::BeforeReset => Self::None,
        };
        written_again
    }
}
