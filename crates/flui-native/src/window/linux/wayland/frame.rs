//! When a Wayland window delivers the frame it was asked for: once the
//! compositor has shown the last one (its frame callback's `done`), or
//! once that callback is given up.
//!
//! The raster thread arms the callback just before it presents, and the
//! present's commit carries it to the compositor. A present that is
//! skipped (an outdated surface, a zero size) commits nothing, so its
//! callback never comes: after its grace the window stops waiting for it.
//! A window the compositor does not draw, without saying so, sends no `done`
//! either, so its callbacks go unanswered one after another: each one the
//! window gives up doubles the grace of the next, from [`CALLBACK_GRACE`]
//! up to [`MAX_CALLBACK_GRACE`], so an unpaced window is asked for a frame
//! less and less often, down to once per ceiling, and never polled. The
//! first `done` the compositor sends ends the backoff: the window is paced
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

use crate::owner::linux::wayland::wait::FrameHold;

/// How long a window waits for a frame callback before it gives it up,
/// while the compositor answered the last one.
pub(crate) const CALLBACK_GRACE: Duration = Duration::from_secs(1);

/// The longest a window waits for a frame callback: the grace after enough
/// callbacks in a row went unanswered.
pub(crate) const MAX_CALLBACK_GRACE: Duration = Duration::from_secs(8);

/// The schedule a window's callback graces follow: the one every surface that
/// shows nothing backs off on, from [`CALLBACK_GRACE`] to
/// [`MAX_CALLBACK_GRACE`].
const GRACES: flui_platform::Backoff =
    flui_platform::Backoff::new(CALLBACK_GRACE, MAX_CALLBACK_GRACE);

/// The grace of a callback armed after `unanswered` callbacks in a row were
/// given up: [`CALLBACK_GRACE`] doubled once per callback given up, at most
/// [`MAX_CALLBACK_GRACE`].
pub(crate) fn grace(unanswered: u32) -> Duration {
    GRACES.delay(unanswered)
}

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
    unanswered: u32,
}

impl Callbacks {
    /// The instant the window gives up the callback that is out.
    pub(crate) fn gives_up_at(&self) -> Option<Instant> {
        self.out.map(|out| out.armed + out.grace)
    }

    /// Arm a callback at `now` unless one still holds the window back: the
    /// ticket the callback carries to its `done`, or `None` when the window
    /// still waits on the one out.
    pub(crate) fn arm(&mut self, now: Instant) -> Option<u64> {
        if self.gives_up_at().is_some_and(|until| now < until) {
            return None;
        }
        // A ticket per present: a window would present for longer than the
        // universe lasts before the count saturated, and two equal tickets
        // then only release a callback a little early.
        self.issued = self.issued.saturating_add(1);
        self.out = Some(Out {
            armed: now,
            ticket: self.issued,
            grace: grace(self.unanswered),
        });
        Some(self.issued)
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

    /// The window delivers a frame at `now`: a callback out past its grace is
    /// given up, and the next one waits twice as long, up to the ceiling.
    pub(crate) fn deliver(&mut self, now: Instant) {
        if self.gives_up_at().is_some_and(|until| now >= until) {
            self.out = None;
            self.unanswered = self.unanswered.saturating_add(1);
        }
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
/// takes. A frame under way holds the next one back for this time at most.
pub(crate) const CONFIGURE_COMMIT_GRACE: Duration = Duration::from_millis(100);

/// Where the newest configure is on its way to the commit that applies it.
///
/// A configure that only sizes the window is acknowledged when the frame that
/// lays out at its size starts, and that frame's present commits it: the
/// compositor takes the new size with a buffer drawn at it. Acknowledged
/// earlier, the present of a frame already under way would carry it with a
/// buffer of the old size; committed on its own, the buffer the window last
/// drew would show stretched, and the commit would take the frame callback
/// the next present armed. So while a configure waits, no frame starts until
/// the frame under way has presented, or its renderer said it never will
/// ([`Self::frames_settled`]; the app runner builds one frame of a
/// compositor-paced window at a time, ADR-0356). With a viewport, a configure
/// no frame takes up within [`CONFIGURE_COMMIT_GRACE`] is committed without
/// one; a frame that neither presents nor settles holds the next for that
/// grace at most.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ConfigureCommit {
    stage: Stage,
    /// When the window last started a frame that has not presented or
    /// settled yet.
    frame_out: Option<Instant>,
}

/// The newest configure's stage ([`ConfigureCommit`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Stage {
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
        let since = match self.stage {
            Stage::Committed => viewported.then_some(now),
            Stage::Held { since, .. } | Stage::Acknowledged { since } => since,
        };
        self.stage = Stage::Held { serial, since };
    }

