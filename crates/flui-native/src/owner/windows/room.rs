//! The room in the swap chains of the owner's windows, and the paints the loop
//! holds back until a chain has some (ADR-0495).
//!
//! A DXGI swap chain says with its frame-latency waitable object that it takes
//! another present. [`SwapChainRoom`] counts what was taken of it against the
//! presents made. The main loop waits for the signals of the windows whose
//! paint has no room beside its messages and its deadlines, so no window's
//! frame waits on the owner thread while the loop could take input or draw
//! another window.
//!
//! What a window still has to paint is the system's to keep, as its invalid
//! region, so that every loop on the thread finds it: a move or a resize, a
//! menu, a drag, a message box of the application's. The main loop hides one
//! from the system ([`HeldPaints::hold`]) for as long as it asks for its next
//! message, to be handed what is behind it, and for as long as it waits, and
//! gives it back before any other code runs. In another loop the window's
//! procedure waits for the room itself ([`SwapChainRoom::wait`]).

use std::cell::RefCell;
use std::os::windows::io::{AsRawHandle as _, OwnedHandle};
use std::sync::Arc;
use std::time::Duration;

use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::{FrameStamp, GpuFrameTime};
use flui_platform::{NewSwapChain, RoomSignal};
use smallvec::SmallVec;
use web_time::Instant;
use windows::Win32::Foundation::{CompareObjectHandles, HANDLE, HWND, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Graphics::Gdi::{GetUpdateRect, InvalidateRect, ValidateRect};
use windows::Win32::System::Threading::WaitForSingleObject;

use super::deadline_wait::{serve_sent_messages, wait_until_sent_message};
use crate::owner::counted_room::CountedRoom;
use crate::owner::frame_hold::{FrameHold, FrameStart, RoomWait, ShownWait};
use crate::owner::frame_lead::{ChainState, StartQuery, beside_refreshes};
use crate::owner::frame_pace::FramePace;

/// The room in the swap chain of one window: told of the chain and its presents
/// by the thread that presents, read by the window's.
#[derive(Debug, Default)]
pub(crate) struct SwapChainRoom(CrossThreadMutex<SwapChainState>);

#[derive(Debug, Default)]
struct SwapChainState {
    /// The chain's signal; `None` while there is no chain, or one that gives
    /// none, whose room nobody waits for.
    signal: Option<Arc<OwnedHandle>>,
    /// How many presents the chain holds.
    latency: u32,
    count: CountedRoom,
    /// Which steps of a resize wait for this chain's presents to be shown.
    shown: ShownWait,
    /// When a refresh began that showed a present of this chain, the newest its
    /// statistics told of.
    refreshed: Option<Instant>,
    /// The same by this chain or the ones before it: the display they are shown on goes on.
    display_refreshed: Option<Instant>,
    /// How often that display refreshes, as the window's last frame started.
    period: Option<Duration>,
    /// When the thread woke that slept for the signal, until the next ask.
    woke: Option<Instant>,
    /// The window takes the size of a frame once that is presented ([`BeforeSize`]).
    before_size: bool,
}

/// A wait that ends sooner found what it waited for there already.
const SLEPT: Duration = Duration::from_micros(100);

/// When a wait that `began` then ended, which is now, if the thread slept in it: what ended
/// it came at that moment.
pub(crate) fn woke_after(began: Instant) -> Option<Instant> {
    let now = Instant::now();
    (now.saturating_duration_since(began) >= SLEPT).then_some(now)
}

/// The handle of `signal`, to wait on while `signal` is kept.
fn handle(signal: &OwnedHandle) -> HANDLE {
    HANDLE(signal.as_raw_handle())
}

/// Take the room of one present from `signal`, without a wait: whether it had
/// some.
fn takes_room(signal: &OwnedHandle) -> windows::core::Result<bool> {
    // SAFETY: `signal` keeps the handle open for the call.
    match unsafe { WaitForSingleObject(handle(signal), 0) } {
        WAIT_OBJECT_0 => Ok(true),
        WAIT_TIMEOUT => Ok(false),
        _ => Err(windows::core::Error::from_thread()),
    }
}

impl SwapChainRoom {
    /// The window's presenter has another swap chain, or none. A chain it only
    /// resized keeps its signal, and what was taken of it: the count starts over
    /// for another chain alone.
    pub(crate) fn chain(&self, chain: Option<NewSwapChain>) {
        let latency = chain.as_ref().map_or(0, |chain| chain.latency.frames());
        let signal = chain
            .and_then(|chain| chain.room)
            .map(RoomSignal::into_waitable);
        let mut kept = self.0.lock();
        if let (Some(new), Some(old)) = (&signal, &kept.signal) {
            // SAFETY: compares the objects behind two handles, both open for
            // the call.
            if unsafe { CompareObjectHandles(handle(new), handle(old)) }.as_bool() {
                let before = std::mem::replace(&mut kept.latency, latency);
                // A deeper chain gives its new room by the signal; what a
                // shallower one gave before it does not take back.
                kept.count.reduce_held(before.saturating_sub(latency));
                return;
            }
        }
        let mut count = std::mem::take(&mut kept.count);
        count.on_chain_replaced();
        *kept = SwapChainState {
            signal: signal.map(Arc::new),
            latency,
            count,
            display_refreshed: kept.display_refreshed,
            period: kept.period,
            before_size: kept.before_size,
            ..SwapChainState::default()
        };
    }

    /// The presenter makes a present, of `frame` where it shows one
    /// ([`CountedRoom::on_present`]).
    pub(crate) fn on_present(&self, frame: Option<FrameStamp>) {
        let now = Instant::now();
        let mut kept = self.0.lock();
        let SwapChainState { signal, count, .. } = &mut *kept;
        // A signal the system refuses is given up by the next frame's look at it.
        count.on_present(frame, now, || {
            signal
                .as_deref()
                .is_some_and(|signal| takes_room(signal).unwrap_or(false))
        });
    }

    /// `frame` of the window is on its way to the presenter
    /// ([`CountedRoom::sent`]).
    pub(crate) fn sent(&self, frame: FrameStamp) {
        self.0.lock().count.sent(frame);
    }

    /// `frame` ended without a present, or none is on its way
    /// ([`CountedRoom::settled`]): whether the next one has room by that.
    pub(crate) fn settled(&self, frame: Option<FrameStamp>) -> bool {
        self.0.lock().count.settled(frame)
    }

    /// The tick that had room ended without a present
    /// ([`CountedRoom::tick_settled`]): whether the next frame has room by that.
    pub(crate) fn tick_settled(&self) -> bool {
        self.0.lock().count.tick_settled()
    }

    /// The window's thread is done with the frame it started, or with a wait
    /// ([`CountedRoom::window_rests`]).
    pub(crate) fn window_rests(&self) {
        self.0.lock().count.turns.window_rests();
    }

    /// What holds back, by the `wait` of the window's frames, one asked for at `now` and
    /// `wanted` since then.
    pub(crate) fn holds(
        &self,
        wait: &mut RoomWait,
        wanted: Option<Instant>,
        now: Instant,
    ) -> FrameHold {
        let chain = self
            .answers(|count, holds, take| count.state_for_frame(holds, take))
            .unwrap_or(ChainState::Unawaited);
        let mut kept = self.0.lock();
        if matches!(chain, ChainState::Holds { presents: 0, .. }) {
            kept.shown = ShownWait::default();
        }
        let start_query = StartQuery {
            chain,
            refreshed: kept.refreshed,
            left: kept.woke.take(),
            taken_before: Duration::ZERO,
            wanted,
            drawn_between: kept.count.turns.ticked(),
        };
        let hold = wait.hold(start_query, kept.count.turns.frames_took(), now);
        if chain == ChainState::Unawaited {
            return hold;
        }
        kept.count.turns.frame_asked(hold, wait.due(), now);
        hold
    }

    /// How long the GPU took for a frame.
    pub(crate) fn gpu(&self, time: GpuFrameTime) {
        self.0.lock().count.turns.gpu(time);
    }

    /// The chain's statistics tell of a present shown at the refresh that `began` then,
    /// or start anew, as they do on another display.
    pub(crate) fn showed(&self, began: Option<Instant>) {
        let mut kept = self.0.lock();
        (kept.refreshed, kept.display_refreshed) = (began, began);
    }

    /// When a refresh of the display the chain is shown on began, the newest told.
    #[cfg(test)]
    pub(crate) fn refreshed(&self) -> Option<Instant> {
        self.0.lock().refreshed
    }

    /// Whether the presenter may draw a tick of its own at `now`, one every
    /// `interval` ([`CountedRoom::tick_has_room`]).
    pub(crate) fn tick_has_room(&self, now: Instant, interval: Duration) -> bool {
        self.answers(|count, holds, take| count.tick_has_room(now, interval, holds, take))
            .unwrap_or(true)
    }

    /// Whether the display took every present made, so the window shows the last
    /// one, asked at `now` by a step of a resize that waits for it otherwise. A
    /// chain that gives no signal cannot say, and holds nobody.
    pub(crate) fn is_empty(&self, now: Instant) -> bool {
        let empty = self
            .answers(|count, holds, take| {
                let empty = count.is_empty(holds, take);
                count.turns.step_asks(empty, now);
                empty
            })
            .unwrap_or(true);
        if empty {
            self.0.lock().shown = ShownWait::default();
        }
        empty
    }

    /// Whether a step of a resize waits until the chain is empty: not each one of a
    /// chain whose display did not answer the ones before.
    pub(crate) fn awaits_display(&self) -> bool {
        self.0.lock().shown.is_due()
    }

    /// A step of a resize ended without that wait.
    pub(crate) fn step_skips_display(&self) {
        self.0.lock().shown.on_step_skipped();
    }

    /// The window's thread draws the frame it started, of a size the window takes only once
    /// that is presented, until the answer is dropped.
    pub(crate) fn frames_come_before_size(&self) -> BeforeSize<'_> {
        let mut kept = self.0.lock();
        kept.before_size = true;
        kept.count.turns.frame_is_held_back();
        BeforeSize(self)
    }

    /// Whether a present now is of a frame whose size the window takes after it.
    pub(crate) fn is_before_size(&self) -> bool {
        self.0.lock().before_size
    }

    /// The chain was waited for until it is empty, and is not.
    pub(crate) fn display_is_silent(&self) {
        self.0.lock().shown.in_vain();
    }

    /// What `asked` reads of the count, of the presents the chain holds and of a
    /// way to take room from it without a wait. `None` for a chain without a signal,
    /// and for one whose signal the system refuses, which is told once.
    fn answers<T>(
        &self,
        asked: impl FnOnce(&mut CountedRoom, u32, &mut dyn FnMut() -> bool) -> T,
    ) -> Option<T> {
        let mut kept = self.0.lock();
        let SwapChainState {
            signal,
            latency,
            count,
            ..
        } = &mut *kept;
        let waited = signal.as_ref()?;
        let mut refused = None;
        let answer = asked(count, *latency, &mut || {
            takes_room(waited).unwrap_or_else(|error| {
                refused = Some(error);
                false
            })
        });
        let Some(error) = refused else {
            return Some(answer);
        };
        *signal = None;
        // A subscriber is told with nothing held.
        drop(kept);
        tracing::warn!(%error, "a window starts its frames without waiting for its swap chain");
        None
    }

    /// Wait at most `timeout` for the chain's room, handling the messages other
    /// threads send to this thread's windows meanwhile, which ends the wait too:
    /// the caller asks [`Self::holds`] or [`Self::is_empty`] again.
    pub(crate) fn wait(&self, timeout: Duration) {
        let Some(signal) = self.signal() else {
            return;
        };
        let began = Instant::now();
        if wait_until_sent_message(handle(&signal), timeout) {
            // Kept before a message is handled, whose code may start a frame.
            self.0.lock().woke = woke_after(began);
            self.took(&signal);
        }
        serve_sent_messages();
    }

    /// A frame has `frame_start` at `now` ([`CountedRoom::on_frame_started`]).
    pub(crate) fn on_frame_started(&self, frame_start: FrameStart, now: Instant) {
        let mut kept = self.0.lock();
        kept.period = frame_start.pace.map(FramePace::refresh);
        kept.count.on_frame_started(frame_start, now);
    }

    /// How long before `now` the display last began a refresh and how long after it begins the
    /// next, where this chain or the one before told of one lately ([`beside_refreshes`]).
    pub(crate) fn beside_refreshes(&self, now: Instant) -> Option<(Duration, Duration)> {
        let (told, period) = {
            let kept = self.0.lock();
            (kept.display_refreshed?, kept.period?)
        };
        beside_refreshes(now, told, period)
    }

    fn signal(&self) -> Option<Arc<OwnedHandle>> {
        self.0.lock().signal.clone()
    }

    /// A wait on `signal` took room for one present, unless another chain
    /// replaced the one it is of.
    fn took(&self, signal: &Arc<OwnedHandle>) {
        let mut kept = self.0.lock();
        if kept
            .signal
            .as_ref()
            .is_some_and(|kept| Arc::ptr_eq(kept, signal))
        {
            kept.count.took();
        }
    }
}

