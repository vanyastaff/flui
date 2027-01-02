//! When an X11 window answers the window manager that resizes it
//! (`_NET_WM_SYNC_REQUEST`, EWMH).
//!
//! A window that lists `_NET_WM_SYNC_REQUEST` and names two XSync counters in
//! `_NET_WM_SYNC_REQUEST_COUNTER` is sent a request ahead of each resize the
//! window manager makes: a number, which the window sets its counter to once
//! it has repainted for the configure that follows. A window manager that
//! waits for the counter (mutter, KWin, xfwm4, openbox) resizes no faster than
//! the window repaints, and one that composites (mutter, KWin) goes on showing
//! the window as it was meanwhile, so it never draws the new size around
//! content of the old one. [`ResizeSync`] decides when each counter is set:
//!
//! - a request waits for the configure it precedes (a configure with no
//!   request before it is the window's own and answers nothing);
//! - at the window's next read of the server, a configure with no frame asked
//!   for (one that kept the size, or whose size an earlier read met) is
//!   answered by the last frame drawn: once it is shown, at once where it is, and
//!   by the one that follows where it failed;
//! - otherwise the request is answered once the X server shows the next frame
//!   the window delivers. A frame handed to the GPU is not on the screen yet:
//!   with a FIFO swap chain the driver presents it at a later refresh, and a
//!   window manager told before that draws the new size around content of the
//!   old one;
//! - a frame drawn on the raster thread is presented after its handler returned,
//!   so the request waits for the frame first and then for its present
//!   ([`OnItsWay`]);
//! - a frame that drew nothing, since the raster thread had as many as it takes, or
//!   refused it or failed at it, leaves the request to the one that follows
//!   ([`DrawnFrame::NotYet`]): those before it are of the old size;
//! - a frame with nothing to draw, after which the window asks for none, is answered
//!   as those before it are: once the last of them is shown, or at once where all are;
//! - a frame of a driver whose presents the server does not name (`presented`) is
//!   answered once it is presented.
//!
//! No window manager is left waiting. The frame it waits for starts whatever
//! the swap chain still holds ([`ResizeSync::awaits_frame`]): drawn at another
//! size, it presents to a chain of its own. A request is answered [`SHOWN_LIMIT`]
//! after its first frame ended, whatever was drawn or shown by then. Where the server
//! had the present for half of that (a window that no screen shows is completed once a
//! second), later frames are answered as they are presented until it completes one
//! again. A request that comes before the
//! last one was answered is of a window manager that does not wait for each:
//! the older is answered as the newer one's frame is handed over, so a long
//! drag is answered all along.
//!
//! The second counter is the extended one of EWMH's frame synchronisation, on
//! which a request the window manager marks extended is answered: at an even
//! value no lower than the request's. The window says nothing else there. A
//! toolkit that paints into its window makes that counter odd while it does, so
//! that a compositor shows no frame half painted; a frame of the GPU's reaches
//! the window whole, as one present, and the two changes of the counter would
//! cost each frame two requests, the window manager two alarms, and the window
//! two messages back (mutter's `_NET_WM_FRAME_DRAWN` and `_NET_WM_FRAME_TIMINGS`).
//! xfwm4 moreover takes any change of the counter for the answer. The counter
//! never rests above the largest even value, `i64::MAX - 1`: an odd one freezes
//! the window under mutter (`meta_sync_counter_is_waiting`).

#![forbid(unsafe_code)]

use std::num::NonZeroI64;
use std::time::{Duration, Instant};

use flui_foundation::FrameStamp;

use super::presented::PresentCount;
use super::window_presents::OnItsWay;

/// How long a resize waits for the server to show its frame: six refreshes at
/// 60 Hz, where a frame waits behind the two or three of its swap chain. KWin
/// on X11 gives up on a window after 250 ms, xfwm4 after 500, and mutter after a
/// second; xfwm4 then synchronises with it no more.
pub(crate) const SHOWN_LIMIT: Duration = Duration::from_millis(100);

/// How long the server had a present, in such a wait that ran out, for the wait to say that it
/// completes none in time: three refreshes at 60 Hz. The renderer had the rest of the wait.
const SERVED: Duration = Duration::from_millis(50);

/// The value of an XSync counter: the SYNC extension's signed 64-bit `INT64`,
/// which window managers compare as signed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct CounterValue(i64);

impl CounterValue {
    /// The value whose low and high 32 bits are `low` and `high`, as a
    /// `_NET_WM_SYNC_REQUEST` message carries it.
    pub(crate) fn from_words(low: u32, high: u32) -> Self {
        Self(((u64::from(high) << 32) | u64::from(low)).cast_signed())
    }