    /// No frame the window started is on its way to a present any more: the
    /// renderer settled the last one without one. A configure that waits
    /// holds no frame back.
    pub(crate) fn frames_settled(&mut self) {
        self.frame_out = None;
    }

    /// A configure the window acknowledged and commits itself: nothing waits.
    pub(crate) fn settle(&mut self) {
        self.stage = Stage::Committed;
    }

    /// Whether a configure waits at `now` for the frame under way to present
    /// before the next frame may start.
    pub(crate) fn holds_frame(self, now: Instant) -> bool {
        matches!(self.stage, Stage::Held { .. })
            && self
                .frame_out
                .is_some_and(|started| now < started + CONFIGURE_COMMIT_GRACE)
    }

    /// When the loop wakes for the configure: at its deadline, or once the
    /// frame under way that holds the next one back has had its grace,
    /// whichever comes first.
    pub(crate) fn wake_at(self, now: Instant) -> Option<Instant> {
        let frame_free = match self.stage {
            Stage::Held { .. } => self
                .frame_out
                .map(|started| started + CONFIGURE_COMMIT_GRACE)
                .filter(|free| *free > now),
            Stage::Committed | Stage::Acknowledged { .. } => None,
        };
        match (self.deadline(), frame_free) {
            (Some(deadline), Some(free)) => Some(deadline.min(free)),
            (deadline, free) => deadline.or(free),
        }
    }

    /// A frame starts at `now`: the serial to acknowledge for it, if a
    /// configure waits.
    pub(crate) fn frame_starts(&mut self, now: Instant) -> Option<u32> {
        self.frame_out = Some(now);
        self.release()
    }

    /// The serial of the configure that waits, acknowledged now for a commit
    /// the caller makes.
    pub(crate) fn release(&mut self) -> Option<u32> {
        let Stage::Held { serial, since } = self.stage else {
            return None;
        };
        self.stage = Stage::Acknowledged { since };
        Some(serial)
    }

    /// A frame presents: its commit applies the configure acknowledged for
    /// it, and no frame is out. One held is not acknowledged yet, and waits
    /// on.
    pub(crate) fn presented(&mut self) {
        self.frame_out = None;
        self.committed();
    }

    /// A commit is made: it applies the configure acknowledged.
    pub(crate) fn committed(&mut self) {
        if let Stage::Acknowledged { .. } = self.stage {
            self.stage = Stage::Committed;
        }
    }

    /// The instant the window commits the configure without a frame; `None`
    /// for one only a frame commits.
    pub(crate) fn deadline(self) -> Option<Instant> {
        match self.stage {
            Stage::Committed => None,
            Stage::Held { since, .. } | Stage::Acknowledged { since } => {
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
        let overdue = match std::mem::take(&mut self.stage) {
            Stage::Held { serial, .. } => Overdue::Held(serial),
            Stage::Acknowledged { .. } => Overdue::Acknowledged,
            Stage::Committed => return None,
        };
        Some(overdue)
    }
}

/// What decides whether a window delivers a frame.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Pacing {
    /// A frame was asked for.
    pub(crate) asked: bool,
    /// The compositor configured the window.
    pub(crate) configured: bool,
    /// The compositor does not show the window.
    pub(crate) suspended: bool,
    /// When the frame callback that is out is given up
    /// ([`Callbacks::gives_up_at`]).
    pub(crate) callback_until: Option<Instant>,
}

impl Pacing {
    /// Whether the window delivers its frame now.
    pub(crate) fn due(self, now: Instant) -> bool {
        self.asked
            && self.configured
            && !self.suspended
            && self.callback_until.is_none_or(|until| now >= until)
    }