/// The time in which a window's frames are presented before the window takes their size
/// ([`SwapChainRoom::frames_come_before_size`]).
#[must_use = "the frames come before the size until this is dropped"]
pub(crate) struct BeforeSize<'room>(&'room SwapChainRoom);

impl Drop for BeforeSize<'_> {
    fn drop(&mut self) {
        self.0.0.lock().before_size = false;
    }
}

/// A window's paint that waits for room in its swap chain, or for its time.
#[derive(Debug, Clone)]
pub(crate) struct HeldPaint {
    window: HWND,
    /// When it goes ahead whatever the chain says.
    until: Instant,
    /// The chain whose word it waits for, with the signal of that; `None` where time
    /// alone ends the wait.
    chain: Option<(Arc<SwapChainRoom>, Arc<OwnedHandle>)>,
}

impl HeldPaint {
    /// The paint of `window`, which waits until `until` and no longer than a word of
    /// `chain`, where it awaits one.
    pub(crate) fn new(window: HWND, until: Instant, chain: Option<&Arc<SwapChainRoom>>) -> Self {
        Self {
            window,
            until,
            chain: chain.and_then(|chain| Some((Arc::clone(chain), chain.signal()?))),
        }
    }

    /// The window it is of.
    pub(crate) fn window(&self) -> HWND {
        self.window
    }

