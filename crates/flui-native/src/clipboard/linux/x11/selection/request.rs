//! A request under answer: the targets it asks a selection for, the property
//! each goes to, and what each is answered with.
//!
//! A request names one target, or `MULTIPLE` and a property that pairs each
//! of several targets with a property of its own (ICCCM §2.6.2): session
//! clipboard managers read a copy that way. Its requestor is told once, after
//! every target is answered, and a target refused leaves the others
//! answered.

use x11rb::NONE;
use x11rb::errors::{ReplyError, ReplyOrIdError};
use x11rb::protocol::xproto::{self, AtomEnum, ConnectionExt as _, SelectionRequestEvent};

use super::super::connection::{ReplyOutcome, reply_within};
use super::Selections;
use super::report::Diagnostic;
use super::representation::Representation;
use super::transfer::{DeletionsHeard, NotHeard};
use crate::clipboard::text::TextForm;

/// The most targets one `MULTIPLE` asks for: several times what an ordinary
/// copy offers. One that asks for more is refused unread.
pub(super) const MAX_CONVERSIONS: u32 = 32;

/// A request, each of its targets decided.
pub(super) struct Request {
    pub(super) event: SelectionRequestEvent,
    /// The targets, in the order they are answered.
    pub(super) conversions: Vec<Conversion>,
}

/// One target of a request.
pub(super) struct Conversion {
    pub(super) target: xproto::Atom,
    /// The requestor's property the answer is written to.
    pub(super) property: xproto::Atom,
    pub(super) verdict: Verdict,
}

/// What a target is answered with.
pub(super) enum Verdict {
    /// `TARGETS`: the targets the selection converts to.
    Targets(Vec<xproto::Atom>),
    /// `TIMESTAMP`: when the selection was taken.
    Timestamp(xproto::Timestamp),
    /// The hint a concealed text carries.
    ConcealedHint,
    /// `SAVE_TARGETS`, which only says that the clipboard is left to the
    /// clipboard manager as the application ends: an empty property, as for a
    /// target with a side effect.
    SavesTargets,
    /// A representation that fits one request.
    Whole(Representation),
    /// A representation that goes `INCR` to a requestor whose property
    /// deletions the thread hears.
    Incremental(Representation, DeletionsHeard),
    /// Text only the owner thread has; refused when the request is answered
    /// without it.
    Asked(TextForm),
    /// Refused.
    Refused,
}

impl Request {
    /// Whether any of the request goes `INCR`.
    pub(super) fn transfers(&self) -> bool {
        self.conversions
            .iter()
            .any(|conversion| matches!(conversion.verdict, Verdict::Incremental(..)))
    }

    /// Whether the request waits for the owner thread's text.
    pub(super) fn asks(&self) -> bool {
        self.conversions
            .iter()
            .any(|conversion| matches!(conversion.verdict, Verdict::Asked(_)))
    }
}

impl Selections {
    /// The targets `event` asks for, each with the property its answer goes
    /// to; an error when a `MULTIPLE` names none that can be read.
    pub(super) fn conversions_of(
        &mut self,
        event: &SelectionRequestEvent,
    ) -> Result<Result<Vec<(xproto::Atom, xproto::Atom)>, NotHeard>, ReplyOrIdError> {
        if event.target != self.atoms.multiple {
            return Ok(Ok(vec![(event.target, answered_in(event))]));
        }
        if event.property == NONE {
            return Ok(Err(NotHeard::Refused));
        }
        let cookie = self.connection.get_property(
            false,
            event.requestor,
            event.property,
            AtomEnum::ANY,
            0,
            2 * MAX_CONVERSIONS,
        )?;
        let pairs = match reply_within(&self.connection, cookie) {
            Ok(ReplyOutcome::Reply(pairs)) => pairs,
            Ok(ReplyOutcome::Late) => {
                self.diagnostics.push(Diagnostic::ServerLate);
                return Ok(Err(NotHeard::Refused));
            }
            Ok(ReplyOutcome::Stopping) => return Ok(Err(NotHeard::Refused)),
            Err(ReplyError::X11Error(error)) => return Ok(Err(NotHeard::by(&error))),
            Err(ReplyError::ConnectionError(error)) => return Err(error.into()),
        };
        let atoms: Vec<xproto::Atom> = match pairs.value32() {
            Some(atoms) if pairs.bytes_after == 0 => atoms.collect(),
            _ => return Ok(Err(NotHeard::Refused)),
        };
        let (pairs, []) = atoms.as_chunks::<2>() else {
            return Ok(Err(NotHeard::Refused));
        };
        Ok(Ok(pairs
            .iter()
            .map(|&[target, property]| (target, property))
            .collect()))
    }
}

/// The property `event`'s requestor is told its answer is in. An obsolete
/// client names none: the target is its name.
pub(super) fn answered_in(event: &SelectionRequestEvent) -> xproto::Atom {
    if event.property == NONE {
        event.target
    } else {
        event.property
    }
}
