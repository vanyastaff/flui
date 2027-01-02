//! The frames of an AppKit window, as its Metal layer takes and shows them: when the next one
//! starts (ADR-0514), and what is reported of those the screen showed.
//!
//! The renderer presents each frame to the layer on the window's own thread. The window server
//! takes one of them at each refresh, composes the screen with it, shows it at the refresh
//! after that or the next ([`server_depth`](super::server_depth)), and gives the drawable of the
//! one before back to the layer as it takes the next. Metal tells of each as it goes on the
//! screen, on a thread of its own: a refresh or two after the layer had room again. A frame that
//! started without room would end in `nextDrawable`, which holds the main thread for up to a
//! second, with the input of every window behind it; one that started sooner than its work needs
//! shows older input than it could.
//!
//! Nothing here names a class of AppKit, so every host runs its tests; the layer that tells
//! of the presents is [`metal_layer`](super::metal_layer)'s.

#![forbid(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use smallvec::SmallVec;

use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::{FrameLatency, FrameStamp, GpuFrameTime};
use flui_platform::{
    DisplayId, DisplayRevision, DisplaySnapshot, FramePresented, FrameRequest, RefreshPeriod,
};
use web_time::Instant;

use super::server_depth::{ServerDepth, ShownPresent};
use crate::owner::frame_asked::FrameAsked;
use crate::owner::frame_hold::{FrameHold, RoomWait};
use crate::owner::frame_lead::{ChainState, StartQuery};
use crate::owner::frame_pace::FramePace;
use crate::owner::frame_times::FrameTimes;
use crate::owner::frame_timing::{
    PresentationReports, frame_request_now, frame_request_of, rebased_at,
};

/// A reading of the media clock Metal stamps its presents by, beside the clocks FLUI keeps.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MediaNow {
    /// `CACurrentMediaTime`, in seconds.
    pub(crate) media_secs: f64,
    /// The event clock, in nanoseconds.
    pub(crate) event: u64,
    pub(crate) instant: Instant,
}

impl MediaNow {
    /// This reading of the media clock and `secs` of the same. `None` where `secs` is Metal's
    /// "never shown", a time of 0 or less, or no finite number of seconds.
    fn with_stamp(self, secs: f64) -> Option<(Duration, Duration)> {
        let stamp = Duration::try_from_secs_f64(secs)
            .ok()
            .filter(|stamp| !stamp.is_zero())?;
        Some((Duration::try_from_secs_f64(self.media_secs).ok()?, stamp))
    }
}

/// How long the refreshes of a display are counted on from one that showed a present: the
/// error of the period adds up.
const COUNTED: Duration = Duration::from_millis(250);

/// How many presents are made at most before a GPU that tells the time of its frames told that
/// of the first one.
const UNTIMED: u64 = 8;

/// By how many of the last frames the soonest and the latest end of the next one are told.
const GPU_TIMES: usize = 8;

/// A present that Metal has not told of.
#[derive(Debug, Clone, Copy)]
struct Unshown {
    /// Its number in the layer.
    number: u64,
    /// When the GPU is done with it, by how long the last frame known took there: the window
    /// server takes it no sooner.
    done: Instant,
    /// Between which times it is done, by the shortest and the longest of the last ones.
    between: [Instant; 2],
}

/// What the renderer presented to a window's layer, and when the screen last showed a new
/// one.
///
/// The layer is the window's for good: what it holds stays in it as the renderer configures it
/// again.
#[derive(Debug, Default)]
struct LayerPresents {
    /// How many presents wait in the layer for the window server, beside the one it took last;
    /// `None` while the renderer draws nothing to the layer.
    holds: Option<FrameLatency>,
    /// How many were made.
    made: u64,
    /// Those not shown yet, the oldest first: the server takes them in their order.
    unshown: SmallVec<[Unshown; 3]>,
    refreshed: Option<Instant>,
    /// How long the GPU took for the last frames it told of, the newest last.
    gpu: VecDeque<Duration>,
    /// How many refreshes after the window server took a present it is shown.
    depth: ServerDepth,
    /// How many presents were made for a display that ran at another rate: they tell nothing of
    /// that.
    unjudged: u64,
}

/// What a window's layer has for the next frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LayerRoom {
    chain: ChainState,
    /// The refresh at which the layer has room though nothing tells of it: the window server
    /// takes a present then and shows none.
    from: Option<Instant>,
}

impl LayerPresents {
    /// A present is made at `now`. Answers its number.
    fn on_present_started(&mut self, now: Instant) -> u64 {
        self.made += 1;
        let last = self.unshown.last();
        // The GPU begins with it once it is done with the one before.
        let ends = |before: Option<Instant>, took: Option<&Duration>| {
            before.map_or(now, |before| before.max(now)) + took.copied().unwrap_or_default()
        };
        self.unshown.push(Unshown {
            number: self.made,
            done: ends(last.map(|last| last.done), self.gpu.back()),
            between: [
                ends(last.map(|last| last.between[0]), self.gpu.iter().min()),
                ends(last.map(|last| last.between[1]), self.gpu.iter().max()),
            ],
        });
        self.made
    }

    /// The GPU took so long for a frame.
    fn drawn_in(&mut self, took: Duration) {
        if self.gpu.len() == GPU_TIMES {
            self.gpu.pop_front();
        }
        self.gpu.push_back(took);
    }

    /// The window is on another display, or its display runs at another rate.
    fn at_another_display(&mut self) {
        self.depth = ServerDepth::default();
        self.unjudged = self.made;
    }

    /// Metal is done with the present of that `number`, and so with those before it: `at` that
    /// refresh, of a display that has one every `period`, or without showing it.
    fn shown(&mut self, number: u64, at: Option<Instant>, period: Option<Duration>) {
        let shown = self.unshown.iter().find(|present| present.number == number);
        if let (Some(&Unshown { between, .. }), Some(at), Some(period)) = (shown, at, period)
            && self.is_timed()
            && number > self.unjudged
        {
            let present = ShownPresent {
                done: between,
                at,
                before: self.refreshed,
            };
            self.depth.shown(present, period);
        }
        self.unshown.retain(|present| present.number > number);
        self.refreshed = at.or(self.refreshed);
    }

    /// Whether the end of a frame is known, by how long the GPU took for others.
    fn is_timed(&self) -> bool {
        !self.gpu.is_empty() || self.made > UNTIMED
    }

    /// When the window server takes each present not shown, on a display that refreshes every
    /// `period`: one at each refresh, the first with its frame done. `None` where no refresh is
    /// known.
    fn taken(&self, period: Duration) -> Option<SmallVec<[Instant; 3]>> {
        let known = self.refreshed.filter(|_| self.is_timed())?;
        let mut last = None;
        self.unshown
            .iter()
            .map(|present| {
                // The one shown at that refresh was taken so many before it, and the server took
                // one at each since, where there was one.
                let from = last.map_or_else(
                    || known.checked_sub(period * (self.depth.refreshes() - 1)),
                    |last: Instant| last.checked_add(period),
                )?;
                let until = present.done.saturating_duration_since(from);
                if until > COUNTED {
                    return None;
                }
                let refreshes = until.as_nanos().div_ceil(period.as_nanos().max(1));
                last = Some(from + period.saturating_mul(u32::try_from(refreshes).ok()?));
                last
            })
            .collect()
    }