    /// When it goes ahead whatever the chain says.
    pub(crate) fn until(&self) -> Instant {
        self.until
    }

    /// What tells that its chain has room, open while `self` is held.
    pub(crate) fn signal(&self) -> Option<HANDLE> {
        self.chain.as_ref().map(|(_, signal)| handle(signal))
    }

    /// The loop's wait ended with [`Self::signal`], which took the room.
    pub(crate) fn took(&self) {
        if let Some((room, signal)) = &self.chain {
            room.took(signal);
        }
    }

    /// The loop slept for the signals of several windows and `woke` with one of them: the
    /// others that came did so then too.
    pub(crate) fn woke(&self, woke: Option<Instant>) {
        if let Some((room, _)) = &self.chain {
            room.0.lock().woke = woke;
        }
    }
}

/// Paints without room, one per window.
pub(crate) type HeldPaintList = SmallVec<[HeldPaint; 4]>;

/// The paints the main loop of a thread hides from the system just now, one per
/// window. A window procedure gives them back before it runs the application's
/// code ([`release_held_paints`]), so none is hidden from a loop that code
/// starts.
#[derive(Debug, Default)]
pub(crate) struct HeldPaints(RefCell<HeldPaintList>);

impl HeldPaints {
    /// Hide `paint`: the system asks its window for none until
    /// [`Self::release`]. `false`, with nothing hidden, when the system refuses.
    pub(crate) fn hold(&self, paint: HeldPaint) -> bool {
        // SAFETY: a call on a window of this thread, with no pointer.
        if !unsafe { ValidateRect(Some(paint.window), None) }.as_bool() {
            return false;
        }
        let mut held = self.0.borrow_mut();
        held.retain(|earlier| earlier.window != paint.window);
        held.push(paint);
        true
    }

