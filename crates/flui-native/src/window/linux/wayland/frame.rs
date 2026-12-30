//! When a Wayland window has room for the frame it was asked for: once the
//! compositor took the last one (its frame callback's `done`), or once that
//! callback is given up. When the frame starts then, and that it waits for one
//! not committed yet, is for [`Commits`](super::commits::Commits) to say.
//!
//! The raster thread arms the callback just before it presents, and the
//! present's commit carries it to the compositor. A present that is
//! skipped (an outdated surface, a zero size) commits nothing, so its
//! callback never comes: after its grace the window stops waiting for it.
//! A window the compositor does not draw, without saying so, sends no `done`
//! either, so its callbacks go unanswered one after another: each one the
//! window gives up doubles the grace of the next, from
//! [`HOLD_GRACE`](crate::owner::frame_hold::HOLD_GRACE) up to
//! [`MAX_HOLD_GRACE`](crate::owner::frame_hold::MAX_HOLD_GRACE), so an
//! unpaced window is asked for a frame less and less often, down to once
//! per ceiling, and never polled. The first `done` the compositor sends
//! ends the backoff: the window is paced
//! again. Each callback carries a ticket, so a `done` of an older one ends
//! the backoff but never releases the callback that is out now: the
//! compositor showed an earlier commit, not the one the window waits on.
//!
//! A window the compositor says it does not show (`suspended`: covered by
//! other windows, on a hidden workspace, its outputs off) is occluded: it
//! is given no frame, and no grace runs out for it. The frame asked for
//! is kept, and delivered once the compositor shows the window again.

#![forbid(unsafe_code)]

use std::time::Duration;

use web_time::Instant;

use crate::owner::frame_hold::grace;

/// A frame callback that is out: when it was armed, its ticket, and the
/// grace it gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Out {
    armed: Instant,
    ticket: u64,
    grace: Duration,
}

/// A window's frame callbacks: the one out, if any, the last ticket issued
/// and how many callbacks in a row the window gave up unanswered.
#[derive(Debug, Default)]
pub(crate) struct Callbacks {
    out: Option<Out>,
    issued: u64,
    /// The last ticket issued before the window hid.
    forgotten: u64,
    unanswered: u32,
}

impl Callbacks {
    /// These with every ticket issued so far forgotten: no commit is waited
    /// for, and tickets go on from there.
    pub(crate) const fn forget(&self) -> Self {
        Self {
            out: None,
            issued: self.issued,
            forgotten: self.issued,
            unanswered: 0,
        }
    }

    /// Whether `ticket` was forgotten.
    pub(crate) const fn forgot(&self, ticket: u64) -> bool {
        ticket <= self.forgotten
    }

    /// The instant the window gives up the callback that is out.
    pub(crate) fn gives_up_at(&self) -> Option<Instant> {
        self.out.map(|out| out.armed + out.grace)
    }

    /// Arm the callback of a commit made at `now`: the ticket it carries to its
    /// `done`. The window waits on the newest one, no longer than on the one
    /// that was out before it.
    pub(crate) fn arm(&mut self, now: Instant) -> u64 {
        // A ticket per present: a window would present for longer than the
        // universe lasts before the count saturated, and two equal tickets
        // then only release a callback a little early.
        self.issued = self.issued.saturating_add(1);
        let before = self.out.filter(|out| now < out.armed + out.grace);
        self.out = Some(Out {
            ticket: self.issued,
            ..before.unwrap_or(Out {
                armed: now,
                ticket: self.issued,
                grace: grace(self.unanswered),
            })
        });
        self.issued
    }

    /// The compositor answered the callback `ticket` (`done`): it draws the
    /// window, so the backoff ends. The callback out is released when it is
    /// that one or an older one: a commit's callback comes after every
    /// earlier commit's. An answer to an older callback does not release the
    /// one out, whose commit the compositor has not shown, but ends its
    /// backoff too: it keeps the first grace, so a present that committed
    /// nothing holds a window the compositor paces for no longer than that.
    pub(crate) fn answered(&mut self, ticket: u64) {
        self.unanswered = 0;
        match self.out {
            Some(out) if out.ticket <= ticket => self.out = None,
            Some(ref mut out) => out.grace = out.grace.min(grace(0)),
            None => {}
        }
    }

    /// The window delivers a frame at `now`: whether a callback was out past
    /// its grace, which is given up, and the next one waits twice as long, up
    /// to the ceiling.
    pub(crate) fn deliver(&mut self, now: Instant) -> bool {
        let given_up = self.gives_up_at().is_some_and(|until| now >= until);
        if given_up {
            self.out = None;
            self.unanswered = self.unanswered.saturating_add(1);
        }
        given_up
    }
}