    /// What the layer has at `now`, on a display that refreshes every `period`, where that is
    /// known.
    ///
    /// A present counts as taken from its refresh on, for as many as the server needs to show
    /// it: one still not shown after that waits in the layer, as in a window that another covers,
    /// and so do those behind it. A frame started over them would find no drawable.
    fn room(&self, now: Instant, period: Option<Duration>) -> LayerRoom {
        let Some(holds) = self.holds else {
            return LayerRoom {
                chain: ChainState::Unawaited,
                from: None,
            };
        };
        let holds = usize::try_from(holds.frames()).unwrap_or(usize::MAX);
        // When each is taken, and in how many refreshes from now the last one is seen.
        let counted = period.and_then(|period| {
            let taken = self.taken(period)?;
            let seen = |taken: &Instant| *taken + period * self.depth.refreshes();
            // Metal's word of a present comes a little after it is seen.
            let in_time = (taken.first()).is_none_or(|first| now < seen(first) + period / 8);
            let last = in_time.then(|| taken.last().map(seen)).flatten();
            let until = last?.saturating_duration_since(now).as_nanos();
            let refreshes = until.div_ceil(period.as_nanos().max(1));
            let presents = usize::try_from(refreshes).unwrap_or(usize::MAX);
            // Those seen now are in it as well, until their word comes.
            Some((taken, presents.max(self.unshown.len())))
        });
        let (taken, presents) = counted.unwrap_or((SmallVec::new(), self.unshown.len()));
        let waiting = self.unshown.len() - taken.iter().filter(|at| **at <= now).count();
        // The one whose refresh leaves room.
        let leaves = (self.unshown.len().checked_sub(holds)).and_then(|at| taken.get(at));
        let room = waiting < holds;
        LayerRoom {
            chain: ChainState::Holds {
                presents: u32::try_from(presents).unwrap_or(u32::MAX),
                room,
            },
            from: leaves.filter(|_| !room).copied(),
        }
    }
}

/// What the present of one drawable writes for the drawable's presented handler.
#[derive(Debug, Clone, Copy)]
struct PresentRecord {
    /// The present's number in the layer.
    number: u64,
    /// The frame it shows, `None` for one that shows no frame of the window.
    frame: Option<FrameStamp>,
}

/// Where the present of one drawable says what it shows: empty for a drawable that nothing
/// is presented in.
#[derive(Debug, Clone, Default)]
pub(crate) struct DrawableSlot(Arc<OnceLock<PresentRecord>>);

/// The frames of one window: shared by the window, which asks for them, its layer, whose
/// drawables they are drawn in, the handlers Metal calls as it shows them, on a thread of
/// its own, and the surface the renderer presents them through.
#[derive(Default)]
pub(crate) struct LayerFrames {
    /// The window's next frame, asked for or not.
    pub(crate) asked: FrameAsked,
    /// Where the frames shown are reported, once the window said so.
    reports: OnceLock<PresentationReports>,
    /// Has the window look again at the frame it held back.
    looks_again: OnceLock<Box<dyn Fn() + Send + Sync>>,
    /// The refresh interval of the display the window is on, in nanoseconds, which the
    /// window keeps current: 0 when variable or unknown.
    refresh_nanos: AtomicU64,
    /// The slot of the newest drawable that the layer handed out and no present has claimed
    /// yet: the next present of the window presents that one.
    armed: CrossThreadMutex<Option<DrawableSlot>>,
    presents: CrossThreadMutex<LayerPresents>,
    times: CrossThreadMutex<FrameTimes>,
}

impl LayerFrames {
    /// Report the frames shown to `reports` from now on; a layer reports to one window.
    pub(crate) fn report_to(&self, reports: PresentationReports) {
        if self.reports.set(reports).is_err() {
            tracing::warn!(
                target: "flui.present",
                "a Metal layer was told a second window to report to; it keeps the first"
            );
        }
    }

    /// `looks_again`, called on any thread, has the window look again at the frame it asked
    /// for, whose wait may be over ([`FrameRoom::hold`]). A layer has one window.
    pub(crate) fn wake_by(&self, looks_again: Box<dyn Fn() + Send + Sync>) {
        let _ = self.looks_again.set(looks_again);
    }

    /// The display under the window refreshes as `new` says from now on.
    pub(crate) fn set_refresh(&self, new: NewRefresh) {
        let nanos = new.period.map_or(0, |period| {
            u64::try_from(period.as_nanos()).unwrap_or(u64::MAX)
        });
        let is_another_rate = self.refresh_nanos.swap(nanos, Ordering::Relaxed) != nanos;
        if is_another_rate || new.is_another_display {
            self.presents.lock().at_another_display();
        }
    }

    fn refresh(&self) -> Option<RefreshPeriod> {
        match self.refresh_nanos.load(Ordering::Relaxed) {
            0 => None,
            nanos => RefreshPeriod::try_from(Duration::from_nanos(nanos)).ok(),
        }
    }

    /// The renderer configured the layer to hold `latency` presents, or let go of it.
    pub(crate) fn configured(&self, latency: Option<FrameLatency>) {
        self.presents.lock().holds = latency;
    }

    /// A drawable was handed out: the slot its present writes in.
    pub(crate) fn arm(&self) -> DrawableSlot {
        let slot = DrawableSlot::default();
        *self.armed.lock() = Some(slot.clone());
        slot
    }

    /// The window is about to present the drawable handed out last, showing `frame` (`None`
    /// for a present that shows no frame of the window): its slot takes the frame, and the
    /// window's reports learn which presentation the window presents.
    pub(crate) fn presenting(&self, frame: Option<FrameStamp>) {
        self.on_present_at(frame, Instant::now());
    }

    fn on_present_at(&self, frame: Option<FrameStamp>, now: Instant) {
        if let Some(reports) = self.reports.get() {
            reports.presenting(frame);
        }
        if let Some(frame) = frame {
            self.times.lock().on_present(frame, now);
        }
        // A present in no drawable of the layer's own is told of by nobody.
        let Some(slot) = self.armed.lock().take() else {
            return;
        };
        let number = self.presents.lock().on_present_started(now);
        let _ = slot.0.set(PresentRecord { number, frame });
    }