    /// When the window gives up the callback that holds its frame back;
    /// `None` with nothing armed, nothing asked for, or while the window
    /// is not shown, whose frame waits for the compositor instead.
    pub(crate) fn gives_up_at(self) -> Option<Instant> {
        self.callback_until
            .filter(|_| self.asked && !self.suspended)
    }

    /// What holds back a frame asked of the window now, whether or not one
    /// is: the compositor while it has not configured the window or keeps
    /// it suspended, else the callback that is out until its grace.
    pub(crate) fn hold(self) -> FrameHold {
        if !self.configured || self.suspended {
            FrameHold::Compositor
        } else {
            self.callback_until
                .map_or(FrameHold::Free, FrameHold::Until)
        }
    }
}

/// The first output in `entered` (the order a surface entered them) the
/// compositor still announces: one removed while the surface was on it
/// sends the surface no `leave`.
pub(crate) fn first_live<T: Copy>(entered: &[T], live: impl Fn(T) -> bool) -> Option<T> {
    entered.iter().copied().find(|output| live(*output))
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
        assert_eq!(callbacks.arm(now), Some(1), "armed with the first ticket");
        assert_eq!(callbacks.arm(now + ms(900)), None, "still waiting on it");
        assert_eq!(callbacks.gives_up_at(), Some(now + CALLBACK_GRACE));
        let pacing = |asked, callback_until| Pacing {
            asked,
            configured: true,
            suspended: false,
            callback_until,
        };
        let until = callbacks.gives_up_at();
        assert_eq!(pacing(true, until).gives_up_at(), until);
        assert_eq!(
            pacing(false, until).gives_up_at(),
            None,
            "no frame asked for"
        );
        assert_eq!(pacing(true, None).gives_up_at(), None);
        assert!(pacing(true, None).due(now));
        assert!(!pacing(true, until).due(now), "the callback holds it");
        assert!(
            pacing(true, until).due(now + CALLBACK_GRACE),
            "given up at the grace"
        );
        assert!(!pacing(false, None).due(now), "nothing asked for");
        let unconfigured = Pacing {
            configured: false,
            ..pacing(true, None)
        };
        assert!(!unconfigured.due(now));
        // A frame asked of the window waits, whether or not one is, for the
        // callback out, and for the compositor while it is unconfigured.
        assert_eq!(pacing(false, None).hold(), FrameHold::Free);
        assert_eq!(
            pacing(false, until).hold(),
            FrameHold::Until(now + CALLBACK_GRACE)
        );
        assert_eq!(unconfigured.hold(), FrameHold::Compositor);
    }

