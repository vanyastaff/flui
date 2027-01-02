//! What an X11 window's renderer presented and has yet to, and what the server said of it: by
//! that the window's next frame starts, the renderer draws a tick of its own (ADR-0495,
//! ADR-0514), and a synchronised resize knows which present answers it.
//!
//! The renderer draws on the raster thread (ADR-0305 §10), so a frame's handler returns before
//! its present is made. A frame sent keeps the room it started with until then, or the next one
//! would start with the same.

#![forbid(unsafe_code)]

use std::time::Duration;

use flui_foundation::{FrameLatency, FrameStamp};
use flui_platform::SettledFrames;
use web_time::Instant;

use super::presented::{Answer, Completion, PresentCount, PresentsInFlight, shows};
use super::resize_sync::DrawnFrame;
use crate::owner::chain_presents::ChainPresents;
use crate::owner::frame_hold::{FrameHold, FrameStart, RoomWait};
use crate::owner::frame_lead::{ChainState, StartQuery};
use crate::owner::frame_pace::FramePace;
use crate::owner::frame_turns::{Awaits, FrameTurns};

/// The presents of one window, and the frames they show. The renderer's thread makes them, and
/// the owner's hears of them and starts the frames.
#[derive(Debug, Default)]
pub(crate) struct WindowPresents {
    in_flight: PresentsInFlight,
    /// The frame the newest present of one shows.
    presented: Option<FrameStamp>,
    /// How many frames the window drew. A tick, which draws the frame before again, is none.
    drawn: u64,
    /// The last of them; `None` where it had no stamp, or none was drawn.
    last_drawn: Option<FrameStamp>,
    /// The last one that changed nothing: what the window showed before it shows it too.
    unchanged: Option<FrameStamp>,
    /// Whether the next refresh is the window's or that of an animation its renderer draws.
    pub(crate) turns: FrameTurns,
    /// Whether the presents of the renderer's chain are to wait for the refresh.
    waits_for_refresh: bool,
    /// From when on another frame may start, if the one under way draws.
    next_after: Option<Instant>,
    /// From when on the next frame may start where no completion holds it back.
    unheld_from: Option<Instant>,
}

/// How often the display of a window is taken to refresh where nothing tells.
const UNKNOWN_REFRESH: Duration = Duration::from_nanos(1_000_000_000 / 60);

/// What puts on the screen what a window drew last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OnItsWay {
    /// The present of this frame, which the renderer has yet to make.
    Frame(FrameStamp),
    /// This present, which the server has yet to complete.
    Present(PresentCount),
}

impl WindowPresents {
    /// The presents of a window whose server tells of none.
    #[cfg(x11_host)]
    pub(crate) fn untold() -> Self {
        Self {
            in_flight: PresentsInFlight::untold(),
            ..Self::default()
        }
    }

    /// The renderer has another swap chain, which holds `latency` presents and made none, or
    /// none. Its presents are to wait for the refresh, or not.
    pub(crate) fn swap_chain(&mut self, latency: Option<FrameLatency>, waits_for_refresh: bool) {
        self.waits_for_refresh = waits_for_refresh;
        self.in_flight.swap_chain(latency);
    }

    /// The window drew `frame`, which the renderer has yet to present.
    pub(crate) fn sent(&mut self, frame: FrameStamp) {
        self.turns.sent(frame);
        self.on_draw(Some(frame));
    }

    fn on_draw(&mut self, frame: Option<FrameStamp>) {
        self.drawn += 1;
        self.last_drawn = frame;
        self.unheld_from = self.next_after.take().or(self.unheld_from);
    }

    /// The renderer is about to present `frame` at `now`, on the server's clock at `monotonic`;
    /// after the `made` presents of its swap chain, where it counts them.
    pub(crate) fn presenting(
        &mut self,
        frame: Option<FrameStamp>,
        made: Option<u64>,
        now: Instant,
        monotonic: Duration,
    ) {
        if !frame.is_some_and(|frame| self.has_drawn(frame)) {
            self.on_draw(frame);
        }
        self.turns.on_present(frame, now);
        self.presented = frame.or(self.presented);
        if let Some(made) = made {
            self.in_flight.presenting(made, frame, monotonic);
        }
    }

