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
//!   answered once the frame on its way to the screen is shown, or at once
//!   where none is;
//! - otherwise the request is answered once the X server shows the next frame
//!   the window delivers. A frame handed to the GPU is not on the screen yet:
//!   with a FIFO swap chain the driver presents it at a later refresh, and a
//!   window manager told before that draws the new size around content of the
//!   old one;
//! - a frame whose showing nothing will tell is answered as its handler
//!   returns, whatever the handler did with it: one that presented nothing (it
//!   declined, failed or panicked) with none before it on its way, or one of a
//!   driver whose presents the server does not name (`presented`).
//!
//! No window manager is left waiting. The frame it waits for starts whatever
//! the swap chain still holds ([`ResizeSync::awaits_frame`]): drawn at another
//! size, it presents to a chain of its own. A present the server has not completed
//! within [`SHOWN_LIMIT`] is answered then (a window that no screen shows is
//! completed once a second), and later frames are answered as they are handed
//! over until the server completes one again. A request that comes before the
//! last one was answered is of a window manager that does not wait for each:
//! the older is answered as the newer one's frame is handed over, so a long
//! drag is answered all along.
//!
//! The second counter is the extended one of the frame synchronisation a
//! window manager offers by listing `_NET_WM_FRAME_DRAWN`: odd while the
//! window draws a frame, so the compositor never shows one half drawn, even
//! once it is drawn. A request the window manager marks extended is answered
//! on it, at an even value no lower than the request's; until then the frames
//! count on below it, and the compositor keeps showing the window as it was
//! (mutter's `meta_sync_counter_is_waiting`). A window manager that waits on
//! the extended counter and lists no `_NET_WM_FRAME_DRAWN` is told nothing but
//! the answer: xfwm4 takes any change of the counter for it. The counter never
//! rests above the largest even value, `i64::MAX - 1`.

#![forbid(unsafe_code)]

use std::num::NonZeroI64;
use std::time::{Duration, Instant};

use super::presented::PresentCount;

/// How long a resize waits for the server to show its frame: six refreshes at
/// 60 Hz, where a frame waits behind the two or three of its swap chain. KWin
/// on X11 gives up on a window after 250 ms, xfwm4 after 500, and mutter after a
/// second; xfwm4 then synchronises with it no more.
pub(crate) const SHOWN_LIMIT: Duration = Duration::from_millis(100);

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

    /// The odd value a frame begins at, after this even one, which is at most
    /// [`LARGEST_EVEN`](Self::LARGEST_EVEN), so the sum cannot overflow.
    const fn odd_after(self) -> Self {
        Self(self.0.saturating_add(1))
    }

    /// The even value a frame ends at, after this odd one: the largest even
    /// value where no larger one is.
    const fn even_after(self) -> Self {
        Self(self.0.saturating_add(1)).even_at_least()
    }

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

/// A request a configure followed, owed its answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Owed {
    /// The window has not read the server since the configure.
    AtRead(SyncRequest),
    /// The read asked for a frame: the request is answered by it.
    ByFrame(SyncRequest),
}

impl Owed {
    const fn request(self) -> SyncRequest {
        match self {
            Self::AtRead(request) | Self::ByFrame(request) => request,
        }
    }
}

/// A request whose frame was handed to the GPU and not shown yet.
#[derive(Debug, Clone, Copy)]
struct Unshown {
    request: SyncRequest,
    /// The newest present as the request was repainted for: it is answered once
    /// the server completed it.
    present: PresentCount,
    /// When it is answered though the server completed nothing.
    until: Instant,
}

/// When a window sets the counters a synchronised resize waits on (see the
/// module). Owner-thread state of one window.
#[derive(Debug, Default)]
pub(crate) struct ResizeSync {
    /// The last request heard, waiting for the configure it precedes; a
    /// later one replaces it (EWMH: the counter takes the last value).
    requested: Option<SyncRequest>,
    /// The request of the last configure, not repainted for yet.
    owed: Option<Owed>,
    /// The request of the last frame that repainted for one, not shown yet.
    unshown: Option<Unshown>,
    /// The last wait for a frame's showing ran out, and the server completed
    /// no present since: the next frames do not wait.
    unheard: bool,
    /// The extended counter's value as last set: even outside a frame.
    extended: CounterValue,
}

/// A frame the window delivers, between [`ResizeSync::frame_begins`] and
/// [`ResizeSync::frame_ends`]: what its end answers.
#[derive(Debug)]
#[must_use = "a frame begun is ended, or the window manager waits on its counter"]
pub(crate) struct FrameSync {
    answers: Option<SyncRequest>,
    /// The extended counter was made odd as the frame began.
    paced: bool,
}

impl ResizeSync {
    /// The window manager sent `request` ahead of a resize.
    pub(crate) fn request(&mut self, request: SyncRequest) {
        self.requested = Some(request);
    }

