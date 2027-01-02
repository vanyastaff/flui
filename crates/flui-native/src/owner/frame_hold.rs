//! How long a window's next frame is held back, and when the loop wakes for it.
//!
//! A frame that starts while nothing can take its present ends in a wait inside
//! the present, or inside the swap chain's next image, on the thread that takes
//! input: every other window waits with it, and what the frame shows was read a
//! refresh before it is seen. So a desktop host holds the frame back instead,
//! until the system takes another (ADR-0495):
//!
//! - Wayland: the frame before it is committed, and the frame callback its present
//!   carried is answered;
//! - X11: the server completed enough of the window's presents;
//! - Win32: the swap chain's own signal gives room for one;
//! - macOS: the window server took the present before it out of the window's Metal
//!   layer, by the refreshes counted from the last one that Metal showed.
//!
//! A frame with room starts as late as the frames before it say it may, so that it
//! shows the newest input ([`super::frame_lead`], ADR-0514).
//!
//! A system that stops answering does not hold a frame for ever: the frame goes
//! ahead once its [`grace`] is over, and each one that did so without an answer
//! doubles the grace of the next.

#![forbid(unsafe_code)]

use std::time::Duration;

use web_time::Instant;

use super::frame_lead::Start;
#[cfg(any(room_host, test))]
use super::frame_lead::{ChainState, FrameLead, StartQuery};
use super::frame_pace::FramePace;
#[cfg(any(room_host, test))]
use super::frame_times::Took;

/// How long a frame waits for a system that answered the last one.
pub(crate) const HOLD_GRACE: Duration = Duration::from_secs(1);

/// The longest a frame waits: the grace after enough of them in a row went
/// ahead unanswered.
pub(crate) const MAX_HOLD_GRACE: Duration = Duration::from_secs(8);

/// The schedule graces follow: the one every surface that shows nothing backs
/// off on, from [`HOLD_GRACE`] to [`MAX_HOLD_GRACE`].
const GRACES: flui_platform::Backoff = flui_platform::Backoff::new(HOLD_GRACE, MAX_HOLD_GRACE);

/// The grace of a frame held after `unanswered` others in a row went ahead
/// without an answer: [`HOLD_GRACE`] doubled once per such frame, at most
/// [`MAX_HOLD_GRACE`].
pub(crate) fn grace(unanswered: u32) -> Duration {
    GRACES.delay(unanswered)
}

/// When a frame asked of a window now goes through, ordered from the
/// soonest: the first of several windows is their minimum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum FrameHold {
    /// At once: nothing holds the window's next frame back.
    Free,
    /// Once its grace is over at this instant, or sooner, when the system
    /// answers.
    Until(Instant),
    /// Only once the system says so: a Wayland compositor has not configured
    /// the window, or suspended it. What it sends wakes the loop.
    #[cfg(any(wayland_host, test))]
    Compositor,
}

/// When the loop wakes for the wake deadline `deadline`, which it serves
/// by asking every window for a frame, where `first` is the soonest
/// [`FrameHold`] of its windows (`None`: it holds none): at the deadline,
/// but not before a window lets a frame through, and not at all while
/// only the compositor can release one. A deadline the loop wakes for
/// later is still armed and delivered then. A deadline that moves on each
/// answer, as the runtime's in-flight floor does while a raster thread holds a
/// frame, would otherwise wake the loop at its own pace for frames no window
/// delivers.
#[cfg(any(windows, linux_host, test))]
pub(crate) fn deadline_wake(
    deadline: Option<Instant>,
    first: Option<FrameHold>,
) -> Option<Instant> {
    let deadline = deadline?;
    match first {
        None | Some(FrameHold::Free) => Some(deadline),
        Some(FrameHold::Until(released)) => Some(deadline.max(released)),
        #[cfg(any(wayland_host, test))]
        Some(FrameHold::Compositor) => None,
    }
}

/// The wait of one window's frames for its swap chain.
#[cfg(any(room_host, test))]
#[derive(Clone, Debug, Default)]
pub(crate) struct RoomWait {
    /// When the frame held back goes ahead without room.
    until: Option<Instant>,
    /// How many frames in a row went ahead so.
    unanswered: u32,
    /// How long before its refresh a frame with room starts.
    lead: FrameLead,
    /// From when on the last frame asked for keeps to its window's pace; `None` where it waits
    /// for no chain, and nothing keeps it to a refresh.
    paced_from: Option<Instant>,
}