    /// The server completed a present, heard at the monotonic clock's `now`.
    pub(crate) fn completed(&mut self, completion: Completion, now: Duration) -> Answer {
        self.in_flight.completed(completion, now)
    }

    /// When the refresh of the newest present taken began, on the server's monotonic clock.
    #[cfg(x11_host)]
    pub(crate) fn refreshed(&self) -> Option<Duration> {
        self.in_flight.refreshed()
    }

    /// Whether the driver may number its presents as the window counts them
    /// ([`PresentsInFlight::may_name_frames`]).
    #[cfg(x11_host)]
    pub(crate) fn may_name_frames(&self) -> bool {
        self.in_flight.may_name_frames()
    }

    /// A frame of the window has `frame_start` at `now`.
    ///
    /// Where the server tells of no present, as Mesa's software driver makes none, nothing else
    /// may keep a window that animates to its display, so after a frame that draws the next one
    /// starts nine tenths of a refresh later at the soonest: a driver that does hold its frames
    /// to the refresh, and numbers them its own way, still finds each on time. The renderer
    /// spaces those of a chain that waits for none itself. The longer interval of an energy saver
    /// is not kept here, as no host keeps it where it hears of no present (ADR-0518).
    pub(crate) fn on_frame_started(&mut self, frame_start: FrameStart, now: Instant) {
        self.turns.on_frame_started(frame_start.start, now);
        let refresh = frame_start.pace.map_or(UNKNOWN_REFRESH, FramePace::refresh);
        self.next_after = Some(now + refresh * 9 / 10);
    }

    /// What holds back, by the `wait` of the window's frames, one asked for at `now` and
    /// `wanted` since then. The newest present the server took was taken at the refresh that
    /// `refreshed` began. One that `awaits` nothing starts whatever the chain holds.
    pub(crate) fn hold(
        &mut self,
        wait: &mut RoomWait,
        awaits: bool,
        wanted: Instant,
        refreshed: Option<Instant>,
        now: Instant,
    ) -> FrameHold {
        let chain = self.in_flight.chain().filter(|_| awaits);
        let start_query = StartQuery {
            chain: chain.map_or(ChainState::Unawaited, |chain| {
                chain.state(self.turns.on_their_way())
            }),
            refreshed,
            // It left the chain then.
            left: refreshed,
            taken_before: Duration::ZERO,
            wanted: Some(wanted),
            drawn_between: self.turns.ticked(),
        };
        let hold = wait.hold(start_query, self.turns.frames_took(), now);
        if chain.is_some() {
            self.turns.frame_asked(hold, wait.due(), now);
            return hold;
        }
        let held = awaits && self.waits_for_refresh;
        match self.unheld_from.filter(|&from| held && from > now) {
            Some(from) => FrameHold::Until(from),
            None => hold,
        }
    }

    /// Whether the renderer may present at `now` what it draws of its own, one tick of an
    /// animation every `interval`: where the refresh is not the window's ([`FrameTurns::next`])
    /// and the chain has room. A chain the server tells nothing of holds none back.
    pub(crate) fn tick_has_room(&mut self, now: Instant, interval: Duration) -> bool {
        let Some(chain) = self.in_flight.chain() else {
            return true;
        };
        let turn = self.turns.next(now, interval, Duration::ZERO);
        let is_empty = || chain.state(0) == EMPTY;
        let room = (turn.tick_needs(is_empty))
            .is_some_and(|needs| chain.has_room(needs, self.turns.on_their_way()));
        if room {
            self.turns.tick_starts();
        }
        room
    }

