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
//! How many are enough on the last two, all of them or all but one, is the
//! window's own to find out ([`FrameLead`], ADR-0508).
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

#[cfg(any(windows, test))]
use super::frame_lead::Awaits;
#[cfg(any(windows, x11_host, test))]
use super::frame_lead::{ChainState, FrameLead, Refreshes, Ticked};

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

/// The wait of one window's frames for its swap chain.
#[cfg(any(windows, x11_host, test))]
#[derive(Clone, Debug, Default)]
pub(crate) struct RoomWait {
    /// When the frame held back goes ahead without what it awaits.
    until: Option<Instant>,
    /// How many frames in a row went ahead so.
    unanswered: u32,
    /// What the window's frames await of the chain.
    lead: FrameLead,
}

#[cfg(any(windows, x11_host, test))]
impl RoomWait {
    /// What the window's next frame awaits of the chain.
    #[cfg(any(windows, test))]
    pub(crate) fn awaits(&self) -> Awaits {
        self.lead.awaits()
    }

    /// What holds back a frame asked for at `now`, over a `chain` in that state;
    /// `ticked` is what the renderer drew on its own since the last one. A chain that
    /// has what the frame [awaits](FrameLead::awaits) ends a wait and its backoff; without
    /// it the first call starts the grace, which the later ones keep. The frame may
    /// have to be asked for again before its grace is over
    /// ([`FrameLead::asks_again`]).
    pub(crate) fn hold(&mut self, chain: ChainState, ticked: Ticked, now: Instant) -> FrameHold {
        if self.lead.asked(chain, ticked, now) {
            self.until = None;
            self.unanswered = 0;
            return FrameHold::Free;
        }
        let unanswered = self.unanswered;
        let until = *self.until.get_or_insert_with(|| now + grace(unanswered));
        if until <= now {
            FrameHold::Free
        } else {
            FrameHold::Until(self.lead.asks_again().map_or(until, |at| at.min(until)))
        }
    }

    /// The frame starts at `now`, on a display with these `refreshes` where their
    /// period is known; `ticked` is as in [`Self::hold`]. Answers whether it goes ahead
    /// without what it awaits, having waited its grace out unanswered.
    pub(crate) fn starts(
        &mut self,
        ticked: Ticked,
        refreshes: Option<Refreshes>,
        now: Instant,
    ) -> bool {
        let unanswered = self.until.take().is_some();
        self.unanswered = self.unanswered.saturating_add(u32::from(unanswered));
        self.lead.starts(unanswered, ticked, refreshes, now);
        unanswered
    }

    /// The refresh the frame that just started began right after
    /// ([`FrameLead::started_after`]).
    #[cfg(any(windows, test))]
    pub(crate) fn started_after(&self) -> Option<Instant> {
        self.lead.started_after()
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
    /// What the ticks that had room since the window's last frame started tell of it.
    ticked: Ticked,
    window: WindowThread,
    last: Option<LastFrame>,
}

/// The last frame the window's thread started, as the ticks after it find it.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug)]
struct LastFrame {
    started: Instant,
    /// The refresh it started right after, where it is to be seen at the next one.
    after: Option<Instant>,
    /// Its stamp, once it was sent.
    sent: Option<FrameStamp>,
    /// How long after its start it was presented.
    presented: Option<Duration>,
}

/// What a tick finds of the window's last frame.
#[cfg(any(windows, test))]
enum LastSeen {
    /// Nothing: it presented nothing, or the tick looks too late to tell.
    Unknown,
    /// The display took it at the refresh after its start.
    Fitted,
    /// It took longer than a refresh: it is still drawn, or was presented later than that
    /// after its start.
    Late,
    /// It started right after the refresh that began then, over an empty chain, and is in
    /// the chain still: past the next refresh the GPU was not done with it.
    Queued { since: Instant },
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
    /// The chain had what its next frame waits for, first asked then: the frame starts
    /// as soon as the thread is done with what it has before that.
    MayStart(Instant),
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

    /// What the chain, which `holds` so many presents, has for the window's next
    /// frame, taking what is missing with `take` as in [`Self::has_room`]. It has what
    /// the frame `awaits`, and the frame is about to start at `now`, or the frame waits
    /// for that.
    pub(crate) fn state_for_frame(
        &mut self,
        holds: u32,
        awaits: Awaits,
        now: Instant,
        mut take: impl FnMut() -> bool,
    ) -> ChainState {
        let chain = if self.is_empty(holds, &mut take) {
            ChainState::Empty
        } else if self.has_room(take) {
            ChainState::Room
        } else {
            ChainState::Full
        };
        self.frame_asks(chain.has(awaits), now);
        chain
    }