#[cfg(any(room_host, test))]
impl RoomWait {
    /// What holds back a frame asked for at `now`, by what the host `asked` with, after
    /// those before it `took` so long. Room ends a wait for it and its backoff, and the
    /// frame starts at its time; without room the first call starts the grace, which the
    /// later ones keep.
    pub(crate) fn hold(
        &mut self,
        start_query: StartQuery,
        took: impl IntoIterator<Item = Took>,
        now: Instant,
    ) -> FrameHold {
        for (ticket, needed) in took {
            self.lead.took(ticket, needed);
        }
        let paced = start_query.chain != ChainState::Unawaited;
        let until = if let Some(starts) = self.lead.asked(start_query, now) {
            self.until = None;
            self.unanswered = 0;
            starts
        } else {
            let unanswered = self.unanswered;
            *self.until.get_or_insert_with(|| now + grace(unanswered))
        };
        self.paced_from = paced.then_some(until);
        if until <= now {
            FrameHold::Free
        } else {
            FrameHold::Until(until)
        }
    }

    /// The refresh the frame held back is to be seen at, where that is known
    /// ([`FrameLead::due`]).
    #[cfg(any(room_host, test))]
    pub(crate) fn due(&self) -> Option<Instant> {
        self.lead.due()
    }

    /// Whether the chain has a word to say to the frame held back, or its time alone
    /// ends the wait ([`FrameLead::awaits_chain`]).
    #[cfg(any(windows, test))]
    pub(crate) fn awaits_chain(&self) -> bool {
        self.lead.awaits_chain()
    }

    /// Whether the frame held back starts now where the host waits by a coarse clock
    /// ([`FrameLead::starts_early`]).
    #[cfg(windows)]
    pub(crate) fn starts_early(&self) -> bool {
        self.lead.starts_early()
    }

    /// The frame starts at `now`, in a window of that `pace`, where its display's period is
    /// known. One that waits for no chain, or that starts before its time as those under a menu
    /// do, does not keep to it: it says nothing of when the next one follows.
    pub(crate) fn start_frame(&mut self, pace: Option<FramePace>, now: Instant) -> FrameStart {
        let overrun = self.until.take().is_some();
        self.unanswered = self.unanswered.saturating_add(u32::from(overrun));
        FrameStart {
            overrun,
            start: self.lead.start_frame(overrun, pace),
            pace,
            paced: self.paced_from.is_some_and(|from| from <= now),
        }
    }
}

/// How a window's frame started.
#[cfg(any(lead_host, test))]
#[derive(Clone, Copy, Debug)]
pub(crate) struct FrameStart {
    /// It went ahead without room, having waited its grace out unanswered.
    #[cfg_attr(
        not(any(windows, test)),
        expect(
            dead_code,
            reason = "a Linux display server counts the presents itself"
        )
    )]
    pub(crate) overrun: bool,
    pub(crate) start: Option<Start>,
    /// How often the window's frames are to follow one another; `None` where its display's period
    /// is unknown.
    pub(crate) pace: Option<FramePace>,
    /// Whether the frame keeps to that pace, and not to no refresh at all.
    pub(crate) paced: bool,
}

/// Which steps of a live resize wait until the display shows what a swap chain
/// holds: each one, for as long as it answers. After a wait in vain the next step
/// goes without, after another the next three, up to [`Self::MOST_SKIPPED`]. An
/// answer, and another chain, start over from the default.
#[cfg(any(windows, test))]
#[derive(Debug, Default)]
pub(crate) struct ShownWait {
    /// The steps to go without a wait.
    skips: u32,
    /// How many go without after the last wait in vain.
    skipped: u32,
}

#[cfg(any(windows, test))]
impl ShownWait {
    const MOST_SKIPPED: u32 = 63;

    /// Whether a step waits now.
    pub(crate) fn is_due(&self) -> bool {
        self.skips == 0
    }

    /// A step ended without a wait.
    pub(crate) fn on_step_skipped(&mut self) {
        self.skips = self.skips.saturating_sub(1);
    }