    /// The value's high and low halves, as the SYNC extension's `INT64` holds
    /// them.
    pub(crate) fn halves(self) -> (i32, u32) {
        let high = i32::try_from(self.0 >> 32).expect("BUG: the high half of an i64 fits an i32");
        let low = u32::try_from(self.0 & 0xFFFF_FFFF).expect("BUG: a masked low half fits a u32");
        (high, low)
    }

    /// The largest even value: an odd one says "drawing" to a window manager
    /// that synchronises frames, so the extended counter never rests above it.
    const LARGEST_EVEN: Self = Self(i64::MAX - 1);

    /// The smallest even value no lower than this one, or the largest even
    /// value where none is: a window manager that asks for `i64::MAX` is
    /// answered with the value below it.
    const fn even_at_least(self) -> Self {
        if self.0 % 2 == 0 {
            self
        } else {
            match self.0.checked_add(1) {
                Some(even) => Self(even),
                None => Self::LARGEST_EVEN,
            }
        }
    }
}

/// One `_NET_WM_SYNC_REQUEST` (EWMH): the value the window manager waits for,
/// and which counter it waits on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SyncRequest {
    value: NonZeroI64,
    /// The window manager waits on the extended counter.
    extended: bool,
}

impl SyncRequest {
    /// The request a `_NET_WM_SYNC_REQUEST` message carries in its five
    /// 32-bit words: the protocol atom, a timestamp, the value's low and high
    /// words, and a word that is not zero when the window manager waits on the
    /// extended counter. `None` for the value 0, which the protocol forbids.
    pub(crate) fn from_message(data: [u32; 5]) -> Option<Self> {
        let value = CounterValue::from_words(data[2], data[3]).0;
        Some(Self {
            value: NonZeroI64::new(value)?,
            extended: data[4] != 0,
        })
    }

    fn value(self) -> CounterValue {
        CounterValue(self.value.get())
    }
}

/// What a window sets its counters to: nothing, either, or both.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct CounterWrites {
    /// The value for the counter a window manager without frame
    /// synchronisation waits on.
    pub basic: Option<CounterValue>,
    /// The value for the extended counter.
    pub extended: Option<CounterValue>,
}

impl CounterWrites {
    /// These writes and then `later`: a counter both set takes the later
    /// value.
    fn then(self, later: Self) -> Self {
        Self {
            basic: later.basic.or(self.basic),
            extended: later.extended.or(self.extended),
        }
    }
}

/// A request a configure followed, which no frame was started for yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingConfigure {
    /// The window has not read the server since the configure.
    AtRead(SyncRequest),
    /// The read asked for a frame, which answers the request.
    ByFrame(SyncRequest),
}

impl PendingConfigure {
    const fn request(self) -> SyncRequest {
        let (Self::AtRead(request) | Self::ByFrame(request)) = self;
        request
    }
}

/// A request whose frame drew nothing: the window's next one answers it, or it is answered at
/// `until`.
#[derive(Debug, Clone, Copy)]
struct Undrawn {
    request: SyncRequest,
    until: Instant,
}

/// What a window drew in a frame it started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DrawnFrame {
    /// What it shows is on its way so, or on the screen (`None`), where nothing tells of its
    /// presents too.
    By(Option<OnItsWay>),
    /// Nothing, for now: the renderer has frames enough from before, or refused this one or
    /// failed at it, and the window starts another.
    NotYet,
}

/// A request whose frame was drawn and is not shown yet.
#[derive(Debug, Clone, Copy)]
struct Unshown {
    request: SyncRequest,
    /// What shows the window as it was repainted for the request: it is answered once
    /// the server completed that present.
    by: OnItsWay,
    /// When it is answered though the server completed nothing.
    until: Instant,
    /// Since when the server has `by`, a present, as far as the window knows.
    served: Option<Instant>,
}

/// When a window sets the counters a synchronised resize waits on (see the
/// module). Owner-thread state of one window.
#[derive(Debug, Default)]
pub(crate) struct ResizeSync {
    /// The last request heard, waiting for the configure it precedes; a
    /// later one replaces it (EWMH: the counter takes the last value).
    requested: Option<SyncRequest>,
    /// The request of the last configure, not repainted for yet.
    pending_configure: Option<PendingConfigure>,
    /// The one before that, for which a frame was started and none drawn.
    undrawn: Option<Undrawn>,
    /// The one before that, whose frame was drawn and is not shown yet. Its limit is
    /// the sooner one.
    unshown: Option<Unshown>,
    /// The last wait for a frame's showing ran out, and the server completed
    /// no present since: the next frames do not wait.
    unheard: bool,
    /// The extended counter's value as last set.
    extended: CounterValue,
}

/// The requests a frame repaints for, between [`ResizeSync::frame_begins`] and
/// [`ResizeSync::frame_ends`].
#[derive(Debug)]
#[must_use = "a frame begun is ended, or the window manager waits on its counter"]
pub(crate) struct RepaintedFor {
    /// The last request, and when it is answered whatever is drawn, if a frame before this
    /// one drew nothing for it.
    newest: Option<(SyncRequest, Option<Instant>)>,
    /// One before it, for which no frame was drawn.
    older: Option<Undrawn>,
}