    /// These frames, if they were on their way, ended without a present. Answers whether the
    /// window's next frame may have by that the room it waits for, which no completion tells
    /// of.
    pub(crate) fn settled(&mut self, settled: SettledFrames) -> bool {
        if let Some(frame) = settled.frame()
            && !self.has_drawn(frame)
        {
            // Drawn on the window's thread, it was not sent.
            self.on_draw(Some(frame));
        }
        if let SettledFrames::Unchanged(frame) = settled {
            self.unchanged = Some(frame);
        }
        self.turns.settled(settled.frame());
        self.may_end_wait()
    }

    /// The tick that had room ended without a present, and answers as [`Self::settled`] does.
    pub(crate) fn tick_settled(&mut self) -> bool {
        self.turns.tick_settled();
        self.may_end_wait()
    }

    fn may_end_wait(&self) -> bool {
        let has_room = |chain: ChainPresents| chain.has_room(1, self.turns.on_their_way());
        self.turns.awaits() == Some(Awaits::Start) && self.in_flight.chain().is_some_and(has_room)
    }

    /// What puts on the screen what the window drew last: the frame it sent last, or the newest
    /// present the server has not completed. `None` where nothing is on its way, or nothing will
    /// tell when that present is shown.
    fn on_its_way(&self) -> Option<OnItsWay> {
        let sent = self.turns.newest_sent().map(OnItsWay::Frame);
        sent.or_else(|| Some(OnItsWay::Present(self.in_flight.on_its_way()?)))
    }

    /// How many frames the window drew, for [`Self::drawn_since`].
    pub(crate) const fn drawn(&self) -> u64 {
        self.drawn
    }

    /// What the window drew in the frame it is done with now, before which it had `drawn` so
    /// many; `asks` whether it asked for another meanwhile. It drew none where the renderer took
    /// no more, with those before still to present, or refused this one, and then another
    /// follows; or where it had no work, and then the last it drew is what it shows, or has yet
    /// to, if the renderer failed at that one.
    pub(crate) fn drawn_since(&self, drawn: u64, asks: bool) -> DrawnFrame {
        if self.drawn == drawn && (asks || self.turns.newest_sent().is_some()) {
            return DrawnFrame::NotYet;
        }
        self.became_of_last()
    }

    /// What became of the frame the window drew last.
    pub(crate) fn became_of_last(&self) -> DrawnFrame {
        match self.last_drawn {
            Some(frame) => self.became_of(frame),
            None => DrawnFrame::By(self.on_its_way()),
        }
    }

    /// What became of `frame`, which was on its way: it still is, or its present is. One that
    /// ended without a present is shown by what the window showed before it, if it changed
    /// nothing, or by the frame sent after it. With none there the window has yet to draw what
    /// it was to show.
    pub(crate) fn became_of(&self, frame: FrameStamp) -> DrawnFrame {
        if self.turns.is_on_its_way(frame) {
            return DrawnFrame::By(Some(OnItsWay::Frame(frame)));
        }
        if self.presented_shows(frame) {
            let present = self.in_flight.that_shows(frame);
            return DrawnFrame::By(present.map(OnItsWay::Present));
        }
        if self.unchanged.is_some_and(|last| shows(last, frame)) {
            return DrawnFrame::By(self.in_flight.on_its_way().map(OnItsWay::Present));
        }
        match self.turns.sent_after(frame) {
            Some(next) => DrawnFrame::By(Some(OnItsWay::Frame(next))),
            None => DrawnFrame::NotYet,
        }
    }

    /// Whether `frame` is one the window is known to have drawn.
    fn has_drawn(&self, frame: FrameStamp) -> bool {
        self.last_drawn.is_some_and(|last| shows(last, frame))
    }

    /// Whether a present was made that shows `frame`.
    fn presented_shows(&self, frame: FrameStamp) -> bool {
        self.presented.is_some_and(|shown| shows(shown, frame))
    }
}

/// A chain whose every present the server completed.
const EMPTY: ChainState = ChainState::Holds {
    presents: 0,
    room: true,
};

