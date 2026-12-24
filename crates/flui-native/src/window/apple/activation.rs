//! What `WindowCommand::Activate` asks of AppKit while the application is not
//! in front, decided where every host's tests reach it: which request the
//! system's version answers, and the one request for attention the
//! application owes until it comes forward.
//!
//! AppKit answers an activation request with no result. From macOS 14 the
//! system decides whether to grant `activate` from the context, of which a
//! yield by the application in front is a part, and promises no rule;
//! `activateIgnoringOtherApps:` with `NO`, the call before it, refuses while
//! another application is active. So a window asked to come forward from
//! behind leaves the application owing a request for attention, which it
//! makes once the system had time to answer, unless the application came
//! forward meanwhile or every window that asked was put away. The Dock icon
//! the request bounces is the application's, so the application owes at most
//! one, answered by the newest `Activate`'s follow-up. The AppKit calls are
//! `window::apple::macos::attention`'s.

use std::num::NonZeroU64;

use flui_foundation::IdMint;
use flui_platform::WindowId;

use crate::version::gate::apple::MacOSVersion;
use crate::version::gate::{Gate, Since};

/// `NSApplication.activate` (macOS 14), the request the system answers from
/// the context, the front application's yield included. Before it, and for a
/// window that knows no version yet (not bound to the displays), the request
/// is `activateIgnoringOtherApps:` with `NO`, which the system grants only
/// while no other application is active.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Cooperative;

impl Gate for Cooperative {
    type Version = MacOSVersion;
    const SINCE: u64 = MacOSVersion::new(14, 0, 0).rank();
}

/// The proof that the running system's `version` has `activate`, or `None`
/// where the request is `activateIgnoringOtherApps:`.
pub(crate) fn cooperative(version: Option<MacOSVersion>) -> Option<Since<Cooperative>> {
    version.and_then(MacOSVersion::since::<Cooperative>)
}

/// Which `Activate` a follow-up for attention answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AttentionTicket(NonZeroU64);

/// The request for attention an application owes after an `Activate` from
/// behind: at most one at a time, presented by the ticket of the first
/// `Activate` that owed it, for every window that asked since. It is owed until
/// its follow-up makes it, the application comes forward (a window takes the
/// keyboard) or the last window that asked is put away (hidden, minimized or
/// closed); a refused `Activate` after that owes a new one.
#[derive(Debug, Default)]
pub(crate) struct PendingAttention {
    owed: Option<AttentionTicket>,
    /// The windows the owed request answers, each once: at most the
    /// application's open windows.
    askers: Vec<WindowId>,
    tickets: IdMint<NonZeroU64>,
}

impl PendingAttention {
    /// `window`'s `Activate` from behind owes a request for attention. While
    /// none is owed, the ticket whose follow-up the caller schedules; while
    /// one is, `window` joins the windows it answers and no ticket comes back,
    /// so the first follow-up still asks on time however often `Activate`
    /// comes. No ticket either once every ticket was issued.
    pub(crate) fn owe(&mut self, window: WindowId) -> Option<AttentionTicket> {
        if !self.askers.contains(&window) {
            self.askers.push(window);
        }
        if self.owed.is_some() {
            return None;
        }
        let ticket = AttentionTicket(self.tickets.next().ok()?);
        self.owed = Some(ticket);
        Some(ticket)
    }

    /// The application came forward: nothing is owed.
    pub(crate) fn settle(&mut self) {
        self.owed = None;
        self.askers.clear();
    }

    /// `window` was hidden, minimized or closed: it asks no more,
    /// and the request is settled once no window that asked remains.
    pub(crate) fn put_away(&mut self, window: WindowId) {
        self.askers.retain(|&asker| asker != window);
        if self.askers.is_empty() {
            self.owed = None;
        }
    }

