//! How long a window's next frame is held back, and when the loop wakes for it.
//!
//! A frame that starts while nothing can take its present ends in a wait inside
//! the present, or inside the swap chain's next image, on the thread that takes
//! input: every other window waits with it, and what the frame shows was read a
//! refresh before it is seen. So a desktop host holds the frame back instead,
//! until the system says it takes another (ADR-0495):
//!
//! - Wayland: the frame callback the last present carried is answered;
//! - X11: the server completed enough of the window's presents;
//! - Win32: the swap chain's own signal gives room for one.
//!
//! A system that stops answering does not hold a frame for ever: the frame goes
//! ahead once its [`grace`] is over, and each one that did so without an answer
//! doubles the grace of the next.

#![forbid(unsafe_code)]

use std::time::Duration;

use web_time::Instant;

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

/// The wait of one window's frames for room in its swap chain.
#[cfg(any(windows, x11_host, test))]
#[derive(Debug, Default)]
pub(crate) struct RoomWait {
    /// When the frame held back goes ahead without room.
    until: Option<Instant>,
    /// How many frames in a row went ahead so.
    unanswered: u32,
}

#[cfg(any(windows, x11_host, test))]
impl RoomWait {
    /// What holds back a frame asked for at `now`, where the swap chain says
    /// whether it has `room` for the frame's present. Room ends a wait and its
    /// backoff; without it the first call starts the grace, which the later
    /// ones keep.
    pub(crate) fn hold(&mut self, room: bool, now: Instant) -> FrameHold {
        if room {
            *self = Self::default();
            return FrameHold::Free;
        }
        let unanswered = self.unanswered;
        let until = *self.until.get_or_insert_with(|| now + grace(unanswered));
        if until <= now {
            FrameHold::Free
        } else {
            FrameHold::Until(until)
        }
    }

    /// The frame starts. Answers whether it goes ahead without room, having
    /// waited its grace out unanswered.
    pub(crate) fn starts(&mut self) -> bool {
        let unanswered = self.until.take().is_some();
        self.unanswered = self.unanswered.saturating_add(u32::from(unanswered));
        unanswered
    }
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
    pub(crate) fn skips(&mut self) {
        self.skips = self.skips.saturating_sub(1);
    }

    /// A wait ended out of time.
    pub(crate) fn in_vain(&mut self) {
        self.skipped = (self.skipped * 2 + 1).min(Self::MOST_SKIPPED);
        self.skips = self.skipped;
    }
}

/// The room of a swap chain whose signal counts, as DXGI's does: a wait on it
/// takes room for one present, and the chain gives it back as a present leaves
/// it. A present made without a wait is paid for as it is made or by the next
/// frame that waits, or the chain would hold one present too many from then on.
#[cfg(any(windows, test))]
#[derive(Debug, Default)]
pub(crate) struct CountedRoom {
    /// The room taken and not used by a present; below zero, the presents made
    /// without a wait.
    taken: i64,
    /// What frames that went ahead without room left unpaid. It holds no later
    /// frame back, since the chain may never give it: it is taken when the
    /// chain has it to spare.
    unpaid: u64,
}

#[cfg(any(windows, test))]
impl CountedRoom {
    /// Whether the chain has room for one present, taking what is missing with
    /// `take`, which waits for nothing and answers whether it took room.
    pub(crate) fn has_room(&mut self, mut take: impl FnMut() -> bool) -> bool {
        while self.taken <= 0 {
            if !take() {
                return false;
            }
            self.took();
        }
        while self.unpaid > 0 && take() {
            self.took();
        }
        true
    }

    /// Whether no present is left in the chain, which `holds` so many: all its
    /// room is taken, with `take` as in [`Self::has_room`], and none is used.
    pub(crate) fn is_empty(&mut self, holds: u32, mut take: impl FnMut() -> bool) -> bool {
        while self.unpaid > 0 || self.taken < i64::from(holds) {
            if !take() {
                return false;
            }
            self.took();
        }
        true
    }

    /// A wait took room for one present: the next frame's, or, where that has
    /// some, what an earlier one left unpaid.
    pub(crate) fn took(&mut self) {
        if self.taken > 0 && self.unpaid > 0 {
            self.unpaid -= 1;
        } else {
            self.taken = self.taken.saturating_add(1);
        }
    }

    /// A present is made. One whose frame waited for nothing takes its room here
    /// with `take`, where the chain has it: such a frame may be followed by none
    /// that waits (a covered window's), and what the chain gives back meanwhile
    /// would add up past the most its signal counts, where the rest is lost.
    pub(crate) fn presents(&mut self, take: impl FnOnce() -> bool) {
        if self.taken > 0 || !take() {
            self.taken = self.taken.saturating_sub(1);
        }
    }