#[cfg(test)]
mod tests {
    use flui_foundation::{
        FrameEpoch, PresentationAddress, PresentationId, SurfaceGeneration, UiRuntimeId,
    };

    use super::*;

    const REFRESH: Duration = ms(10);

    const fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    fn frame(epoch: u64) -> FrameStamp {
        let address = PresentationAddress {
            ui_runtime_id: UiRuntimeId::new(1),
            presentation_id: PresentationId::new(1),
        };
        let surface = SurfaceGeneration::ZERO.next();
        FrameStamp::new(address, FrameEpoch::from_raw(epoch), surface)
    }

    fn present(nth: u64) -> OnItsWay {
        OnItsWay::Present(PresentCount(nth))
    }

    /// A window whose chain of such a `latency` showed its first present, of frame 1, and what
    /// its presents are told.
    struct Window {
        presents: WindowPresents,
        wait: RoomWait,
        /// The presents its chain made.
        made: u64,
        start: Instant,
    }

    impl Window {
        fn of(latency: FrameLatency) -> Self {
            let mut window = Self {
                presents: WindowPresents::default(),
                wait: RoomWait::default(),
                made: 0,
                start: Instant::now(),
            };
            window.presents.swap_chain(Some(latency), true);
            window.presents_frame(1);
            window.shows(1);
            window
        }

        /// The renderer presents frame `epoch`, which was sent or, for a tick, is drawn again.
        fn presents_frame(&mut self, epoch: u64) {
            self.presenting(Some(frame(epoch)));
        }

        /// The renderer presents a scene that no frame of the window's tree drew.
        fn presents_scene(&mut self) {
            self.presenting(None);
        }

        fn presenting(&mut self, frame: Option<FrameStamp>) {
            let made = Some(self.made);
            (self.presents).presenting(frame, made, self.start, ms(1));
            self.made += 1;
        }

        /// The server shows the chain's present of that number.
        fn shows(&mut self, serial: u32) {
            let completion = Completion {
                serial,
                taken: true,
                mapped: true,
                ust: ms(1),
            };
            let _answer = self.presents.completed(completion, ms(2));
        }

        /// Whether the window's next frame starts, asked `after` the start.
        fn starts(&mut self, after: Duration) -> bool {
            let now = self.start + after;
            (self.presents).hold(&mut self.wait, true, now, None, now) == FrameHold::Free
        }

        fn ticks(&mut self, after: Duration) -> bool {
            self.presents.tick_has_room(self.start + after, REFRESH)
        }
    }

    /// A frame the raster thread has yet to present keeps the room it started with, so the next
    /// one waits; ended without a present, it leaves the room to that one, which is told of it
    /// since no completion will come. A frame that waits for nothing starts all the same.
    ///
    /// Red-check: count the presents made alone, and two frames start for one room.
    /// ```diff
    /// src/window/linux/x11/window_presents.rs
    /// -chain.state(self.turns.on_their_way())
    /// +chain.state(0)
    /// ```
    #[test]
    fn a_frame_on_its_way_keeps_its_room() {
        let mut window = Window::of(FrameLatency::Low);
        assert!(window.starts(ms(0)), "the chain is empty");
        window.presents.sent(frame(2));
        assert!(!window.starts(ms(1)), "the one before is on its way");
        assert!(
            !window.presents.settled(SettledFrames::Undrawn(frame(1))),
            "it ended long ago"
        );
        assert!(
            window.presents.settled(SettledFrames::Undrawn(frame(2))),
            "its room is free"
        );
        assert!(window.starts(ms(2)));

        window.presents.sent(frame(3));
        window.presents_frame(3);
        assert!(!window.starts(ms(3)), "it waits in the chain");
        let (now, wait) = (window.start + ms(3), &mut RoomWait::default());
        let resized = window.presents.hold(wait, false, now, None, now);
        assert_eq!(resized, FrameHold::Free, "a window manager waits for it");
        window.shows(2);
        assert!(window.starts(ms(4)));
    }