    /// Metal is done with the drawable of `slot`, as its handler hears at `now`: it went on
    /// the screen `at_secs` of the media clock, or was skipped, which is 0. The frame is
    /// reported, and a window that holds one back looks again.
    pub(crate) fn shown(&self, slot: &DrawableSlot, at_secs: f64, now: MediaNow) {
        let Some(&PresentRecord { number, frame }) = slot.0.get() else {
            return;
        };
        let stamped = now.with_stamp(at_secs);
        {
            let at = stamped
                .and_then(|(media, stamp)| now.instant.checked_sub(media.saturating_sub(stamp)));
            let period = self.refresh().map(RefreshPeriod::get);
            self.presents.lock().shown(number, at, period);
        }
        match (frame, stamped) {
            (Some(frame), Some((media_now, stamp))) => {
                let at = rebased_at(now.event, media_now, stamp);
                let refresh = self.refresh();
                tracing::trace!(
                    target: "flui.present",
                    epoch = frame.epoch.get(),
                    presented_secs = at_secs,
                    media_now_secs = now.media_secs,
                    at_ns = at.as_nanos(),
                    refresh_ns = refresh.map(|refresh| refresh.get().as_nanos()),
                    "Metal reported a drawable shown"
                );
                let report = FramePresented::new(frame, at);
                if let Some(reports) = self.reports.get() {
                    reports.report(match refresh {
                        Some(refresh) => report.refresh(refresh),
                        None => report,
                    });
                }
            }
            (Some(_), None) => tracing::trace!(
                target: "flui.present",
                presented_secs = at_secs,
                "Metal reported a drawable never shown"
            ),
            (None, _) => {}
        }
        if self.asked.since().is_some()
            && let Some(looks_again) = self.looks_again.get()
        {
            looks_again();
        }
    }

    /// How long the GPU took for a frame.
    pub(crate) fn gpu(&self, time: GpuFrameTime) {
        self.presents.lock().drawn_in(time.gpu);
        self.times.lock().gpu(time);
    }
}

/// How a window is as AppKit has it draw a frame.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LayerStart {
    /// Whether its frames wait for room in the layer ([`FrameRoom::hold`]).
    pub(crate) waits: bool,
    /// Whether the machine saves energy.
    pub(crate) saves: bool,
}

/// The wait of a window's frames for its layer, on the window's thread.
#[derive(Debug, Default)]
pub(crate) struct FrameRoom {
    wait: RefCell<RoomWait>,
    /// The frame that waited may start, and AppKit was asked for the display pass it runs in:
    /// room counted by the refreshes may be over again until then.
    let_go: Cell<bool>,
}

impl FrameRoom {
    /// What holds back the frame asked of `frames`' window, at `now`; `None` with none asked
    /// for. A frame of a window that `waits` for no room starts at once: one that shows
    /// nothing presents nothing, and one whose edge the user drags draws each size in the
    /// display pass that lays it out.
    pub(crate) fn hold(
        &self,
        frames: &LayerFrames,
        waits: bool,
        now: Instant,
    ) -> Option<FrameHold> {
        let wanted = Some(frames.asked.since()?);
        if waits && self.is_let_go(now) {
            return Some(FrameHold::Free);
        }
        let period = frames.refresh().map(RefreshPeriod::get);
        let (LayerRoom { chain, from }, refreshed, depth) = {
            let presents = frames.presents.lock();
            let depth = presents.depth.refreshes();
            (presents.room(now, period), presents.refreshed, depth)
        };
        let start_query = StartQuery {
            chain: if waits { chain } else { ChainState::Unawaited },
            refreshed,
            left: refreshed,
            // Measured on macOS 27 at 100 Hz: a frame sent 0.6 to 8.8 ms before a refresh is
            // shown at the one after it, and one sent 10.6 ms before is in time.
            taken_before: period.unwrap_or_default() * depth,
            wanted,
            drawn_between: false,
        };
        let took = frames.times.lock().take();
        let held = self.wait.borrow_mut().hold(start_query, took, now);
        self.let_go.set(waits && held == FrameHold::Free);
        Some(match (held, from.filter(|_| waits)) {
            (FrameHold::Until(until), Some(from)) => FrameHold::Until(until.min(from)),
            _ => held,
        })
    }

    /// Whether the frame that waited was let go, and is not late for the refresh it was to be
    /// seen at: a pass that comes much later, as for a window that was hidden, starts another.
    fn is_let_go(&self, now: Instant) -> bool {
        self.let_go.get() && self.wait.borrow().due().is_none_or(|due| now < due)
    }

    /// A frame of `frames`' window starts at `now`: the one it asked for, or one that AppKit
    /// wants drawn, which waits for nothing. Answers the request it is delivered with.
    pub(crate) fn start_frame(
        &self,
        frames: &LayerFrames,
        LayerStart { waits, saves }: LayerStart,
        now: Instant,
    ) -> FrameRequest {
        let held = self.hold(frames, waits, now) != Some(FrameHold::Free);
        self.let_go.set(false);
        let mut wait = self.wait.borrow_mut();
        if held {
            let unasked = StartQuery {
                chain: ChainState::Unawaited,
                refreshed: None,
                left: None,
                taken_before: Duration::ZERO,
                wanted: None,
                drawn_between: false,
            };
            let _at_once = wait.hold(unasked, [], now);
        }
        let _wanted = frames.asked.take();
        let pace = (frames.refresh()).map(|refresh| FramePace::of(refresh.get(), saves));
        let frame_start = wait.start_frame(pace, now);
        frames.times.lock().on_frame_started(frame_start.start);
        frame_request_of(frame_start, frame_request_now)
    }
}

/// The refresh a layer is told its display has now: `None` when the display
/// has none, or the window is on no display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NewRefresh {
    period: Option<Duration>,
    is_another_display: bool,
}

/// The refresh a window's layer reports carry, kept current from the display
/// snapshot: what was last pushed, by the snapshot revision and the display
/// it was read for.
#[derive(Debug, Default)]
pub(crate) struct LayerRefresh {
    pushed: Option<(DisplayRevision, Option<DisplayId>)>,
}