impl ResizeSync {
    /// The window manager sent `request` ahead of a resize.
    pub(crate) fn request(&mut self, request: SyncRequest) {
        self.requested = Some(request);
    }

    /// A configure reached the window: the request before it, if any, is owed
    /// once the window has repainted for it, and replaces one no frame was started for.
    pub(crate) fn configured(&mut self) {
        if let Some(request) = self.requested.take() {
            self.pending_configure = Some(PendingConfigure::AtRead(request));
        }
    }

    /// The window read the server at `now`, after a configure: with a frame
    /// asked for (`frame_asked`), its request waits for that frame. With none
    /// there is nothing left to repaint, and it is answered by what became of the
    /// `last` frame, which may be the one at the configure's size, drawn for a read
    /// that met the size before its request was heard.
    pub(crate) fn read(
        &mut self,
        frame_asked: bool,
        last: DrawnFrame,
        now: Instant,
    ) -> CounterWrites {
        let Some(PendingConfigure::AtRead(request)) = self.pending_configure else {
            return CounterWrites::default();
        };
        if frame_asked {
            self.pending_configure = Some(PendingConfigure::ByFrame(request));
            return CounterWrites::default();
        }
        self.pending_configure = None;
        if let Some(undrawn) = &mut self.undrawn {
            // The frame that answers the older one is at this size.
            undrawn.request = request;
            return CounterWrites::default();
        }
        let until = now + SHOWN_LIMIT;
        match last {
            DrawnFrame::By(on_its_way) => self.answer_past(None, request, on_its_way, until, now),
            DrawnFrame::NotYet => self.answer_by_another(request, until),
        }
    }

    /// Whether a request waits for the window's next frame to start, whatever the swap chain
    /// holds. After one that drew nothing the next starts as any other, or the window would
    /// start them without end.
    pub(crate) const fn awaits_frame(&self) -> bool {
        matches!(self.pending_configure, Some(PendingConfigure::ByFrame(_)))
    }

    /// The window is about to deliver a frame, which answers the requests owed.
    pub(crate) fn frame_begins(&mut self) -> RepaintedFor {
        let undrawn = self.undrawn.take();
        match self.pending_configure.take() {
            Some(pending_configure) => RepaintedFor {
                newest: Some((pending_configure.request(), None)),
                older: undrawn,
            },
            None => RepaintedFor {
                newest: undrawn.map(|undrawn| (undrawn.request, Some(undrawn.until))),
                older: None,
            },
        }
    }

    /// The frame that `repainted` ended at `now`, however its handler returned: its
    /// request is answered once what it has `drawn_frame` is shown. Where nothing is on its
    /// way, or the server does not say which presents it completes, it is answered
    /// now; and where the frame drew nothing yet, a later one answers it.
    pub(crate) fn frame_ends(
        &mut self,
        repainted: RepaintedFor,
        drawn_frame: DrawnFrame,
        now: Instant,
    ) -> CounterWrites {
        let RepaintedFor { newest, older } = repainted;
        let Some((request, until)) = newest else {
            return CounterWrites::default();
        };
        let until = until.unwrap_or(now + SHOWN_LIMIT);
        match drawn_frame {
            DrawnFrame::By(on_its_way) => {
                let older = older.map(|older| older.request);
                self.answer_past(older, request, on_its_way, until, now)
            }
            DrawnFrame::NotYet => {
                let until = older.map_or(until, |older| older.until);
                self.answer_by_another(request, until)
            }
        }
    }

    /// Answer `request` as [`Self::answer_once_shown`] does, and the ones before it, the `older`
    /// among them: with it where they wait for the same to be shown, since the counter takes
    /// the last value, and else now, as the newer one's frame is handed over.
    fn answer_past(
        &mut self,
        older: Option<SyncRequest>,
        request: SyncRequest,
        on_its_way: Option<OnItsWay>,
        until: Instant,
        now: Instant,
    ) -> CounterWrites {
        if let Some(unshown) = &mut self.unshown
            && on_its_way == Some(unshown.by)
        {
            unshown.request = request;
            return CounterWrites::default();
        }
        let unshown = self.unshown.take().map(|unshown| unshown.request);
        let answered = (older.or(unshown)).map_or_default(|older| self.answer(older));
        answered.then(self.answer_once_shown(request, on_its_way, until, now))
    }

    /// The window's next frame answers `request`, whose own drew nothing, at `until` at the
    /// latest. One that waits so already is newer, and is answered with it.
    fn answer_by_another(&mut self, request: SyncRequest, until: Instant) -> CounterWrites {
        let request = self.undrawn.map_or(request, |newer| newer.request);
        self.undrawn = Some(Undrawn { request, until });
        CounterWrites::default()
    }