    /// A window whose presents nobody completes starts no more frames than its display shows,
    /// or some 60 a second where nothing tells its refresh; the frame a window manager waits for
    /// starts at once, and so do one after a frame that drew nothing, which is how the raster
    /// thread's end reaches a window that rests, and one of a chain that waits for no refresh.
    #[test]
    fn a_window_nobody_tells_of_keeps_to_its_display() {
        let start = Instant::now();
        let mut window = WindowPresents::default();
        let mut wait = RoomWait::default();
        window.swap_chain(Some(FrameLatency::Low), true);
        let mut hold = |window: &mut WindowPresents, awaits, after| {
            window.hold(&mut wait, awaits, start, None, start + after)
        };
        assert_eq!(hold(&mut window, true, ms(0)), FrameHold::Free, "the first");
        for (epoch, pace, next) in [
            (1, Some(FramePace::of(REFRESH, false)), ms(9)),
            (2, Some(FramePace::of(ms(5), true)), ms(9) / 2),
            (3, None, UNKNOWN_REFRESH * 9 / 10),
        ] {
            window.on_frame_started(RoomWait::default().start_frame(pace, start), start);
            window.presenting(Some(frame(epoch)), Some(epoch - 1), start, ms(1));
            let held = FrameHold::Until(start + next);
            assert_eq!(hold(&mut window, true, ms(1)), held, "{pace:?}");
            assert_eq!(hold(&mut window, false, ms(1)), FrameHold::Free);
            assert_eq!(hold(&mut window, true, next), FrameHold::Free);
        }

        let later = start + ms(20);
        window.on_frame_started(RoomWait::default().start_frame(None, later), later);
        assert_eq!(hold(&mut window, true, ms(21)), FrameHold::Free, "a rest");
        window.sent(frame(4));
        assert_ne!(hold(&mut window, true, ms(21)), FrameHold::Free, "it drew");
        window.swap_chain(Some(FrameLatency::Low), false);
        assert_eq!(hold(&mut window, true, ms(21)), FrameHold::Free);
    }

    /// The renderer's own tick has the room no frame of the window needs: none while one is on
    /// its way or waits, nor while the last one waits to be shown. The frame waits for a tick
    /// under way, and is told where that ends without a present. A chain the server has told
    /// nothing of holds back neither.
    ///
    /// Red-check: let each tick go, and the frame after it finds the chain full.
    /// ```diff
    /// src/window/linux/x11/window_presents.rs
    /// -self.turns.tick_starts();
    /// -}
    /// -room
    /// +self.turns.tick_starts();
    /// +}
    /// +true
    /// ```
    #[test]
    fn a_tick_has_the_room_no_frame_needs() {
        let mut untold = WindowPresents::default();
        untold.swap_chain(Some(FrameLatency::Low), true);
        untold.presenting(Some(frame(1)), Some(0), Instant::now(), ms(1));
        assert!(untold.tick_has_room(Instant::now(), REFRESH));

        let mut window = Window::of(FrameLatency::Low);
        assert!(window.starts(ms(0)));
        let frame_start = window.wait.start_frame(None, window.start);
        window.presents.on_frame_started(frame_start, window.start);
        window.presents.sent(frame(2));
        assert!(!window.ticks(ms(1)), "a frame is on its way");
        window.presents_frame(2);
        assert!(!window.ticks(ms(2)), "it is not shown yet");
        window.shows(2);
        assert!(window.ticks(ms(9)));
        assert!(!window.starts(ms(9)), "the tick has the room");
        assert!(window.presents.tick_settled(), "the frame has it now");
        assert!(window.starts(ms(9)));

        // It never starts, and waits for nothing: the renderer goes on alone.
        window.presents.turns.window_rests();
        assert!(window.ticks(ms(20)));
        window.presents_frame(2);
        assert!(!window.ticks(ms(30)), "the tick before is not shown");
        window.shows(3);
        assert!(window.ticks(ms(30)));
        assert!(!window.presents.tick_settled(), "no frame waits");

        // A chain of two has room beside the frame, whose next may still be asked for.
        let mut deep = Window::of(FrameLatency::Balanced);
        let frame_start = deep.wait.start_frame(None, deep.start);
        deep.presents.on_frame_started(frame_start, deep.start);
        deep.presents.sent(frame(2));
        deep.presents_frame(2);
        deep.presents.turns.window_rests();
        assert!(!deep.ticks(ms(5)), "the last frame is not shown");
        deep.shows(2);
        assert!(deep.ticks(ms(5)));
    }

