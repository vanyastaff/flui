//! What `WindowCommand::Activate` asks of AppKit while the application is not
//! in front, decided where every host's tests reach it: which request the
//! system's version answers, and the one request for attention a window
//! owes until the application comes forward.
//!
//! AppKit answers an activation request with no result. From macOS 14 the
//! system grants `activate` only when the application in front yields to this
//! one or none is in front, and `activateIgnoringOtherApps:` with `NO`, the
//! call before it, refuses while another application is active. So a window
//! asked to come forward from behind owes a request for attention, which it
//! makes once the system had time to answer unless the window took the
//! keyboard meanwhile, closed, or a newer `Activate` owes one in its place.
//! The AppKit calls themselves are `window::apple::macos::activation`'s.

use crate::version::gate::apple::MacOSVersion;
use crate::version::gate::{Gate, Since};

/// `NSApplication.activate` (macOS 14), the request the system grants only
/// when the application in front yields to this one.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CooperativeActivation;

impl Gate for CooperativeActivation {
    type Version = MacOSVersion;
    const SINCE: u64 = MacOSVersion::new(14, 0, 0).rank();
}

/// The call that asks AppKit to bring the application forward.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ActivationRequest {
    /// `activate`, from macOS 14.
    Activate(Since<CooperativeActivation>),
    /// `activateIgnoringOtherApps:` with `NO`, which the system grants only
    /// while no other application is active: before macOS 14, and for a
    /// window that knows no version yet (not bound to the displays).
    UnlessAnotherIsActive,
}

impl ActivationRequest {
    /// The request the running system's `version` has.
    pub(crate) fn for_version(version: Option<MacOSVersion>) -> Self {
        match version.and_then(MacOSVersion::since::<CooperativeActivation>) {
            Some(proof) => Self::Activate(proof),
            None => Self::UnlessAnotherIsActive,
        }
    }
}

/// Which `Activate` a follow-up for attention answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AttentionTicket(u64);

/// The request for attention a window's `Activate` from behind owes: at most
/// one, the newest `Activate`'s, settled when the window takes the keyboard.
#[derive(Debug, Default)]
pub(crate) struct PendingAttention {
    owed: Option<AttentionTicket>,
    /// The last ticket issued, so no ticket is issued twice.
    issued: u64,
}

impl PendingAttention {
    /// An `Activate` from behind owes a request for attention: the ticket its
    /// follow-up presents. An older one owed is superseded. `None` once the
    /// window issued every ticket, when no follow-up asks.
    pub(crate) fn owe(&mut self) -> Option<AttentionTicket> {
        self.issued = self.issued.checked_add(1)?;
        let ticket = AttentionTicket(self.issued);
        self.owed = Some(ticket);
        Some(ticket)
    }

    /// The window took the keyboard: the application came forward, and
    /// nothing is owed.
    pub(crate) fn settle(&mut self) {
        self.owed = None;
    }

    /// The follow-up of `ticket` is due: whether it asks, which only the
    /// newest unsettled `Activate`'s does, once.
    pub(crate) fn take_due(&mut self, ticket: AttentionTicket) -> bool {
        let due = self.owed == Some(ticket);
        if due {
            self.owed = None;
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::{ActivationRequest, PendingAttention};
    use crate::version::gate::apple::MacOSVersion;

    /// The request follows the running system: `activate` from macOS 14,
    /// `activateIgnoringOtherApps:` with `NO` before it and while no version
    /// is known. Red-check: move the gate (13.6 asks the call it lacks, or
    /// 14 the deprecated one).
    #[test]
    fn the_request_follows_the_system_version() {
        let cases = [
            (Some(MacOSVersion::new(11, 0, 0)), false),
            (Some(MacOSVersion::new(13, 6, 9)), false),
            (Some(MacOSVersion::new(14, 0, 0)), true),
            (Some(MacOSVersion::new(27, 0, 0)), true),
            (None, false),
        ];
        for (version, cooperative) in cases {
            let request = ActivationRequest::for_version(version);
            assert_eq!(
                matches!(request, ActivationRequest::Activate(_)),
                cooperative,
                "{version:?}: {request:?}"
            );
        }
    }

    /// One request for attention is owed at a time: a newer `Activate`
    /// supersedes the older, the window taking the keyboard settles it, and a
    /// follow-up asks once. Red-check: let every follow-up ask (two
    /// `Activate`s bounce twice, a granted one still bounces).
    #[test]
    fn a_window_owes_one_request_for_attention_at_a_time() {
        let mut attention = PendingAttention::default();
        let first = attention.owe().expect("a ticket");
        let second = attention.owe().expect("a ticket");
        assert_ne!(first, second, "no ticket is issued twice");
        assert!(
            !attention.take_due(first),
            "superseded by the newer Activate"
        );
        assert!(attention.take_due(second), "the newest asks");
        assert!(!attention.take_due(second), "once");

        let settled = attention.owe().expect("a ticket");
        attention.settle();
        assert!(!attention.take_due(settled), "the window took the keyboard");
    }

    /// A window that issued every ticket owes nothing more: no ticket comes
    /// back. Red-check: wrap the count (an old follow-up would answer a new
    /// `Activate`).
    #[test]
    fn a_window_that_issued_every_ticket_owes_nothing() {
        let mut attention = PendingAttention {
            owed: None,
            issued: u64::MAX - 1,
        };
        let last = attention.owe().expect("the last ticket");
        assert_eq!(attention.owe(), None);
        assert!(attention.take_due(last), "the last one still asks");
    }
}