    /// Answer `request` once what is `on_its_way` at `now` is shown, or at `until`; now where
    /// nothing is, or where the server showed no present lately.
    fn answer_once_shown(
        &mut self,
        request: SyncRequest,
        on_its_way: Option<OnItsWay>,
        until: Instant,
        now: Instant,
    ) -> CounterWrites {
        match on_its_way {
            None => self.answer(request),
            Some(OnItsWay::Present(_)) if self.unheard => self.answer(request),
            Some(by) => {
                self.unshown = Some(Unshown {
                    request,
                    by,
                    until,
                    served: matches!(by, OnItsWay::Present(_)).then_some(now),
                });
                CounterWrites::default()
            }
        }
    }

    /// The frame a request waits for that the renderer had yet to present.
    pub(crate) fn awaits_present_of(&self) -> Option<FrameStamp> {
        match self.unshown?.by {
            OnItsWay::Frame(frame) => Some(frame),
            OnItsWay::Present(_) => None,
        }
    }

    /// [That frame](Self::awaits_present_of) is over at `now`: the request waits for what it
    /// `became`, its present or the frame that took its place, or, where it was not drawn
    /// after all, for the window's next one.
    pub(crate) fn frame_became(&mut self, became: DrawnFrame, now: Instant) -> CounterWrites {
        let Some(Unshown { request, until, .. }) = self.unshown.take() else {
            return CounterWrites::default();
        };
        match became {
            DrawnFrame::By(on_its_way) => self.answer_once_shown(request, on_its_way, until, now),
            DrawnFrame::NotYet => self.answer_by_another(request, until),
        }
    }

    /// The server completed the window's presents up to `present`: a request
    /// one of them repainted for is answered.
    pub(crate) fn shown(&mut self, present: PresentCount) -> CounterWrites {
        self.unheard = false;
        self.answer_if(|by| matches!(by, OnItsWay::Present(awaited) if awaited <= present))
    }

    /// The driver numbers its presents its own way, so no completion will name
    /// the one a request waits for: it is answered.
    pub(crate) fn never_told(&mut self) -> CounterWrites {
        self.answer_if(|by| matches!(by, OnItsWay::Present(_)))
    }

    /// Answer the request that waits for something to be shown, where `over` says that this
    /// wait is.
    fn answer_if(&mut self, over: impl FnOnce(OnItsWay) -> bool) -> CounterWrites {
        match self.unshown.take_if(|unshown| over(unshown.by)) {
            Some(unshown) => self.answer(unshown.request),
            None => CounterWrites::default(),
        }
    }