/// How long a configure waits for the window's next frame to take effect
/// with it before a window with a viewport commits it without one.
///
/// A compositor resizing a window interactively (mutter, KWin) sends the next
/// configure once the window committed the last one, so a window with a
/// viewport that does not draw within this time commits the configure with
/// the buffer it last drew, which the viewport stretches to the new size, and
/// the resize goes on. Without a viewport that buffer would give the surface
/// its old size, so the configure waits for the next frame however long it
/// takes.
pub(crate) const CONFIGURE_COMMIT_GRACE: Duration = Duration::from_millis(100);

/// Where the newest configure is on its way to the commit that applies it.
///
/// A configure that only sizes the window is acknowledged when the frame that
/// lays out at its size starts, and that frame's present commits it: the
/// compositor takes the new size with a buffer drawn at it. Acknowledged
/// earlier, the present of a frame already under way would carry it with a
/// buffer of the old size; committed on its own, the buffer the window last
/// drew would show stretched, and the commit would take the frame callback
/// the next present armed. The next frame starts only once the frame under way
/// has presented, or its renderer said it never will
/// ([`Commits`](super::commits::Commits)). With a viewport, a configure
/// no frame takes up within [`CONFIGURE_COMMIT_GRACE`] is committed without
/// one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ConfigureCommit {
    /// Every configure acknowledged is committed.
    #[default]
    Committed,
    /// The configure `serial` waits for the next frame to start; `since` is
    /// when the oldest configure still uncommitted came, `None` for one that
    /// only a frame commits (no viewport).
    Held { serial: u32, since: Option<Instant> },
    /// The configure is acknowledged for the frame under way, whose present
    /// commits it.
    Acknowledged { since: Option<Instant> },
}

/// A configure [`ConfigureCommit::take_overdue`] found past its grace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Overdue {
    /// No frame started: acknowledge `serial` and commit it.
    Held(u32),
    /// The frame acknowledged for has not presented: commit it.
    Acknowledged,
}

impl ConfigureCommit {
    /// The configure `serial`, which came at `now`, waits for the next frame;
    /// `viewported` when a commit without a frame can apply it once its grace
    /// is over. A newer configure replaces an older one, which is never
    /// acknowledged, and keeps the deadline of the oldest still uncommitted.
    pub(crate) fn hold(&mut self, serial: u32, now: Instant, viewported: bool) {
        let since = match *self {
            Self::Committed => viewported.then_some(now),
            Self::Held { since, .. } | Self::Acknowledged { since } => since,
        };
        *self = Self::Held { serial, since };
    }

    /// A configure the window acknowledged and commits itself: nothing waits.
    pub(crate) fn settle(&mut self) {
        *self = Self::Committed;
    }

    /// The serial of the configure that waits, acknowledged now for a frame
    /// that starts or a commit the caller makes.
    pub(crate) fn release(&mut self) -> Option<u32> {
        let Self::Held { serial, since } = *self else {
            return None;
        };
        *self = Self::Acknowledged { since };
        Some(serial)
    }

    /// A commit is made, a present's or the window's own: it applies the
    /// configure acknowledged. One held is not acknowledged yet, and waits on.
    pub(crate) fn committed(&mut self) {
        if let Self::Acknowledged { .. } = self {
            *self = Self::Committed;
        }
    }

    /// The instant the window commits the configure without a frame; `None`
    /// for one only a frame commits.
    pub(crate) fn deadline(self) -> Option<Instant> {
        match self {
            Self::Committed => None,
            Self::Held { since, .. } | Self::Acknowledged { since } => {
                since.map(|since| since + CONFIGURE_COMMIT_GRACE)
            }
        }
    }

    /// The configure past its grace at `now`, which the caller commits; it
    /// counts as committed from here on.
    pub(crate) fn take_overdue(&mut self, now: Instant) -> Option<Overdue> {
        if self.deadline().is_none_or(|deadline| now < deadline) {
            return None;
        }
        let overdue = match std::mem::take(self) {
            Self::Held { serial, .. } => Overdue::Held(serial),
            Self::Acknowledged { .. } => Overdue::Acknowledged,
            Self::Committed => return None,
        };
        Some(overdue)
    }
}

/// The first output in `entered` (the order a surface entered them) the
/// compositor still announces: one removed while the surface was on it
/// sends the surface no `leave`.
pub(crate) fn first_live<T: Copy>(entered: &[T], live: impl Fn(T) -> bool) -> Option<T> {
    entered.iter().copied().find(|output| live(*output))
}