    /// A configure reached the window: the request before it, if any, is owed
    /// once the window has repainted for it, and replaces one still owed.
    pub(crate) fn configured(&mut self) {
        if let Some(request) = self.requested.take() {
            self.owed = Some(Owed::AtRead(request));
        }
    }

    /// The window read the server at `now`, after a configure: with a frame
    /// asked for (`frame_asked`), its request waits for that frame. With none
    /// there is nothing left to repaint, and it is answered once `on_its_way`,
    /// the newest present the server has not completed, is shown: the frame at
    /// the configure's size may be that one, drawn for a read that met the size
    /// before its request was heard.
    pub(crate) fn read(
        &mut self,
        frame_asked: bool,
        on_its_way: Option<PresentCount>,
        now: Instant,
    ) -> CounterWrites {
        let Some(Owed::AtRead(request)) = self.owed else {
            return CounterWrites::default();
        };
        if frame_asked {
            self.owed = Some(Owed::ByFrame(request));
            return CounterWrites::default();
        }
        self.owed = None;
        match &mut self.unshown {
            // The counter takes the last value: it answers the older one too.
            Some(unshown) => {
                unshown.request = request;
                CounterWrites::default()
            }
            None => self.answer_once_shown(request, on_its_way, now),
        }
    }

    /// Whether a request waits for the window's next frame to start.
    pub(crate) const fn awaits_frame(&self) -> bool {
        matches!(self.owed, Some(Owed::ByFrame(_)))
    }

    /// The window is about to deliver a frame, which answers the request owed.
    /// Where the window manager synchronises frames (`paced`), the extended
    /// counter turns odd until the frame ends.
    pub(crate) fn frame_begins(&mut self, paced: bool) -> (FrameSync, CounterWrites) {
        let answers = self.owed.take().map(Owed::request);
        let mut writes = CounterWrites::default();
        if paced {
            self.extended = self.extended.odd_after();
            writes.extended = Some(self.extended);
        }
        (FrameSync { answers, paced }, writes)
    }

    /// The frame `frame` ended at `now`, however its handler returned: the
    /// extended counter turns even again, and the request the frame repainted
    /// for is answered once `on_its_way`, the newest present the server has not
    /// completed, is shown. `None` where there is none, or the server does not
    /// say which presents it completes: it is answered now.
    pub(crate) fn frame_ends(
        &mut self,
        frame: FrameSync,
        on_its_way: Option<PresentCount>,
        now: Instant,
    ) -> CounterWrites {
        let mut writes = CounterWrites::default();
        if frame.paced {
            self.extended = self.extended.even_after();
            writes.extended = Some(self.extended);
        }
        let Some(request) = frame.answers else {
            return writes;
        };
        if let Some(older) = self.unshown.take() {
            writes = writes.then(self.answer(older.request));
        }
        writes.then(self.answer_once_shown(request, on_its_way, now))
    }

    /// Answer `request` once the server shows `present`, handed over by `now`;
    /// now where there is none, or where the server showed none lately.
    fn answer_once_shown(
        &mut self,
        request: SyncRequest,
        present: Option<PresentCount>,
        now: Instant,
    ) -> CounterWrites {
        match present {
            Some(present) if !self.unheard => {
                self.unshown = Some(Unshown {
                    request,
                    present,
                    until: now + SHOWN_LIMIT,
                });
                CounterWrites::default()
            }
            Some(_) | None => self.answer(request),
        }
    }

    /// The server completed the window's presents up to `present`: a request
    /// one of them repainted for is answered.
    pub(crate) fn shown(&mut self, present: PresentCount) -> CounterWrites {
        self.unheard = false;
        match self.unshown.take_if(|unshown| unshown.present <= present) {
            Some(unshown) => self.answer(unshown.request),
            None => CounterWrites::default(),
        }
    }

    /// The driver numbers its presents its own way, so no completion will name
    /// the frame a request waits for: it is answered.
    pub(crate) fn never_told(&mut self) -> CounterWrites {
        match self.unshown.take() {
            Some(unshown) => self.answer(unshown.request),
            None => CounterWrites::default(),
        }
    }