    /// What a synchronised resize waits for: the frame that repainted for it while the renderer
    /// has it, and then the present that shows it, whatever was sent or drawn since. A frame
    /// that ended without a present is not shown by the ones before it, and leaves the resize to
    /// the next. Nothing is awaited where no completion will name a present.
    ///
    /// Red-check: take the newest present for a frame's own, and a window that animates answers
    /// a resize later at each frame; or the present before for a frame the next one replaced,
    /// and the resize is answered before either is drawn.
    /// ```diff
    /// src/window/linux/x11/window_presents.rs
    /// -let present = self.in_flight.that_shows(frame);
    /// +let present = self.in_flight.on_its_way();
    /// ```
    /// ```diff
    /// src/window/linux/x11/window_presents.rs
    /// -Some(next) => DrawnFrame::By(Some(OnItsWay::Frame(next))),
    /// +Some(next) => DrawnFrame::By(self.in_flight.on_its_way().map(OnItsWay::Present)),
    /// ```
    #[test]
    fn a_resize_waits_for_the_present_of_its_frame() {
        let mut window = Window::of(FrameLatency::Balanced);
        let by_present = |nth| DrawnFrame::By(Some(present(nth)));
        let by_frame = |epoch| DrawnFrame::By(Some(OnItsWay::Frame(frame(epoch))));
        let became = |window: &Window, epoch| window.presents.became_of(frame(epoch));
        assert_eq!(window.presents.on_its_way(), None, "the first is shown");
        window.presents.sent(frame(2));
        let sent = Some(OnItsWay::Frame(frame(2)));
        assert_eq!(window.presents.on_its_way(), sent);
        // A tick draws the frame before again.
        window.presents_frame(1);
        assert_eq!(became(&window, 2), by_frame(2), "a tick is not it");
        window.presents_frame(2);
        assert_eq!(became(&window, 2), by_present(3));
        window.presents.sent(frame(3));
        assert_eq!(became(&window, 2), by_present(3), "nor the next");
        window.presents_frame(3);
        assert_eq!(became(&window, 2), by_present(3), "drawn too");

        // One that failed is not what the one before it shows.
        window.presents.sent(frame(4));
        let _ = window.presents.settled(SettledFrames::Undrawn(frame(4)));
        assert_eq!(became(&window, 4), DrawnFrame::NotYet);
        window.shows(4);
        assert_eq!(became(&window, 4), DrawnFrame::NotYet, "that one is shown");
        assert_eq!(became(&window, 3), DrawnFrame::By(None), "it is shown");
        window.presents_frame(5);
        assert_eq!(became(&window, 4), by_present(5), "the next shows it");

        // One that changed nothing is what the one before it shows.
        window.presents.sent(frame(6));
        let _ = (window.presents).settled(SettledFrames::Unchanged(frame(6)));
        window.presents.sent(frame(7));
        assert_eq!(became(&window, 6), by_present(5));
        window.shows(5);
        assert_eq!(became(&window, 6), DrawnFrame::By(None), "that is shown");
        window.presents_frame(7);

        // One that the frame sent after it replaced is shown by that frame.
        for epoch in [8, 9] {
            window.presents.sent(frame(epoch));
        }
        let _ = window.presents.settled(SettledFrames::Undrawn(frame(8)));
        assert_eq!(became(&window, 8), by_frame(9));
        window.presents_frame(9);
        assert_eq!(became(&window, 8), by_present(7));
    }