    /// The window's next frame asked at `now` whether the chain has what it awaits, and
    /// was `answered`: it is about to start, or waits. One asked for again before it
    /// started keeps its first time, or input that comes without end and lets no
    /// frame start would let no tick be drawn either.
    fn frame_asks(&mut self, answered: bool, now: Instant) {
        if !answered {
            self.window = WindowThread::AwaitsRoom(now);
        } else if !matches!(
            self.window,
            WindowThread::Draws(_) | WindowThread::MayStart(_)
        ) {
            self.window = WindowThread::MayStart(now);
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

    /// What the renderer drew on its own since the window's last frame started.
    pub(crate) fn ticked(&self) -> Ticked {
        self.ticked
    }

    /// A frame of the window starts at `now`: with room or, as an `overrun`,
    /// without, and then what its present lacks stays unpaid. `after` is
    /// [`RoomWait::started_after`].
    pub(crate) fn frame_starts(&mut self, overrun: bool, after: Option<Instant>, now: Instant) {
        self.window = WindowThread::Draws(now);
        self.ticked = Ticked::No;
        self.last = Some(LastFrame {
            started: now,
            after,
            sent: None,
            presented: None,
        });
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
    /// way, for an `interval` after one started, unless it had nothing to draw, and for
    /// two after the window's thread asked last for what it waits for, room or an empty
    /// chain, since a refresh brings that. Later than that the thread is busy, and the ticks go on
    /// with the frame's room: the animation moves on, and the frame takes the next
    /// there is.
    ///
    /// The window's thread sees no more of a frame that its ticks follow, so they tell
    /// whether it missed its refresh, in a chain that `holds` so many presents.
    pub(crate) fn tick_has_room(
        &mut self,
        now: Instant,
        interval: Duration,
        holds: u32,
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
                WindowThread::MayStart(since) | WindowThread::Draws(since) => ago(since) < interval,
                WindowThread::Idle => (self.last)
                    .is_some_and(|last| last.presented.is_some() && ago(last.started) < interval),
            };
        if frame_comes {
            return false;
        }
        let told = match self.last_frame(interval, holds, now, &mut take) {
            LastSeen::Unknown => Ticked::Alone,
            LastSeen::Fitted => Ticked::Fitted,
            // The signal of the refresh that shows it may come a little after a tick is due.
            LastSeen::Queued { since } if ago(since) < interval * 9 / 8 => return false,
            LastSeen::Late | LastSeen::Queued { .. } => Ticked::Missed,
        };
        while self.taken < 1 {
            if !take() {
                return false;
            }
            self.took();
        }
        self.tick = true;
        self.ticked = self.ticked.max(told);
        true
    }

    /// What a tick at `now`, one every `interval`, finds of the window's last frame in a
    /// chain that `holds` so many presents.
    fn last_frame(
        &mut self,
        interval: Duration,
        holds: u32,
        now: Instant,
        take: impl FnMut() -> bool,
    ) -> LastSeen {
        if let WindowThread::Draws(_) = self.window {
            return LastSeen::Late;
        }
        let Some(LastFrame {
            started,
            after,
            presented: Some(took),
            ..
        }) = self.last
        else {
            return LastSeen::Unknown;
        };
        if took > interval {
            return LastSeen::Late;
        }
        let shown = self.held(holds, take) <= 0;
        match after {
            Some(refresh) if !shown => LastSeen::Queued { since: refresh },
            // A refresh later the display may have taken it at the second one.
            _ if shown
                && now.saturating_duration_since(after.unwrap_or(started)) < interval * 2 =>
            {
                LastSeen::Fitted
            }
            _ => LastSeen::Unknown,
        }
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
    pub(crate) fn is_empty(&mut self, holds: u32, take: impl FnMut() -> bool) -> bool {
        self.on_their_way() == 0 && self.held(holds, take) <= 0
    }

    /// How many presents the chain, which `holds` so many, has still to show: all the
    /// room it gives is taken, with `take` as in [`Self::has_room`].
    fn held(&mut self, holds: u32, mut take: impl FnMut() -> bool) -> i64 {
        let holds = i64::from(holds);
        while self.unpaid > 0 || self.taken < holds {
            if !take() {
                break;
            }
            self.took();
        }
        let unpaid = i64::try_from(self.unpaid).unwrap_or(i64::MAX);
        holds.saturating_sub(self.taken).saturating_add(unpaid)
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
        if let Some(last) = &mut self.last {
            last.sent.get_or_insert(frame);
        }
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
            WindowThread::Idle | WindowThread::MayStart(_) | WindowThread::Draws(_) => false,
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
    pub(crate) fn presents(
        &mut self,
        frame: Option<FrameStamp>,
        now: Instant,
        take: impl FnOnce() -> bool,
    ) {
        match &mut self.last {
            Some(last) if last.presented.is_none() => {
                if frame.is_some() && last.sent == frame {
                    last.presented = Some(now.saturating_duration_since(last.started));
                }
            }
            // A present over it hides it in the chain from the ticks after that.
            last => *last = None,
        }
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
        self.last = None;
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
    use std::collections::VecDeque;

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
        let hold = |wait: &mut RoomWait, chain, now| wait.hold(chain, Ticked::No, now);
        assert_eq!(
            hold(&mut wait, ChainState::Empty, start),
            FrameHold::Free,
            "room"
        );
        assert!(!wait.starts(Ticked::No, None, start));

        let mut now = start;
        for expected in [1, 2, 4, 8, 8].map(Duration::from_secs) {
            let until = now + expected;
            assert_eq!(
                hold(&mut wait, ChainState::Full, now),
                FrameHold::Until(until)
            );
            assert_eq!(
                hold(&mut wait, ChainState::Full, now + ms(500)),
                FrameHold::Until(until),
                "asked again: the same grace"
            );
            assert_eq!(
                hold(&mut wait, ChainState::Full, until),
                FrameHold::Free,
                "it goes ahead"
            );
            assert!(wait.starts(Ticked::No, None, until), "without room");
            now = until;
        }
        assert_eq!(hold(&mut wait, ChainState::Empty, now), FrameHold::Free);
        assert!(!wait.starts(Ticked::No, None, now));
        assert_eq!(
            hold(&mut wait, ChainState::Full, now),
            FrameHold::Until(now + HOLD_GRACE),
            "room ended the backoff"
        );
        assert_eq!(
            hold(&mut wait, ChainState::Empty, now + ms(3)),
            FrameHold::Free,
            "room ends a wait"
        );
    }

    /// A frame that waits for an empty chain is asked for again as soon as a miss is
    /// certain, and goes for the room there is; without any it has its whole grace.
    /// Red-check: wait for the grace alone, and a window whose frame came late stands
    /// still for a second.
    #[test]
    fn a_frame_held_for_an_empty_chain_is_asked_for_again_before_its_grace() {
        let (start, refresh) = (Instant::now(), Duration::from_millis(10));
        let mut wait = RoomWait::default();
        assert_eq!(
            wait.hold(ChainState::Empty, Ticked::No, start),
            FrameHold::Free
        );
        let refreshes = Refreshes {
            period: refresh,
            at: None,
        };
        assert!(!wait.starts(Ticked::No, Some(refreshes), start));
        let again = start + refresh * 5 / 2;
        for (chain, then) in [
            (ChainState::Room, FrameHold::Free),
            (ChainState::Full, FrameHold::Until(start + HOLD_GRACE)),
        ] {
            let mut wait = wait.clone();
            assert_eq!(
                wait.hold(chain, Ticked::No, start),
                FrameHold::Until(again),
                "{chain:?}"
            );
            assert_eq!(wait.hold(chain, Ticked::No, again), then, "{chain:?}");
            assert_eq!(wait.awaits(), Awaits::Room);
        }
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
                room.presents(None, Instant::now(), take);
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
        room.presents(None, Instant::now(), take);
        assert!(room.has_room(take));
        room.presents(None, Instant::now(), take);
        assert!(!room.has_room(take), "both presents are in the chain");

        // The first leaves; a wait elsewhere takes its room.
        room.took();
        assert!(room.has_room(take));
        room.presents(None, Instant::now(), take);
        // One more, forced past a full chain, then two leave it.
        room.presents(None, Instant::now(), take);
        signal.set(1);
        assert!(!room.has_room(take), "the forced one is paid for first");
        assert_eq!(signal.get(), 0);
        signal.set(1);
        assert!(room.has_room(take));
        room.presents(None, Instant::now(), take);

        // The chain gives nothing for a grace: the frame goes ahead, and the
        // next one waits for one present. Both leave at once.
        assert!(!room.has_room(take));
        room.frame_starts(true, None, Instant::now());
        room.presents(None, Instant::now(), take);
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
            room.presents(None, Instant::now(), take);
            assert!(room.has_room(take));
            assert!(!room.is_empty(2, take), "one of two is in it");
            room.presents(None, Instant::now(), take);
            assert!(!room.has_room(take), "both are");
            shows_one();
            assert!(!room.is_empty(2, take), "the other still is");
            shows_one();
            assert!(room.is_empty(2, take));
        }

        // A frame goes ahead of a chain that did not answer: three are in it, and
        // each leaves by a wait's end or by a look.
        for waited in [true, false] {
            room.presents(None, Instant::now(), take);
            room.presents(None, Instant::now(), take);
            assert!(!room.has_room(take));
            room.frame_starts(true, None, Instant::now());
            room.presents(None, Instant::now(), take);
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
        one.presents(None, Instant::now(), take);
        assert!(!one.has_room(take));
        one.frame_starts(true, None, Instant::now());
        assert!(!one.is_empty(1, take));
        shows_one();
        assert!(one.is_empty(1, take));

        // Two of three leave at once: room for one frame more, and no third.
        room.presents(None, Instant::now(), take);
        room.presents(None, Instant::now(), take);
        room.frame_starts(true, None, Instant::now());
        room.presents(None, Instant::now(), take);
        shows_one();
        shows_one();
        assert!(!room.is_empty(2, take));
        assert!(room.has_room(take));
        room.presents(None, Instant::now(), take);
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
        room.presents(Some(frame(1)), Instant::now(), take);
        assert!(!room.has_room(take), "one is in the chain");
        assert!(!room.is_empty(2, take));
        signal.set(1);
        assert!(room.has_room(take), "which showed it");
        room.sent(frame(3));

        assert!(!room.settled(Some(frame(3))), "no frame waits");
        assert!(room.has_room(take), "one ended without a present");
        room.sent(frame(4));
        assert!(!room.has_room(take));

        room.frame_starts(true, None, Instant::now());
        assert!(room.has_room(take), "its grace is over");
        room.sent(frame(5));
        for number in [2, 4, 5] {
            room.presents(Some(frame(number)), Instant::now(), take);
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

    /// A tick tells of a frame the window's thread draws for long, and of none that
    /// waits until the thread is done with another window's.
    /// Red-check: take a frame that may start for one that is drawn, and a window
    /// beside a slow one is told that it misses its refreshes.
    #[test]
    fn a_tick_beside_a_frame_that_did_not_start_is_not_its_doing() {
        let (start, interval) = (Instant::now(), Duration::from_millis(10));
        for (starts, told) in [(false, Ticked::Alone), (true, Ticked::Missed)] {
            let mut room = CountedRoom::default();
            let chain = room.state_for_frame(2, Awaits::Room, start, || true);
            assert!(chain.has(Awaits::Room), "it may start");
            if starts {
                room.frame_starts(false, None, start);
            }
            assert!(!room.tick_has_room(start + interval / 2, interval, 2, || true));
            assert!(room.tick_has_room(start + interval * 2, interval, 2, || true));
            assert_eq!(room.ticked(), told);
        }
    }

    /// A tick tells whether the frame before it was seen at the refresh after its start:
    /// not where it was presented later than that, nor where the chain has it still. The
    /// signal of that refresh may come a little after the tick, which is refused so long
    /// and told no lie. Where the refresh is not known, or the tick looks after the second
    /// one, a frame still in the chain, or gone from it, says nothing. One that had nothing
    /// to draw, or whose chain is gone, holds no tick back.
    /// Red-check: judge the chain at the first look, and a late signal makes a frame that
    /// fits one that missed; judge it at any, and one that missed is told to have fitted.
    #[test]
    fn a_tick_tells_whether_the_frame_before_it_missed_its_refresh() {
        const INTERVAL: Duration = Duration::from_millis(16);
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        // Whether the frame starts right after a refresh, when it is presented, when its
        // signal comes, and what each look at the chain finds.
        type Looks = &'static [(u64, Option<Ticked>)];
        let rows: [(bool, u64, u64, Looks); 8] = [
            (true, 10, 16, &[(12, None), (16, Some(Ticked::Fitted))]),
            (true, 10, 17, &[(16, None), (20, Some(Ticked::Fitted))]),
            (true, 10, 32, &[(16, None), (20, Some(Ticked::Missed))]),
            (true, 17, 32, &[(20, Some(Ticked::Missed))]),
            (true, 10, 32, &[(33, Some(Ticked::Alone))]),
            (false, 10, 16, &[(12, None), (16, Some(Ticked::Fitted))]),
            (false, 10, 28, &[(20, Some(Ticked::Alone))]),
            (false, 17, 32, &[(20, Some(Ticked::Missed))]),
        ];
        for (after_refresh, presented, shown, looks) in rows {
            let signal = std::cell::Cell::new(2_u32);
            let take = || takes(&signal);
            let mut room = CountedRoom::default();
            let chain = room.state_for_frame(2, Awaits::Empty, start, take);
            assert_eq!(chain, ChainState::Empty);
            room.frame_starts(false, after_refresh.then_some(start), start);
            room.sent(frame(1));
            room.presents(Some(frame(1)), at(presented), take);
            for (look, told) in looks {
                signal.set(u32::from(*look >= shown));
                let has = room.tick_has_room(at(*look), INTERVAL, 2, take);
                let found = has.then(|| room.ticked());
                assert_eq!(found, *told, "{presented} {shown}: at {look} ms");
            }
        }

        let mut room = CountedRoom::default();
        room.frame_starts(false, Some(start), start);
        assert!(!room.tick_has_room(at(1), INTERVAL, 2, || true));
        room.window_rests();
        assert!(room.tick_has_room(at(2), INTERVAL, 2, || true));
        room.frame_starts(false, Some(start), start);
        room.sent(frame(1));
        room.presents(Some(frame(1)), at(1), || true);
        room.starts_over();
        assert!(room.tick_has_room(at(2), INTERVAL, 2, || true));

        // Presented twice, and the second is in the chain.
        let signal = std::cell::Cell::new(2_u32);
        let take = || takes(&signal);
        let mut room = CountedRoom::default();
        assert!(room.has_room(take));
        room.frame_starts(false, Some(start), start);
        room.sent(frame(1));
        room.presents(Some(frame(1)), at(1), take);
        room.presents(Some(frame(1)), at(2), take);
        signal.set(1);
        assert!(room.tick_has_room(at(16), INTERVAL, 2, take));
        assert_eq!(room.ticked(), Ticked::Alone);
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
        room.presents(Some(frame(1)), Instant::now(), take);
        room.presents(Some(frame(1)), Instant::now(), take);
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
        room.presents(Some(frame(4)), Instant::now(), take);
        assert!(room.sent.is_empty(), "nothing presents a frame before it");

        room.starts_over();
        signal.set(1);
        assert!(room.has_room(take));
        room.sent(frame(5));
        let chain = room.state_for_frame(2, Awaits::Room, Instant::now(), take);
        assert_eq!(chain, ChainState::Full);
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
        /// The presents in the chain, the oldest first.
        chain: VecDeque<Queued>,
        most_queued: u32,
        window: Window,
        tick: Work,
        frames: u64,
        /// When each frame sent and not presented was asked for.
        unshown: VecDeque<u64>,
        /// How long after they were asked for the frames were seen, together.
        latency: u64,
        ticks: u64,
        /// The refreshes at which the chain had nothing to show.
        missed: u64,
        /// The ticks counted from the start, up to the last one the renderer drew.
        passed: u64,
        /// When the renderer asks again for the room it was refused.
        asks_again: u64,
        /// When what the renderer draws is done, and whether that is a tick.
        done: Option<(u64, bool)>,
        /// Until when the window's thread does something else, and asks for no
        /// frame.
        away_until: u64,
        /// The user drags the window's edge: each frame is waited for until it is
        /// shown before the next one starts.
        dragged: bool,
        /// The longest of those waits.
        longest_wait: u64,
        /// The wait of the window's frames; without one they await room alone, as in a
        /// window whose frames miss their refreshes.
        wait: Option<RoomWait>,
        /// How many frames awaited no more than room.
        over_another: u64,
    }

    /// A present in the chain.
    struct Queued {
        /// When the GPU is done with it.
        done: u64,
        /// When the frame it shows was asked for, unless a tick shows it.
        asked: Option<u64>,
    }

    /// How long the renderer and then the GPU take for one thing they draw.
    #[derive(Clone, Copy, Debug, Default)]
    struct Work {
        renderer: u64,
        gpu: u64,
    }

    /// What the window's thread asks for.
    #[derive(Clone, Copy, Default)]
    struct Window {
        frame: Work,
        /// A frame is asked for so often; 0 for one after another.
        every: u64,
        /// After each frame the window asks for one more, which has nothing to draw.
        asks_twice: bool,
    }

    /// What the window's thread is at.
    #[derive(Clone, Copy)]
    enum Doing {
        /// It asks for its next frame from then on, one that has something to draw or
        /// not.
        Asks {
            from: u64,
            asked: Option<u64>,
            draws: bool,
        },
        /// It builds that frame until then, which it asked for first at `asked`.
        Builds { until: u64, asked: u64, draws: bool },
    }

    impl Animated {
        const REFRESH: u64 = 16;
        /// How long the renderer draws a tick.
        const TICK: u64 = 6;

        fn new(depth: u32, adapts: bool) -> Self {
            Self {
                wait: adapts.then(RoomWait::default),
                depth,
                started: Instant::now(),
                now: 0,
                room: CountedRoom::default(),
                signal: std::cell::Cell::new(depth),
                chain: VecDeque::new(),
                most_queued: 0,
                window: Window::default(),
                tick: Work {
                    renderer: Self::TICK,
                    gpu: 0,
                },
                frames: 0,
                unshown: VecDeque::new(),
                latency: 0,
                ticks: 0,
                missed: 0,
                passed: 0,
                asks_again: 0,
                done: None,
                away_until: 0,
                dragged: false,
                longest_wait: 0,
                over_another: 0,
            }
        }

        fn at(&self) -> Instant {
            self.started + Duration::from_millis(self.now)
        }

        /// The renderer presents what it drew: the newest frame sent or, as a tick, the
        /// one before those on their way.
        fn presents(&mut self, tick: bool) {
            let asked = if tick {
                self.ticks += 1;
                None
            } else {
                self.unshown.drain(..).next()
            };
            let shown = self.frames - self.unshown.len() as u64;
            let (now, signal) = (self.at(), &self.signal);
            (self.room).presents(Some(frame(shown)), now, || takes(signal));
            let gpu_free = self.chain.back().map_or(0, |last| last.done);
            let work = if tick { self.tick } else { self.window.frame };
            self.chain.push_back(Queued {
                done: gpu_free.max(self.now) + work.gpu,
                asked,
            });
            let queued = u32::try_from(self.chain.len()).unwrap();
            self.most_queued = self.most_queued.max(queued);
        }

        /// A refresh begins: the display takes the next present the GPU is done with.
        fn refreshes(&mut self) {
            let now = self.now;
            let Some(shown) = self.chain.pop_front_if(|next| next.done <= now) else {
                self.missed += 1;
                return;
            };
            self.signal.set(self.signal.get() + 1);
            self.latency += shown.asked.map_or(0, |asked| now - asked);
        }

        /// Whether the window's next frame starts now.
        fn starts(&mut self) -> bool {
            let (now, signal) = (self.at(), &self.signal);
            let awaits = self.wait.as_ref().map_or(Awaits::Room, RoomWait::awaits);
            let chain = (self.room).state_for_frame(self.depth, awaits, now, || takes(signal));
            let refresh = Some(Refreshes {
                period: Duration::from_millis(Self::REFRESH),
                at: Some(self.started + Duration::from_millis(self.now - self.now % Self::REFRESH)),
            });
            let ticked = self.room.ticked();
            let overrun = match &mut self.wait {
                Some(wait) => (wait.hold(chain, ticked, now) == FrameHold::Free)
                    .then(|| wait.starts(ticked, refresh, now)),
                None => chain.has(awaits).then_some(false),
            };
            if let Some(overrun) = overrun {
                self.over_another += u64::from(awaits == Awaits::Room);
                let after = self.wait.as_ref().and_then(RoomWait::started_after);
                self.room.frame_starts(overrun, after, now);
            }
            overrun.is_some()
        }

        /// Runs `refreshes`, the window's frames each `built` milliseconds long on its
        /// thread, the ticks `phase` after each refresh. The renderer draws one thing at
        /// a time.
        fn run(&mut self, refreshes: u64, built: Option<u64>, phase: u64) {
            let asks = |from, draws| Doing::Asks {
                from,
                asked: None,
                draws,
            };
            let mut doing = asks(0, true);
            let mut waits_since = None;
            let end = self.now + refreshes * Self::REFRESH;
            while self.now < end {
                if self.now.is_multiple_of(Self::REFRESH) {
                    self.refreshes();
                }
                if let Some((_, tick)) = self.done.take_if(|(done, _)| *done == self.now) {
                    self.presents(tick);
                    if !tick && self.dragged {
                        waits_since = Some(self.now + 1);
                    }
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
                match (&mut doing, built) {
                    // The window's thread sleeps.
                    _ if waits_since.is_some() => {}
                    (Doing::Builds { until, .. }, _) if self.now < *until => {}
                    (Doing::Builds { asked, draws, .. }, _) => {
                        let (asked, draws) = (*asked, *draws);
                        if draws {
                            self.frames += 1;
                            self.unshown.push_back(asked);
                            self.room.sent(frame(self.frames));
                        }
                        self.room.window_rests();
                        doing = if draws && self.window.asks_twice {
                            asks(self.now + 1, false)
                        } else {
                            // The next one: at once, or at the next of its times.
                            asks(self.now.next_multiple_of(self.window.every.max(1)), true)
                        };
                    }
                    (Doing::Asks { from, .. }, _) if self.now < (*from).max(self.away_until) => {}
                    (Doing::Asks { asked, draws, .. }, Some(built)) => {
                        let (asked, draws) = (*asked.get_or_insert(self.now), *draws);
                        if self.starts() {
                            doing = Doing::Builds {
                                until: self.now + if draws { built } else { 1 },
                                asked,
                                draws,
                            };
                        }
                    }
                    (Doing::Asks { .. }, None) => {}
                }
                self.renders(phase);
                self.now += 1;
            }
        }

        /// The renderer draws the frame sent to it or, with none, a tick that is due.
        fn renders(&mut self, phase: u64) {
            let tick = (self.now + Self::REFRESH - phase) / Self::REFRESH;
            if self.done.is_some() {
                return;
            }
            if !self.unshown.is_empty() {
                self.done = Some((self.now + self.window.frame.renderer.max(1), false));
                self.passed = tick;
            } else if tick > self.passed && self.now >= self.asks_again {
                let (now, signal) = (self.at(), &self.signal);
                let interval = Duration::from_millis(Self::REFRESH);
                let depth = self.depth;
                if (self.room).tick_has_room(now, interval, depth, || takes(signal)) {
                    self.done = Some((self.now + self.tick.renderer, true));
                    self.passed = tick;
                } else {
                    self.asks_again = self.now + Self::REFRESH / 4;
                }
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
        for (depth, adapts) in [(1, false), (2, false), (2, true)] {
            for phase in [0, 1, 5, 9, 15] {
                if depth == 1 && phase + Animated::TICK > Animated::REFRESH {
                    // Drawn over a refresh, a tick asks while the last is shown:
                    // a chain of one shows it at every second refresh.
                    continue;
                }
                let named = format!(
                    "a chain of {depth}, a lead: {adapts}, ticks {phase} ms after a refresh"
                );
                let mut idle = Animated::new(depth, adapts);
                idle.run(100, None, phase);
                assert!(idle.ticks >= 99, "{named}: {} ticks", idle.ticks);
                assert!(idle.missed <= 2, "{named}: {} missed", idle.missed);

                let mut busy = Animated::new(depth, adapts);
                busy.run(20, None, phase);
                busy.ticks = 0;
                busy.run(100, Some(4), phase);
                assert!(busy.frames >= 98, "{named}: {} frames", busy.frames);
                assert!(busy.ticks <= 2, "{named}: {} ticks", busy.ticks);
                assert!(busy.missed <= 3, "{named}: {} missed", busy.missed);
                assert!(busy.most_queued <= depth, "{named}: a chain too full");
                if adapts {
                    busy.most_queued = 0;
                    busy.run(100, Some(4), phase);
                    assert_eq!(busy.most_queued, 1, "{named}: shown at the next refresh");
                }

                // The last of these frames waits, and its window's thread is away.
                busy.ticks = 0;
                busy.missed = 0;
                busy.away_until = busy.now + 50 * Animated::REFRESH;
                busy.run(50, Some(4), phase);
                assert!(busy.ticks >= 47, "{named}: {} ticks", busy.ticks);
                assert!(busy.missed <= 3, "{named}: {} missed", busy.missed);
                busy.run(50, Some(4), phase);
                assert!(busy.most_queued <= depth, "{named}: a chain too full");

                let mut late = Animated::new(depth, adapts);
                late.run(20, None, phase);
                late.run(400, Some(100), phase);
                assert!(late.frames >= 50, "{named}: {} frames", late.frames);
                assert!(late.missed <= 64, "{named}: {} missed", late.missed);
                assert!(
                    late.most_queued <= depth + 1,
                    "{named}: a frame waits twice"
                );
            }
        }
    }

    /// A window that draws a frame now and then beside an animation of the renderer's: no
    /// refresh goes without a tick or a frame, and the frames that fit a refresh are seen
    /// earlier than over a full chain. Of those that do not, the tries alone cost one each.
    /// That holds also where the window asks once more after each frame and has nothing
    /// to draw, and where its frames come at a multiple of the refresh.
    /// Red-check: take a refused tick for passed, and every ninth refresh shows nothing
    /// new; tell nothing of a frame that was presented late, or that the GPU was not done
    /// with, and each of them misses its refresh for good.
    #[test]
    fn frames_now_and_then_beside_an_animation_cost_it_no_refresh() {
        const PHASES: [u64; 4] = [0, 1, 5, 9];
        let work = |renderer, gpu| Work { renderer, gpu };
        // A frame on the window's thread and on the renderer's, a tick there, whether they
        // fit a refresh, and how many of 1000 refreshes a run may lose, without the second
        // ask and with it.
        let rows = [
            (1, work(1, 1), work(1, 1), true, [0, 0]),
            // One that starts in the middle of a refresh, in place of its tick, ends after it.
            (6, work(4, 2), work(4, 2), true, [6, 6]),
            (4, work(3, 11), work(3, 11), false, [4, 7]),
            // Presented too late to be tried again.
            (10, work(12, 0), work(8, 0), false, [1, 4]),
        ];
        for (built, frame, tick, fits, lost) in rows {
            let run = |adapts, phase, every, asks_twice| {
                let mut run = Animated::new(2, adapts);
                run.tick = tick;
                run.run(20, None, phase);
                run.window = Window {
                    frame,
                    every,
                    asks_twice,
                };
                run.missed = 0;
                run.run(1000, Some(built), phase);
                (run.missed, run.latency / run.frames)
            };
            for (asks_twice, every) in [(false, 144), (false, 149), (true, 144), (true, 149)] {
                let mut latency = [0; 2];
                for phase in PHASES {
                    let full = run(false, phase, every, asks_twice);
                    let lead = run(true, phase, every, asks_twice);
                    assert!(
                        lead.0 <= full.0 + lost[usize::from(asks_twice)],
                        "{built} ms and {frame:?} every {every}, ticks {phase} ms after a \
                         refresh, once more {asks_twice}: {} refreshes lost, {} over a full chain",
                        lead.0,
                        full.0
                    );
                    latency = [latency[0] + full.1, latency[1] + lead.1];
                }
                let [full, lead] = latency.map(|sum| sum / PHASES.len() as u64);
                // Those at a multiple of the refresh find the chain in one state for good.
                let sooner = if fits && every == 149 { 10 } else { 0 };
                assert!(
                    lead + sooner <= full + u64::from(!fits),
                    "{built} ms and {frame:?} every {every}: seen after {lead} ms, not {full}"
                );
            }
        }
    }

    /// A long frame once in some hundred short ones costs its window the shorter latency
    /// for a moment, beside an animation of the renderer's as without one.
    /// Red-check: count no frame that a tick follows, and each long one makes the wait for
    /// the next try longer, up to seventeen seconds.
    #[test]
    fn a_long_frame_now_and_then_beside_an_animation_is_soon_forgotten() {
        for asks_twice in [false, true] {
            for phase in [0, 5, 9] {
                let mut run = Animated::new(2, true);
                run.window = Window {
                    frame: Work {
                        renderer: 1,
                        gpu: 1,
                    },
                    every: 149,
                    asks_twice,
                };
                run.tick = run.window.frame;
                run.run(20, None, phase);
                for long in 1..=6 {
                    run.over_another = 0;
                    run.run(10, Some(40), phase);
                    run.run(1500, Some(2), phase);
                    let most = if asks_twice { 10 } else { 6 };
                    assert!(
                        (1..=most).contains(&run.over_another),
                        "after {long} long ones, ticks {phase} ms after a refresh, once more \
                         {asks_twice}: {} frames over another",
                        run.over_another
                    );
                }
            }
        }
    }

    /// A step of a resize waits for the display beside an animation as long as the
    /// presents before its own take, and no longer: no tick queues up behind them.
    /// Red-check: draw ticks during the wait, and the chain is never empty.
    #[test]
    fn a_step_of_a_resize_ends_beside_an_animation() {
        for (depth, adapts) in [(1, false), (2, false), (2, true)] {
            for phase in [0, 1, 5, 9, 15] {
                let named = format!(
                    "a chain of {depth}, a lead: {adapts}, ticks {phase} ms after a refresh"
                );
                let mut dragged = Animated::new(depth, adapts);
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
        assert!(
            !room.tick_has_room(start, INTERVAL, 2, take),
            "one on its way"
        );
        room.presents(Some(frame(1)), Instant::now(), take);
        assert!(room.tick_has_room(start, INTERVAL, 2, take), "it presented");
        room.presents(Some(frame(1)), Instant::now(), take);
        assert_eq!(signal.get(), 1, "each took one");

        // A frame waits, and its window's thread is away for long.
        let almost = Duration::from_millis(15);
        room.frame_asks(false, start);
        assert!(
            !room.tick_has_room(start + INTERVAL + almost, INTERVAL, 2, take),
            "one waits"
        );
        assert_eq!(signal.get(), 1, "whose room the chain still has");
        assert!(
            room.tick_has_room(start + 2 * INTERVAL, INTERVAL, 2, take),
            "nobody asks for it"
        );
        room.presents(Some(frame(1)), Instant::now(), take);

        // It asks again, and starts.
        signal.set(1);
        assert!(room.has_room(take));
        room.frame_asks(true, start);
        // The loop asks for a paint, then the window's procedure does.
        room.frame_asks(true, start + INTERVAL / 2);
        assert!(
            !room.tick_has_room(start + almost, INTERVAL, 2, take),
            "one is drawn"
        );
        assert!(
            room.tick_has_room(start + INTERVAL, INTERVAL, 2, take),
            "it is late"
        );
        assert!(!room.tick_settled(), "a frame that started waits for none");
        room.window_rests();
        assert!(room.has_room(take), "the unshown tick left its room");
        assert!(
            room.tick_has_room(start, INTERVAL, 2, take),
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
        assert!(room.tick_has_room(start, INTERVAL, 2, take));
        assert!(!room.has_room(take), "the tick has it");
        room.frame_asks(false, start);
        assert!(room.tick_settled(), "the waiting frame has room by that");
        assert!(room.has_room(take));

        // A step of a resize waits for the display.
        room.window_rests();
        assert!(room.tick_has_room(start, INTERVAL, 2, take));
        assert!(!room.is_empty(1, take), "the tick is under way");
        room.step_asks(false, start);
        assert!(!room.settled(Some(frame(1))), "the tick still is");
        assert!(room.tick_settled(), "the chain is empty by that");
        assert!(room.is_empty(1, take));
        room.step_asks(true, start);
        assert!(!room.tick_settled(), "nobody waits");

        room.window_rests();
        assert!(room.tick_has_room(start, INTERVAL, 2, take));
        assert!(!room.tick_settled(), "no frame waits");
        assert!(room.tick_has_room(start, INTERVAL, 2, take));
        room.presents(None, Instant::now(), take);
        assert!(!room.has_room(take), "the tick presented with it");
        signal.set(1);
        assert!(room.has_room(take));

        // One whose end nobody told of holds nothing from the next one's ask.
        room.window_rests();
        assert!(room.tick_has_room(start, INTERVAL, 2, take));
        room.frame_asks(false, start);
        assert!(!room.tick_has_room(start, INTERVAL, 2, take));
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
        room.frame_starts(true, None, started);
        assert!(!room.tick_has_room(started, INTERVAL, 2, take));
        assert!(room.tick_has_room(started + INTERVAL, INTERVAL, 2, take));

        // Its handler panicked, so nothing said that it is over.
        let next = started + 10 * INTERVAL;
        room.frame_asks(true, next);
        room.frame_starts(false, None, next);
        assert!(
            !room.tick_has_room(next, INTERVAL, 2, take),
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
                room.presents(None, Instant::now(), take);
                // It leaves the chain at the next refresh.
                signal.set((signal.get() + 1).min(MOST));
            }
            for _frame in 0..depth {
                assert!(room.has_room(take), "a chain of {depth}");
                room.presents(None, Instant::now(), take);
            }
            assert!(!room.has_room(take), "a chain of {depth} is full");
        }
    }
}