    /// The instant a request is answered at though its frame is not shown.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.unshown.map(|unshown| unshown.until)
    }

    /// The clock reads `now`: a request whose frame the server did not show in
    /// time is answered, and the next frames wait for no showing until the
    /// server completes one.
    pub(crate) fn overdue(&mut self, now: Instant) -> CounterWrites {
        match self.unshown.take_if(|unshown| unshown.until <= now) {
            Some(unshown) => {
                self.unheard = true;
                self.answer(unshown.request)
            }
            None => CounterWrites::default(),
        }
    }

    /// Answer `request`, outside a frame's drawing.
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
        /// A frame nothing will tell the showing of.
        Frame,
        /// A frame whose last present is the window's nth.
        Presented(u64),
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
            Clock, Configure, Frame, Kept, KeptBehind, Presented, Repaint, Request, Shown, Untold,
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
                    Kept,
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
                    Repaint => sync.read(true, None, now),
                    Kept => sync.read(false, None, now),
                    KeptBehind(nth) => sync.read(false, Some(PresentCount(nth)), now),
                    Frame | Presented(_) => {
                        let (frame, begun) = sync.frame_begins(false);
                        assert_eq!(begun, CounterWrites::default(), "{case}: an unpaced frame");
                        let present = match *step {
                            Presented(nth) => Some(PresentCount(nth)),
                            _ => None,
                        };
                        sync.frame_ends(frame, present, now)
                    }
                    Shown(nth) => sync.shown(PresentCount(nth)),
                    Untold => sync.never_told(),
                    Clock(millis) => {
                        now = start + Duration::from_millis(millis);
                        sync.overdue(now)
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
        let _ = sync.read(true, None, now);
        assert!(sync.awaits_frame());
        let (frame, _) = sync.frame_begins(false);
        assert!(!sync.awaits_frame(), "it began");
        let _ = sync.frame_ends(frame, None, now);

        sync.request(request(5, false));
        sync.configured();
        let _ = sync.read(false, None, now);
        assert!(!sync.awaits_frame(), "nothing to repaint");
    }

    /// Under a window manager that synchronises frames, the extended counter
    /// is odd while each frame draws and even after; an extended request is
    /// answered on it at an even value no lower than its own, after its frame,
    /// once that is shown, or at the read, and never on the basic counter.
    /// Until then the counter stays below the request, which is what tells the
    /// window manager to wait.
    #[test]
    fn the_extended_counter_brackets_each_frame() {
        let now = Instant::now();
        let frame = |sync: &mut ResizeSync, paced: bool, present: Option<PresentCount>| {
            let (frame, begun) = sync.frame_begins(paced);
            let ended = sync.frame_ends(frame, present, now);
            assert_eq!(begun.basic, None);
            assert_eq!(ended.basic, None);
            (
                begun.extended.map(|value| value.0),
                ended.extended.map(|value| value.0),
            )
        };
        let first = PresentCount(1);

        let mut sync = ResizeSync::default();
        assert_eq!(
            frame(&mut sync, true, None),
            (Some(1), Some(2)),
            "odd as the frame draws, even once drawn"
        );
        assert_eq!(frame(&mut sync, false, None), (None, None));

        // (case, the request, the value that answers it)
        let table = [
            ("even", 10, 10),
            ("odd", 11, 12),
            ("the counter's own next value", 4, 4),
            // No even value is above `i64::MAX - 1`, and an odd one says
            // "drawing": the counter rests there.
            ("the largest", i64::MAX, i64::MAX - 1),
        ];
        for (case, raw, answer) in table {
            let resized = |frame_asked| {
                let mut sync = ResizeSync::default();
                let _ = frame(&mut sync, true, None);
                sync.request(request(raw, true));
                sync.configured();
                let at_read = sync.read(frame_asked, None, now);
                assert_eq!(at_read.basic, None, "{case}");
                (sync, at_read.extended.map(|value| value.0))
            };

            let (_, at_read) = resized(false);
            assert_eq!(at_read, Some(answer), "{case}: at the read");

            // A window manager that lists no `_NET_WM_FRAME_DRAWN` hears the
            // answer alone: it may take any change of the counter for it.
            for (paced, brackets) in [(true, (Some(3), Some(4))), (false, (None, None))] {
                let (mut sync, at_read) = resized(true);
                assert_eq!(at_read, None, "{case}: a frame is asked for");
                assert_eq!(
                    frame(&mut sync, paced, None),
                    (brackets.0, Some(answer)),
                    "{case}, paced {paced}: answered after the frame"
                );

                let (mut sync, _) = resized(true);
                assert_eq!(
                    frame(&mut sync, paced, Some(first)),
                    brackets,
                    "{case}, paced {paced}: drawn, not shown"
                );
                let shown = sync.shown(first);
                assert_eq!(
                    (shown.basic, shown.extended.map(|value| value.0)),
                    (None, Some(answer)),
                    "{case}, paced {paced}: shown"
                );
            }
        }

        // Below the counter: it never goes back.
        let mut sync = ResizeSync::default();
        let _ = frame(&mut sync, true, None);
        sync.request(request(1, true));
        sync.configured();
        assert_eq!(frame(&mut sync, true, None), (Some(3), Some(4)));

        // The largest even value: an odd one follows it, and it again.
        let mut sync = ResizeSync {
            extended: CounterValue::LARGEST_EVEN,
            ..ResizeSync::default()
        };
        assert_eq!(
            frame(&mut sync, true, None),
            (Some(i64::MAX), Some(i64::MAX - 1))
        );
    }
}