    /// Which frame repaints for a resize: one the window sent or presented since it began,
    /// not one from before that the renderer still has. Where it drew none, another follows
    /// if it asks for one or the renderer was full; else what it showed before is the answer.
    /// One without a stamp counts, and a tick, which draws the frame before again, does not.
    ///
    /// Red-check: take the newest on its way, and the window manager is told of a frame of
    /// the old size.
    /// ```diff
    /// src/window/linux/x11/window_presents.rs
    /// -self.became_of_last()
    /// +DrawnFrame::By(self.on_its_way())
    /// ```
    #[test]
    fn a_frame_that_drew_nothing_is_not_answered_by_those_before_it() {
        let mut window = Window::of(FrameLatency::Balanced);
        let drawn = |window: &Window, before, asks| window.presents.drawn_since(before, asks);
        let first = window.presents.drawn();
        assert_eq!(
            drawn(&window, first, false),
            DrawnFrame::By(None),
            "it is shown"
        );
        assert_eq!(
            drawn(&window, first, true),
            DrawnFrame::NotYet,
            "it was refused"
        );

        window.presents.sent(frame(2));
        let second = DrawnFrame::By(Some(OnItsWay::Frame(frame(2))));
        assert_eq!(drawn(&window, first, false), second);
        assert_eq!(drawn(&window, first, true), second, "it animates");
        let full = window.presents.drawn();
        assert_eq!(drawn(&window, full, false), DrawnFrame::NotYet);
        window.presents_frame(2);
        let presented = DrawnFrame::By(Some(present(2)));
        assert_eq!(drawn(&window, first, false), presented, "drawn meanwhile");
        assert_eq!(drawn(&window, full, false), presented, "nothing to draw");
        assert_eq!(
            drawn(&window, full, true),
            DrawnFrame::NotYet,
            "it was refused"
        );
        window.presents_frame(2);
        assert_eq!(drawn(&window, full, true), DrawnFrame::NotYet, "a tick");

        // The renderer failed at it before the handler returned, and tries again later: a
        // frame with no work meanwhile does not say that the window is as it should be.
        window.presents.sent(frame(3));
        let _ = window.presents.settled(SettledFrames::Undrawn(frame(3)));
        assert_eq!(drawn(&window, full, false), DrawnFrame::NotYet, "it failed");
        let failed = window.presents.drawn();
        assert_eq!(drawn(&window, failed, false), DrawnFrame::NotYet, "no work");

        // The next is drawn on the window's thread, which sends none, and changes nothing;
        // the ticks of an animation in it are no frames.
        let _ = (window.presents).settled(SettledFrames::Unchanged(frame(4)));
        let before = DrawnFrame::By(Some(present(3)));
        assert_eq!(drawn(&window, failed, true), before, "as the one before");
        let unchanged = window.presents.drawn();
        window.presents_frame(4);
        assert_eq!(
            drawn(&window, unchanged, true),
            DrawnFrame::NotYet,
            "a tick"
        );

        // A scene plugin's has no stamp, and is drawn before the handler returns.
        window.presents_scene();
        let plugin = DrawnFrame::By(Some(present(5)));
        assert_eq!(drawn(&window, unchanged, true), plugin, "it animates");
    }

    /// A driver that numbers its presents its own way holds no resize back.
    #[test]
    fn a_driver_that_counts_its_own_way_holds_no_resize() {
        let mut foreign = WindowPresents::default();
        foreign.presenting(Some(frame(1)), Some(0), Instant::now(), ms(1));
        assert_eq!(foreign.on_its_way(), None);
        foreign.sent(frame(2));
        assert_eq!(
            foreign.became_of(frame(1)),
            DrawnFrame::By(None),
            "it was made"
        );
    }
}