    /// A configure the window draws for is acknowledged when the next frame
    /// starts and committed by that frame's present; the newest of several
    /// replaces the older ones and keeps the oldest one's deadline; while one
    /// waits, no frame starts until the frame under way presented, for the
    /// grace at most; one that no frame takes up, or whose frame never
    /// presents, is committed without a frame once its grace is over.
    #[test]
    fn a_configure_is_acknowledged_by_the_next_frame_and_committed_by_its_present() {
        let now = Instant::now();
        let ms = Duration::from_millis;
        let mut configure = ConfigureCommit::default();
        assert_eq!(configure.deadline(), None, "nothing waits");
        assert_eq!(configure.frame_starts(now), None, "no configure to take up");
        assert!(!configure.holds_frame(now), "nothing waits on that frame");

        configure.hold(7, now, true);
        assert!(
            configure.holds_frame(now + ms(5)),
            "the frame under way would carry it at the old size"
        );
        configure.committed();
        assert_eq!(
            configure.release(),
            Some(7),
            "a commit of another kind leaves it held"
        );
        configure.hold(7, now, true);
        configure.presented();
        assert!(
            !configure.holds_frame(now + ms(5)),
            "the frame under way presented"
        );
        configure.hold(8, now + ms(10), true);
        assert_eq!(
            configure.deadline(),
            Some(now + CONFIGURE_COMMIT_GRACE),
            "the oldest configure sets the deadline"
        );
        assert_eq!(
            configure.frame_starts(now + ms(20)),
            Some(8),
            "the newest is acknowledged"
        );
        assert_eq!(configure.release(), None, "once");
        configure.presented();
        assert_eq!(configure.deadline(), None, "its present commits it");

        configure.hold(9, now + ms(30), true);
        configure.frame_starts(now + ms(30));
        configure.hold(10, now + ms(40), true);
        assert!(configure.holds_frame(now + ms(40)));
        assert!(
            !configure.holds_frame(now + ms(30) + CONFIGURE_COMMIT_GRACE),
            "a frame that never presents holds the next for the grace at most"
        );
        assert_eq!(
            configure.wake_at(now + ms(40)),
            Some(now + ms(30) + CONFIGURE_COMMIT_GRACE),
            "the loop wakes when the frame under way stops holding the next"
        );
        assert_eq!(
            configure.wake_at(now + ms(30) + CONFIGURE_COMMIT_GRACE),
            configure.deadline(),
            "a hold that ended wakes nothing at once"
        );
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
        configure.frame_starts(now + ms(99));
        assert_eq!(
            configure.take_overdue(now + CONFIGURE_COMMIT_GRACE),
            Some(Overdue::Acknowledged),
            "its frame never presented"
        );
        assert_eq!(configure.take_overdue(now + CONFIGURE_COMMIT_GRACE), None);

        configure.hold(12, now, true);
        configure.settle();
        assert_eq!(configure.deadline(), None, "committed by the window itself");
    }

    /// A frame its renderer settled without a present holds no configure
    /// back; a configure of a window without a viewport has no deadline: it
    /// is never acknowledged while another frame is out, and the next frame
    /// takes it up however late.
    #[test]
    fn a_settled_frame_holds_no_configure_and_without_a_viewport_only_a_frame_commits() {
        let now = Instant::now();
        let ms = Duration::from_millis;
        let mut configure = ConfigureCommit::default();
        assert_eq!(configure.frame_starts(now), None, "an empty frame starts");
        configure.hold(1, now + ms(5), true);
        assert!(
            configure.holds_frame(now + ms(5)),
            "the frame under way may still present"
        );
        configure.frames_settled();
        assert!(
            !configure.holds_frame(now + ms(5)),
            "it settled without a present"
        );
        assert_eq!(
            configure.wake_at(now + ms(5)),
            Some(now + ms(5) + CONFIGURE_COMMIT_GRACE),
            "only the deadline wakes the loop"
        );
        assert_eq!(configure.frame_starts(now + ms(6)), Some(1));
        configure.presented();

        let _none = configure.frame_starts(now + ms(10));
        configure.hold(2, now + ms(10), false);
        let late = now + ms(10) + CONFIGURE_COMMIT_GRACE * 10;
        assert_eq!(configure.deadline(), None, "only a frame commits it");
        assert_eq!(
            configure.take_overdue(late),
            None,
            "never acknowledged while the frame under way may present"
        );
        assert!(
            !configure.holds_frame(now + ms(10) + CONFIGURE_COMMIT_GRACE),
            "the frame under way holds the next for the grace at most"
        );
        assert_eq!(configure.wake_at(late), None, "nothing to wake for");
        assert_eq!(
            configure.frame_starts(late),
            Some(2),
            "the next frame takes it up"
        );
        configure.hold(3, late, false);
        assert_eq!(
            configure.deadline(),
            None,
            "a newer configure keeps the older one's lack of a deadline"
        );
    }