    /// The follow-up of `ticket` is due: whether it asks, which only the
    /// follow-up of the request still owed does, once; asking settles it.
    pub(crate) fn take_due(&mut self, ticket: AttentionTicket) -> bool {
        let due = self.owed == Some(ticket);
        if due {
            self.settle();
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::IdMint;
    use flui_platform::{WindowId, WindowIdMint};

    use super::{PendingAttention, cooperative};
    use crate::version::gate::apple::MacOSVersion;

    /// Two window ids, as a platform issues them.
    fn two_windows() -> (WindowId, WindowId) {
        let mint = WindowIdMint::new();
        (
            mint.next().expect("a first window id"),
            mint.next().expect("a second window id"),
        )
    }

    /// The request follows the running system: `activate` from macOS 14,
    /// `activateIgnoringOtherApps:` with `NO` before it and while no version
    /// is known. Red-check: move the gate (13.6 asks the call it lacks, or 14
    /// the deprecated one).
    #[test]
    fn the_request_follows_the_system_version() {
        let cases = [
            (Some(MacOSVersion::new(11, 0, 0)), false),
            (Some(MacOSVersion::new(13, 6, 9)), false),
            (Some(MacOSVersion::new(14, 0, 0)), true),
            (Some(MacOSVersion::new(27, 0, 0)), true),
            (None, false),
        ];
        for (version, expected) in cases {
            assert_eq!(cooperative(version).is_some(), expected, "{version:?}");
        }
    }

    /// The application owes one request for attention at a time: a later
    /// `Activate`, of the same window or another, joins the one owed and its
    /// first follow-up asks, once; the application coming forward settles it,
    /// and a refused `Activate` after the request was made owes a new one.
    /// Red-check: give each `Activate` a ticket of its own (refused ones less
    /// than the wait apart push the request back and never ask while they
    /// come).
    #[test]
    fn an_application_owes_one_request_for_attention_at_a_time() {
        let (first_window, second_window) = two_windows();
        let mut attention = PendingAttention::default();
        let first = attention.owe(first_window).expect("a ticket");
        assert_eq!(
            attention.owe(second_window),
            None,
            "a later Activate joins the request owed"
        );
        assert_eq!(attention.owe(first_window), None, "and again");
        assert!(attention.take_due(first), "the first follow-up asks");
        assert!(!attention.take_due(first), "once");

        let made = attention.owe(first_window).expect("a ticket");
        assert_ne!(first, made, "no ticket is issued twice");
        attention.settle();
        assert!(!attention.take_due(made), "the application came forward");
    }

    /// A window put away asks no more, and the request stands while another
    /// window that asked is still out. Red-check: settle whatever window is
    /// put away (an older window's refused `Activate` is dropped), or keep the
    /// window put away (a hidden window still bounces).
    #[test]
    fn a_window_put_away_takes_back_only_its_own_claim() {
        let (older, newer) = two_windows();
        let mut attention = PendingAttention::default();
        let ticket = attention.owe(older).expect("a ticket");
        attention.put_away(newer);
        assert!(attention.take_due(ticket), "a window that never asked");

        let ticket = attention.owe(older).expect("a ticket");
        assert_eq!(attention.owe(newer), None, "the newer joins");
        attention.put_away(newer);
        assert!(attention.take_due(ticket), "the older window still asks");

        let ticket = attention.owe(older).expect("a ticket");
        attention.put_away(older);
        assert!(!attention.take_due(ticket), "no window that asked is out");
    }

    /// A window that asks again is counted once, so the windows a request
    /// answers are at most the application's. Red-check: count every
    /// `Activate` (a stream of them grows the list without a bound).
    #[test]
    fn a_window_that_asks_again_is_counted_once() {
        let (window, _) = two_windows();
        let mut attention = PendingAttention::default();
        let _ = attention.owe(window).expect("a ticket");
        for _ in 0..3 {
            assert_eq!(attention.owe(window), None);
        }
        assert_eq!(attention.askers, [window]);
    }

    /// An application that issued every ticket owes nothing more: no ticket
    /// comes back. Red-check: wrap the count (an old follow-up would answer
    /// a new `Activate`).
    #[test]
    fn an_application_that_issued_every_ticket_owes_nothing() {
        let (window, _) = two_windows();
        let mut attention = PendingAttention {
            owed: None,
            askers: Vec::new(),
            tickets: IdMint::starting_after(u64::MAX - 1),
        };
        let last = attention.owe(window).expect("the last ticket");
        assert!(attention.take_due(last), "the last one still asks");
        assert_eq!(attention.owe(window), None, "no ticket is left");
    }
}