impl LayerRefresh {
    /// What to push to the layer of a window on `display` under `snapshot`:
    /// the display's refresh period, without one when it has none or the
    /// window is on no display; nothing to push when neither the snapshot nor
    /// the display moved since the last push. A rate change on the same
    /// display is a new snapshot revision, so it is pushed too.
    pub(crate) fn update(
        &mut self,
        snapshot: &DisplaySnapshot,
        display: Option<DisplayId>,
    ) -> Option<NewRefresh> {
        let read = (snapshot.revision(), display);
        if self.pushed == Some(read) {
            return None;
        }
        let before = self.pushed.replace(read);
        Some(NewRefresh {
            period: display
                .and_then(|id| snapshot.get(id)?.refresh_period)
                .map(RefreshPeriod::get),
            is_another_display: before.is_none_or(|(_, before)| before != display),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use flui_foundation::geometry::{Bounds, Point, Size};
    use flui_foundation::{
        FrameEpoch, PresentationAddress, PresentationId, SurfaceGeneration, UiRuntimeId,
    };
    use flui_platform::{DisplayDescription, DisplayKey, DisplayRegistry, EventTime};

    use super::*;
    use crate::owner::frame_hold::HOLD_GRACE;

    const PERIOD: Duration = Duration::from_millis(10);

    fn stamp(epoch: u64) -> FrameStamp {
        FrameStamp::new(
            PresentationAddress {
                ui_runtime_id: UiRuntimeId::new(1),
                presentation_id: PresentationId::new(1),
            },
            FrameEpoch::from_raw(epoch),
            SurfaceGeneration::ZERO.next(),
        )
    }

    /// The same display, at another rate or none.
    const fn at(period: Option<Duration>) -> NewRefresh {
        NewRefresh {
            period,
            is_another_display: false,
        }
    }

    /// The GPU's word of a frame that took it no time.
    const AT_ONCE: GpuFrameTime = GpuFrameTime::new(FrameEpoch::ZERO, Duration::ZERO);

    /// A reading of the clocks as the media clock says `media_secs`.
    fn reading(media_secs: f64, event: u64) -> MediaNow {
        MediaNow {
            media_secs,
            event,
            instant: Instant::now(),
        }
    }

    /// The frames of a window on a display of 100 Hz whose layer holds two presents, and
    /// how often the window was asked to look again.
    fn frames_of_two() -> (LayerFrames, Arc<AtomicUsize>) {
        let frames = LayerFrames::default();
        frames.set_refresh(at(Some(PERIOD)));
        frames.configured(Some(FrameLatency::Balanced));
        let looks = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&looks);
        frames.wake_by(Box::new(move || {
            counted.fetch_add(1, Ordering::Relaxed);
        }));
        (frames, looks)
    }

    /// A drawable's presented time lands as far before the event reading as
    /// it lies before the media clock's reading; a drawable never shown, or a
    /// time that is no number of seconds, reports nothing; the refresh rides
    /// along when known.
    #[test]
    fn a_shown_drawable_is_reported_on_the_event_clock() {
        let carried = |refresh, at_secs, now: MediaNow| {
            let frames = LayerFrames::default();
            let reports = PresentationReports::default();
            frames.report_to(reports.clone());
            frames.set_refresh(at(refresh));
            let slot = frames.arm();
            frames.presenting(Some(stamp(3)));
            frames.shown(&slot, at_secs, now);
            reports
                .carried_by(FrameRequest::new(EventTime::from_nanos(1)))
                .presented
        };
        // Binary fractions, so the seconds convert to nanoseconds exactly.
        let report = carried(Some(PERIOD), 2.25, reading(2.5, 500_000_000)).expect("shown");
        assert_eq!(report.frame, stamp(3), "the frame its present carried");
        assert_eq!(
            report.at.as_nanos(),
            250_000_000,
            "250 ms before the reading"
        );
        let ahead = carried(Some(PERIOD), 2.5, reading(2.25, 500_000_000)).expect("shown");
        assert_eq!(ahead.at.as_nanos(), 750_000_000, "250 ms after the reading");
        assert_eq!(report.refresh, RefreshPeriod::try_from(PERIOD).ok());
        let unknown = carried(None, 100.0, reading(100.0, 50_000_000)).expect("shown");
        assert_eq!(unknown.refresh, None);
        for never in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert!(
                carried(Some(PERIOD), never, reading(100.0, 50_000_000)).is_none(),
                "{never} is no shown frame"
            );
        }
    }

    /// A frame asked for while the layer holds all it may waits until Metal shows one, or
    /// skips it, and the window is asked to look again then; a window that asked for none is
    /// left alone.
    /// Red-check: count a drawable only once it is shown at a time, and the frame waits for
    /// its grace.
    /// ```diff
    /// src/owner/apple/layer_frames.rs
    /// -        self.unshown.retain(|present| present.number > number);
    /// +        if at.is_some() {
    /// +            self.unshown.retain(|present| present.number > number);
    /// +        }
    /// ```
    #[test]
    fn a_frame_waits_for_room_in_the_layer() {
        let (frames, looks) = frames_of_two();
        frames.gpu(AT_ONCE);
        let room = FrameRoom::default();
        let now = Instant::now();
        let [first, second, third] = [1, 2, 3].map(|epoch| {
            let slot = frames.arm();
            frames.presenting(Some(stamp(epoch)));
            slot
        });
        frames.shown(&first, 1.0, reading(1.0, 1));
        assert_eq!(looks.load(Ordering::Relaxed), 0, "no frame waits");
        assert_eq!(room.hold(&frames, true, now), None, "none is asked for");

        frames.asked.ask();
        let taken = room.hold(&frames, true, now);
        assert!(
            taken > Some(FrameHold::Until(now)) && taken <= Some(FrameHold::Until(now + PERIOD)),
            "until the window server takes one of the two: {taken:?}"
        );
        let later = now + PERIOD * 2;
        assert_eq!(
            room.hold(&frames, true, later),
            Some(FrameHold::Until(now + HOLD_GRACE)),
            "it shows none, so it took none"
        );
        assert_eq!(
            room.hold(&frames, false, now),
            Some(FrameHold::Free),
            "a window that shows nothing waits for no room"
        );
        frames.shown(&second, 0.0, reading(1.0, 1));
        assert_eq!(looks.load(Ordering::Relaxed), 1, "the window looks again");
        assert_eq!(room.hold(&frames, true, now), Some(FrameHold::Free));
        drop(third);
    }

    /// A drawable that nothing is presented in takes no room, and one presented without a
    /// frame of the window does.
    /// Red-check: count the drawables handed out, and the first case waits.
    /// ```diff
    /// src/owner/apple/layer_frames.rs
    ///  let slot = DrawableSlot::default();
    /// +        let _ = self.presents.lock().on_present_started(Instant::now());
    /// ```
    #[test]
    fn what_is_presented_takes_room() {
        for (presented, room_left) in [(false, true), (true, false)] {
            let (frames, _) = frames_of_two();
            frames.configured(Some(FrameLatency::Low));
            let _slot = frames.arm();
            if presented {
                frames.presenting(None);
            }
            frames.asked.ask();
            let now = Instant::now();
            let held = FrameRoom::default().hold(&frames, true, now);
            assert_eq!(held == Some(FrameHold::Free), room_left, "{presented}");
        }
    }

    /// The layer keeps what it holds as the renderer configures it again, and one that the
    /// renderer let go of holds nothing back.
    /// Red-check: start the count over, and the frame starts over a full layer.
    /// ```diff
    /// src/owner/apple/layer_frames.rs
    /// -        self.presents.lock().holds = latency;
    /// +        *self.presents.lock() = LayerPresents {
    /// +            holds: latency,
    /// +            ..LayerPresents::default()
    /// +        };
    /// ```
    #[test]
    fn a_layer_configured_again_keeps_what_it_holds() {
        let (frames, _) = frames_of_two();
        for epoch in 1..=2 {
            let _slot = frames.arm();
            frames.presenting(Some(stamp(epoch)));
        }
        frames.asked.ask();
        let now = Instant::now();
        frames.configured(Some(FrameLatency::Balanced));
        let hold = |frames: &LayerFrames| FrameRoom::default().hold(frames, true, now);
        assert_eq!(hold(&frames), Some(FrameHold::Until(now + HOLD_GRACE)));
        frames.configured(None);
        assert_eq!(hold(&frames), Some(FrameHold::Free));
    }

    /// AppKit draws a window when it wants to, over a full layer too: the frame starts, takes
    /// the request that waited, and a later one that waits has its whole grace.
    /// Red-check: start it as the held one, and the next grace is twice as long.
    /// ```diff
    /// src/owner/apple/layer_frames.rs
    /// -        let held = self.hold(frames, waits, now) != Some(FrameHold::Free);
    /// +        let held = false;
    /// ```
    #[test]
    fn a_frame_that_appkit_wants_waits_for_nothing() {
        let (frames, _) = frames_of_two();
        let room = FrameRoom::default();
        for epoch in 1..=2 {
            let _slot = frames.arm();
            frames.presenting(Some(stamp(epoch)));
        }
        let now = Instant::now();
        let full = Some(FrameHold::Until(now + HOLD_GRACE));
        frames.asked.ask();
        assert_eq!(room.hold(&frames, true, now), full);
        let start = LayerStart {
            waits: true,
            saves: false,
        };
        let _request = room.start_frame(&frames, start, now);
        assert_eq!(room.hold(&frames, true, now), None, "it was taken");
        frames.asked.ask();
        assert_eq!(room.hold(&frames, true, now), full);
    }

    /// On a machine that saves energy a window on a fast monitor shows each frame for several
    /// refreshes, and its request says when the next one follows. One whose edge is dragged
    /// keeps to no refresh and says nothing.
    #[test]
    fn a_window_on_a_fast_monitor_keeps_the_pace_of_a_machine_that_saves_energy() {
        let refresh = Duration::from_nanos(6_944_444);
        let told = |start| {
            let (frames, _) = frames_of_two();
            frames.set_refresh(at(Some(refresh)));
            let slot = frames.arm();
            frames.presenting(Some(stamp(1)));
            frames.shown(&slot, 1.0, reading(1.0, 1));
            frames.asked.ask();
            let request = FrameRoom::default().start_frame(&frames, start, Instant::now());
            request.interval.map(RefreshPeriod::get)
        };
        let start = LayerStart {
            waits: true,
            saves: true,
        };
        assert_eq!(told(start), Some(refresh * 2));
        assert_eq!(
            told(LayerStart {
                saves: false,
                ..start
            }),
            None
        );
        assert_eq!(
            told(LayerStart {
                waits: false,
                ..start
            }),
            None
        );
    }

    /// The window server takes a present at the first refresh with its frame done on the GPU,
    /// and shows it at the next: until then the layer has no room for the one of `Low`, and the
    /// display shows nothing new for each refresh until then and the one after. A present not
    /// shown by then was not taken.
    ///
    /// Red-check: leave the GPU's time out, and the slow frame is taken at 10 ms.
    /// ```diff
    /// src/owner/apple/layer_frames.rs
    /// -            done: ends(last.map(|last| last.done), self.gpu.back()),
    /// +            done: ends(last.map(|last| last.done), None),
    /// ```
    /// Or count the presents alone, and the slow one is seen too soon.
    /// ```diff
    /// src/owner/apple/layer_frames.rs
    /// -            Some((taken, presents.max(self.unshown.len())))
    /// +            Some((taken, self.unshown.len()))
    /// ```
    #[test]
    fn a_present_is_taken_at_the_first_refresh_with_its_frame_done() {
        let ms = Duration::from_millis;
        let start = Instant::now();
        let mut presents = LayerPresents {
            holds: Some(FrameLatency::Low),
            refreshed: Some(start),
            ..LayerPresents::default()
        };
        for (gpu, taken) in [(3, 10), (8, 20)] {
            presents.gpu = [ms(gpu)].into();
            presents.unshown.clear();
            presents.on_present_started(start + ms(4));
            for (now, presents_left, room, from) in [
                (5, taken / 10 + 1, false, Some(taken)),
                (taken - 1, 2, false, Some(taken)),
                (taken, 1, true, None),
                (taken + 9, 1, true, None),
                (taken + 11, 1, true, None),
                (taken + 12, 1, false, None),
            ] {
                let expected = LayerRoom {
                    chain: ChainState::Holds {
                        presents: u32::try_from(presents_left).expect("a small number"),
                        room,
                    },
                    from: from.map(|from| start + ms(from)),
                };
                let there_is = presents.room(start + ms(now), Some(PERIOD));
                assert_eq!(there_is, expected, "at {now} ms, {gpu} ms on the GPU");
            }
        }
        // Long after the last refresh known, and without a period, Metal's word alone counts.
        for (now, period) in [(400, Some(PERIOD)), (12, None)] {
            presents.unshown[0].done = start + ms(now);
            let there_is = presents.room(start + ms(now), period);
            assert_eq!((there_is.chain, there_is.from), (HELD, None), "{period:?}");
        }
    }

    /// A frame that may start runs in the next display pass, a moment later. That its room was
    /// counted until the refresh between the two, and Metal's word of it is still on its way,
    /// does not make it one that AppKit wants: it keeps the refresh it is for. In a pass that
    /// comes after that refresh it does not.
    ///
    /// Red-check: ask for room again as the pass runs, and the frame is for no refresh.
    /// ```diff
    /// src/owner/apple/layer_frames.rs
    /// -        if waits && self.is_let_go(now) {
    /// -            return Some(FrameHold::Free);
    /// -        }
    /// ```
    #[test]
    fn a_frame_let_go_keeps_its_refresh_until_the_display_pass() {
        let ms = Duration::from_millis;
        let start = Instant::now();
        let runs = LayerStart {
            waits: true,
            saves: false,
        };
        for (pass, is_for_one) in [(ms(2), true), (ms(400), false)] {
            let (frames, _) = frames_of_two();
            frames.gpu(AT_ONCE);
            frames.configured(Some(FrameLatency::Low));
            let room = FrameRoom::default();
            frames.asked.ask();
            let _first = room.start_frame(&frames, runs, start);
            let slot = frames.arm();
            frames.on_present_at(Some(stamp(1)), start + ms(1));
            let shown = MediaNow {
                instant: start + ms(20),
                ..reading(1.0, 1)
            };
            frames.shown(&slot, 1.0, shown);
            let _slot = frames.arm();
            frames.on_present_at(Some(stamp(2)), start + ms(21));

            frames.asked.ask();
            let before = start + Duration::from_micros(39_900);
            assert_eq!(room.hold(&frames, true, before), Some(FrameHold::Free));
            let request = room.start_frame(&frames, runs, before + pass);
            assert_eq!(request.target_present.is_some(), is_for_one, "{pass:?}");
        }
    }

    /// A layer whose one present waits.
    const HELD: ChainState = ChainState::Holds {
        presents: 1,
        room: false,
    };

    /// What a frame takes, in microseconds: on the window's thread, which presents it, and then
    /// on the GPU.
    type Work = fn(u64) -> [u64; 2];

    /// What a window server does with a window's presents.
    #[derive(Clone)]
    struct Server {
        /// The refreshes at which it takes none, as another window covers this one.
        covered: std::ops::Range<u64>,
        /// How many refreshes after it took a present it shows it, by the one it took it at.
        depth: fn(u64) -> u64,
        /// The refreshes at which the display runs at half its rate, and makes every other one.
        halved: std::ops::Range<u64>,
    }

    /// One that shows each present a refresh after it took it, and always takes them.
    const PROMPT: Server = Server {
        covered: 0..0,
        depth: |_| 1,
        halved: 0..0,
    };

    /// How a window did over a window server.
    #[derive(Default)]
    struct Run {
        /// How many of the refreshes that a window server drew showed no new frame.
        lost: u64,
        /// How long before they were seen the frames started, in microseconds.
        ages: Vec<u64>,
        /// How long `nextDrawable` held the window's thread in all.
        blocked: u64,
        /// How many refreshes ahead the server took its frames at the end, as measured.
        depth: u32,
    }

    impl Run {
        /// How old so many in a hundred of the last 500 frames were at most.
        fn age_of(&self, share: usize) -> u64 {
            let mut ages: Vec<_> = self.ages.iter().rev().take(500).copied().collect();
            ages.sort_unstable();
            ages[ages.len() * share / 100]
        }

        fn oldest(&self) -> u64 {
            self.age_of(99)
        }

        fn usual(&self) -> u64 {
            self.age_of(50)
        }
    }

    impl std::fmt::Display for Run {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            let (lost, oldest, blocked) = (self.lost, self.oldest(), self.blocked);
            write!(f, "{lost} lost, {oldest} us old, {blocked} us blocked")
        }
    }

