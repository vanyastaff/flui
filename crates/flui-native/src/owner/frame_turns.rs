//! Whose drawing the next refresh of a window shows: a frame its own thread starts, or a tick
//! of an animation its renderer draws alone on the raster thread (ADR-0439 §3, ADR-0514 §7).

#![forbid(unsafe_code)]

use std::time::Duration;

use flui_foundation::{FrameStamp, GpuFrameTime};
use smallvec::SmallVec;
use web_time::Instant;

use super::frame_hold::FrameHold;
use super::frame_lead::Start;
use super::frame_times::{FrameTimes, FramesTook};

/// What the window's thread and the thread that presents tell of the window's frames, and
/// which refreshes that leaves to ticks.
///
/// A frame is known by its stamp, since not every present ends one: the ticks present too.
#[derive(Debug, Default)]
pub(crate) struct FrameTurns {
    /// The frames sent to the renderer that neither presented nor ended
    /// without a present, the oldest first.
    sent: SmallVec<[FrameStamp; 2]>,
    /// The renderer draws a tick, which has room of its own. One at a time: a
    /// thread draws its frames and ticks one after another.
    tick: bool,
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
    #[cfg_attr(
        not(any(windows, test)),
        expect(dead_code, reason = "a step of a live resize waits so on Win32 alone")
    )]
    AwaitsDisplay(Instant),
    /// Its next frame may start, first asked then: it does as soon as the thread is done
    /// with what it has before that.
    MayStart(Instant),
    /// It draws [the last frame](FrameTurns::last).
    Draws,
}

/// What the window's thread waits for.
#[cfg(any(windows, x11_host, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Awaits {
    /// Room for its next frame, or that frame's time.
    Start,
    /// That the display took every present.
    Display,
}

/// Whose a refresh of the window is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Turn {
    /// The window's: it has a frame for it, or waits to start one.
    Window,
    /// A tick's.
    Tick,
    /// A tick's, once the display took the window's last frame: its next may be asked for until
    /// then.
    TickOnceShown,
    /// A tick's, and the one after it the window's: the chain needs room for both.
    TickBeforeFrame,
}

impl Turn {
    /// How much room in the chain the renderer's tick needs, `None` where the refresh is not
    /// its own; `shown` whether the display took every present the chain was given.
    #[cfg(any(windows, x11_host, test))]
    pub(crate) fn tick_needs(self, shown: impl FnOnce() -> bool) -> Option<u32> {
        match self {
            Self::Window => None,
            Self::Tick => Some(1),
            Self::TickOnceShown => shown().then_some(1),
            Self::TickBeforeFrame => Some(2),
        }
    }
}

impl FrameTurns {
    /// The window's next frame asked at `now` and was told to `hold`: until it is `due` at
    /// a refresh, where it waits for its time.
    pub(crate) fn frame_asked(&mut self, hold: FrameHold, due: Option<Instant>, now: Instant) {
        if hold == FrameHold::Free {
            self.frame_may_start(now);
        } else {
            self.frame_waits(due, now);
        }
    }

    /// It waits: for room, or for the time to start that has it seen at the refresh `due`.
    fn frame_waits(&mut self, due: Option<Instant>, now: Instant) {
        self.window = WindowThread::AwaitsStart { asked: now, due };
    }

    /// It starts at once. One asked for again before it started keeps its first time, or input
    /// that comes without end and lets no frame start would let no tick be drawn either.
    fn frame_may_start(&mut self, now: Instant) {
        if !matches!(self.window, WindowThread::Draws | WindowThread::MayStart(_)) {
            self.window = WindowThread::MayStart(now);
        }
    }

    /// The window's thread asked at `now` whether the display took every present, and was
    /// `answered`: it waits for that, or no longer.
    #[cfg(any(windows, test))]
    pub(crate) fn step_asks(&mut self, answered: bool, now: Instant) {
        if !answered {
            self.window = WindowThread::AwaitsDisplay(now);
        } else if let WindowThread::AwaitsDisplay(_) = self.window {
            self.window = WindowThread::Idle;
        }
    }

    /// The frame that started last waits before it is presented, though it is drawn: no frame
    /// after it needs as long.
    #[cfg(windows)]
    pub(crate) fn frame_is_held_back(&mut self) {
        self.times.exclude_started_frame();
    }

