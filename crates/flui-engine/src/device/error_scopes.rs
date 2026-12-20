//! Browser WebGPU error scopes and bounded epoch-keyed pending answers
//! (ADR-0460 §1).
//!
//! On browser WebGPU the uncaptured-error event arrives from the browser after
//! the frame has settled, so each frame's submission scope pushes the three
//! [`wgpu::ErrorFilter`] scopes (`Internal`, `Validation`, `OutOfMemory`) in
//! [`ErrorScopes`]. Their guards sit innermost first so `Drop` pops them in
//! reverse push order on every exit, an early error or unwind included; a
//! clean exit pops them into three futures and drives them against the slot's
//! [`ScopeAnswers`].
//!
//! Each slot owns one [`ScopeAnswers`] per device generation, bounded at
//! [`MAX_PENDING_SCOPE_EPOCHS`] in-flight draws and [`MAX_PENDING_SCOPE_EPOCHS`]
//! ready events, with zero heap allocation on a clean frame. The first fault
//! reported among a draw's scopes wins and wakes the executor through the
//! slot's [`SlotFrameWaker`]; later faults of the same draw are counted and
//! ignored. When all scopes of an optimistically presented draw resolve `None`,
//! the draw retires from the ring and records a coalesced
//! [`ScopeEvent::CleanPresented`] so the slot's fault streak resets once a
//! frame is known clean on the GPU. Detaching the slot or rebuilding the device
//! closes its [`ScopeAnswers`], dropping pending records and ignoring any late
//! promises still in flight.

#[cfg(all(test, not(target_arch = "wasm32")))]
use std::pin::Pin;
use std::{future::Future, sync::Arc, task::Poll};

use flui_foundation::{
    FrameEpoch, GpuFault,
    panic::{FirstPanic, contain_os_entry, discard_payload, payload_text},
    sync::CrossThreadMutex,
};

use crate::device::frame_errors::CapturedFault;

/// The three [`wgpu::ErrorFilter`] scopes pushed per pass of a frame.
pub(crate) const SCOPES_PER_PASS: u8 = 3;

/// Bound on in-flight scoped draws and undrained scope events per slot.
pub(crate) const MAX_PENDING_SCOPE_EPOCHS: usize = 16;

/// What a slot's asynchronous GPU error scope calls once a late fault arrives
/// after its frame settled (ADR-0460 §1): it marks late work waiting for the
/// executor and schedules the executor's next turn.
///
/// A wake that panics is contained, its text logged on `flui.gpu`, and its
/// payload discarded, since the asynchronous completion has nobody to resume
/// it on.
#[derive(Clone)]
pub struct SlotFrameWaker(Arc<dyn Fn() + Send + Sync>);

impl SlotFrameWaker {
    pub(crate) fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self(wake)
    }

    /// Schedule the executor's turn that applies the late fault.
    pub fn wake(&self) {
        let mut caught = FirstPanic::new();
        let _woken = caught.contain(|| (self.0)());
        if let Some(payload) = caught.into_payload() {
            let text = payload_text(&*payload)
                .unwrap_or("non-text payload")
                .to_owned();
            discard_payload(payload);
            contain_os_entry("wgpu slot frame wake", || {
                tracing::error!(
                    target: "flui.gpu",
                    panic = %text,
                    "the wake of a late GPU error-scope answer panicked",
                );
            });
        }
    }
}

impl std::fmt::Debug for SlotFrameWaker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SlotFrameWaker").finish_non_exhaustive()
    }
}

/// What a slot's asynchronous GPU error scopes resolved to since the
/// executor's last turn (ADR-0460 §1).
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScopeEvent {
    /// All error scopes of an optimistically presented draw resolved `None`:
    /// the draw is confirmed clean on the GPU, ending any fault streak.
    CleanPresented,
    /// An error scope of `epoch` resolved with a GPU fault: `fault` and
    /// `message` name the first error the draw's scopes reported.
    Faulted {
        /// The frame's epoch.
        epoch: FrameEpoch,
        /// The kind of the first GPU error reported for the draw.
        fault: GpuFault,
        /// wgpu's message for that first error.
        message: String,
    },
}