    /// A window that animates for 1000 refreshes of [`PERIOD`], in a layer of three drawables
    /// that lets as many presents wait as its `latency` says, over a window server: at each
    /// refresh it shows the present that it composed, takes the next one done, and gives back
    /// the drawable of the one before it. It takes none at the refreshes in `covered`, as
    /// another window covers this one.
    fn animates(latency: FrameLatency, work: Work, server: Server) -> Run {
        let Server {
            covered,
            depth,
            halved,
        } = server;
        const TICK: usize = 100;
        /// How many refreshes the layer needs for its first frames, which are not counted.
        const STARTS: u64 = 10;
        const DRAWABLES: usize = 3;
        let period = u64::try_from(PERIOD.as_micros()).expect("a small number");
        let start = Instant::now();
        let at = |micros| start + Duration::from_micros(micros);
        let (frames, _) = frames_of_two();
        frames.configured(Some(latency));
        let room = FrameRoom::default();
        let mut run = Run::default();
        // The presents the server did not take yet, and those it took: when the GPU is done
        // with each or at which refresh it is shown, when its frame began, and its drawable.
        let mut sent: std::collections::VecDeque<(u64, u64, DrawableSlot)> = [].into();
        let mut taken: std::collections::VecDeque<(u64, u64, DrawableSlot)> = [].into();
        let (mut last_shown, mut told) = (0, std::collections::VecDeque::new());
        let (mut times, mut gpu_free) = (std::collections::VecDeque::new(), 0);
        let (mut epoch, mut builds, mut sleeps_until) = (0, None, 0);
        let mut last_taken = false;
        for now in (0..period * 1_000).step_by(TICK) {
            let refresh = now / period;
            if now % period == 0 && !(halved.contains(&refresh) && refresh % 2 == 1) {
                if let Some((_, began, slot)) = taken.pop_front_if(|(shown, ..)| *shown <= refresh)
                {
                    run.ages.push(now - began);
                    // Metal's handlers run a little later, and now and then much later.
                    let late = if refresh % 50 == 7 { 3_000 } else { 500 };
                    told.push_back((now + late, now, slot));
                } else if refresh > STARTS && !(covered.start + 1..=covered.end).contains(&refresh)
                {
                    run.lost += 1;
                }
                if !covered.contains(&refresh)
                    && let Some((_, began, slot)) = sent.pop_front_if(|(done, ..)| *done <= now)
                {
                    last_shown = (refresh + depth(refresh)).max(last_shown + 1);
                    taken.push_back((last_shown, began, slot));
                    last_taken = true;
                }
            }
            while let Some((_, shown, slot)) = told.pop_front_if(|(heard, ..)| *heard <= now) {
                let secs = |micros| Duration::from_micros(micros + 1).as_secs_f64();
                let heard = MediaNow {
                    media_secs: secs(now),
                    event: 1,
                    instant: at(now),
                };
                frames.shown(&slot, secs(shown), heard);
                sleeps_until = 0;
            }
            if let Some((began, takes)) = builds {
                if began + takes > now {
                    continue;
                }
                // The drawable is asked for at the end of the build, which is not long before
                // it is presented.
                if sent.len() + usize::from(last_taken) == DRAWABLES {
                    run.blocked += TICK as u64;
                    continue;
                }
                builds = None;
                let slot = frames.arm();
                epoch += 1;
                frames.on_present_at(Some(stamp(epoch)), at(now));
                let [_, drawn] = work(epoch);
                gpu_free = gpu_free.max(now) + drawn;
                sent.push_back((gpu_free, began, slot));
                // The device tells of a frame two later.
                let took = Duration::from_micros(drawn);
                times.push_back(GpuFrameTime::new(FrameEpoch::from_raw(epoch), took));
                if times.len() > 2 {
                    frames.gpu(times.pop_front().expect("three were there"));
                }
            }
            if now < sleeps_until {
                continue;
            }
            frames.asked.ask();
            match room.hold(&frames, true, at(now)) {
                Some(FrameHold::Free) => {
                    let start = LayerStart {
                        waits: true,
                        saves: false,
                    };
                    let _request = room.start_frame(&frames, start, at(now));
                    let [built, _] = work(epoch + 1);
                    builds = Some((now, built));
                }
                Some(FrameHold::Until(starts)) => {
                    let wait = starts.saturating_duration_since(at(0)).as_micros();
                    sleeps_until = u64::try_from(wait).expect("a small number");
                }
                held => unreachable!("Metal's layer holds it so: {held:?}"),
            }
        }
        run.depth = frames.presents.lock().depth.refreshes();
        run
    }