/// The last output in `entered` the compositor still announces.
pub(crate) fn last_live<T: Copy>(entered: &[T], live: impl Fn(T) -> bool) -> Option<T> {
    entered.iter().rev().copied().find(|output| live(*output))
}

/// What the compositor said about whether it draws a window.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Sight {
    /// The window acknowledged a configure.
    pub(crate) configured: bool,
    /// The compositor answered a frame callback of the window's: it
    /// mapped the window at least once.
    pub(crate) shown: bool,
    /// The surface is on an output now.
    pub(crate) on_output: bool,
    /// The compositor suspended the window.
    pub(crate) suspended: bool,
}

impl Sight {
    /// Whether the window is occluded: not configured yet, suspended, or
    /// shown once and on no output now. A configured window the
    /// compositor has not shown yet is on no output either, since a
    /// surface enters one only once it is mapped with its first frame; it
    /// is not occluded, or it would never be given that frame.
    pub(crate) fn occluded(self) -> bool {
        !self.configured || self.suspended || (self.shown && !self.on_output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::owner::frame_hold::{HOLD_GRACE, MAX_HOLD_GRACE};

    /// A configured window is occluded once the compositor suspends it,
    /// or once it showed the window and the window is on no output; a
    /// window it has not shown yet waits for its first frame unoccluded,
    /// on no output.
    #[test]
    fn a_window_is_occluded_once_shown_and_off_every_output() {
        for (case, configured, shown, on_output, suspended, expected) in [
            ("not configured", false, false, false, false, true),
            (
                "configured, before its first frame",
                true,
                false,
                false,
                false,
                false,
            ),
            ("shown, on an output", true, true, true, false, false),
            ("shown, on no output", true, true, false, false, true),
            (
                "suspended before its first frame",
                true,
                false,
                false,
                true,
                true,
            ),
            ("suspended on an output", true, true, true, true, true),
        ] {
            let sight = Sight {
                configured,
                shown,
                on_output,
                suspended,
            };
            assert_eq!(sight.occluded(), expected, "{case}");
        }
    }

    /// A frame waits on the callback its present armed until the
    /// compositor answers or the grace runs out; a present that committed
    /// nothing never holds the window for longer.
    #[test]
    fn a_lost_frame_callback_holds_the_window_for_its_grace_only() {
        let now = Instant::now();
        let ms = Duration::from_millis;
        let mut callbacks = Callbacks::default();
        assert_eq!(callbacks.gives_up_at(), None, "nothing armed");
        assert_eq!(callbacks.arm(now), 1, "armed with the first ticket");
        assert_eq!(callbacks.arm(now + ms(900)), 2, "another commit's");
        assert_eq!(callbacks.gives_up_at(), Some(now + HOLD_GRACE));
        callbacks.answered(1);
        assert!(callbacks.gives_up_at().is_some(), "the newest is out");
        callbacks.answered(2);
        assert_eq!(callbacks.gives_up_at(), None);
    }

    /// A configure the window draws for is acknowledged when the next frame
    /// starts and committed by that frame's present; the newest of several
    /// replaces the older ones and keeps the oldest one's deadline; one that
    /// no frame takes up, or whose frame never presents, is committed without
    /// a frame once its grace is over. One of a window without a viewport has
    /// no deadline: the next frame takes it up however late.
    #[test]
    fn a_configure_is_acknowledged_by_the_next_frame_and_committed_by_its_present() {
        let now = Instant::now();
        let ms = Duration::from_millis;
        let mut configure = ConfigureCommit::default();
        assert_eq!(configure.deadline(), None, "nothing waits");
        assert_eq!(configure.release(), None, "no configure to take up");

        configure.hold(7, now, true);
        configure.committed();
        configure.hold(8, now + ms(10), true);
        assert_eq!(
            configure.deadline(),
            Some(now + CONFIGURE_COMMIT_GRACE),
            "a commit made before the acknowledgement leaves it held, and the oldest configure \
             sets the deadline"
        );
        assert_eq!(
            configure.release(),
            Some(8),
            "the frame that starts takes up the newest"
        );
        assert_eq!(configure.release(), None, "once");
        configure.committed();
        assert_eq!(configure.deadline(), None, "its present commits it");

        configure.hold(9, now + ms(30), true);
        configure.release();
        configure.hold(10, now + ms(40), true);
        assert_eq!(
            configure.take_overdue(now + ms(30) + CONFIGURE_COMMIT_GRACE),
            Some(Overdue::Held(10)),
            "acknowledged, not committed, then replaced: the newest is overdue"
        );
        assert_eq!(configure.deadline(), None);

        configure.hold(11, now, true);
        assert_eq!(
            configure.take_overdue(now + ms(99)),
            None,
            "within its grace"
        );
        configure.release();
        assert_eq!(
            configure.take_overdue(now + CONFIGURE_COMMIT_GRACE),
            Some(Overdue::Acknowledged),
            "its frame never presented"
        );
        assert_eq!(configure.take_overdue(now + CONFIGURE_COMMIT_GRACE), None);

        configure.hold(12, now, true);
        configure.settle();
        assert_eq!(configure.deadline(), None, "committed by the window itself");

        configure.hold(13, now, false);
        configure.hold(14, now, true);
        let late = now + CONFIGURE_COMMIT_GRACE * 10;
        assert_eq!(
            configure.deadline(),
            None,
            "a newer configure keeps the older one's lack of a deadline"
        );
        assert_eq!(
            configure.take_overdue(late),
            None,
            "only a frame commits it"
        );
        assert_eq!(configure.release(), Some(14), "however late");
    }

    /// A window whose callbacks go unanswered is asked for frames less and
    /// less often: each callback it gives up doubles the next one's grace up
    /// to the ceiling, and the compositor's first `done` ends the backoff. A
    /// `done` of an older callback ends it too, but never releases the one
    /// out now. Red-check: keep `grace(0)` for every callback and the
    /// window is asked for a frame once a second forever; release the
    /// callback out on any `done` and the stale one lets the next frame go
    /// before the compositor showed the last.
    /// ```diff
    /// src/window/linux/wayland/frame.rs
    /// -                grace: grace(self.unanswered),
    /// +                grace: grace(0),
    /// ```
    /// ```diff
    /// src/window/linux/wayland/frame.rs
    /// -            Some(out) if out.ticket <= ticket => self.out = None,
    /// +            Some(_) => self.out = None,
    /// ```
    #[test]
    fn unanswered_callbacks_back_off_to_the_ceiling_until_one_is_answered() {
        let start = Instant::now();
        let mut callbacks = Callbacks::default();
        let mut now = start;
        // (callback, the grace it gets)
        let schedule = [
            (1, HOLD_GRACE),
            (2, HOLD_GRACE * 2),
            (3, HOLD_GRACE * 4),
            (4, MAX_HOLD_GRACE),
            (5, MAX_HOLD_GRACE),
        ];
        for (ticket, wait) in schedule {
            assert_eq!(callbacks.arm(now), ticket, "callback {ticket}");
            assert_eq!(
                callbacks.gives_up_at(),
                Some(now + wait),
                "callback {ticket}"
            );
            callbacks.deliver(now + wait.saturating_sub(Duration::from_millis(1)));
            assert!(callbacks.gives_up_at().is_some(), "not given up early");
            now += wait;
            callbacks.deliver(now);
            assert_eq!(callbacks.gives_up_at(), None, "given up at its grace");
        }
        let elapsed = now.saturating_duration_since(start);
        assert_eq!(
            elapsed,
            HOLD_GRACE * 7 + MAX_HOLD_GRACE * 2,
            "five frames in twenty-three seconds, not one a second"
        );

        // Two callbacks out in turn: the older one's `done` comes late.
        let older = callbacks.arm(now);
        now += MAX_HOLD_GRACE;
        callbacks.deliver(now);
        let current = callbacks.arm(now);
        callbacks.answered(older);
        assert_eq!(
            callbacks.gives_up_at(),
            Some(now + HOLD_GRACE),
            "an older `done` leaves the callback out, at the first grace: the compositor paces \
             the window again"
        );
        callbacks.answered(current);
        assert_eq!(callbacks.gives_up_at(), None, "its own `done` releases it");
        callbacks.arm(now);
        assert_eq!(
            callbacks.gives_up_at(),
            Some(now + HOLD_GRACE),
            "an answered window is paced again"
        );
        assert_eq!(grace(u32::MAX), MAX_HOLD_GRACE, "no overflow");
    }

    /// A surface is on the first output it entered that still exists.
    #[test]
    fn a_removed_output_names_no_display() {
        let live = |output: u32| output != 7;
        assert_eq!(first_live(&[7, 9], live), Some(9));
        assert_eq!(last_live(&[9, 11, 7], live), Some(11));
        assert_eq!(first_live(&[7], live), None);
        assert_eq!(first_live::<u32>(&[], live), None);
    }
}