/// The three WebGPU error scopes pushed around one submission scope
/// (ADR-0460 §1).
///
/// Fields are declared innermost first so `Drop` pops them in reverse push
/// order on every exit (`wgpu` panics on an out-of-order pop outside an
/// unwind). `OutOfMemory` is pushed innermost so its `pop` runs first and its
/// device-timeline promise resolves ahead of a downstream `Validation` error
/// raised by using the invalid allocation in the same frame.
#[derive(Debug)]
#[must_use = "error scopes left unpopped discard what they caught on drop"]
pub(crate) struct ErrorScopes {
    out_of_memory: wgpu::ErrorScopeGuard,
    validation: wgpu::ErrorScopeGuard,
    internal: wgpu::ErrorScopeGuard,
}

impl ErrorScopes {
    /// Pushes `Internal`, `Validation`, then `OutOfMemory` onto `device`'s
    /// calling-thread scope stack.
    pub(crate) fn push(device: &wgpu::Device) -> Self {
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let out_of_memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        Self {
            out_of_memory,
            validation,
            internal,
        }
    }

    /// Pops the three scopes innermost first and returns their futures in
    /// `(out_of_memory, validation, internal)` precedence order.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn pop(
        self,
    ) -> (
        impl Future<Output = Option<wgpu::Error>> + Send,
        impl Future<Output = Option<wgpu::Error>> + Send,
        impl Future<Output = Option<wgpu::Error>> + Send,
    ) {
        let Self {
            out_of_memory,
            validation,
            internal,
        } = self;
        let out_of_memory = out_of_memory.pop();
        let validation = validation.pop();
        let internal = internal.pop();
        (out_of_memory, validation, internal)
    }

    /// Pops the three scopes innermost first and returns their futures in
    /// `(out_of_memory, validation, internal)` precedence order.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn pop(
        self,
    ) -> (
        impl Future<Output = Option<wgpu::Error>>,
        impl Future<Output = Option<wgpu::Error>>,
        impl Future<Output = Option<wgpu::Error>>,
    ) {
        let Self {
            out_of_memory,
            validation,
            internal,
        } = self;
        let out_of_memory = out_of_memory.pop();
        let validation = validation.pop();
        let internal = internal.pop();
        (out_of_memory, validation, internal)
    }
}