    /// The chain holds `by` presents fewer than it did and takes back none of the
    /// room it gave: that much is taken from it, for no present, before the next
    /// frame starts.
    pub(crate) fn holds_fewer(&mut self, by: u32) {
        self.taken = self.taken.saturating_sub(i64::from(by));
    }

    /// A frame goes ahead without room: what its present lacks stays unpaid.
    pub(crate) fn overrun(&mut self) {
        if self.taken <= 0 {
            self.unpaid = self.unpaid.saturating_add(self.taken.abs_diff(1));
            self.taken = 1;
        }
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

    /// A frame starts at once with room and waits without it, for one grace
    /// however often it is asked for; a frame that went ahead without room
    /// doubles the next grace, up to the ceiling, and room ends the backoff.
    /// Red-check: start the grace again at each ask, and a window whose
    /// animation asks every turn never gets its frame.
    #[test]
    fn a_frame_waits_for_room_as_long_as_its_grace() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let mut wait = RoomWait::default();
        assert_eq!(wait.hold(true, start), FrameHold::Free, "room");
        assert!(!wait.starts());

        let mut now = start;
        for expected in [1, 2, 4, 8, 8].map(Duration::from_secs) {
            let until = now + expected;
            assert_eq!(wait.hold(false, now), FrameHold::Until(until));
            assert_eq!(
                wait.hold(false, now + ms(500)),
                FrameHold::Until(until),
                "asked again: the same grace"
            );
            assert_eq!(wait.hold(false, until), FrameHold::Free, "it goes ahead");
            assert!(wait.starts(), "without room");
            now = until;
        }
        assert_eq!(wait.hold(true, now), FrameHold::Free);
        assert!(!wait.starts());
        assert_eq!(
            wait.hold(false, now),
            FrameHold::Until(now + HOLD_GRACE),
            "room ended the backoff"
        );
        assert_eq!(
            wait.hold(true, now + ms(3)),
            FrameHold::Free,
            "room ends a wait"
        );
    }

    /// A chain told to hold one present fewer has one in it at a time from the next
    /// frame on, whether what it gave before was in use, free, or taken by a frame
    /// that has not presented.
    /// Red-check: take the new depth without a word to the count, and every frame
    /// from then on starts one present early.
    #[test]
    fn a_chain_made_shallower_holds_its_new_depth() {
        // The room of a chain of two: what its signal has, what a frame took, and
        // the presents in it, which leave it one by one.
        for (in_signal, taken, in_chain) in [(0_u32, false, 2_u32), (2, false, 0), (1, true, 0)] {
            let signal = std::cell::Cell::new(in_signal);
            let take = || {
                signal
                    .get()
                    .checked_sub(1)
                    .inspect(|left| signal.set(*left))
                    .is_some()
            };
            let mut room = CountedRoom::default();
            if taken {
                room.took();
            }
            room.holds_fewer(1);
            for left in (0..in_chain).rev() {
                assert!(!room.has_room(take), "{} in it", left + 1);
                signal.set(signal.get() + 1);
            }
            for _frame in 0..3 {
                assert!(room.has_room(take), "none in it");
                room.presents(take);
                assert!(!room.has_room(take), "one in it");
                signal.set(signal.get() + 1);
            }
        }
    }

    /// Room is taken once per present: a frame asked for twice before it
    /// presents takes it once, one that presents nothing keeps it for the next,
    /// and a present made without a wait is paid for before the next frame.
    /// A frame that goes ahead over a full chain leaves the next one to wait for
    /// one present alone, and what it left unpaid is taken once the chain has it
    /// to spare.
    /// Red-check: count a present only when room was taken for it, and the
    /// chain holds one more present for good.
    #[test]
    fn a_counted_signal_is_waited_for_once_per_present() {
        // The chain holds two presents.
        let signal = std::cell::Cell::new(2_u32);
        let take = || {
            signal
                .get()
                .checked_sub(1)
                .inspect(|left| signal.set(*left))
                .is_some()
        };
        let mut room = CountedRoom::default();
        assert!(room.has_room(take));
        assert!(room.has_room(take), "asked again");
        assert_eq!(signal.get(), 1, "taken once");
        room.presents(take);
        assert!(room.has_room(take));
        room.presents(take);
        assert!(!room.has_room(take), "both presents are in the chain");

        // The first leaves; a wait elsewhere takes its room.
        room.took();
        assert!(room.has_room(take));
        room.presents(take);
        // One more, forced past a full chain, then two leave it.
        room.presents(take);
        signal.set(1);
        assert!(!room.has_room(take), "the forced one is paid for first");
        assert_eq!(signal.get(), 0);
        signal.set(1);
        assert!(room.has_room(take));
        room.presents(take);

        // The chain gives nothing for a grace: the frame goes ahead, and the
        // next one waits for one present. Both leave at once.
        assert!(!room.has_room(take));
        room.overrun();
        room.presents(take);
        assert!(!room.has_room(take));
        signal.set(1);
        assert!(room.has_room(take), "one present is enough");
        assert_eq!(signal.get(), 0);
        signal.set(1);
        assert!(room.has_room(take));
        assert_eq!(signal.get(), 0, "the unpaid one is taken");
        signal.set(1);
        assert!(room.has_room(take));
        assert_eq!(signal.get(), 1, "once");
    }