    /// Hide those of `paints` whose windows still have something to paint.
    pub(crate) fn hold_again(&self, paints: HeldPaintList) {
        for paint in paints {
            // SAFETY: a query of a window of this thread that writes nothing; a
            // window closed meanwhile has nothing to paint.
            if unsafe { GetUpdateRect(paint.window, None, false) }.as_bool() {
                let _hidden = self.hold(paint);
            }
        }
    }

    /// Give every hidden paint back to the system, which asks for it again:
    /// which they were.
    pub(crate) fn release(&self) -> HeldPaintList {
        let held = self.0.take();
        for paint in &held {
            // SAFETY: as in `hold`; a window closed meanwhile fails the call.
            let _ = unsafe { InvalidateRect(Some(paint.window), None, false) };
        }
        held
    }

    /// The paints hidden now, for the loop to wait on.
    pub(crate) fn held(&self) -> HeldPaintList {
        self.0.borrow().clone()
    }
}

/// Give the system back the paints the main loop of this thread hides from it.
/// The procedures of the owner's own windows call this before they run a
/// subscriber or a hook, and FLUI's window class does the same for each message:
/// one is sent while the loop looks for its next message, and what it runs may
/// be a loop, which paints what the system asks of it.
pub(super) fn release_held_paints() {
    super::thread_held_paints().release();
}