    /// The window server composes for a whole refresh before it shows a frame. So a window that
    /// animates has its frames done just before the refresh ahead of their own, from the first
    /// ones on: each refresh shows a new one, no older than its work and that refresh, with one
    /// present waiting in the layer as with two, and where the work takes more than a refresh too.
    ///
    /// Red-check: leave the server's refresh out of the lead, and frames are late until each
    /// step of it was learned from some.
    /// ```diff
    /// src/owner/apple/layer_frames.rs
    /// -            taken_before: period.unwrap_or_default() * depth,
    /// +            taken_before: Duration::ZERO,
    /// ```
    /// Or count a present that the server took until it is shown, and with one waiting every
    /// second refresh shows none.
    /// ```diff
    /// src/owner/apple/layer_frames.rs
    /// -        let waiting = self.unshown.len() - taken.iter().filter(|at| **at <= now).count();
    /// +        let waiting = self.unshown.len();
    /// ```
    #[test]
    fn a_frame_is_done_before_the_refresh_in_which_it_is_composed() {
        let period = u64::try_from(PERIOD.as_micros()).expect("a small number");
        let (low, balanced) = (FrameLatency::Low, FrameLatency::Balanced);
        let cases: [(FrameLatency, Work, u64); 10] = [
            (balanced, |_| [1_000, 500], 2),
            (balanced, |_| [3_000, 1_000], 2),
            (balanced, |_| [4_500, 2_000], 2),
            (balanced, |_| [8_000, 1_000], 2),
            (balanced, |_| [3_000, 8_000], 4),
            (balanced, |_| [9_000, 6_000], 4),
            (low, |_| [1_000, 500], 2),
            (low, |_| [3_000, 1_000], 2),
            (low, |_| [4_500, 2_000], 2),
            (low, |_| [8_000, 1_000], 2),
        ];
        for (latency, work, lost) in cases {
            let run = animates(latency, work, PROMPT);
            let took: u64 = work(1).iter().sum();
            let named = format!("{latency:?}, {:?} us: {run}", work(1));
            assert!(run.lost <= lost, "{named}");
            assert!(run.oldest() <= period + took + period / 4, "{named}");
            assert_eq!(run.blocked, 0, "{named}");
        }
    }