    /// The instant a request is answered at though its frame is not shown, or not drawn.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        let undrawn = self.undrawn.map(|undrawn| undrawn.until);
        let unshown = self.unshown.map(|unshown| unshown.until);
        undrawn.into_iter().chain(unshown).min()
    }

    /// The clock reads `now`: a request whose frame the server did not show in
    /// time is answered, and the next frames wait for no showing until the
    /// server completes one, if it had the present for long enough ([`SERVED`]). One
    /// the window could draw no frame for in that time is answered too.
    pub(crate) fn overdue(&mut self, now: Instant) -> CounterWrites {
        let mut writes = CounterWrites::default();
        if let Some(unshown) = self.unshown.take_if(|unshown| unshown.until <= now) {
            self.unheard |= unshown
                .served
                .is_some_and(|since| now.saturating_duration_since(since) >= SERVED);
            writes = self.answer(unshown.request);
        }
        match self.undrawn.take_if(|undrawn| undrawn.until <= now) {
            Some(undrawn) => writes.then(self.answer(undrawn.request)),
            None => writes,
        }
    }

    /// Answer `request`.
    fn answer(&mut self, request: SyncRequest) -> CounterWrites {
        if request.extended {
            self.extended = self.extended.max(request.value().even_at_least());
            CounterWrites {
                basic: None,
                extended: Some(self.extended),
            }
        } else {
            CounterWrites {
                basic: Some(request.value()),
                extended: None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::{
        FrameEpoch, PresentationAddress, PresentationId, SurfaceGeneration, UiRuntimeId,
    };

    use super::*;

    fn value(raw: i64) -> CounterValue {
        CounterValue(raw)
    }

    fn request(raw: i64, extended: bool) -> SyncRequest {
        SyncRequest {
            value: NonZeroI64::new(raw).expect("a request's value is not zero"),
            extended,
        }
    }

    fn present(nth: u64) -> OnItsWay {
        OnItsWay::Present(PresentCount(nth))
    }

    fn frame(epoch: u64) -> FrameStamp {
        let address = PresentationAddress {
            ui_runtime_id: UiRuntimeId::new(1),
            presentation_id: PresentationId::new(1),
        };
        let surface = SurfaceGeneration::ZERO.next();
        FrameStamp::new(address, FrameEpoch::from_raw(epoch), surface)
    }

    /// A request's value is the 64-bit number its two words make, signed as
    /// XSync compares it, and splits back into the halves the extension
    /// takes; a value of 0 is no request.
    #[test]
    fn a_request_carries_the_value_of_its_two_words() {
        // (case, low and high words, the value)
        let table = [
            ("one", (1, 0), 1),
            ("the high word", (5, 1), (1 << 32) + 5),
            ("the low word's top bit", (0x8000_0000, 0), 0x8000_0000),
            ("negative", (u32::MAX, u32::MAX), -1),
            ("the largest", (u32::MAX, 0x7FFF_FFFF), i64::MAX),
            ("the smallest", (0, 0x8000_0000), i64::MIN),
        ];
        for (case, (low, high), raw) in table {
            let read = CounterValue::from_words(low, high);
            assert_eq!(read, value(raw), "{case}");
            let (back_high, back_low) = read.halves();
            assert_eq!(
                (back_low, back_high.cast_unsigned()),
                (low, high),
                "{case}: the halves"
            );
            let parsed = SyncRequest::from_message([0, 0, low, high, 1])
                .expect("a value that is not zero is a request");
            assert_eq!(parsed, request(raw, true), "{case}: the message");
        }
        assert_eq!(SyncRequest::from_message([0, 0, 0, 0, 0]), None);
        assert_eq!(
            SyncRequest::from_message([0, 0, 7, 0, 0]),
            Some(request(7, false)),
            "a fifth word of 0 is the basic counter"
        );
    }

    /// What a window and its window manager do, in order.
    #[derive(Clone, Copy)]
    enum Step {
        Request(i64),
        Configure,
        /// The window reads the server, and asks for a frame.
        Repaint,
        /// It reads it and asks for none, with none on its way.
        Kept,
        /// It asks for none, with its nth present on its way.
        KeptBehind(u64),
        /// The same, with the nth frame still with the renderer.
        KeptBehindSent(u64),
        /// The same, and the last frame ended without a present.
        KeptUndrawn,
        /// A frame nothing will tell the showing of.
        Frame,
        /// A frame whose last present is the window's nth.
        Presented(u64),
        /// The nth frame, which the renderer has yet to present.
        Sent(u64),
        /// A frame that drew nothing: another follows it.
        Undrawn,
        /// That frame was presented, as the window's nth present.
        Became(u64),
        /// It was presented, and no completion will name the present.
        Over,
        /// It ended without a present.
        Failed,
        /// A frame with nothing to draw, after which the window asks for none, with its nth
        /// present on its way.
        Idle(u64),
        /// The server shows the window's nth present.
        Shown(u64),
        /// A completion shows that the driver numbers its presents its own way.
        Untold,
        /// The clock reads this many milliseconds.
        Clock(u64),
    }

    /// When a request is answered: after the configure it precedes, at the
    /// read when no frame is asked for, otherwise once the server shows the
    /// next frame, or as that frame ends where nothing will tell; within
    /// [`SHOWN_LIMIT`] whatever the server does. The counter takes the last
    /// request's value and never goes back; a configure without a request,
    /// and a request without a configure, answer nothing.
    #[test]
    fn a_request_is_answered_once_its_frame_is_shown() {
        use Step::{
            Became, Clock, Configure, Failed, Frame, Idle, Kept, KeptBehind, KeptBehindSent,
            KeptUndrawn, Over, Presented, Repaint, Request, Sent, Shown, Undrawn, Untold,
        };
        // (case, steps, the basic counter's writes: the step each is made at,
        //  counted from 1, and the value)
        type Case = (&'static str, &'static [Step], &'static [(usize, i64)]);
        let table: &[Case] = &[
            (
                "a resize: answered once its frame is shown",
                &[Request(4), Configure, Repaint, Presented(1), Shown(1)],
                &[(5, 4)],
            ),
            (
                "nothing tells when the frame is shown: answered after it",
                &[Request(4), Configure, Repaint, Frame, Shown(1)],
                &[(4, 4)],
            ),
            (
                "an older frame is shown first",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Presented(2),
                    Shown(1),
                    Shown(2),
                ],
                &[(6, 4)],
            ),
            (
                "the present was replaced: answered as the newer one is shown",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Presented(1),
                    Presented(2),
                    Shown(2),
                ],
                &[(6, 4)],
            ),
            (
                "a configure that kept the size: answered at the read",
                &[Request(4), Configure, Kept, Frame],
                &[(3, 4)],
            ),
            (
                "one that kept it while a frame is on its way: with that frame",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Presented(1),
                    Request(5),
                    Configure,
                    KeptBehind(1),
                    Shown(1),
                ],
                &[(8, 5)],
            ),
            (
                "a configure whose size an earlier read met: with the frame drawn for it",
                &[Presented(1), Request(4), Configure, KeptBehind(1), Shown(1)],
                &[(5, 4)],
            ),
            (
                "that frame is never shown: answered at the limit",
                &[Request(4), Configure, KeptBehind(1), Clock(99), Clock(100)],
                &[(5, 4)],
            ),
            (
                "the driver is found to tell nothing: answered then",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Presented(1),
                    Untold,
                    Clock(1000),
                ],
                &[(5, 4)],
            ),
            (
                "nothing before the frame",
                &[Request(4), Configure, Repaint, Shown(1), Clock(1000)],
                &[],
            ),
            (
                "a request with no configure yet",
                &[Request(4), Kept, Frame],
                &[],
            ),
            (
                "a configure of the window's own",
                &[Configure, Kept, Presented(1), Shown(1)],
                &[],
            ),
            (
                "two pairs before the read: the last value",
                &[Request(4), Configure, Request(5), Configure, Repaint, Frame],
                &[(6, 5)],
            ),
            (
                "two requests before one configure: the last value",
                &[Request(4), Request(5), Configure, Kept],
                &[(4, 5)],
            ),
            (
                "a frame delivered before the read repaints for the configure",
                &[Request(4), Configure, Presented(1), Shown(1)],
                &[(4, 4)],
            ),
            (
                "answered once",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Presented(1),
                    Shown(1),
                    Kept,
                    Shown(2),
                    Frame,
                    Clock(1000),
                ],
                &[(5, 4)],
            ),
            (
                "a request heard while one waits for its frame",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Request(5),
                    Frame,
                    Configure,
                    Kept,
                ],
                &[(5, 4), (7, 5)],
            ),
            (
                "a window manager that does not wait: each answered by the next",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Presented(1),
                    Request(5),
                    Configure,
                    Repaint,
                    Presented(2),
                    Request(6),
                    Configure,
                    Repaint,
                    Presented(3),
                    Shown(1),
                    Shown(3),
                ],
                &[(8, 4), (12, 5), (14, 6)],
            ),
            (
                "never shown: answered at the limit, and the next at once",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Presented(1),
                    Clock(99),
                    Clock(100),
                    Request(5),
                    Configure,
                    Repaint,
                    Presented(2),
                ],
                &[(6, 4), (10, 5)],
            ),
            (
                "a frame the renderer has yet to present: once that present is shown",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Sent(7),
                    Shown(1),
                    Became(2),
                    Shown(1),
                    Shown(2),
                ],
                &[(8, 4)],
            ),
            (
                "a frame that drew nothing: once the present of the next one is shown",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Undrawn,
                    Shown(1),
                    Sent(7),
                    Became(2),
                    Shown(2),
                ],
                &[(8, 4)],
            ),
            (
                "none is drawn: answered at the limit, from the first that drew nothing",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Undrawn,
                    Clock(60),
                    Undrawn,
                    Clock(99),
                    Clock(100),
                    Request(5),
                    Configure,
                    Repaint,
                    Presented(2),
                    Shown(2),
                ],
                &[(8, 4), (13, 5)],
            ),
            (
                "a resize heard before the next frame: the older as its frame is drawn",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Undrawn,
                    Request(5),
                    Configure,
                    Repaint,
                    Presented(1),
                    Shown(1),
                    Clock(1000),
                ],
                &[(8, 4), (9, 5)],
            ),
            (
                "no frame is drawn, and the window manager does not wait: at the first limit",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Undrawn,
                    Clock(60),
                    Request(5),
                    Configure,
                    Repaint,
                    Undrawn,
                    Clock(99),
                    Clock(100),
                    Clock(1000),
                ],
                &[(11, 5)],
            ),
            (
                "a size met before its request, and its frame failed: as the next one's",
                &[Request(5), Configure, KeptUndrawn, Presented(1), Shown(1)],
                &[(5, 5)],
            ),
            (
                "the same, and none is drawn after it: at the limit",
                &[
                    Request(5),
                    Configure,
                    KeptUndrawn,
                    Clock(99),
                    Clock(100),
                    Presented(1),
                ],
                &[(5, 5)],
            ),
            (
                "a size met before its request, behind an older one: each by its own frame",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Presented(1),
                    Request(5),
                    Configure,
                    KeptBehindSent(8),
                    Shown(1),
                    Became(2),
                    Shown(2),
                ],
                &[(7, 4), (10, 5)],
            ),
            (
                "a frame on its way, and none drawn for the next size: each at its limit",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Sent(7),
                    Clock(10),
                    Request(5),
                    Configure,
                    Repaint,
                    Undrawn,
                    Clock(99),
                    Clock(100),
                    Clock(109),
                    Clock(110),
                ],
                &[(11, 4), (13, 5)],
            ),
            (
                "the first of those failed: the second answers it, at the limit of the first",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Sent(7),
                    Clock(10),
                    Request(5),
                    Configure,
                    Repaint,
                    Undrawn,
                    Failed,
                    Clock(99),
                    Clock(100),
                    Clock(1000),
                ],
                &[(12, 5)],
            ),
            (
                "a resize heard after a frame that failed, unread at the limit of that one",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Sent(7),
                    Failed,
                    Request(5),
                    Configure,
                    Clock(100),
                    Repaint,
                    Presented(1),
                    Shown(1),
                ],
                &[(8, 4), (11, 5)],
            ),
            (
                "one that kept the size after a frame that failed: as that one's",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Sent(7),
                    Failed,
                    Request(5),
                    Configure,
                    KeptUndrawn,
                    Shown(1),
                    Presented(2),
                    Shown(2),
                ],
                &[(11, 5)],
            ),
            (
                "a frame that failed: once the present of the next one is shown",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Presented(1),
                    Request(5),
                    Configure,
                    Repaint,
                    Sent(7),
                    Failed,
                    Shown(1),
                    Sent(8),
                    Became(2),
                    Shown(2),
                ],
                &[(8, 4), (13, 5)],
            ),
            (
                "a frame that failed while a resize was heard: answered as its frame is",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Sent(7),
                    Request(5),
                    Configure,
                    Failed,
                    Repaint,
                    Presented(1),
                    Shown(1),
                    Clock(1000),
                ],
                &[(9, 4), (10, 5)],
            ),
            (
                "one that had nothing to draw: as those before it are shown",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Sent(7),
                    Failed,
                    Idle(1),
                    Shown(1),
                ],
                &[(7, 4)],
            ),
            (
                "the limit is one, whatever became of the frames",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Sent(7),
                    Clock(60),
                    Failed,
                    Clock(80),
                    Presented(1),
                    Clock(99),
                    Clock(100),
                ],
                &[(10, 4)],
            ),
            (
                "one whose present no completion will name: answered as it is presented",
                &[Request(4), Configure, Repaint, Sent(7), Untold, Over],
                &[(6, 4)],
            ),
            (
                "one that is not presented in time says nothing of the server",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Sent(7),
                    Clock(100),
                    Became(1),
                    Request(5),
                    Configure,
                    Repaint,
                    Presented(2),
                    Shown(2),
                ],
                &[(5, 4), (11, 5)],
            ),
            (
                "nor does one presented when the wait was nearly over",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Sent(7),
                    Clock(95),
                    Became(1),
                    Clock(100),
                    Request(5),
                    Configure,
                    Repaint,
                    Presented(2),
                    Shown(2),
                ],
                &[(7, 4), (12, 5)],
            ),
            (
                "the server had a present of the renderer's for long, and shows none",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Sent(7),
                    Clock(50),
                    Became(1),
                    Clock(100),
                    Request(5),
                    Configure,
                    Repaint,
                    Sent(8),
                    Became(2),
                ],
                &[(7, 4), (12, 5)],
            ),
            (
                "the server shows nothing: a frame is answered as it is presented",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Presented(1),
                    Clock(100),
                    Request(5),
                    Configure,
                    Repaint,
                    Sent(8),
                    Became(2),
                ],
                &[(5, 4), (10, 5)],
            ),
            (
                "shown again after that: waited for again",
                &[
                    Request(4),
                    Configure,
                    Repaint,
                    Presented(1),
                    Clock(100),
                    Shown(1),
                    Request(5),
                    Configure,
                    Repaint,
                    Presented(2),
                    Clock(199),
                    Shown(2),
                ],
                &[(5, 4), (12, 5)],
            ),
        ];
        for (case, steps, expected) in table {
            let mut sync = ResizeSync::default();
            let mut written = Vec::new();
            let start = Instant::now();
            let mut now = start;
            for (at, step) in (1..).zip(*steps) {
                let writes = match *step {
                    Request(raw) => {
                        sync.request(request(raw, false));
                        CounterWrites::default()
                    }
                    Configure => {
                        sync.configured();
                        CounterWrites::default()
                    }
                    Repaint => sync.read(true, DrawnFrame::By(None), now),
                    Kept => sync.read(false, DrawnFrame::By(None), now),
                    KeptBehind(nth) => sync.read(false, DrawnFrame::By(Some(present(nth))), now),
                    KeptBehindSent(epoch) => {
                        let sent = OnItsWay::Frame(frame(epoch));
                        sync.read(false, DrawnFrame::By(Some(sent)), now)
                    }
                    KeptUndrawn => sync.read(false, DrawnFrame::NotYet, now),
                    Frame | Presented(_) | Sent(_) | Undrawn | Idle(_) => {
                        let before = sync.awaits_present_of();
                        let repainted = sync.frame_begins();
                        let drawn_frame = match *step {
                            Presented(nth) | Idle(nth) => DrawnFrame::By(Some(present(nth))),
                            Sent(epoch) => DrawnFrame::By(Some(OnItsWay::Frame(frame(epoch)))),
                            Undrawn => DrawnFrame::NotYet,
                            _ => DrawnFrame::By(None),
                        };
                        let writes = sync.frame_ends(repainted, drawn_frame, now);
                        let awaited = match *step {
                            Sent(epoch) => Some(frame(epoch)),
                            Undrawn => before,
                            _ => None,
                        };
                        assert_eq!(sync.awaits_present_of(), awaited, "{case}");
                        writes
                    }
                    Became(nth) => sync.frame_became(DrawnFrame::By(Some(present(nth))), now),
                    Over => sync.frame_became(DrawnFrame::By(None), now),
                    Failed => sync.frame_became(DrawnFrame::NotYet, now),
                    Shown(nth) => sync.shown(PresentCount(nth)),
                    Untold => sync.never_told(),
                    Clock(millis) => {
                        now = start + Duration::from_millis(millis);
                        let due = sync.deadline().is_some_and(|until| until <= now);
                        let writes = sync.overdue(now);
                        let answered = writes != CounterWrites::default();
                        assert_eq!(answered, due, "{case}, step {at}: the loop woke for it");
                        writes
                    }
                };
                assert_eq!(writes.extended, None, "{case}: the basic counter alone");
                written.extend(writes.basic.map(|value| (at, value.0)));
                assert!(
                    sync.deadline().is_none_or(|until| until > now),
                    "{case}, step {at}: the loop would wake for what is past"
                );
            }
            assert_eq!(written, *expected, "{case}");
        }
    }

    /// A request waits for the window's next frame from the read that asks for
    /// one until the frame begins; one the read answers without a frame waits
    /// for none.
    #[test]
    fn a_request_awaits_the_frame_that_repaints_for_it() {
        let now = Instant::now();
        let mut sync = ResizeSync::default();
        sync.request(request(4, false));
        sync.configured();
        assert!(!sync.awaits_frame(), "the window has not read it");
        let _ = sync.read(true, DrawnFrame::By(None), now);
        assert!(sync.awaits_frame());
        let repainted = sync.frame_begins();
        assert!(!sync.awaits_frame(), "it began");
        let _ = sync.frame_ends(repainted, DrawnFrame::NotYet, now);
        assert!(!sync.awaits_frame(), "the next starts as any other");
        let repainted = sync.frame_begins();
        let _ = sync.frame_ends(repainted, DrawnFrame::By(None), now);

        sync.request(request(5, false));
        sync.configured();
        let _ = sync.read(false, DrawnFrame::By(None), now);
        assert!(!sync.awaits_frame(), "nothing to repaint");
    }

    /// An extended request is answered on the extended counter alone, at an even value no
    /// lower than its own, and that counter changes for nothing else: a window manager may
    /// take any change for the answer (xfwm4 does), and an odd value for a window that is
    /// half painted (mutter does).
    #[test]
    fn the_extended_counter_tells_the_answer_alone() {
        let now = Instant::now();
        let first = PresentCount(1);
        // (case, the counter before, the request, the value that answers it)
        let table = [
            ("even", 2, 10, 10),
            ("odd", 2, 11, 12),
            ("the counter's own next value", 2, 4, 4),
            ("below the counter, which never goes back", 4, 1, 4),
            // No even value is above `i64::MAX - 1`.
            ("the largest", 2, i64::MAX, i64::MAX - 1),
        ];
        for (case, before, raw, answer) in table {
            let answered = CounterWrites {
                basic: None,
                extended: Some(value(answer)),
            };
            let resized = |frame_asked| {
                let mut sync = ResizeSync {
                    extended: value(before),
                    ..ResizeSync::default()
                };
                let unasked = sync.frame_begins();
                let writes = sync.frame_ends(unasked, DrawnFrame::By(None), now);
                assert_eq!(
                    writes,
                    CounterWrites::default(),
                    "{case}: a frame of no resize"
                );
                sync.request(request(raw, true));
                sync.configured();
                let at_read = sync.read(frame_asked, DrawnFrame::By(None), now);
                (sync, at_read)
            };

            let (_, at_read) = resized(false);
            assert_eq!(at_read, answered, "{case}: at the read");

            let (mut sync, at_read) = resized(true);
            assert_eq!(
                at_read,
                CounterWrites::default(),
                "{case}: a frame is asked for"
            );
            let repainted = sync.frame_begins();
            let by_first = DrawnFrame::By(Some(OnItsWay::Present(first)));
            let ended = sync.frame_ends(repainted, by_first, now);
            assert_eq!(ended, CounterWrites::default(), "{case}: drawn, not shown");
            assert_eq!(sync.shown(first), answered, "{case}: shown");
        }
    }
}
