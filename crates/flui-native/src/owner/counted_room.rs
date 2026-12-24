//! The room of a swap chain whose signal counts, shared by the frames a window's thread
//! starts and the ticks of an animation its renderer draws alone (ADR-0495, ADR-0504,
//! ADR-0514).

#![forbid(unsafe_code)]

use std::time::Duration;

use flui_foundation::{FrameStamp, GpuFrameTime};
use smallvec::SmallVec;
use web_time::Instant;

use super::frame_hold::Begun;
use super::frame_lead::ChainState;
use super::frame_times::{FrameTimes, FramesTook};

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
    /// A tick had room since the window's last frame started.
    ticked: bool,
    window: WindowThread,
    last: Option<LastFrame>,
    times: FrameTimes,
}

/// The last frame the window's thread started, as the ticks after it find it.
#[derive(Clone, Copy, Debug)]
struct LastFrame {
    started: Instant,
    /// The refresh it is to be seen at, where one is known.
    due: Option<Instant>,
    /// Its stamp, once it was sent.
    sent: Option<FrameStamp>,
    presented: bool,
}

impl LastFrame {
    /// When it is seen, or is not in time, on a display that refreshes every `interval`.
    fn seen(self, interval: Duration) -> Instant {
        self.due.unwrap_or(self.started + interval)
    }
}