#[cfg(test)]
pub(crate) mod testing {
    //! A semaphore in place of a swap chain's waitable object, which is one, and
    //! a look at what the main loop hides.

    use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};

    use flui_foundation::FrameLatency;
    use flui_platform::{NewSwapChain, RoomSignal};
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Threading::{CreateSemaphoreW, ReleaseSemaphore};
    use windows::core::PCWSTR;

    /// Whether the main loop of this thread hides a paint from the system now.
    pub(crate) fn hides_a_paint() -> bool {
        !super::super::thread_held_paints().held().is_empty()
    }

    /// A swap chain that holds as many presents as its latency and lets go of one
    /// when the test says so.
    pub(crate) struct StandInChain(OwnedHandle);

    impl StandInChain {
        pub(crate) fn new(latency: FrameLatency) -> Self {
            let room = i32::try_from(latency.frames()).expect("a few presents");
            // SAFETY: an unnamed semaphore, made without pointers.
            let semaphore =
                unsafe { CreateSemaphoreW(None, room, 16, PCWSTR::null()) }.expect("a semaphore");
            // SAFETY: the call above handed over this unique handle.
            Self(unsafe { OwnedHandle::from_raw_handle(semaphore.0) })
        }

        /// What its window is told as it is configured to hold `latency` presents:
        /// its signal is, as DXGI's, another handle of the one object.
        pub(crate) fn told(&self, latency: FrameLatency) -> NewSwapChain {
            let signal = self.0.try_clone().expect("another handle");
            NewSwapChain::new(latency).room(RoomSignal::from_waitable(signal))
        }

        /// One present leaves the chain.
        pub(crate) fn on_present_left(&self) {
            // SAFETY: the semaphore is open for the call.
            unsafe { ReleaseSemaphore(HANDLE(self.0.as_raw_handle()), 1, None) }
                .expect("the present leaves");
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::hold::hold_for;
    use flui_foundation::FrameLatency::{Balanced, Low};
    use flui_foundation::{
        FrameEpoch, PresentationAddress, PresentationId, SurfaceGeneration, UiRuntimeId,
    };

    use super::testing::StandInChain;
    use super::*;
    use crate::owner::frame_lead::{Start, Ticket};

    /// Whether `room` takes one present more now.
    fn has_room(room: &SwapChainRoom) -> bool {
        let state = room.answers(|count, holds, take| count.state_for_frame(holds, take));
        state.is_none_or(|state| matches!(state, ChainState::Holds { room: true, .. }))
    }

    /// A chain takes its presents and no more, and one again for each that
    /// leaves; a resize hands out another handle of the same signal and changes
    /// nothing, while another chain starts over. Red-check: start over at each
    /// handle, and the frame that resized its window forgets the room it took,
    /// so the next one waits its grace out.
    /// ```diff windows
    /// src/owner/windows/room.rs
    /// -            if unsafe { CompareObjectHandles(handle(new), handle(old)) }.as_bool() {
    /// +            if false {
    /// ```
    #[test]
    fn a_resized_chain_keeps_what_was_taken_of_it() {
        let room = SwapChainRoom::default();
        assert!(has_room(&room), "no chain holds nothing back");

        let chain = StandInChain::new(Low);
        room.chain(Some(chain.told(Low)));
        // Its first present, of a frame that started before the chain.
        room.on_present(None);
        assert!(!has_room(&room));
        chain.on_present_left();
        assert!(has_room(&room));
        room.chain(Some(chain.told(Low)));
        room.on_present(None);
        assert!(!has_room(&room), "the resized chain is full");
        chain.on_present_left();
        assert!(has_room(&room), "one present left it");

        room.chain(Some(StandInChain::new(Balanced).told(Balanced)));
        room.on_present(None);
        assert!(has_room(&room), "another chain holds two");
        room.on_present(None);
        assert!(!has_room(&room));
        room.chain(Some(NewSwapChain::new(Low)));
        assert!(has_room(&room), "a chain without a signal");
    }

    /// A frame presented before its window's size waits for the display, so its time is
    /// none to start the next ones by, and one drawn after it is measured again.
    ///
    /// Red-check: leave the mark of the frame's start, and every frame after a resize starts
    /// as early as if it took the wait too.
    /// ```diff windows
    /// src/owner/windows/room.rs
    /// -        kept.count.turns.frame_is_held_back();
    /// ```
    #[test]
    fn a_frame_that_waits_for_its_size_is_not_measured() {
        let room = SwapChainRoom::default();
        let begun = |number| FrameStart {
            overrun: false,
            start: Some(Start {
                ticket: Ticket {
                    number,
                    after_rest: false,
                },
                due: None,
                planned: Some(Instant::now()),
                follows: None,
            }),
            pace: None,
            paced: false,
        };
        let draws = |epoch| {
            let stamp = FrameStamp::new(
                PresentationAddress {
                    ui_runtime_id: UiRuntimeId::new(1),
                    presentation_id: PresentationId::new(1),
                },
                FrameEpoch::from_raw(epoch),
                SurfaceGeneration::ZERO,
            );
            room.sent(stamp);
            room.on_present(Some(stamp));
            room.gpu(GpuFrameTime::new(stamp.epoch, Duration::ZERO));
            room.0.lock().count.turns.frames_took().len()
        };
        room.on_frame_started(begun(1), Instant::now());
        assert!(!room.is_before_size());
        assert_eq!(draws(1), 1);
        room.on_frame_started(begun(2), Instant::now());
        let before_size = room.frames_come_before_size();
        assert!(room.is_before_size());
        assert_eq!(draws(2), 0);
        drop(before_size);
        assert!(!room.is_before_size());
        room.on_frame_started(begun(3), Instant::now());
        assert_eq!(draws(3), 1);
    }

    /// The display a window is on refreshes on while its chains change, as they do in a
    /// resize: what one told of it stands for the next, until the statistics start anew.
    ///
    /// Red-check: forget it with the chain, and a frame on a new one is presented by the
    /// refreshes of whichever display the desktop counts.
    /// ```diff windows
    /// src/owner/windows/room.rs
    /// -            display_refreshed: kept.display_refreshed,
    /// ```
    #[test]
    fn a_new_chain_is_shown_on_the_display_of_the_one_before() {
        let room = SwapChainRoom::default();
        let period = Duration::from_millis(10);
        let pace = Some(FramePace::of(period, false));
        room.chain(Some(StandInChain::new(Low).told(Low)));
        let frame_start = FrameStart {
            overrun: false,
            start: None,
            pace,
            paced: false,
        };
        let now = Instant::now();
        room.on_frame_started(frame_start, now);
        assert_eq!(room.beside_refreshes(now), None, "nothing told yet");
        room.showed(Some(now));
        let beside = Some((Duration::from_millis(4), Duration::from_millis(6)));
        let later = now + Duration::from_millis(24);
        assert_eq!(room.beside_refreshes(later), beside);
        room.chain(Some(StandInChain::new(Low).told(Low)));
        assert_eq!(room.refreshed(), None, "no present of this one was shown");
        assert_eq!(room.beside_refreshes(later), beside);
        room.showed(None);
        assert_eq!(room.beside_refreshes(later), None, "another display");
    }

    /// DXGI adds to the signal what a chain holds more than before, and takes
    /// nothing from it when the chain holds less (read off a real one): the
    /// window takes that itself, once, so a chain set from two presents to one
    /// has one in it at a time. One that went and came back is another chain.
    /// Red-check: keep the count as it was, and the second frame starts with the
    /// first still in the chain.
    /// ```diff windows
    /// src/owner/windows/room.rs
    /// -                kept.count.reduce_held(before.saturating_sub(latency));
    /// ```
    #[test]
    fn a_chain_set_to_hold_fewer_presents_gives_no_more_room_than_that() {
        let room = SwapChainRoom::default();
        let chain = StandInChain::new(Balanced);
        room.chain(Some(chain.told(Balanced)));
        room.chain(Some(chain.told(Low)));
        room.chain(Some(chain.told(Low)));
        for _frame in 0..3 {
            assert!(has_room(&room));
            room.on_present(None);
            assert!(!has_room(&room), "one is in it");
            chain.on_present_left();
        }

        room.chain(None);
        assert!(has_room(&room), "no chain holds nothing back");
        let next = StandInChain::new(Low);
        room.chain(Some(next.told(Low)));
        assert!(has_room(&room));
    }

    /// A covered window's frames start without waiting for room, for as long as
    /// it is covered. Each present takes its room of the signal all the same, or
    /// the signal would reach the most it counts, sixteen here, and lose what
    /// comes after.
    /// Red-check: count the present alone, and the seventeenth has no room to
    /// give back.
    /// ```diff windows
    /// src/owner/windows/room.rs
    ///          count.on_present(frame, now, || {
    /// -            signal
    /// -                .as_deref()
    /// -                .is_some_and(|signal| takes_room(signal).unwrap_or(false))
    /// +            false
    /// ```
    #[test]
    fn a_present_nobody_waited_for_takes_its_room() {
        let room = SwapChainRoom::default();
        let chain = StandInChain::new(Balanced);
        room.chain(Some(chain.told(Balanced)));
        for _frame in 0..40 {
            room.on_present(None);
            chain.on_present_left();
        }
        assert!(has_room(&room));
        room.on_present(None);
        assert!(has_room(&room), "one of two is in it");
        room.on_present(None);
        assert!(!has_room(&room), "both are");
    }

    /// The wait in a window's procedure ends with the chain's room, which is
    /// then the frame's, or at its timeout.
    #[test]
    fn a_wait_takes_the_room_it_ends_with() {
        let room = SwapChainRoom::default();
        let chain = StandInChain::new(Low);
        room.chain(Some(chain.told(Low)));
        room.on_present(None);
        assert!(!has_room(&room));

        let started = Instant::now();
        room.wait(Duration::from_millis(30));
        assert!(
            started.elapsed() >= Duration::from_millis(29),
            "no room yet"
        );
        assert!(!has_room(&room));

        std::thread::scope(|scope| {
            scope.spawn(|| {
                hold_for(Duration::from_millis(30));
                chain.on_present_left();
            });
            let started = Instant::now();
            room.wait(Duration::from_secs(20));
            assert!(started.elapsed() < Duration::from_secs(10));
        });
        assert!(has_room(&room), "the room the wait took");
        room.on_present(None);
        assert!(!has_room(&room), "taken once");
    }

    /// Whether a chain is empty goes by how many presents it holds now, and one
    /// that gives no signal is, for nobody can wait for it.
    /// Red-check: ask for room instead, and a chain of two is empty with one in it.
    /// ```diff windows
    /// src/owner/windows/room.rs
    /// -                let empty = count.is_empty(holds, take);
    /// +                let empty = count.has_room(take);
    /// ```
    #[test]
    fn a_chain_is_empty_by_the_depth_it_has() {
        let room = SwapChainRoom::default();
        assert!(room.is_empty(Instant::now()), "no chain");
        let chain = StandInChain::new(Balanced);
        room.chain(Some(chain.told(Balanced)));
        room.on_present(None);
        assert!(has_room(&room));
        assert!(!room.is_empty(Instant::now()), "one of two is in it");
        chain.on_present_left();
        assert!(room.is_empty(Instant::now()));

        room.chain(Some(chain.told(Low)));
        assert!(room.is_empty(Instant::now()), "set to hold one");
        room.on_present(None);
        assert!(!room.is_empty(Instant::now()));
        room.chain(Some(NewSwapChain::new(Low)));
        assert!(room.is_empty(Instant::now()), "a chain without a signal");
    }

    /// A chain whose display was silent is not waited for at the next step, and is
    /// again once it answered, or once it is another chain.
    /// Red-check: keep the count of the steps to skip at either.
    /// ```diff windows
    /// src/owner/windows/room.rs
    /// -            self.0.lock().shown = ShownWait::default();
    /// ```
    /// ```diff windows
    /// src/owner/windows/room.rs
    ///              before_size: kept.before_size,
    /// +            shown: std::mem::take(&mut kept.shown),
    /// ```
    #[test]
    fn a_display_that_answers_is_waited_for_again() {
        let (room, chain) = (SwapChainRoom::default(), StandInChain::new(Balanced));
        room.chain(Some(chain.told(Balanced)));
        room.on_present(None);
        assert!(!room.is_empty(Instant::now()));
        assert!(room.awaits_display());
        room.display_is_silent();
        assert!(!room.awaits_display());
        room.chain(Some(chain.told(Balanced)));
        assert!(!room.awaits_display(), "the same chain, resized");
        chain.on_present_left();
        assert!(room.is_empty(Instant::now()));
        assert!(room.awaits_display(), "it answered");

        room.on_present(None);
        room.display_is_silent();
        let another = StandInChain::new(Balanced);
        room.chain(Some(another.told(Balanced)));
        assert!(room.awaits_display(), "another chain");
    }

    /// The room a wait took of a chain replaced meanwhile is not the new
    /// chain's.
    #[test]
    fn a_replaced_chains_room_is_not_the_next_ones() {
        let room = Arc::new(SwapChainRoom::default());
        let [first, second] = [Low, Low].map(StandInChain::new);
        room.chain(Some(first.told(Low)));
        let held = HeldPaint::new(HWND::default(), Instant::now(), Some(&room));
        assert!(held.signal().is_some());
        room.chain(Some(second.told(Low)));
        room.on_present(None);
        held.took();
        assert!(!has_room(&room));
    }
}