    /// The server may show each frame a refresh later than before, from the start or after a
    /// hitch. A window whose frames were late twice for that starts them a refresh sooner, over
    /// one present as over two, and no longer once the server is prompt again: a frame is as old
    /// as its work and what the server needs, and the tries for less cost it little.
    ///
    /// Red-check: learn the refresh from late frames alone, and over a server that is slow from
    /// its 20th refresh a window of light frames loses 13, and one of `Low` every third.
    /// ```diff
    /// src/owner/apple/layer_frames.rs
    /// -            self.depth.shown(present, period);
    /// +            let _ = (present, period);
    /// ```
    #[test]
    fn a_window_server_that_shows_frames_later_is_met() {
        let period = u64::try_from(PERIOD.as_micros()).expect("a small number");
        let (low, balanced) = (FrameLatency::Low, FrameLatency::Balanced);
        let works: [(FrameLatency, Work); 6] = [
            (balanced, |_| [1_000, 500]),
            (balanced, |_| [4_500, 2_000]),
            (balanced, |_| [8_000, 1_000]),
            (balanced, |_| [9_000, 6_000]),
            (low, |_| [1_000, 500]),
            (low, |_| [4_500, 2_000]),
        ];
        let slow: fn(u64) -> u64 = |_| 2;
        let depths = [
            (slow, 2),
            (|refresh| 1 + u64::from(refresh >= 20), 2),
            (|refresh| 1 + u64::from((20..400).contains(&refresh)), 1),
        ];
        for (case, (depth, last)) in depths.into_iter().enumerate() {
            for (latency, work) in works {
                let run = animates(latency, work, Server { depth, ..PROMPT });
                let took: u64 = work(1).iter().sum();
                let named = format!("{case}: {latency:?}, {:?} us: {run}", work(1));
                assert!(run.lost <= 4, "{named}");
                assert!(run.usual() <= last * period + took + period / 4, "{named}");
                assert_eq!(run.blocked, 0, "{named}");
            }
        }
    }
    /// A display may run at half the rate it tells, as one of a variable rate does on its own,
    /// and a window whose frames take more than a refresh shows one at every second. Neither is
    /// taken for a slow server, and once the display is back a frame is as old as its work and
    /// one refresh again.
    ///
    /// Red-check: take a present for late wherever the refresh before it was free, and windows
    /// of `Low` whose frames take more than a refresh start each a refresh sooner.
    /// ```diff
    /// src/owner/apple/server_depth.rs
    /// -            is_free && !self.was_free && (self.refreshes + 1..=Self::MOST).contains(&least);
    /// +            is_free && (self.refreshes + 1..=Self::MOST).contains(&least);
    /// ```
    #[test]
    fn a_slower_display_is_no_slower_server() {
        let period = u64::try_from(PERIOD.as_micros()).expect("a small number");
        let (low, balanced) = (FrameLatency::Low, FrameLatency::Balanced);
        let works: [(FrameLatency, Work); 6] = [
            (balanced, |_| [1_000, 500]),
            (balanced, |_| [4_500, 2_000]),
            (balanced, |_| [9_000, 6_000]),
            (low, |_| [1_000, 500]),
            (low, |_| [4_500, 2_000]),
            (low, |_| [3_000, 8_000]),
        ];
        for (latency, work) in works {
            let server = Server {
                depth: |refresh| 1 + u64::from((100..480).contains(&refresh)),
                halved: 100..480,
                ..PROMPT
            };
            let run = animates(latency, work, server);
            let took: u64 = work(1).iter().sum();
            let named = format!("{latency:?}, {:?} us: {run}", work(1));
            assert_eq!(run.depth, 1, "{named}");
            if took < period || latency == balanced {
                assert!(run.usual() <= period + took + period / 4, "{named}");
            }
        }
    }

    /// Another display has another window server's word to wait for: what the last one needed,
    /// and presents made for it, say nothing of this one.
    ///
    /// Red-check: keep the depth on another display.
    /// ```diff
    /// src/owner/apple/layer_frames.rs
    /// -        self.depth = ServerDepth::default();
    /// ```
    /// Or keep it at another rate.
    /// ```diff
    /// src/owner/apple/layer_frames.rs
    /// -        if is_another_rate || new.is_another_display {
    /// +        if new.is_another_display {
    /// ```
    /// Or judge the presents made before by the new display.
    /// ```diff
    /// src/owner/apple/layer_frames.rs
    /// -        self.unjudged = self.made;
    /// ```
    #[test]
    fn another_display_starts_the_depth_over() {
        let ms = Duration::from_millis;
        let (frames, _) = frames_of_two();
        frames.presents.lock().drawn_in(ms(0));
        // Three presents, held for 22 ms with refreshes free between them, on a display that
        // tells of its `refresh` after they were made.
        let slow = |from: Instant, refresh: NewRefresh| {
            frames.presents.lock().refreshed = Some(from);
            let shown = [(18, 40), (28, 50), (48, 70)];
            let made = shown.map(|(made, at)| {
                let number = frames.presents.lock().on_present_started(from + ms(made));
                (number, from + ms(at))
            });
            frames.set_refresh(refresh);
            let mut presents = frames.presents.lock();
            for (number, at) in made {
                presents.shown(number, Some(at), Some(PERIOD));
            }
            presents.depth.refreshes()
        };
        let mut start = Instant::now();
        let another_at_that_rate = NewRefresh {
            is_another_display: true,
            ..at(Some(ms(9)))
        };
        for (refresh, depth, of) in [
            (at(Some(PERIOD)), 2, "the one it was made for"),
            (at(Some(ms(9))), 1, "one at another rate"),
            (at(Some(ms(9))), 2, "that one, and presents made for it"),
            (another_at_that_rate, 1, "another one at that rate"),
            (at(Some(ms(9))), 2, "that one, and presents made for it"),
        ] {
            start += ms(100);
            assert_eq!(slow(start, refresh), depth, "{of}");
        }
    }