/// What the window's thread is at with the chain.
#[derive(Clone, Copy, Debug, Default)]
enum WindowThread {
    /// Nothing: its next frame was not asked for, or had no work the last time it
    /// was.
    #[default]
    Idle,
    /// Its next frame waits for room or for its time.
    AwaitsStart {
        /// When it asked last.
        asked: Instant,
        /// [`LastFrame::due`], where it waits for its time.
        due: Option<Instant>,
    },
    /// It waits until the display took every present, and asked last then.
    AwaitsDisplay(Instant),
    /// Its next frame may start, first asked then: it does as soon as the thread is done
    /// with what it has before that.
    MayStart(Instant),
    /// It draws [the last frame](CountedRoom::last).
    Draws,
}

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
    /// frame, taking what is missing with `take` as in [`Self::has_room`].
    pub(crate) fn state_for_frame(
        &mut self,
        holds: u32,
        mut take: impl FnMut() -> bool,
    ) -> ChainState {
        let presents = self.held(holds, &mut take).max(0) + self.on_their_way();
        ChainState::Holds {
            presents: u32::try_from(presents).unwrap_or(u32::MAX),
            room: self.has_room(take),
        }
    }

    /// The window's next frame asked at `now` and waits: for room, or for the time to start
    /// that has it seen at the refresh `due`.
    pub(crate) fn frame_waits(&mut self, due: Option<Instant>, now: Instant) {
        self.window = WindowThread::AwaitsStart { asked: now, due };
    }

    /// The window's next frame asked at `now` and starts then. One asked for again before it
    /// started keeps its first time, or input that comes without end and lets no frame start
    /// would let no tick be drawn either.
    pub(crate) fn frame_may_start(&mut self, now: Instant) {
        if !matches!(self.window, WindowThread::Draws | WindowThread::MayStart(_)) {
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

    /// Whether the renderer drew on its own since the window's last frame started.
    pub(crate) fn ticked(&self) -> bool {
        self.ticked
    }

    /// What the window's frames took that were measured since the last call.
    pub(crate) fn frames_took(&mut self) -> FramesTook {
        self.times.take()
    }

    /// How long the GPU took for a frame.
    pub(crate) fn gpu(&mut self, time: GpuFrameTime) {
        self.times.gpu(time);
    }

    /// A frame of the window has `begun` at `now`: with room or, as an overrun,
    /// without, and then what its present lacks stays unpaid.
    pub(crate) fn frame_starts(&mut self, begun: Begun, now: Instant) {
        self.window = WindowThread::Draws;
        self.ticked = false;
        self.last = Some(LastFrame {
            started: now,
            due: begun.start.and_then(|start| start.due),
            sent: None,
            presented: false,
        });
        self.times.starts(begun.start);
        let needed = self.on_their_way().saturating_add(1);
        if begun.overrun && self.taken < needed {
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
    /// [`Self::has_room`], in a chain that `holds` so many presents.
    ///
    /// A frame of the window shows what the tick would, and later with a tick
    /// before it in the chain. So there is no room for one while a frame is on its
    /// way, nor while the last one waits in the chain for its refresh and the next may still
    /// be asked for, nor for two intervals after the window's thread asked last for what it
    /// waits for: room, its time or an empty chain, since a refresh brings that. Later than
    /// that the thread is busy, and the ticks go on with the frame's room: the animation
    /// moves on, and the frame takes the next there is.
    ///
    /// A frame that is seen later than at the next refresh, whether it is drawn for that long
    /// or waits for its time, leaves the one before its own to a tick, where the chain has
    /// room for both.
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
        let due = match self.window {
            WindowThread::AwaitsStart { due, .. } => due,
            WindowThread::Draws => self.last.and_then(|last| last.due),
            _ => None,
        };
        let seen_before = due.is_some_and(|due| now + interval < due);
        // How much room the tick needs, that of the window's frame included.
        let needed = if seen_before { 2 } else { 1 };
        let frame_comes = !self.sent.is_empty()
            || match self.window {
                _ if seen_before => false,
                WindowThread::AwaitsStart { asked, .. } | WindowThread::AwaitsDisplay(asked) => {
                    ago(asked) < interval * 2
                }
                WindowThread::MayStart(since) => ago(since) < interval,
                WindowThread::Draws => (self.last).is_some_and(|last| now < last.seen(interval)),
                WindowThread::Idle => {
                    // The next frame is asked for within an interval, if one comes at all. The
                    // signal of the refresh that shows the last may come a little after a tick.
                    let next_comes = |last: LastFrame| ago(last.started) < interval + interval / 8;
                    (self.last).is_some_and(|last| last.presented && next_comes(last))
                        && self.held(holds, &mut take) > 0
                }
            };
        if frame_comes {
            return false;
        }
        while self.taken < needed {
            if !take() {
                return false;
            }
            self.took();
        }
        self.tick = true;
        self.ticked = true;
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
        self.times.stamped(frame);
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
            WindowThread::AwaitsStart { .. } => self.taken > self.on_their_way(),
            WindowThread::AwaitsDisplay(_) => self.on_their_way() == 0,
            WindowThread::Idle | WindowThread::MayStart(_) | WindowThread::Draws => false,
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
        if let Some(frame) = frame {
            self.times.presents(frame, now);
            if let Some(last) = &mut self.last {
                last.presented |= last.sent == Some(frame);
            }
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

    use super::super::frame_hold::{FrameHold, RoomWait};
    use super::super::frame_lead::{Asked, Start, Ticket};
    use super::*;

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
        room.frame_starts(BEGUN_WITHOUT_ROOM, Instant::now());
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
            room.frame_starts(BEGUN_WITHOUT_ROOM, Instant::now());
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
        one.frame_starts(BEGUN_WITHOUT_ROOM, Instant::now());
        assert!(!one.is_empty(1, take));
        shows_one();
        assert!(one.is_empty(1, take));

        // Two of three leave at once: room for one frame more, and no third.
        room.presents(None, Instant::now(), take);
        room.presents(None, Instant::now(), take);
        room.frame_starts(BEGUN_WITHOUT_ROOM, Instant::now());
        room.presents(None, Instant::now(), take);
        shows_one();
        shows_one();
        assert!(!room.is_empty(2, take));
        assert!(room.has_room(take));
        room.presents(None, Instant::now(), take);
        assert!(!room.has_room(take), "both are");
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

        room.frame_starts(BEGUN_WITHOUT_ROOM, Instant::now());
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

    /// A tick tells the next frame that the renderer drew between it and the one before:
    /// what became of that one is not known then.
    /// Red-check: leave the mark of the tick for the frame after the next.
    #[test]
    fn a_frame_learns_of_the_ticks_before_it() {
        let (start, interval) = (Instant::now(), Duration::from_millis(10));
        let mut room = CountedRoom::default();
        assert!(!room.ticked());
        assert!(room.tick_has_room(start, interval, 2, || true));
        assert!(room.ticked());
        room.frame_starts(BEGUN, start);
        assert!(!room.ticked(), "the frame shows what it drew");
        assert!(!room.tick_has_room(start + interval / 2, interval, 2, || true));
        assert!(!room.ticked(), "it had no room");
    }

    /// A tick waits for the refresh that shows the window's last frame, whose signal may
    /// come a little after it, and no longer: a frame that missed it, one that had nothing
    /// to draw and one whose chain is gone hold no tick back.
    /// Red-check: take the refresh after a frame's start for the one that shows it, and a
    /// tick is shown a refresh before a frame that started for the second one.
    #[test]
    fn a_tick_waits_for_the_refresh_that_shows_the_last_frame() {
        const INTERVAL: Duration = Duration::from_millis(16);
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        // When the frame starts, the refresh it is due at, if one is known, when it leaves
        // the chain, and whether each look finds room for a tick.
        type Looks = &'static [(u64, bool)];
        let rows: [(u64, Option<u64>, u64, Looks); 8] = [
            (0, Some(16), 16, &[(12, false), (16, true)]),
            (0, Some(16), 17, &[(16, false), (17, true)]),
            (0, Some(16), 32, &[(17, false), (18, true)]),
            (13, Some(16), 16, &[(14, false), (16, true)]),
            (13, Some(32), 32, &[(29, false), (30, false), (31, true)]),
            (4, None, 16, &[(15, false), (16, true)]),
            (4, None, 32, &[(19, false), (22, true)]),
            (4, Some(32), 16, &[(15, false), (16, true)]),
        ];
        for (starts, due, shown, looks) in rows {
            let signal = std::cell::Cell::new(2_u32);
            let take = || takes(&signal);
            let mut room = CountedRoom::default();
            assert!(room.has_room(take));
            room.frame_starts(begun(due.map(at)), at(starts));
            room.sent(frame(1));
            room.presents(Some(frame(1)), at(starts + 1), take);
            for &(look, has) in looks {
                signal.set(signal.get() + u32::from(look == shown));
                assert_eq!(
                    room.tick_has_room(at(look), INTERVAL, 2, take),
                    has,
                    "from {starts} to {due:?}, out of the chain at {shown}: at {look} ms"
                );
            }
        }

        // One that is due two refreshes later leaves the first to a tick, with room for both.
        for (holds, has) in [(1, false), (2, true)] {
            let signal = std::cell::Cell::new(holds);
            let take = || takes(&signal);
            let mut room = CountedRoom::default();
            assert!(room.has_room(take));
            room.frame_starts(begun(Some(at(32))), start);
            assert_eq!(room.tick_has_room(at(2), INTERVAL, holds, take), has);
            assert!(!room.tick_has_room(at(17), INTERVAL, holds, take));
        }

        // One that is drawn for longer than it had.
        let mut room = CountedRoom::default();
        room.frame_starts(begun(Some(at(16))), start);
        assert!(!room.tick_has_room(at(15), INTERVAL, 2, || true));
        assert!(room.tick_has_room(at(16), INTERVAL, 2, || true));

        let mut room = CountedRoom::default();
        room.frame_starts(begun(Some(at(16))), start);
        assert!(!room.tick_has_room(at(1), INTERVAL, 2, || true));
        room.window_rests();
        assert!(room.tick_has_room(at(2), INTERVAL, 2, || true));
        room.frame_starts(begun(Some(at(16))), start);
        room.sent(frame(1));
        room.presents(Some(frame(1)), at(1), || true);
        room.starts_over();
        assert!(room.tick_has_room(at(2), INTERVAL, 2, || true));
    }

    /// A frame that starts with room, on a display whose pace is not known.
    const BEGUN: Begun = Begun {
        overrun: false,
        start: None,
    };

    /// One that went ahead without.
    const BEGUN_WITHOUT_ROOM: Begun = Begun {
        overrun: true,
        start: None,
    };

    /// One that is to be seen at the refresh `due`.
    fn begun(due: Option<Instant>) -> Begun {
        Begun {
            overrun: false,
            start: Some(Start {
                ticket: Ticket {
                    number: 1,
                    after_rest: false,
                },
                due,
                planned: due,
                follows: None,
            }),
        }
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
        let full = ChainState::Holds {
            presents: 2,
            room: false,
        };
        assert_eq!(room.state_for_frame(2, take), full);
        room.frame_waits(None, Instant::now());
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
        /// The refresh, counted from the start, that the last frame is to be seen at, where
        /// one is known: the renderer draws the tick after it from then on.
        due: Option<u64>,
        /// How long after a refresh the renderer wakes for such a tick.
        wakes_late: u64,
        /// How long before a refresh a present is done that it shows.
        taken_before: u64,
        /// When the renderer asks again for the room it was refused.
        asks_again: u64,
        /// When what the renderer draws is done, and whether that is a tick.
        done: Option<(u64, bool)>,
        /// The times the GPU has still to tell, with when it does.
        timed: VecDeque<(u64, GpuFrameTime)>,
        /// Until when the window's thread does something else, and asks for no
        /// frame.
        away_until: u64,
        /// The user drags the window's edge: each frame is waited for until it is
        /// shown before the next one starts.
        dragged: bool,
        /// The longest of those waits.
        longest_wait: u64,
        /// The wait of the window's frames; without one they await room alone.
        wait: Option<RoomWait>,
        /// Until when the window's thread sleeps, where the chain has no word for it.
        sleeps_until: u64,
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

        fn new(depth: u32, leads: bool) -> Self {
            Self {
                wait: leads.then(RoomWait::default),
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
                due: None,
                wakes_late: 0,
                taken_before: 0,
                asks_again: 0,
                done: None,
                timed: VecDeque::new(),
                away_until: 0,
                dragged: false,
                longest_wait: 0,
                sleeps_until: 0,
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
            let shown = frame(self.frames - self.unshown.len() as u64);
            let (now, signal) = (self.at(), &self.signal);
            (self.room).presents(Some(shown), now, || takes(signal));
            let gpu_free = self.chain.back().map_or(0, |last| last.done);
            let work = if tick { self.tick } else { self.window.frame };
            let done = gpu_free.max(self.now) + work.gpu;
            self.chain.push_back(Queued { done, asked });
            let gpu = Duration::from_millis(work.gpu);
            (self.timed).push_back((done, GpuFrameTime::new(shown.epoch, gpu)));
            let queued = u32::try_from(self.chain.len()).unwrap();
            self.most_queued = self.most_queued.max(queued);
        }

        /// A refresh begins: the display takes the next present the GPU is done with.
        fn refreshes(&mut self) {
            let now = self.now;
            let taken = now.saturating_sub(self.taken_before);
            let Some(shown) = self.chain.pop_front_if(|next| next.done <= taken) else {
                self.missed += 1;
                return;
            };
            self.signal.set(self.signal.get() + 1);
            self.latency += shown.asked.map_or(0, |asked| now - asked);
        }

        /// Whether the window's next frame, wanted at `asked`, starts now.
        fn starts(&mut self, asked: u64) -> bool {
            if self.now < self.sleeps_until {
                return false;
            }
            let (now, signal) = (self.at(), &self.signal);
            let refreshed = self.now - self.now % Self::REFRESH;
            let at = |ms| self.started + Duration::from_millis(ms);
            let asked = Asked {
                chain: (self.room).state_for_frame(self.depth, || takes(signal)),
                refreshed: Some(at(refreshed)),
                left: Some(at(refreshed)),
                wanted: Some(at(asked)),
                drawn_between: self.room.ticked(),
            };
            let took = self.room.frames_took();
            let begun = match &mut self.wait {
                Some(wait) => match wait.hold(asked, took, now) {
                    FrameHold::Until(until) if !wait.awaits_chain() => {
                        let millis = (until - self.started).as_nanos().div_ceil(1_000_000);
                        self.sleeps_until = u64::try_from(millis).unwrap();
                        None
                    }
                    FrameHold::Free => {
                        Some(wait.starts(Some(Duration::from_millis(Self::REFRESH))))
                    }
                    _ => None,
                },
                None => {
                    matches!(asked.chain, ChainState::Holds { room: true, .. }).then_some(BEGUN)
                }
            };
            if begun.is_none() {
                let due = self.wait.as_ref().and_then(RoomWait::due);
                self.room.frame_waits(due, now);
            }
            if let Some(begun) = begun {
                self.room.frame_may_start(now);
                self.due = begun.start.and_then(|start| start.due).map(|due| {
                    let since = (due - self.started).as_millis();
                    u64::try_from(since).unwrap() / Self::REFRESH
                });
                self.room.frame_starts(begun, now);
            }
            begun.is_some()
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
                while let Some((_, time)) = self.timed.pop_front_if(|(told, _)| *told <= self.now) {
                    self.room.gpu(time);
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
                        if self.starts(asked) {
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

        /// The renderer draws the frame sent to it or, with none, a tick that is due, `phase`
        /// after a refresh until a frame says when it is seen.
        fn renders(&mut self, phase: u64) {
            let phase = self.due.map_or(phase, |_| self.wakes_late);
            let tick = (self.now + Self::REFRESH - phase) / Self::REFRESH;
            if self.done.is_some() {
                return;
            }
            if !self.unshown.is_empty() {
                self.done = Some((self.now + self.window.frame.renderer.max(1), false));
                self.passed = self.due.unwrap_or(tick);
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
        for (depth, leads) in [(1, false), (2, false), (2, true)] {
            for phase in [0, 1, 5, 9, 15] {
                if depth == 1 && phase + Animated::TICK > Animated::REFRESH {
                    // Drawn over a refresh, a tick asks while the last is shown:
                    // a chain of one shows it at every second refresh.
                    continue;
                }
                let named = format!(
                    "a chain of {depth}, a lead: {leads}, ticks {phase} ms after a refresh"
                );
                let mut idle = Animated::new(depth, leads);
                idle.run(100, None, phase);
                assert!(idle.ticks >= 99, "{named}: {} ticks", idle.ticks);
                assert!(idle.missed <= 2, "{named}: {} missed", idle.missed);

                let mut busy = Animated::new(depth, leads);
                busy.run(20, None, phase);
                busy.ticks = 0;
                busy.run(100, Some(4), phase);
                assert!(busy.frames >= 98, "{named}: {} frames", busy.frames);
                assert!(busy.ticks <= 2, "{named}: {} ticks", busy.ticks);
                assert!(busy.missed <= 3, "{named}: {} missed", busy.missed);
                assert!(busy.most_queued <= depth, "{named}: a chain too full");
                if leads {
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

                let mut late = Animated::new(depth, leads);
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
    /// earlier than over a full chain. Of those that do not, the first ones alone cost one
    /// each. That holds also where the window asks once more after each frame and has nothing
    /// to draw, and where its frames come at a multiple of the refresh.
    /// Red-check: take a refused tick for passed, and every ninth refresh shows nothing
    /// new; forget how long the last frame took, or have no tick drawn in the refresh before
    /// the one a long frame is due at, while it is drawn or while it waits, and each of those
    /// misses one.
    #[test]
    fn frames_now_and_then_beside_an_animation_cost_it_no_refresh() {
        const PHASES: [u64; 4] = [0, 1, 5, 9];
        let work = |renderer, gpu| Work { renderer, gpu };
        // A frame on the window's thread and on the renderer's, a tick there, and whether
        // they fit a refresh.
        let rows = [
            (1, work(1, 1), work(1, 1), true),
            (6, work(4, 2), work(4, 2), true),
            (4, work(3, 11), work(3, 11), false),
            (10, work(12, 0), work(8, 0), false),
        ];
        for (built, frame, tick, fits) in rows {
            let run = |leads, phase, every, asks_twice| {
                let mut run = Animated::new(2, leads);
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
                        lead.0 <= full.0 + if fits { 0 } else { 2 },
                        "{built} ms and {frame:?} every {every}, ticks {phase} ms after a \
                         refresh, once more {asks_twice}: {} refreshes lost, {} over a full chain",
                        lead.0,
                        full.0
                    );
                    latency = [latency[0] + full.1, latency[1] + lead.1];
                }
                let [full, lead] = latency.map(|sum| sum / PHASES.len() as u64);
                // Those at a multiple of the refresh find the chain in one state for good.
                let sooner = if fits && every == 149 { 7 } else { 0 };
                assert!(
                    lead + sooner <= full + u64::from(!fits),
                    "{built} ms and {frame:?} every {every}: seen after {lead} ms, not {full}"
                );
            }
        }
    }

    /// Letters typed beside an animation cost it no refresh in a window that drew too few
    /// frames in a row to know its lead: each is seen at the next refresh that the chain has
    /// no tick for, whether the compositor takes what that shows as it begins or before, and
    /// the tick after it is drawn then.
    /// Red-check: guess the refresh of the first frame after a rest by the window's lead, and
    /// each letter typed right after a refresh leaves the next one empty; have one that waits
    /// for its time start as late as its own time allows, and the compositor misses it.
    #[test]
    fn letters_beside_an_animation_cost_it_no_refresh() {
        for (every, taken_before) in (140..=160).flat_map(|every| [(every, 0), (every, 2)]) {
            let mut typed = Animated::new(2, true);
            typed.wakes_late = 2;
            typed.taken_before = taken_before;
            typed.tick = Work {
                renderer: 1,
                gpu: 1,
            };
            typed.run(20, None, 0);
            typed.window.frame = typed.tick;
            typed.run(2, Some(1), 0);
            typed.window.every = every;
            typed.window.asks_twice = true;
            typed.missed = 0;
            typed.run(500, Some(1), 0);
            let missed = typed.missed;
            assert_eq!(missed, 0, "every {every} ms, taken {taken_before} before");
        }
    }

    /// A step of a resize waits for the display beside an animation as long as the
    /// presents before its own take, and no longer: no tick queues up behind them.
    /// Red-check: draw ticks during the wait, and the chain is never empty.
    #[test]
    fn a_step_of_a_resize_ends_beside_an_animation() {
        for (depth, leads) in [(1, false), (2, false), (2, true)] {
            for phase in [0, 1, 5, 9, 15] {
                let named = format!(
                    "a chain of {depth}, a lead: {leads}, ticks {phase} ms after a refresh"
                );
                let mut dragged = Animated::new(depth, leads);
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
        room.frame_may_start(start);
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
        room.frame_waits(None, start);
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
        room.frame_may_start(start);
        // The loop asks for a paint, then the window's procedure does.
        room.frame_may_start(start + INTERVAL / 2);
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
        room.frame_waits(None, start);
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
        room.frame_waits(None, start);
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
        room.frame_waits(None, asked);
        room.frame_starts(BEGUN_WITHOUT_ROOM, started);
        assert!(!room.tick_has_room(started, INTERVAL, 2, take));
        assert!(room.tick_has_room(started + INTERVAL, INTERVAL, 2, take));

        // Its handler panicked, so nothing said that it is over.
        let next = started + 10 * INTERVAL;
        room.frame_may_start(next);
        room.frame_starts(BEGUN, next);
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