    /// A chain is empty once every present left it, however much room it has
    /// before, one made without room among them; what the answer took of the
    /// signal is the next presents'.
    /// Red-check: ask for room instead, or leave the unpaid one out, and the chain
    /// is empty with one in it.
    #[test]
    fn a_chain_is_empty_once_every_present_left_it() {
        // The chain holds two presents.
        let signal = std::cell::Cell::new(2_u32);
        let take = || {
            signal
                .get()
                .checked_sub(1)
                .inspect(|left| signal.set(*left))
                .is_some()
        };
        let shows_one = || signal.set(signal.get() + 1);
        let mut room = CountedRoom::default();
        assert!(room.is_empty(2, take), "nothing was presented");
        for _frame in 0..3 {
            room.presents(take);
            assert!(room.has_room(take));
            assert!(!room.is_empty(2, take), "one of two is in it");
            room.presents(take);
            assert!(!room.has_room(take), "both are");
            shows_one();
            assert!(!room.is_empty(2, take), "the other still is");
            shows_one();
            assert!(room.is_empty(2, take));
        }

        // A frame goes ahead of a chain that did not answer: three are in it, and
        // each leaves by a wait's end or by a look.
        for waited in [true, false] {
            room.presents(take);
            room.presents(take);
            assert!(!room.has_room(take));
            room.overrun();
            room.presents(take);
            for left in [2, 1, 0] {
                if waited {
                    room.took();
                } else {
                    shows_one();
                }
                assert_eq!(room.is_empty(2, take), left == 0, "{left} left in it");
            }
        }

        // A frame that went ahead of a chain of one and presented nothing leaves the
        // present before it in there.
        let mut one = CountedRoom::default();
        signal.set(1);
        one.presents(take);
        assert!(!one.has_room(take));
        one.overrun();
        assert!(!one.is_empty(1, take));
        shows_one();
        assert!(one.is_empty(1, take));

        // Two of three leave at once: room for one frame more, and no third.
        room.presents(take);
        room.presents(take);
        room.overrun();
        room.presents(take);
        shows_one();
        shows_one();
        assert!(!room.is_empty(2, take));
        assert!(room.has_room(take));
        room.presents(take);
        assert!(!room.has_room(take), "both are");
    }

    /// While the display does not answer, fewer and fewer steps of a drag wait for
    /// it, so a chain that lost a signal does not hold back every one, and none
    /// goes without for ever.
    /// Red-check: let every step wait, and three hundred of them wait as often.
    #[test]
    fn steps_the_display_does_not_answer_wait_less_and_less() {
        let mut wait = ShownWait::default();
        let waited = (0..300).filter(|_| {
            let due = wait.is_due();
            if due {
                wait.in_vain();
            } else {
                wait.skips();
            }
            due
        });
        let every_64 = [126, 190, 254];
        let expected = [0, 2, 6, 14, 30, 62].into_iter().chain(every_64);
        assert!(waited.eq(expected));
    }

    /// A covered window presents a frame now and then that waited for nothing,
    /// for as long as it stays covered. Each takes its room as it is made, so the
    /// signal, which counts no further than its most, loses none, and the chain
    /// holds as many presents as ever once the window is seen.
    /// Red-check: leave the present for the next frame to pay, and that frame
    /// waits for room the signal no longer has.
    #[test]
    fn presents_that_wait_for_nothing_lose_no_room() {
        const MOST: u32 = 16;
        for depth in [1_u32, 2] {
            let signal = std::cell::Cell::new(depth);
            let take = || {
                signal
                    .get()
                    .checked_sub(1)
                    .inspect(|left| signal.set(*left))
                    .is_some()
            };
            let mut room = CountedRoom::default();
            for _present in 0..MOST * 3 {
                room.presents(take);
                // It leaves the chain at the next refresh.
                signal.set((signal.get() + 1).min(MOST));
            }
            for _frame in 0..depth {
                assert!(room.has_room(take), "a chain of {depth}");
                room.presents(take);
            }
            assert!(!room.has_room(take), "a chain of {depth} is full");
        }
    }
}
