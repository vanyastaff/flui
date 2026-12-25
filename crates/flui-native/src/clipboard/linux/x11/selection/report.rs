//! What the clipboard thread says through `tracing`.
//!
//! Reports go out once the state is committed, each contained, a
//! subscriber's panic discarded, so a subscriber that fails costs no answer
//! and leaves the clipboard serving.

use flui_foundation::panic::FirstPanic;

use super::Selections;
use super::answer::MAX_ASKS;
use super::transfer::TransferRefused;
use crate::clipboard::linux::MAX_READERS;
use crate::host::MAX_TRANSFERS;

/// What the thread reports through `tracing`. A subscriber is user code,
/// so a report is queued while the state changes and made once the change is
/// committed and its requestors told ([`Selections::report`]), each
/// contained: a subscriber that panics loses no answer, refusal or mark.
#[derive(Debug, Clone, Copy)]
pub(super) enum Diagnostic {
    /// An `INCR` transfer did not start.
    Transfer(TransferRefused),
    /// A request for the primary selection came while every transfer ran.
    PrimaryPastWriters,
    /// A request for the primary selection came past [`MAX_ASKS`] waiting.
    PrimaryPastAsks,
    /// Text that would go `INCR` was asked for past [`MAX_ASKS`] waiting.
    TransferPastAsks,
    /// The owner thread left requests for the primary selection past their
    /// deadline.
    OwnerSilent,
    /// A transfer's requestor took no chunk before the deadline.
    TransferTimedOut,
    /// Another client took a selection before the write could own it.
    TakenBeforeOwned,
    /// The server did not answer a request in time; it counted as failed.
    ServerLate,
    /// A read waited past its deadline.
    ReadTimedOut,
    /// A read came past [`MAX_READERS`] waiting.
    ReadPastReaders,
    /// The thread ended before the server read its marks back: these many
    /// answers were never written.
    Dropped(usize),
}

impl Diagnostic {
    pub(super) fn report(self) {
        match self {
            Self::Transfer(TransferRefused::Writers) => {
                tracing::debug!(
                    "an X11 selection transfer past {MAX_TRANSFERS} at once was refused"
                );
            }
            Self::Transfer(TransferRefused::Budget) => {
                tracing::debug!(
                    "an X11 selection transfer past the retained-text budget was refused"
                );
            }
            Self::Transfer(TransferRefused::Length) => {
                tracing::debug!("an X11 selection transfer past 4 GiB was refused");
            }
            Self::Transfer(TransferRefused::Closing) => {
                tracing::debug!("an X11 selection transfer was refused as the clipboard ended");
            }
            Self::PrimaryPastWriters => tracing::debug!(
                "an X11 primary selection request while {MAX_TRANSFERS} transfers run was refused"
            ),
            Self::PrimaryPastAsks => {
                tracing::debug!(
                    "an X11 primary selection request past {MAX_ASKS} waiting was refused"
                );
            }
            Self::TransferPastAsks => {
                tracing::debug!("an X11 selection transfer past {MAX_ASKS} waiting was refused");
            }
            Self::OwnerSilent => {
                tracing::debug!(
                    "the owner thread left an X11 primary selection request unanswered"
                );
            }
            Self::TransferTimedOut => tracing::debug!("an X11 selection transfer timed out"),
            Self::TakenBeforeOwned => {
                tracing::debug!("an X11 selection was taken before the write could own it");
            }
            Self::ReadTimedOut => tracing::debug!("an X11 selection read timed out"),
            Self::ReadPastReaders => {
                tracing::debug!("an X11 selection read past {MAX_READERS} waiting was refused");
            }
            Self::ServerLate => tracing::debug!(
                "the X server did not answer the clipboard in time; the request was dropped"
            ),
            Self::Dropped(answers) => tracing::debug!(
                answers,
                "the X11 clipboard ended before the server read its marks back; answers dropped"
            ),
        }
    }
}

impl Selections {
    /// Make the reports this step's committed changes owe, each through
    /// [`report`]: a subscriber that panics costs neither another report nor
    /// the clipboard, which goes on serving.
    pub(super) fn report(&mut self) {
        for diagnostic in std::mem::take(&mut self.diagnostics) {
            report(|| diagnostic.report());
        }
    }
}

/// Run a diagnostic, the one way the clipboard thread reports: a subscriber
/// that panics is the application's diagnostic failing, not the clipboard,
/// and the thread is a boundary nobody resumes on, so the panic is contained
/// and its payload discarded (ADR-0281).
pub(super) fn report(diagnostic: impl FnOnce()) {
    let mut failure = FirstPanic::new();
    failure.contain(diagnostic);
    if let Some(payload) = failure.into_payload() {
        flui_foundation::panic::discard_payload(payload);
    }
}

/// Report a panic the thread contained. The payload may own anything; it is
/// destroyed under containment (ADR-0281).
pub(super) fn contained(payload: Box<dyn std::any::Any + Send>) {
    report(|| {
        tracing::error!(
            panic = %crate::owner::panic_boundary::panic_payload_message(payload.as_ref()),
            "the X11 clipboard's thread panicked"
        );
    });
    flui_foundation::panic::discard_payload(payload);
}