    /// An occluded window (the compositor suspended it) is given no frame
    /// and gives up no callback, however long it waits; the frame asked
    /// for is delivered once the compositor shows the window again.
    #[test]
    fn an_occluded_window_holds_its_frame_until_it_is_shown() {
        let now = Instant::now();
        let long_ago = now.checked_sub(CALLBACK_GRACE * 5);
        let occluded = Pacing {
            asked: true,
            configured: true,
            suspended: true,
            callback_until: long_ago.map(|armed| armed + CALLBACK_GRACE),
        };
        assert!(!occluded.due(now), "past the grace, still occluded");
        assert_eq!(occluded.gives_up_at(), None, "no wake for a grace");
        assert_eq!(
            occluded.hold(),
            FrameHold::Compositor,
            "the compositor shows it"
        );
        let unarmed = Pacing {
            callback_until: None,
            ..occluded
        };
        assert!(!unarmed.due(now), "nothing armed, still occluded");
        let shown = Pacing {
            suspended: false,
            ..occluded
        };
        assert!(shown.due(now), "shown again: the kept frame goes out");
    }

    /// A window whose callbacks go unanswered is asked for frames less and
    /// less often: each callback it gives up doubles the next one's grace up
    /// to the ceiling, and the compositor's first `done` ends the backoff. A
    /// `done` of an older callback ends it too, but never releases the one
    /// out now. Red-check: keep `grace(0)` for every callback and the
    /// window is asked for a frame once a second forever; release the
    /// callback out on any `done` and the stale one lets the next frame go
    /// before the compositor showed the last.
    #[test]
    fn unanswered_callbacks_back_off_to_the_ceiling_until_one_is_answered() {
        let start = Instant::now();
        let mut callbacks = Callbacks::default();
        let mut now = start;
        // (callback, the grace it gets)
        let schedule = [
            (1, CALLBACK_GRACE),
            (2, CALLBACK_GRACE * 2),
            (3, CALLBACK_GRACE * 4),
            (4, MAX_CALLBACK_GRACE),
            (5, MAX_CALLBACK_GRACE),
        ];
        for (ticket, wait) in schedule {
            assert_eq!(callbacks.arm(now), Some(ticket), "callback {ticket}");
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
            CALLBACK_GRACE * 7 + MAX_CALLBACK_GRACE * 2,
            "five frames in twenty-three seconds, not one a second"
        );

        // Two callbacks out in turn: the older one's `done` comes late.
        let older = callbacks.arm(now).expect("nothing out");
        now += MAX_CALLBACK_GRACE;
        callbacks.deliver(now);
        let current = callbacks.arm(now).expect("the older one was given up");
        callbacks.answered(older);
        assert_eq!(
            callbacks.gives_up_at(),
            Some(now + CALLBACK_GRACE),
            "an older `done` leaves the callback out, at the first grace: the compositor paces \
             the window again"
        );
        callbacks.answered(current);
        assert_eq!(callbacks.gives_up_at(), None, "its own `done` releases it");
        callbacks.arm(now);
        assert_eq!(
            callbacks.gives_up_at(),
            Some(now + CALLBACK_GRACE),
            "an answered window is paced again"
        );
        assert_eq!(grace(u32::MAX), MAX_CALLBACK_GRACE, "no overflow");
    }

    /// A surface is on the first output it entered that still exists.
    #[test]
    fn a_removed_output_names_no_display() {
        let live = |output: u32| output != 7;
        assert_eq!(first_live(&[7, 9], live), Some(9));
        assert_eq!(first_live(&[7], live), None);
        assert_eq!(first_live::<u32>(&[], live), None);
    }
}