    /// A frame is done at an unknown time, by how long the GPU took for others, so one long
    /// frame among short ones does not make the next one's present look held for less.
    ///
    /// Red-check: take the time of the last frame told alone, and the depth is lost.
    /// ```diff
    /// src/owner/apple/layer_frames.rs
    /// -                ends(last.map(|last| last.between[0]), self.gpu.iter().min()),
    /// -                ends(last.map(|last| last.between[1]), self.gpu.iter().max()),
    /// +                ends(last.map(|last| last.between[0]), self.gpu.back()),
    /// +                ends(last.map(|last| last.between[1]), self.gpu.back()),
    /// ```
    #[test]
    fn one_long_frame_does_not_hide_a_slow_server() {
        let ms = Duration::from_millis;
        let mut presents = LayerPresents::default();
        let start = Instant::now();
        presents.refreshed = Some(start);
        presents.drawn_in(ms(1));
        for (made, shown) in [(18, 40), (28, 50), (48, 70), (59, 80), (69, 90)] {
            if made == 59 {
                presents.drawn_in(ms(9));
            }
            let number = presents.on_present_started(start + ms(made));
            presents.shown(number, Some(start + ms(shown)), Some(PERIOD));
        }
        assert_eq!(presents.depth.refreshes(), 2);
    }

    /// Nor does a short frame before a long one make the long one's present look held: it was
    /// done later than the short one says.
    ///
    /// Red-check: tell the latest end by the last frame alone, and the depth grows.
    /// ```diff
    /// src/owner/apple/layer_frames.rs
    /// -                ends(last.map(|last| last.between[1]), self.gpu.iter().max()),
    /// +                ends(last.map(|last| last.between[1]), self.gpu.back()),
    /// ```
    #[test]
    fn long_frames_among_short_ones_make_no_slow_server() {
        let ms = Duration::from_millis;
        let mut presents = LayerPresents::default();
        let start = Instant::now();
        presents.refreshed = Some(start + ms(10));
        for took in [9, 1] {
            presents.drawn_in(ms(took));
        }
        // By turns one that takes 9 ms, so it is done after a refresh that shows nothing new,
        // and one of 1 ms behind it: each is taken at the next refresh and seen at the one after.
        for (made, took, shown) in [(8, 9, 30), (18, 1, 40), (38, 9, 60), (48, 1, 70)] {
            let number = presents.on_present_started(start + ms(made));
            presents.shown(number, Some(start + ms(shown)), Some(PERIOD));
            presents.drawn_in(ms(took));
        }
        assert_eq!(presents.depth.refreshes(), 1);
    }

    /// A window that another covers, before AppKit says so, has frames that nobody takes: it
    /// waits for the window server and does not stand in `nextDrawable`, and goes on as soon as
    /// it is seen again. One whose frames start a refresh or more before the server takes them,
    /// or are seen two after that, has no word of the last one then, and may stand there once.
    ///
    /// Red-check: count a present as taken for longer than the refresh in which it is composed,
    /// and the thread stands for as long as the window is covered.
    /// ```diff
    /// src/owner/apple/layer_frames.rs
    /// -            let in_time = (taken.first()).is_none_or(|first| now < seen(first) + period / 8);
    /// +            let in_time = true;
    /// ```
    #[test]
    fn a_covered_window_waits_without_a_drawable() {
        let (low, balanced) = (FrameLatency::Low, FrameLatency::Balanced);
        let slow: fn(u64) -> u64 = |_| 2;
        let cases: [(FrameLatency, Work, _, bool); 7] = [
            (low, |_| [1_000, 500], PROMPT.depth, false),
            (low, |_| [4_500, 2_000], PROMPT.depth, false),
            (balanced, |_| [1_000, 500], PROMPT.depth, false),
            (balanced, |_| [4_500, 2_000], PROMPT.depth, false),
            (balanced, |_| [6_500, 1_000], PROMPT.depth, true),
            (low, |_| [1_000, 500], slow, true),
            (balanced, |_| [4_500, 2_000], slow, true),
        ];
        for (latency, work, depth, stands) in cases {
            let covered = 400..460;
            let server = Server {
                covered,
                depth,
                ..PROMPT
            };
            let run = animates(latency, work, server);
            let named = format!("{latency:?}, {:?} us, {}: {run}", work(1), depth(1));
            assert!(run.lost <= 4, "{named}");
            assert_eq!(run.blocked > 0, stands, "{named}");
        }
    }

    /// The refresh a layer carries follows the display snapshot: pushed when the
    /// window is first placed, again when the same display changes its rate (a
    /// new revision) or the window moves to another display, and not again while
    /// nothing moved.
    #[test]
    fn a_layer_follows_its_display_s_refresh() {
        let registry = DisplayRegistry::new();
        let id = registry
            .mint(&DisplayKey::AndroidId(1))
            .expect("ids are not exhausted");
        let other = registry
            .mint(&DisplayKey::AndroidId(2))
            .expect("ids are not exhausted");
        let at = |hz: f64| {
            let panel = Bounds::new(Point::new(0, 0), Size::new(1440, 900));
            let mut display = DisplayDescription::from_device(
                id,
                "panel",
                panel,
                panel,
                flui_foundation::geometry::DevicePixelRatio::try_new(2.0)
                    .expect("a positive ratio"),
            )
            .expect("a display with an area");
            display.refresh_period = RefreshPeriod::from_hz(hz).ok();
            display
        };
        let pushed = |hz: Option<f64>, is_another_display| {
            let period = hz.and_then(|hz| RefreshPeriod::from_hz(hz).ok());
            Some(NewRefresh {
                period: period.map(RefreshPeriod::get),
                is_another_display,
            })
        };
        let first = DisplaySnapshot::empty()
            .successor(vec![at(100.0)])
            .expect("revisions are not exhausted");
        let mut refresh = LayerRefresh::default();
        assert_eq!(refresh.update(&first, Some(id)), pushed(Some(100.0), true));
        assert_eq!(refresh.update(&first, Some(id)), None, "nothing moved");
        let slower = first
            .successor(vec![at(60.0)])
            .expect("revisions are not exhausted");
        assert_eq!(
            refresh.update(&slower, Some(id)),
            pushed(Some(60.0), false),
            "the same display at 60 Hz"
        );
        assert_eq!(
            refresh.update(&slower, Some(other)),
            pushed(None, true),
            "a display the snapshot lacks"
        );
        assert_eq!(
            refresh.update(&slower, None),
            pushed(None, true),
            "on no display"
        );
    }
}