/// Polls all three popped scope futures of `draw_id` concurrently until each
/// resolves, delivering each answer into `answers` as soon as it is ready and
/// checking `out_of_memory` before `validation` before `internal` whenever
/// more than one resolves in the same poll.
pub(crate) async fn drive_error_scopes<O, V, I>(
    out_of_memory: O,
    validation: V,
    internal: I,
    answers: Arc<ScopeAnswers>,
    draw_id: u64,
) where
    O: Future<Output = Option<wgpu::Error>>,
    V: Future<Output = Option<wgpu::Error>>,
    I: Future<Output = Option<wgpu::Error>>,
{
    let mut out_of_memory = std::pin::pin!(out_of_memory);
    let mut validation = std::pin::pin!(validation);
    let mut internal = std::pin::pin!(internal);
    let mut done = [false; 3];
    std::future::poll_fn(|cx| {
        if !done[0]
            && let Poll::Ready(error) = out_of_memory.as_mut().poll(cx)
        {
            done[0] = true;
            answers.record_wgpu_answer(draw_id, error.as_ref());
        }
        if !done[1]
            && let Poll::Ready(error) = validation.as_mut().poll(cx)
        {
            done[1] = true;
            answers.record_wgpu_answer(draw_id, error.as_ref());
        }
        if !done[2]
            && let Poll::Ready(error) = internal.as_mut().poll(cx)
        {
            done[2] = true;
            answers.record_wgpu_answer(draw_id, error.as_ref());
        }
        if done == [true; 3] {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;
}

/// One in-flight scoped draw waiting for its [`SCOPES_PER_PASS`] scope
/// futures to resolve.
#[derive(Debug, Clone, Copy)]
struct PendingDraw {
    draw_id: u64,
    epoch: FrameEpoch,
    remaining: u8,
    presented: bool,
    first_fault: Option<GpuFault>,
    later_faults: u8,
}

/// Fixed-capacity inline ring of [`ScopeEvent`]s waiting for the executor.
///
/// Consecutive [`ScopeEvent::CleanPresented`] entries coalesce at the tail so
/// an arbitrary run of clean frames occupies at most one slot and allocates
/// nothing.
#[derive(Debug)]
struct EventRing {
    entries: [Option<ScopeEvent>; MAX_PENDING_SCOPE_EPOCHS],
    head: usize,
    len: usize,
}

impl Default for EventRing {
    fn default() -> Self {
        Self {
            entries: std::array::from_fn(|_| None),
            head: 0,
            len: 0,
        }
    }
}

impl EventRing {
    fn push(&mut self, event: ScopeEvent) -> Option<ScopeEvent> {
        if self.len == MAX_PENDING_SCOPE_EPOCHS {
            let evicted = self.entries[self.head].take();
            self.entries[self.head] = Some(event);
            self.head = (self.head + 1) % MAX_PENDING_SCOPE_EPOCHS;
            return evicted;
        }
        let tail = (self.head + self.len) % MAX_PENDING_SCOPE_EPOCHS;
        self.entries[tail] = Some(event);
        self.len += 1;
        None
    }

    fn push_clean_presented(&mut self) -> Option<ScopeEvent> {
        if self.len > 0 {
            let back = (self.head + self.len - 1) % MAX_PENDING_SCOPE_EPOCHS;
            if matches!(self.entries[back], Some(ScopeEvent::CleanPresented)) {
                return None;
            }
        }
        self.push(ScopeEvent::CleanPresented)
    }

    fn pop(&mut self) -> Option<ScopeEvent> {
        if self.len == 0 {
            return None;
        }
        let event = self.entries[self.head].take();
        self.head = (self.head + 1) % MAX_PENDING_SCOPE_EPOCHS;
        self.len -= 1;
        event
    }

    fn take_all(&mut self) -> [Option<ScopeEvent>; MAX_PENDING_SCOPE_EPOCHS] {
        self.head = 0;
        self.len = 0;
        std::mem::replace(&mut self.entries, std::array::from_fn(|_| None))
    }
}

#[derive(Debug)]
struct AnswersState {
    closed: bool,
    next_draw_id: u64,
    last_emitted_draw: u64,
    in_flight: [Option<PendingDraw>; MAX_PENDING_SCOPE_EPOCHS],
    ready: EventRing,
    waker: Option<SlotFrameWaker>,
}

impl Default for AnswersState {
    fn default() -> Self {
        Self {
            closed: false,
            next_draw_id: 0,
            last_emitted_draw: 0,
            in_flight: [None; MAX_PENDING_SCOPE_EPOCHS],
            ready: EventRing::default(),
            waker: None,
        }
    }
}

/// One slot's bounded pending error-scope answers for one device generation
/// (ADR-0460 §1).
#[derive(Debug, Default)]
pub(crate) struct ScopeAnswers {
    /// ADR-0323 §2's `handle`: browser microtasks write late scope answers and
    /// the executor drains them on its turn. Nothing outside primitive swaps
    /// runs under this lock.
    state: CrossThreadMutex<AnswersState>,
}

impl ScopeAnswers {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub(crate) fn with_waker(waker: Option<SlotFrameWaker>) -> Arc<Self> {
        let answers = Self::new();
        answers.state.lock().waker = waker;
        answers
    }

    pub(crate) fn set_waker(&self, waker: SlotFrameWaker) {
        let previous = {
            let mut state = self.state.lock();
            if state.closed {
                Some(waker)
            } else {
                state.waker.replace(waker)
            }
        };
        drop(previous);
    }

    pub(crate) fn waker(&self) -> Option<SlotFrameWaker> {
        self.state.lock().waker.clone()
    }

    /// Closes this record on slot detach or device replacement: clears pending
    /// draws and events, releases the waker, and makes every later promise
    /// completion a silent no-op.
    pub(crate) fn close(&self) {
        let (events, waker) = {
            let mut state = self.state.lock();
            state.closed = true;
            state.in_flight = [None; MAX_PENDING_SCOPE_EPOCHS];
            (state.ready.take_all(), state.waker.take())
        };
        drop((events, waker));
    }

    /// Whether any draw's error scopes are still awaiting resolution on this
    /// slot, or a resolved event waits for the executor's turn.
    pub(crate) fn has_pending(&self) -> bool {
        let state = self.state.lock();
        !state.closed && (state.ready.len > 0 || state.in_flight.iter().any(Option::is_some))
    }

    /// Number of draws currently awaiting scope resolution.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn in_flight_count(&self) -> usize {
        let state = self.state.lock();
        if state.closed {
            return 0;
        }
        state.in_flight.iter().filter(|slot| slot.is_some()).count()
    }

    /// Registers [`SCOPES_PER_PASS`] pending scope answers for `epoch`,
    /// joining `existing` when a second pass runs for the same draw (a
    /// suboptimal swapchain re-present). Returns `None` once closed.
    pub(crate) fn attach_pass(&self, existing: Option<u64>, epoch: FrameEpoch) -> Option<u64> {
        let mut state = self.state.lock();
        if state.closed {
            return None;
        }
        if let Some(draw_id) = existing
            && let Some(entry) = state
                .in_flight
                .iter_mut()
                .flatten()
                .find(|entry| entry.draw_id == draw_id)
        {
            entry.remaining = entry.remaining.saturating_add(SCOPES_PER_PASS);
            return Some(draw_id);
        }
        let draw_id = state.next_draw_id.saturating_add(1);
        state.next_draw_id = draw_id;
        let pending = PendingDraw {
            draw_id,
            epoch,
            remaining: SCOPES_PER_PASS,
            presented: true,
            first_fault: None,
            later_faults: 0,
        };
        if let Some(empty) = state.in_flight.iter_mut().find(|slot| slot.is_none()) {
            *empty = Some(pending);
        } else if let Some(oldest) = state
            .in_flight
            .iter_mut()
            .min_by_key(|slot| slot.map_or(u64::MAX, |entry| entry.draw_id))
        {
            // Bounded ring: if the host or browser stalls promises past
            // `MAX_PENDING_SCOPE_EPOCHS` frames, the oldest slot makes room.
            *oldest = Some(pending);
        }
        drop(state);
        Some(draw_id)
    }

    /// Records one scope's [`wgpu::Error`] answer (`None` when the scope caught
    /// no error) for `draw_id`.
    pub(crate) fn record_wgpu_answer(&self, draw_id: u64, error: Option<&wgpu::Error>) {
        self.record_answer(draw_id, error.map(CapturedFault::from_wgpu));
    }

    /// Records one scope's answer for `draw_id`. The first fault reported on
    /// `draw_id` queues a [`ScopeEvent::Faulted`] and rings the slot's frame
    /// waker outside the lock; later faults on the same `draw_id` are counted
    /// and ignored. Once all scopes of a fault-free draw answer `None`, the
    /// draw retires from `in_flight` and records [`ScopeEvent::CleanPresented`].
    pub(crate) fn record_answer(&self, draw_id: u64, fault: Option<CapturedFault>) {
        let mut dropped_fault = None;
        let mut evicted_first = None;
        let mut evicted_second = None;
        let mut debug_later = None;
        let mut wake = None;
        {
            let mut state = self.state.lock();
            if state.closed {
                dropped_fault = fault;
            } else if let Some(index) = state
                .in_flight
                .iter()
                .position(|slot| slot.is_some_and(|entry| entry.draw_id == draw_id))
            {
                let mut entry = state.in_flight[index].expect("BUG: index matched Some");
                if let Some(captured) = fault {
                    if entry.first_fault.is_none() {
                        entry.first_fault = Some(captured.fault);
                        state.last_emitted_draw = state.last_emitted_draw.max(entry.draw_id);
                        evicted_first = state.ready.push(ScopeEvent::Faulted {
                            epoch: entry.epoch,
                            fault: captured.fault,
                            message: captured.message,
                        });
                        wake.clone_from(&state.waker);
                    } else {
                        entry.later_faults = entry.later_faults.saturating_add(1);
                        dropped_fault = Some(captured);
                    }
                }
                entry.remaining = entry.remaining.saturating_sub(1);
                if entry.remaining == 0 {
                    state.in_flight[index] = None;
                    if let Some(first) = entry.first_fault {
                        if entry.later_faults > 0 {
                            debug_later = Some((first, entry.later_faults));
                        }
                    } else if entry.presented && entry.draw_id > state.last_emitted_draw {
                        state.last_emitted_draw = entry.draw_id;
                        evicted_second = state.ready.push_clean_presented();
                    }
                } else {
                    state.in_flight[index] = Some(entry);
                }
            } else {
                dropped_fault = fault;
            }
            drop(state);
        }
        drop((dropped_fault, evicted_first, evicted_second));
        if let Some((fault, later)) = debug_later {
            contain_os_entry("wgpu scope fault", || {
                tracing::debug!(
                    target: "flui.gpu",
                    %fault,
                    later,
                    "errors after the frame's first scoped fault",
                );
            });
        }
        if let Some(waker) = wake {
            waker.wake();
        }
    }

    /// Pops the next ready [`ScopeEvent`] in arrival order.
    pub(crate) fn pop_ready(&self) -> Option<ScopeEvent> {
        let mut state = self.state.lock();
        if state.closed {
            return None;
        }
        state.ready.pop()
    }

    /// Marks `draw_id` as not having presented: any fault its scopes catch is
    /// still reported, while a clean completion retires silently without
    /// resetting the slot's fault streak.
    pub(crate) fn suppress_clean(&self, draw_id: u64) {
        let mut state = self.state.lock();
        if state.closed {
            return;
        }
        if let Some(entry) = state
            .in_flight
            .iter_mut()
            .flatten()
            .find(|entry| entry.draw_id == draw_id)
        {
            entry.presented = false;
        }
    }
}

/// Collects the popped [`ErrorScopes`] of one slot draw across its passes and
/// schedules their resolution into the slot's [`ScopeAnswers`].
pub(crate) struct FrameScopeCollector {
    answers: Arc<ScopeAnswers>,
    epoch: FrameEpoch,
    draw_id: Option<u64>,
    #[cfg(all(test, not(target_arch = "wasm32")))]
    tasks: Vec<Pin<Box<dyn Future<Output = ()> + Send>>>,
}

impl FrameScopeCollector {
    pub(crate) fn new(answers: Arc<ScopeAnswers>, epoch: FrameEpoch) -> Self {
        Self {
            answers,
            epoch,
            draw_id: None,
            #[cfg(all(test, not(target_arch = "wasm32")))]
            tasks: Vec::new(),
        }
    }

    /// Pops `scopes` innermost first and hands their futures to the platform's
    /// local executor (`wasm_bindgen_futures::spawn_local` on `wasm32`, or the
    /// test harness's deferred task queue on native tests).
    pub(crate) fn collect(&mut self, scopes: ErrorScopes) {
        let Some(draw_id) = self.answers.attach_pass(self.draw_id, self.epoch) else {
            // The slot closed while the frame ran: `scopes` drops here,
            // popping innermost first.
            return;
        };
        self.draw_id = Some(draw_id);
        let (out_of_memory, validation, internal) = scopes.pop();
        let future = drive_error_scopes(
            out_of_memory,
            validation,
            internal,
            Arc::clone(&self.answers),
            draw_id,
        );
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(future);
        #[cfg(all(test, not(target_arch = "wasm32")))]
        self.tasks.push(Box::pin(future));
        #[cfg(all(not(test), not(target_arch = "wasm32")))]
        drop(future);
    }

    /// Suppresses [`ScopeEvent::CleanPresented`] if the draw collected scopes
    /// during setup or a partial pass and then exited without presenting.
    pub(crate) fn mark_not_presented(&self) {
        if let Some(draw_id) = self.draw_id {
            self.answers.suppress_clean(draw_id);
        }
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn take_tasks(&mut self) -> Vec<Pin<Box<dyn Future<Output = ()> + Send>>> {
        std::mem::take(&mut self.tasks)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn fault(kind: GpuFault, msg: &str) -> CapturedFault {
        CapturedFault {
            fault: kind,
            message: msg.to_owned(),
        }
    }

    /// The first fault reported among a draw's three scopes wins and rings the
    /// waker once; later faults on the same epoch are ignored regardless of
    /// which kind arrives second, and all three scopes completing retires the
    /// draw from `in_flight`.
    #[test]
    fn first_scope_fault_wins_and_wakes_once_per_epoch() {
        for (first, second, third) in [
            (GpuFault::OutOfMemory, Some(GpuFault::Validation), None),
            (
                GpuFault::Validation,
                Some(GpuFault::Internal),
                Some(GpuFault::OutOfMemory),
            ),
            (GpuFault::Internal, None, Some(GpuFault::Validation)),
        ] {
            let wakes = Arc::new(AtomicUsize::new(0));
            let woken = Arc::clone(&wakes);
            let answers =
                ScopeAnswers::with_waker(Some(SlotFrameWaker::new(Arc::new(move || {
                    woken.fetch_add(1, Ordering::SeqCst);
                }))));
            let epoch = FrameEpoch::from_raw(7);
            let draw_id = answers.attach_pass(None, epoch).expect("open");
            assert_eq!(answers.in_flight_count(), 1);

            answers.record_answer(draw_id, Some(fault(first, "primary cause")));
            assert_eq!(wakes.load(Ordering::SeqCst), 1, "first fault wakes once");
            answers.record_answer(draw_id, second.map(|kind| fault(kind, "downstream second")));
            answers.record_answer(draw_id, third.map(|kind| fault(kind, "downstream third")));
            assert_eq!(
                wakes.load(Ordering::SeqCst),
                1,
                "later faults do not wake again"
            );
            assert_eq!(answers.in_flight_count(), 0, "all three scopes retired");
            assert_eq!(
                answers.pop_ready(),
                Some(ScopeEvent::Faulted {
                    epoch,
                    fault: first,
                    message: "primary cause".to_owned(),
                })
            );
            assert_eq!(answers.pop_ready(), None);
        }
    }

    /// Clean draws retire as soon as their third scope answers `None`, keep
    /// zero entries in flight across thousands of frames, coalesce into one
    /// `CleanPresented` event, and never ring the fault waker.
    #[test]
    fn clean_epochs_retire_without_unbounded_growth_or_wakes() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let woken = Arc::clone(&wakes);
        let answers = ScopeAnswers::with_waker(Some(SlotFrameWaker::new(Arc::new(move || {
            woken.fetch_add(1, Ordering::SeqCst);
        }))));

        for raw in 1..=1_000_u64 {
            let epoch = FrameEpoch::from_raw(raw);
            let draw_id = answers.attach_pass(None, epoch).expect("open");
            for _ in 0..SCOPES_PER_PASS {
                answers.record_answer(draw_id, None);
            }
            assert_eq!(answers.in_flight_count(), 0, "epoch {raw} retired");
        }
        assert_eq!(wakes.load(Ordering::SeqCst), 0);
        assert_eq!(answers.pop_ready(), Some(ScopeEvent::CleanPresented));
        assert_eq!(
            answers.pop_ready(),
            None,
            "clean draws coalesce into one event"
        );
    }

    /// Even when promises never resolve, `in_flight` never grows past
    /// `MAX_PENDING_SCOPE_EPOCHS`, and once closed (a detached slot or a
    /// replaced device) late answers are dropped without waking.
    #[test]
    fn stalled_promises_stay_bounded_and_closed_records_ignore_late_answers() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let woken = Arc::clone(&wakes);
        let answers = ScopeAnswers::with_waker(Some(SlotFrameWaker::new(Arc::new(move || {
            woken.fetch_add(1, Ordering::SeqCst);
        }))));

        let mut last_draw = 0;
        for raw in 1..=(MAX_PENDING_SCOPE_EPOCHS as u64 * 4) {
            last_draw = answers
                .attach_pass(None, FrameEpoch::from_raw(raw))
                .expect("open");
            assert!(answers.in_flight_count() <= MAX_PENDING_SCOPE_EPOCHS);
        }
        assert_eq!(answers.in_flight_count(), MAX_PENDING_SCOPE_EPOCHS);

        answers.close();
        assert_eq!(answers.in_flight_count(), 0);
        assert!(!answers.has_pending());
        answers.record_answer(last_draw, Some(fault(GpuFault::Validation, "after detach")));
        assert_eq!(
            wakes.load(Ordering::SeqCst),
            0,
            "closed record wakes nobody"
        );
        assert_eq!(answers.pop_ready(), None);
    }

    /// Dropping `ErrorScopes` without calling `pop` (an early error or unwind)
    /// pops all three scopes innermost first so wgpu's thread-local scope
    /// stack stays balanced; `pop` captures a real wgpu error in its matching
    /// filter and drives it into `ScopeAnswers`.
    #[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
    #[test]
    fn error_scopes_pop_innermost_first_on_drop_and_capture_real_wgpu_errors() {
        let Some((device, _queue)) =
            crate::tests::support::try_test_device_and_queue("error scopes pop innermost first")
        else {
            return;
        };
        // Early drop (unpopped) must pop innermost first without panicking in wgpu.
        let unpopped = ErrorScopes::push(&device);
        drop(unpopped);

        // Clean pop followed by real validation error inside a second scope set.
        let answers = ScopeAnswers::new();
        let clean_draw = answers
            .attach_pass(None, FrameEpoch::from_raw(1))
            .expect("open clean");
        let (oom, val, int) = ErrorScopes::push(&device).pop();
        pollster::block_on(drive_error_scopes(
            oom,
            val,
            int,
            Arc::clone(&answers),
            clean_draw,
        ));
        assert_eq!(answers.pop_ready(), Some(ScopeEvent::CleanPresented));

        let fault_draw = answers
            .attach_pass(None, FrameEpoch::from_raw(2))
            .expect("open faulted");
        let scopes = ErrorScopes::push(&device);
        // Zero-extent texture triggers a real wgpu validation error caught by
        // the `Validation` scope rather than the uncaptured handler.
        let _invalid = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("invalid zero-extent texture"),
            size: wgpu::Extent3d {
                width: 0,
                height: 0,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let (oom, val, int) = scopes.pop();
        pollster::block_on(drive_error_scopes(
            oom,
            val,
            int,
            Arc::clone(&answers),
            fault_draw,
        ));
        assert!(matches!(
            answers.pop_ready(),
            Some(ScopeEvent::Faulted {
                epoch,
                fault: GpuFault::Validation,
                ..
            }) if epoch == FrameEpoch::from_raw(2)
        ));
    }
}
