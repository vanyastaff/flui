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

#[cfg(any(windows, test))]
use flui_foundation::FrameStamp;
#[cfg(any(windows, test))]
use smallvec::SmallVec;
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
///
/// A frame on its way to its present, on a raster thread, holds the room it
/// started with ([`Self::sent`]): the next frame needs room of its own, or two
/// would start for one signal. It is known by its stamp, since not every present
/// ends one: the thread also draws the ticks of an animation alone, each with room
/// of its own ([`Self::tick_has_room`]).
#[cfg(any(windows, test))]
#[derive(Debug, Default)]
pub(crate) struct CountedRoom {
    /// The room taken and not used by a present; below zero, the presents made
    /// without a wait.
    taken: i64,
    /// The frames sent to the renderer that neither presented nor ended
    /// without a present, the oldest first.
    sent: SmallVec<[FrameStamp; 2]>,
    /// The renderer draws a tick, which has room of its own. One at a time: a
    /// thread draws its frames and ticks one after another.
    tick: bool,
    /// What frames that went ahead without room left unpaid. It holds no later
    /// frame back, since the chain may never give it: it is taken when the
    /// chain has it to spare.
    unpaid: u64,
    window: WindowThread,
}

/// What the window's thread is at with the chain.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, Default)]
enum WindowThread {
    /// Nothing: its next frame was not asked for, or had no work the last time it
    /// was.
    #[default]
    Idle,
    /// Its next frame waits for room, and asked for it last then.
    AwaitsRoom(Instant),
    /// It waits until the display took every present, and asked last then.
    AwaitsDisplay(Instant),
    /// It draws a frame, which started then.
    Draws(Instant),
}