    /// A wait ended out of time.
    pub(crate) fn in_vain(&mut self) {
        self.skipped = (self.skipped * 2 + 1).min(Self::MOST_SKIPPED);
        self.skips = self.skipped;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A wake deadline wakes the loop no sooner than a window lets a
    /// frame through: at once for a window nothing holds or with no
    /// window, at the end of a callback's grace for one whose callback
    /// is out, and never by time for one only the compositor releases.
    /// Several windows are released by the first of them.
    #[test]
    fn a_wake_deadline_waits_for_a_window_to_take_its_frame() {
        let now = Instant::now();
        let ms = Duration::from_millis;
        let deadline = Some(now + ms(50));
        let grace = now + ms(1_000);
        let first = |holds: &[FrameHold]| holds.iter().copied().min();
        for (case, deadline, holds, expected) in [
            ("no deadline", None, vec![FrameHold::Free], None),
            ("no window", deadline, vec![], deadline),
            ("a free window", deadline, vec![FrameHold::Free], deadline),
            (
                "a callback out",
                deadline,
                vec![FrameHold::Until(grace)],
                Some(grace),
            ),
            (
                "a callback given up before the deadline",
                deadline,
                vec![FrameHold::Until(now)],
                deadline,
            ),
            (
                "a suspended or unconfigured window",
                deadline,
                vec![FrameHold::Compositor],
                None,
            ),
            (
                "a held window beside a free one",
                deadline,
                vec![FrameHold::Until(grace), FrameHold::Free],
                deadline,
            ),
            (
                "a held window beside a suspended one",
                deadline,
                vec![FrameHold::Compositor, FrameHold::Until(grace)],
                Some(grace),
            ),
            (
                "two callbacks out",
                deadline,
                vec![FrameHold::Until(grace + ms(500)), FrameHold::Until(grace)],
                Some(grace),
            ),
        ] {
            assert_eq!(deadline_wake(deadline, first(&holds)), expected, "{case}");
        }
    }

    /// The chain as a frame of a window whose display has no known pace finds it.
    fn chain(room: bool) -> StartQuery {
        StartQuery {
            chain: ChainState::Holds {
                presents: 2 - u32::from(room),
                room,
            },
            refreshed: None,
            left: None,
            taken_before: Duration::ZERO,
            wanted: None,
            drawn_between: false,
        }
    }

    /// A frame starts at once with room and waits without it, for one grace
    /// however often it is asked for; a frame that went ahead without room
    /// doubles the next grace, up to the ceiling, and room ends the backoff.
    /// Red-check: start the grace again at each ask, and a window whose
    /// animation asks every turn never gets its frame.
    /// ```diff
    /// src/owner/frame_hold.rs
    /// -            *self.until.get_or_insert_with(|| now + grace(unanswered))
    /// +            *self.until.insert(now + grace(unanswered))
    /// ```
    #[test]
    fn a_frame_waits_for_room_as_long_as_its_grace() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let mut wait = RoomWait::default();
        let hold = |wait: &mut RoomWait, room, now| wait.hold(chain(room), [], now);
        assert_eq!(hold(&mut wait, true, start), FrameHold::Free, "room");
        assert!(!wait.start_frame(None, start).overrun);

        let mut now = start;
        for expected in [1, 2, 4, 8, 8].map(Duration::from_secs) {
            let until = FrameHold::Until(now + expected);
            assert_eq!(hold(&mut wait, false, now), until);
            assert_eq!(
                hold(&mut wait, false, now + ms(500)),
                until,
                "asked again: the same grace"
            );
            now += expected;
            assert_eq!(
                hold(&mut wait, false, now),
                FrameHold::Free,
                "it goes ahead"
            );
            assert!(wait.start_frame(None, now).overrun, "without room");
        }
        assert_eq!(hold(&mut wait, true, now), FrameHold::Free);
        assert!(!wait.start_frame(None, now).overrun);
        assert_eq!(
            hold(&mut wait, false, now),
            FrameHold::Until(now + HOLD_GRACE),
            "room ended the backoff"
        );
        assert_eq!(
            hold(&mut wait, true, now + ms(3)),
            FrameHold::Free,
            "room ends a wait"
        );
    }