    /// What the window's thread waits for, if for anything.
    #[cfg(any(windows, x11_host, test))]
    pub(crate) fn awaits(&self) -> Option<Awaits> {
        match self.window {
            WindowThread::AwaitsStart { .. } => Some(Awaits::Start),
            WindowThread::AwaitsDisplay(_) => Some(Awaits::Display),
            WindowThread::Idle | WindowThread::MayStart(_) | WindowThread::Draws => None,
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

    /// A frame of the window starts at `now`, with what it is to `start` with.
    pub(crate) fn on_frame_started(&mut self, start: Option<Start>, now: Instant) {
        self.window = WindowThread::Draws;
        self.ticked = false;
        self.last = Some(LastFrame {
            started: now,
            due: start.and_then(|start| start.due),
            sent: None,
            presented: false,
        });
        self.times.on_frame_started(start);
    }

    /// Whether `frame` is on its way to a present.
    #[cfg(any(x11_host, test))]
    pub(crate) fn is_on_its_way(&self, frame: FrameStamp) -> bool {
        self.sent.contains(&frame)
    }

    /// The newest frame on its way to a present.
    #[cfg(any(x11_host, test))]
    pub(crate) fn newest_sent(&self) -> Option<FrameStamp> {
        self.sent.last().copied()
    }

    /// The first frame sent after `frame` that is on its way to a present.
    #[cfg(any(x11_host, test))]
    pub(crate) fn sent_after(&self, frame: FrameStamp) -> Option<FrameStamp> {
        let is_later =
            |sent: &&FrameStamp| sent.address == frame.address && sent.epoch > frame.epoch;
        self.sent.iter().find(is_later).copied()
    }

    /// Since when a frame of the window is on its way to a present, if one is.
    #[cfg(any(wayland_host, test))]
    pub(crate) fn on_its_way_since(&self) -> Option<Instant> {
        let last = self.last.filter(|_| !self.sent.is_empty())?;
        Some(last.started)
    }

    /// The window's thread is done with the frame it started, which it sent or had
    /// no work for, or with a wait.
    pub(crate) fn window_rests(&mut self) {
        self.window = WindowThread::Idle;
    }

    /// Whose the next refresh is at `now`, where the renderer has something of its own to
    /// present, one tick of an animation every `interval`, which is ready so long `before` the
    /// refresh that shows it.
    ///
    /// A frame of the window shows what the tick would, and later with a tick
    /// before it in the chain. So there is no turn for one while a frame is on its
    /// way, nor while the last one waits in the chain for its refresh and the next may still
    /// be asked for, nor for two intervals after the window's thread asked last for what it
    /// waits for: room, its time or an empty chain, since a refresh brings that. Later than
    /// that the thread is busy, and the ticks go on with the frame's room: the animation
    /// moves on, and the frame takes the next there is.
    ///
    /// A frame that is seen later than at the next refresh, whether it is drawn for that long
    /// or waits for its time, leaves the one before its own to a tick, where the chain has
    /// room for both.
    pub(crate) fn next(&mut self, now: Instant, interval: Duration, before: Duration) -> Turn {
        // The tick before is over, whoever told of its end.
        self.tick = false;
        if !self.sent.is_empty() {
            return Turn::Window;
        }
        let due = match self.window {
            WindowThread::AwaitsStart { due, .. } => due,
            WindowThread::Draws => self.last.and_then(|last| last.due),
            _ => None,
        };
        if due.is_some_and(|due| now + before + interval < due) {
            return Turn::TickBeforeFrame;
        }
        let ago = |then| now.saturating_duration_since(then);
        let frame_comes = match self.window {
            WindowThread::AwaitsStart { asked, .. } | WindowThread::AwaitsDisplay(asked) => {
                ago(asked) < interval * 2
            }
            WindowThread::MayStart(since) => ago(since) < interval,
            WindowThread::Draws => (self.last).is_some_and(|last| now < last.seen(interval)),
            WindowThread::Idle => {
                // The next frame is asked for within an interval, if one comes at all. The
                // word of the refresh that shows the last may come a little after a tick.
                let next_comes = |last: LastFrame| ago(last.started) < interval + interval / 8;
                if (self.last).is_some_and(|last| last.presented && next_comes(last)) {
                    return Turn::TickOnceShown;
                }
                false
            }
        };
        if frame_comes {
            Turn::Window
        } else {
            Turn::Tick
        }
    }

    /// The renderer draws a tick, and has room for its present.
    pub(crate) fn tick_starts(&mut self) {
        self.tick = true;
        self.ticked = true;
    }

    /// How many presents are on their way to the chain: of the frames sent that
    /// have yet to end, and of a tick.
    #[cfg(any(windows, x11_host, test))]
    pub(crate) fn on_their_way(&self) -> usize {
        self.sent.len() + usize::from(self.tick)
    }

    /// `frame` is on its way to a present.
    pub(crate) fn sent(&mut self, frame: FrameStamp) {
        self.sent.push(frame);
        self.window = WindowThread::Idle;
        if let Some(last) = &mut self.last {
            last.sent.get_or_insert(frame);
        }
        self.times.stamped(frame);
    }

    /// `frame`, if it was on its way, ended without a present. Without one, none is on its
    /// way and none has work.
    pub(crate) fn settled(&mut self, frame: Option<FrameStamp>) {
        if let Some(frame) = frame {
            self.sent.retain(|sent| *sent != frame);
        } else {
            self.sent.clear();
            self.window = WindowThread::Idle;
        }
    }

    /// The tick that had room ended without a present.
    pub(crate) fn tick_settled(&mut self) {
        self.tick = false;
    }

    /// A present is made, of `frame` where it shows one: it ends that frame and
    /// each one sent before it, which nothing presents any more. One that shows a
    /// frame presented before is a tick's.
    pub(crate) fn on_present(&mut self, frame: Option<FrameStamp>, now: Instant) {
        let before = self.sent.len();
        if let Some(frame) = frame {
            self.times.on_present(frame, now);
            if let Some(last) = &mut self.last {
                last.presented |= last.sent == Some(frame);
            }
            self.sent
                .retain(|sent| sent.address == frame.address && sent.epoch > frame.epoch);
        }
        if self.sent.len() == before {
            self.tick = false;
        }
    }
}