#[cfg(any(windows, test))]
impl CountedRoom {
    /// Whether the chain has room for one present more than what is on its way
    /// there will make, taking what is missing with `take`, which waits for nothing
    /// and answers whether it took room.
    pub(crate) fn has_room(&mut self, mut take: impl FnMut() -> bool) -> bool {
        while self.taken <= self.on_their_way() {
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

    /// The window's next frame asked at `now` whether it has room, and was
    /// `answered`: it is about to start, or waits. One asked for again before it
    /// started keeps its first time, or input that comes without end and lets no
    /// frame start would let no tick be drawn either.
    pub(crate) fn frame_asks(&mut self, answered: bool, now: Instant) {
        if !answered {
            self.window = WindowThread::AwaitsRoom(now);
        } else if !matches!(self.window, WindowThread::Draws(_)) {
            self.window = WindowThread::Draws(now);
        }
    }

    /// The window's thread asked at `now` whether the display took every present
    /// ([`Self::is_empty`]), and was `answered`: it waits for that, or no longer.
    pub(crate) fn step_asks(&mut self, answered: bool, now: Instant) {
        if !answered {
            self.window = WindowThread::AwaitsDisplay(now);
        } else if let WindowThread::AwaitsDisplay(_) = self.window {
            self.window = WindowThread::Idle;
        }
    }

    /// A frame of the window starts at `now`: with room or, as an `overrun`,
    /// without, and then what its present lacks stays unpaid.
    pub(crate) fn frame_starts(&mut self, overrun: bool, now: Instant) {
        self.window = WindowThread::Draws(now);
        let needed = self.on_their_way().saturating_add(1);
        if overrun && self.taken < needed {
            self.unpaid = self.unpaid.saturating_add(self.taken.abs_diff(needed));
            self.taken = needed;
        }
    }

    /// The window's thread is done with the frame it started, which it sent or had
    /// no work for, or with a wait.
    pub(crate) fn window_rests(&mut self) {
        self.window = WindowThread::Idle;
    }

    /// Whether the renderer may present at `now` what it draws of its own, one
    /// tick of an animation every `interval`, taking room with `take` as in
    /// [`Self::has_room`].
    ///
    /// A frame of the window shows what the tick would, and later with a tick
    /// before it in the chain. So there is no room for one while a frame is on its
    /// way, for an `interval` after one started, and for two after the window's
    /// thread asked last for what it waits for, room or an empty chain, since a
    /// refresh brings that. Later than that the thread is busy, and the ticks go on
    /// with the frame's room: the animation moves on, and the frame takes the next
    /// there is.
    pub(crate) fn tick_has_room(
        &mut self,
        now: Instant,
        interval: Duration,
        mut take: impl FnMut() -> bool,
    ) -> bool {
        // The one before is over, whoever told of its end.
        self.tick = false;
        let ago = |then| now.saturating_duration_since(then);
        let frame_comes = !self.sent.is_empty()
            || match self.window {
                WindowThread::AwaitsRoom(asked) | WindowThread::AwaitsDisplay(asked) => {
                    ago(asked) < interval * 2
                }
                WindowThread::Draws(since) => ago(since) < interval,
                WindowThread::Idle => false,
            };
        if frame_comes {
            return false;
        }
        while self.taken < 1 {
            if !take() {
                return false;
            }
            self.took();
        }
        self.tick = true;
        true
    }

    /// How many presents are on their way to the chain: of the frames sent that
    /// have yet to end, and of a tick.
    fn on_their_way(&self) -> i64 {
        i64::try_from(self.sent.len())
            .unwrap_or(i64::MAX)
            .saturating_add(i64::from(self.tick))
    }

    /// Whether no present is left in the chain, which `holds` so many, and none is
    /// on its way there: all its room is taken, with `take` as in
    /// [`Self::has_room`], and none is used.
    pub(crate) fn is_empty(&mut self, holds: u32, mut take: impl FnMut() -> bool) -> bool {
        if self.on_their_way() > 0 {
            return false;
        }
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
        if self.taken > self.on_their_way() && self.unpaid > 0 {
            self.unpaid -= 1;
        } else {
            self.taken = self.taken.saturating_add(1);
        }
    }

    /// `frame` is on its way to a present, which uses room taken before it.
    pub(crate) fn sent(&mut self, frame: FrameStamp) {
        self.sent.push(frame);
        self.window = WindowThread::Idle;
    }

    /// `frame`, if it was on its way, ended without a present: the room it held is
    /// the next frame's. Without one, none is on its way and none has work. Answers
    /// whether the window's thread may have by that what it waits for.
    pub(crate) fn settled(&mut self, frame: Option<FrameStamp>) -> bool {
        if let Some(frame) = frame {
            self.sent.retain(|sent| *sent != frame);
        } else {
            self.sent.clear();
            self.window = WindowThread::Idle;
        }
        self.may_end_wait()
    }

    /// The tick that had room ended without a present, and answers as
    /// [`Self::settled`] does.
    pub(crate) fn tick_settled(&mut self) -> bool {
        self.tick = false;
        self.may_end_wait()
    }

    fn may_end_wait(&self) -> bool {
        match self.window {
            WindowThread::AwaitsRoom(_) => self.taken > self.on_their_way(),
            WindowThread::AwaitsDisplay(_) => self.on_their_way() == 0,
            WindowThread::Idle | WindowThread::Draws(_) => false,
        }
    }

    /// A present is made, of `frame` where it shows one: it ends that frame and
    /// each one sent before it, which nothing presents any more. One that shows a
    /// frame presented before is a tick's.
    ///
    /// A present with no room taken for it takes its own here with `take`, where
    /// the chain has it: such a frame may be followed by none that waits (a covered
    /// window's), and what the chain gives back meanwhile would add up past the most
    /// its signal counts, where the rest is lost. Where the chain has none, it
    /// leaves what is on its way short of one.
    pub(crate) fn presents(&mut self, frame: Option<FrameStamp>, take: impl FnOnce() -> bool) {
        let before = self.sent.len();
        if let Some(frame) = frame {
            self.sent
                .retain(|sent| sent.address == frame.address && sent.epoch > frame.epoch);
        }
        if self.sent.len() == before {
            self.tick = false;
        }
        if self.taken > self.on_their_way() || !take() {
            self.taken = self.taken.saturating_sub(1);
        }
    }

    /// Another chain replaced this one, empty: what was taken of this one is gone
    /// with it, while what is on its way presents to the other.
    pub(crate) fn starts_over(&mut self) {
        (self.taken, self.unpaid) = (0, 0);
    }

    /// The chain holds `by` presents fewer than it did and takes back none of the
    /// room it gave: that much is taken from it, for no present, before the next
    /// frame starts.
    pub(crate) fn holds_fewer(&mut self, by: u32) {
        self.taken = self.taken.saturating_sub(i64::from(by));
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
                room.presents(None, take);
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
        room.presents(None, take);
        assert!(room.has_room(take));
        room.presents(None, take);
        assert!(!room.has_room(take), "both presents are in the chain");

        // The first leaves; a wait elsewhere takes its room.
        room.took();
        assert!(room.has_room(take));
        room.presents(None, take);
        // One more, forced past a full chain, then two leave it.
        room.presents(None, take);
        signal.set(1);
        assert!(!room.has_room(take), "the forced one is paid for first");
        assert_eq!(signal.get(), 0);
        signal.set(1);
        assert!(room.has_room(take));
        room.presents(None, take);

        // The chain gives nothing for a grace: the frame goes ahead, and the
        // next one waits for one present. Both leave at once.
        assert!(!room.has_room(take));
        room.frame_starts(true, Instant::now());
        room.presents(None, take);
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
            room.presents(None, take);
            assert!(room.has_room(take));
            assert!(!room.is_empty(2, take), "one of two is in it");
            room.presents(None, take);
            assert!(!room.has_room(take), "both are");
            shows_one();
            assert!(!room.is_empty(2, take), "the other still is");
            shows_one();
            assert!(room.is_empty(2, take));
        }

        // A frame goes ahead of a chain that did not answer: three are in it, and
        // each leaves by a wait's end or by a look.
        for waited in [true, false] {
            room.presents(None, take);
            room.presents(None, take);
            assert!(!room.has_room(take));
            room.frame_starts(true, Instant::now());
            room.presents(None, take);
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
        one.presents(None, take);
        assert!(!one.has_room(take));
        one.frame_starts(true, Instant::now());
        assert!(!one.is_empty(1, take));
        shows_one();
        assert!(one.is_empty(1, take));

        // Two of three leave at once: room for one frame more, and no third.
        room.presents(None, take);
        room.presents(None, take);
        room.frame_starts(true, Instant::now());
        room.presents(None, take);
        shows_one();
        shows_one();
        assert!(!room.is_empty(2, take));
        assert!(room.has_room(take));
        room.presents(None, take);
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

    /// A frame on its way to its present keeps the room it started with: over a
    /// chain of two the third waits, until a present leaves the chain or a frame
    /// ends without one. One that goes ahead without room has room of its own.
    /// Red-check: count a frame only as it presents, and every frame starts with
    /// the room of the first, so they reach the chain in pairs.
    #[test]
    fn a_frame_on_its_way_keeps_the_room_it_started_with() {
        let signal = std::cell::Cell::new(2_u32);
        let take = || {
            signal
                .get()
                .checked_sub(1)
                .inspect(|left| signal.set(*left))
                .is_some()
        };
        let mut room = CountedRoom::default();
        for number in 1..=2 {
            assert!(room.has_room(take));
            room.sent(frame(number));
        }
        assert!(!room.has_room(take), "both are on their way");
        room.presents(Some(frame(1)), take);
        assert!(!room.has_room(take), "one is in the chain");
        assert!(!room.is_empty(2, take));
        signal.set(1);
        assert!(room.has_room(take), "which showed it");
        room.sent(frame(3));

        assert!(!room.settled(Some(frame(3))), "no frame waits");
        assert!(room.has_room(take), "one ended without a present");
        room.sent(frame(4));
        assert!(!room.has_room(take));

        room.frame_starts(true, Instant::now());
        assert!(room.has_room(take), "its grace is over");
        room.sent(frame(5));
        for number in [2, 4, 5] {
            room.presents(Some(frame(number)), take);
        }
        signal.set(3);
        assert!(room.has_room(take), "all three left the chain");
        assert_eq!(signal.get(), 1, "the one without room is paid for");
        room.sent(frame(6));
        assert!(!room.is_empty(2, take), "one is on its way");
        room.settled(None);
        assert!(room.has_room(take), "none is on its way");
        assert_eq!(signal.get(), 1);
        assert!(room.is_empty(2, take));
    }

    /// The `epoch`-th frame of one presentation.
    fn frame(epoch: u64) -> FrameStamp {
        use flui_foundation::{
            FrameEpoch, PresentationAddress, PresentationId, SurfaceGeneration, UiRuntimeId,
        };
        FrameStamp::new(
            PresentationAddress {
                ui_runtime_id: UiRuntimeId::new(1),
                presentation_id: PresentationId::new(1),
            },
            FrameEpoch::from_raw(epoch),
            SurfaceGeneration::ZERO.next(),
        )
    }

    /// A present that shows no frame sent, as a tick's and the second of one frame,
    /// leaves the frames on their way their room, and so does a notice that names a
    /// frame which presented. Another chain takes them over, and a frame nobody told
    /// the end of holds room until a later one presents. A frame that ends while the
    /// next one waits gives it its room, and says so.
    /// Red-check: end the oldest frame at every present instead of the frame it
    /// shows, and the next one starts with the room of the second on its way.
    #[test]
    fn a_present_ends_the_frame_it_shows() {
        let signal = std::cell::Cell::new(3_u32);
        let take = || {
            signal
                .get()
                .checked_sub(1)
                .inspect(|left| signal.set(*left))
                .is_some()
        };
        let mut room = CountedRoom::default();
        for number in 1..=2 {
            assert!(room.has_room(take));
            room.sent(frame(number));
        }
        room.presents(Some(frame(1)), take);
        room.presents(Some(frame(1)), take);
        room.settled(Some(frame(1)));
        // The second present of the first took room of its own.
        assert_eq!((room.sent.as_slice(), signal.get()), (&[frame(2)][..], 0));
        assert!(!room.has_room(take), "one is left, which the second needs");

        room.starts_over();
        signal.set(2);
        assert!(room.has_room(take), "another chain holds two");
        assert_eq!(signal.get(), 0, "one of them the second's");
        room.sent(frame(3));
        room.sent(frame(4));
        room.presents(Some(frame(4)), take);
        assert!(room.sent.is_empty(), "nothing presents a frame before it");

        room.starts_over();
        signal.set(1);
        assert!(room.has_room(take));
        room.sent(frame(5));
        let answered = room.has_room(take);
        room.frame_asks(answered, Instant::now());
        assert!(!answered);
        assert!(!room.settled(Some(frame(4))), "it ended long ago");
        assert!(
            room.settled(Some(frame(5))),
            "the one that waits has its room"
        );
        assert!(room.has_room(take));
    }

    /// A display of 16 ms, a swap chain, an animation the renderer ticks at every
    /// refresh and a window that draws frames beside it.
    struct Animated {
        started: Instant,
        /// Milliseconds since the start.
        now: u64,
        room: CountedRoom,
        signal: std::cell::Cell<u32>,
        depth: u32,
        queued: u32,
        most_queued: u32,
        frames: u64,
        /// The frames sent and not presented.
        unshown: u64,
        ticks: u64,
        /// The refreshes at which the chain had nothing to show.
        missed: u64,
        /// When the tick being drawn is done.
        tick_done: Option<u64>,
        /// Until when the window's thread does something else, and asks for no
        /// frame.
        away_until: u64,
        /// The user drags the window's edge: each frame is waited for until it is
        /// shown before the next one starts.
        dragged: bool,
        /// The longest of those waits.
        longest_wait: u64,
    }

    impl Animated {
        const REFRESH: u64 = 16;
        /// How long the renderer draws a tick.
        const TICK: u64 = 6;

        fn new(depth: u32) -> Self {
            Self {
                started: Instant::now(),
                now: 0,
                room: CountedRoom::default(),
                signal: std::cell::Cell::new(depth),
                depth,
                queued: 0,
                most_queued: 0,
                frames: 0,
                unshown: 0,
                ticks: 0,
                missed: 0,
                tick_done: None,
                away_until: 0,
                dragged: false,
                longest_wait: 0,
            }
        }

        fn at(&self) -> Instant {
            self.started + Duration::from_millis(self.now)
        }

        fn presents(&mut self, shown: u64) {
            let signal = &self.signal;
            self.room.presents(Some(frame(shown)), || takes(signal));
            self.queued += 1;
            self.most_queued = self.most_queued.max(self.queued);
        }

        /// Runs `refreshes`, the window's frames each `built` milliseconds long and
        /// one after another, the ticks `phase` after each refresh. The renderer
        /// draws one thing at a time, a frame at once.
        fn run(&mut self, refreshes: u64, built: Option<u64>, phase: u64) {
            let mut done_at = None;
            let mut drew_at = None;
            let mut waits_since = None;
            let end = self.now + refreshes * Self::REFRESH;
            while self.now < end {
                if self.now.is_multiple_of(Self::REFRESH) {
                    if self.queued > 0 {
                        self.queued -= 1;
                        self.signal.set(self.signal.get() + 1);
                    } else {
                        self.missed += 1;
                    }
                }
                let refresh = self.now / Self::REFRESH;
                if self.tick_done == Some(self.now) {
                    self.tick_done = None;
                    self.ticks += 1;
                    self.presents(self.frames - self.unshown);
                }
                let (now, signal) = (self.at(), &self.signal);
                if let Some(since) = waits_since {
                    // The wait asks as it begins, and as the signal ends it.
                    if since == self.now || signal.get() > 0 {
                        let shown = self.room.is_empty(self.depth, || takes(signal));
                        self.room.step_asks(shown, now);
                        if shown {
                            self.longest_wait = self.longest_wait.max(self.now - since);
                            waits_since = None;
                        }
                    }
                }
                if waits_since.is_some() {
                    // The window's thread sleeps.
                } else if done_at == Some(self.now) {
                    done_at = None;
                    self.frames += 1;
                    self.unshown += 1;
                    self.room.sent(frame(self.frames));
                    self.room.window_rests();
                } else if let (None, Some(built)) = (done_at, built)
                    && self.now >= self.away_until
                {
                    let answered = self.room.has_room(|| takes(signal));
                    self.room.frame_asks(answered, now);
                    done_at = answered.then_some(self.now + built);
                }
                if self.tick_done.is_none() && self.unshown > 0 {
                    self.unshown = 0;
                    self.presents(self.frames);
                    drew_at = Some(refresh);
                    waits_since = self.dragged.then_some(self.now + 1);
                }
                let (now, signal) = (self.at(), &self.signal);
                let interval = Duration::from_millis(Self::REFRESH);
                if self.now % Self::REFRESH == phase
                    && drew_at != Some(refresh)
                    && self.room.tick_has_room(now, interval, || takes(signal))
                {
                    self.tick_done = Some(self.now + Self::TICK);
                    drew_at = Some(refresh);
                }
                self.now += 1;
            }
        }
    }

    /// Take one of `signal`, without a wait.
    fn takes(signal: &std::cell::Cell<u32>) -> bool {
        signal
            .get()
            .checked_sub(1)
            .inspect(|left| signal.set(*left))
            .is_some()
    }

    /// The ticks of an animation leave its window's frames their room: frames that
    /// fit a refresh come one a refresh and show the animation, with no tick beside
    /// them. A frame of several refreshes misses them alone, since the ticks go on
    /// with its room, and no frame waits longer than for the one present that took
    /// it. With no frame asked for, every refresh shows a tick.
    /// Red-check: let a tick present whatever `tick_has_room` answers, and a window
    /// that types over an animation draws no frame after the first.
    #[test]
    fn the_ticks_of_an_animation_leave_a_frame_its_room() {
        for depth in [1, 2] {
            for phase in [0, 1, 5, 9, 15] {
                if depth == 1 && phase + Animated::TICK > Animated::REFRESH {
                    // Drawn over a refresh, a tick asks while the last is shown:
                    // a chain of one shows it at every second refresh.
                    continue;
                }
                let named = format!("a chain of {depth}, ticks {phase} ms after a refresh");
                let mut idle = Animated::new(depth);
                idle.run(100, None, phase);
                assert!(idle.ticks >= 99, "{named}: {} ticks", idle.ticks);
                assert!(idle.missed <= 2, "{named}: {} missed", idle.missed);

                let mut busy = Animated::new(depth);
                busy.run(20, None, phase);
                busy.ticks = 0;
                busy.run(100, Some(4), phase);
                assert!(busy.frames >= 98, "{named}: {} frames", busy.frames);
                assert!(busy.ticks <= 2, "{named}: {} ticks", busy.ticks);
                assert!(busy.missed <= 3, "{named}: {} missed", busy.missed);
                assert!(busy.most_queued <= depth, "{named}: a chain too full");

                // The last of these frames waits, and its window's thread is away.
                busy.ticks = 0;
                busy.missed = 0;
                busy.away_until = busy.now + 50 * Animated::REFRESH;
                busy.run(50, Some(4), phase);
                assert!(busy.ticks >= 47, "{named}: {} ticks", busy.ticks);
                assert!(busy.missed <= 3, "{named}: {} missed", busy.missed);
                busy.run(50, Some(4), phase);
                assert!(busy.most_queued <= depth, "{named}: a chain too full");

                let mut late = Animated::new(depth);
                late.run(20, None, phase);
                late.run(400, Some(100), phase);
                assert!(late.frames >= 50, "{named}: {} frames", late.frames);
                assert!(late.missed <= 60, "{named}: {} missed", late.missed);
                assert!(
                    late.most_queued <= depth + 1,
                    "{named}: a frame waits twice"
                );
            }
        }
    }

    /// A step of a resize waits for the display beside an animation as long as the
    /// presents before its own take, and no longer: no tick queues up behind them.
    /// Red-check: draw ticks during the wait, and the chain is never empty.
    #[test]
    fn a_step_of_a_resize_ends_beside_an_animation() {
        for depth in [1, 2] {
            for phase in [0, 1, 5, 9, 15] {
                let named = format!("a chain of {depth}, ticks {phase} ms after a refresh");
                let mut dragged = Animated::new(depth);
                dragged.run(20, None, phase);
                dragged.dragged = true;
                dragged.run(100, Some(4), phase);
                let refreshes = dragged.longest_wait.div_ceil(Animated::REFRESH);
                assert!(
                    refreshes <= u64::from(depth),
                    "{named}: {refreshes} refreshes"
                );
                assert!(dragged.frames >= 98, "{named}: {} frames", dragged.frames);
            }
        }
    }

    /// A tick takes no room while a frame of the window's is on its way, waits, or
    /// started less than an interval ago, counted from the first time it was told
    /// it may, though the chain has some.
    /// Red-check: answer a tick by the chain's room alone.
    #[test]
    fn a_tick_waits_for_a_frame_that_shows_it() {
        const INTERVAL: Duration = Duration::from_millis(16);
        let signal = std::cell::Cell::new(3_u32);
        let take = || takes(&signal);
        let start = Instant::now();
        let mut room = CountedRoom::default();
        room.frame_asks(true, start);
        room.sent(frame(1));
        assert!(!room.tick_has_room(start, INTERVAL, take), "one on its way");
        room.presents(Some(frame(1)), take);
        assert!(room.tick_has_room(start, INTERVAL, take), "it presented");
        room.presents(Some(frame(1)), take);
        assert_eq!(signal.get(), 1, "each took one");

        // A frame waits, and its window's thread is away for long.
        let almost = Duration::from_millis(15);
        room.frame_asks(false, start);
        assert!(
            !room.tick_has_room(start + INTERVAL + almost, INTERVAL, take),
            "one waits"
        );
        assert_eq!(signal.get(), 1, "whose room the chain still has");
        assert!(
            room.tick_has_room(start + 2 * INTERVAL, INTERVAL, take),
            "nobody asks for it"
        );
        room.presents(Some(frame(1)), take);

        // It asks again, and starts.
        signal.set(1);
        assert!(room.has_room(take));
        room.frame_asks(true, start);
        // The loop asks for a paint, then the window's procedure does.
        room.frame_asks(true, start + INTERVAL / 2);
        assert!(
            !room.tick_has_room(start + almost, INTERVAL, take),
            "one is drawn"
        );
        assert!(
            room.tick_has_room(start + INTERVAL, INTERVAL, take),
            "it is late"
        );
        assert!(!room.tick_settled(), "a frame that started waits for none");
        room.window_rests();
        assert!(room.has_room(take), "the unshown tick left its room");
        assert!(
            room.tick_has_room(start, INTERVAL, take),
            "a frame that is over keeps no tick waiting"
        );
    }

    /// The room a tick got is the tick's until it presents or ends without a
    /// present: a frame that would start meanwhile waits for room of its own, and
    /// is told of the room an unshown tick leaves, which no signal tells of.
    /// Red-check: leave the tick out of what is on its way, and the frame starts
    /// with the tick's room, so its present waits in the chain.
    #[test]
    fn a_tick_keeps_the_room_it_started_with() {
        const INTERVAL: Duration = Duration::from_millis(16);
        let signal = std::cell::Cell::new(1_u32);
        let take = || takes(&signal);
        let start = Instant::now();
        let mut room = CountedRoom::default();
        assert!(room.tick_has_room(start, INTERVAL, take));
        assert!(!room.has_room(take), "the tick has it");
        room.frame_asks(false, start);
        assert!(room.tick_settled(), "the waiting frame has room by that");
        assert!(room.has_room(take));

        // A step of a resize waits for the display.
        room.window_rests();
        assert!(room.tick_has_room(start, INTERVAL, take));
        assert!(!room.is_empty(1, take), "the tick is under way");
        room.step_asks(false, start);
        assert!(!room.settled(Some(frame(1))), "the tick still is");
        assert!(room.tick_settled(), "the chain is empty by that");
        assert!(room.is_empty(1, take));
        room.step_asks(true, start);
        assert!(!room.tick_settled(), "nobody waits");

        room.window_rests();
        assert!(room.tick_has_room(start, INTERVAL, take));
        assert!(!room.tick_settled(), "no frame waits");
        assert!(room.tick_has_room(start, INTERVAL, take));
        room.presents(None, take);
        assert!(!room.has_room(take), "the tick presented with it");
        signal.set(1);
        assert!(room.has_room(take));

        // One whose end nobody told of holds nothing from the next one's ask.
        room.window_rests();
        assert!(room.tick_has_room(start, INTERVAL, take));
        room.frame_asks(false, start);
        assert!(!room.tick_has_room(start, INTERVAL, take));
        assert!(room.has_room(take));
    }

    /// A frame that went ahead without room is one that started: no tick is drawn
    /// beside it until it is late.
    /// Red-check: leave it the frame that waits, which asked long ago.
    #[test]
    fn a_tick_waits_for_a_frame_that_went_ahead() {
        const INTERVAL: Duration = Duration::from_millis(16);
        let signal = std::cell::Cell::new(0_u32);
        let take = || takes(&signal);
        let asked = Instant::now();
        let started = asked + 6 * INTERVAL;
        let mut room = CountedRoom::default();
        room.frame_asks(false, asked);
        room.frame_starts(true, started);
        assert!(!room.tick_has_room(started, INTERVAL, take));
        assert!(room.tick_has_room(started + INTERVAL, INTERVAL, take));

        // Its handler panicked, so nothing said that it is over.
        let next = started + 10 * INTERVAL;
        room.frame_asks(true, next);
        room.frame_starts(false, next);
        assert!(
            !room.tick_has_room(next, INTERVAL, take),
            "the next started"
        );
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
                room.presents(None, take);
                // It leaves the chain at the next refresh.
                signal.set((signal.get() + 1).min(MOST));
            }
            for _frame in 0..depth {
                assert!(room.has_room(take), "a chain of {depth}");
                room.presents(None, take);
            }
            assert!(!room.has_room(take), "a chain of {depth} is full");
        }
    }
}