    /// A frame with room waits for its time, which is no grace: it starts then with the
    /// room it had, and the next one that finds none has its whole grace.
    /// Red-check: keep the time for the end of a grace, and a frame that started as late
    /// as it should doubles the next grace.
    /// ```diff
    /// src/owner/frame_hold.rs
    /// -            self.until = None;
    /// +            self.until = Some(starts);
    /// ```
    #[test]
    fn a_frame_with_room_waits_for_its_time_alone() {
        let (start, refresh) = (Instant::now(), Duration::from_millis(10));
        let mut wait = RoomWait::default();
        let asked = |presents, refreshed| StartQuery {
            chain: ChainState::Holds {
                presents,
                room: true,
            },
            refreshed: Some(refreshed),
            left: None,
            taken_before: Duration::ZERO,
            wanted: Some(refreshed),
            drawn_between: false,
        };
        assert_eq!(wait.hold(asked(0, start), [], start), FrameHold::Free);
        assert!(
            !wait
                .start_frame(Some(FramePace::of(refresh, false)), start)
                .overrun
        );
        let next = start + refresh;
        let FrameHold::Until(late) = wait.hold(asked(1, next), [], next) else {
            panic!("it starts late in the refresh");
        };
        assert!((next..=next + refresh).contains(&late));
        assert_eq!(wait.hold(asked(0, late), [], late), FrameHold::Free);
        assert!(
            !wait
                .start_frame(Some(FramePace::of(refresh, false)), late)
                .overrun
        );
        assert_eq!(
            wait.hold(chain(false), [], late),
            FrameHold::Until(late + HOLD_GRACE)
        );
    }

    /// On a machine that saves energy, only a frame that waits for its chain and starts at its
    /// time keeps to the window's pace. One that does not leaves what the window's frames taught
    /// as it is.
    /// Red-check: say of each frame that it is paced, and so are one that waits for nothing and
    /// one that starts under a menu before its time.
    /// ```diff
    /// src/owner/frame_hold.rs
    /// -            paced: self.paced_from.is_some_and(|from| from <= now),
    /// +            paced: true,
    /// ```
    /// refresh, and the frame after such a one starts as if none before was known.
    #[test]
    fn a_frame_that_keeps_to_no_refresh_is_not_paced_and_teaches_nothing() {
        let refresh = Duration::from_millis(7);
        let (saving, first) = (FramePace::of(refresh, true), Instant::now());
        let mut wait = RoomWait::default();
        let mut taught = None;
        // The window's frames, one for each two refreshes and of a millisecond each: how long
        // after a refresh one is to start, and whether it is paced where it starts then or at
        // once.
        let mut frame = |number: u32, state, at_once: bool| {
            let refreshed = first + refresh * 2 * number;
            let start_query = StartQuery {
                chain: state,
                refreshed: Some(refreshed),
                wanted: Some(refreshed),
                ..chain(true)
            };
            let hold = wait.hold(start_query, taught.take(), refreshed);
            let time = if let FrameHold::Until(until) = hold {
                until
            } else {
                refreshed
            };
            let frame_start =
                wait.start_frame(Some(saving), if at_once { refreshed } else { time });
            taught = (frame_start.start).map(|start| (start.ticket, Duration::from_millis(1)));
            assert_eq!(frame_start.pace, Some(saving), "the window's own pace");
            (time - refreshed, frame_start.paced)
        };
        let empty = ChainState::Holds {
            presents: 0,
            room: true,
        };
        for number in 0..100 {
            frame(number, empty, false);
        }
        let (waits, paced) = frame(100, empty, false);
        assert!(waits > refresh && paced, "{waits:?}, {paced}");
        let unawaited = frame(101, ChainState::Unawaited, false);
        assert_eq!(unawaited, (Duration::ZERO, false));
        frame(102, empty, false); // As after a rest: nothing tells what is on the screen.
        for (number, at_once) in [(103, true), (104, false)] {
            let (waits, paced) = frame(number, empty, at_once);
            assert!(waits > refresh / 2, "{number}: {waits:?}");
            assert_eq!(paced, !at_once, "{number}");
        }
    }

    /// While the display does not answer, fewer and fewer steps of a drag wait for
    /// it, so a chain that lost a signal does not hold back every one, and none
    /// goes without for ever.
    /// Red-check: let every step wait, and three hundred of them wait as often.
    /// ```diff
    /// src/owner/frame_hold.rs
    /// -        self.skips == 0
    /// +        true
    /// ```
    #[test]
    fn steps_the_display_does_not_answer_wait_less_and_less() {
        let mut wait = ShownWait::default();
        let waited = (0..300).filter(|_| {
            let due = wait.is_due();
            if due {
                wait.in_vain();
            } else {
                wait.on_step_skipped();
            }
            due
        });
        let every_64 = [126, 190, 254];
        let expected = [0, 2, 6, 14, 30, 62].into_iter().chain(every_64);
        assert!(waited.eq(expected));
    }
}
