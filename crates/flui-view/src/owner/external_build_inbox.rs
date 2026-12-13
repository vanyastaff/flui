//! Shared external build queue and its panic-safe frame-wake delivery state.

use rustc_hash::{FxHashMap, FxHashSet};
use std::{
    num::NonZeroU64,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use flui_foundation::panic::FirstPanic;
use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::{ElementId, RebuildReasons};
use flui_foundation::{IdExhausted, IdMint};

#[derive(Default)]
struct WakeState {
    active_threads: FxHashSet<std::thread::ThreadId>,
    reentrant_threads: FxHashSet<std::thread::ThreadId>,
}

/// The frame request a wake answers: the ticket the ledger's mint issued for
/// it, or a request made after the mint was exhausted, which no wake
/// acknowledges, so every later wake retries it. Claims are compared under
/// the ledger's lock, so a wake that began before a newer request never
/// acknowledges it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WakeClaim {
    Ticket(NonZeroU64),
    Unnumbered,
}

/// The frame request still owed, if any.
#[derive(Debug, Default)]
struct WakeLedger {
    mint: IdMint<NonZeroU64>,
    owed: Option<WakeClaim>,
}

impl WakeLedger {
    fn request(&mut self) -> WakeClaim {
        let claim = match self.mint.next() {
            Ok(ticket) => WakeClaim::Ticket(ticket),
            Err(IdExhausted) => WakeClaim::Unnumbered,
        };
        self.owed = Some(claim);
        claim
    }

    fn acknowledge(&mut self, claim: WakeClaim) {
        if matches!(claim, WakeClaim::Ticket(_)) && self.owed == Some(claim) {
            self.owed = None;
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum BuildStamp {
    Tracked(u64),
    Untrackable,
}

/// Sentinel raw value for [`BuildStamp::Untrackable`].
const UNTRACKABLE_PREMISE: u64 = u64::MAX;

impl BuildStamp {
    fn from_raw(raw: u64) -> Self {
        if raw == UNTRACKABLE_PREMISE {
            Self::Untrackable
        } else {
            Self::Tracked(raw)
        }
    }

    fn compatible(self, saved: Self) -> bool {
        matches!((self, saved), (Self::Tracked(now), Self::Tracked(previous)) if now == previous)
    }
}

/// Opaque accepted build-input premise for a suspended presentation segment.
/// Local and external admissions share one inbox identity. Exhausted stamps
/// never match, even themselves; this token intentionally has no equality API.
#[derive(Clone, Debug)]
#[must_use]
pub struct BuildPremise {
    inbox: Weak<ExternalBuildInbox>,
    stamp: BuildStamp,
}

/// Rebuild requests waiting for a drain, kept in the order each id was first
/// queued.
///
/// A drain pushes them onto the dirty heap in this order, which orders
/// same-depth elements among themselves; a hash map's own order changes from
/// map to map.
#[derive(Debug, Default)]
pub(crate) struct PendingBuilds {
    order: Vec<ElementId>,
    reasons: FxHashMap<ElementId, RebuildReasons>,
}

impl PendingBuilds {
    /// Queue `reasons` for `id`, behind every id already queued; an id
    /// already queued keeps its place and merges the causes. Returns whether
    /// `id` was newly queued.
    pub(crate) fn merge(&mut self, id: ElementId, reasons: RebuildReasons) -> bool {
        match self.reasons.entry(id) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(reasons);
                self.order.push(id);
                true
            }
            std::collections::hash_map::Entry::Occupied(mut entry) => {
                entry.get_mut().merge(reasons);
                false
            }
        }
    }

    pub(crate) fn get(&self, id: ElementId) -> Option<RebuildReasons> {
        self.reasons.get(&id).copied()
    }

    /// The queued ids, first queued first.
    #[cfg(test)]
    pub(crate) fn ids(&self) -> &[ElementId] {
        &self.order
    }

    pub(crate) fn len(&self) -> usize {
        self.order.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    pub(crate) fn clear(&mut self) {
        self.order.clear();
        self.reasons.clear();
    }

    /// Move every request into `out`, first queued first. `out` is the
    /// caller's kept buffer, so a steady drain allocates nothing.
    pub(crate) fn take_into(&mut self, out: &mut Vec<(ElementId, RebuildReasons)>) {
        let reasons = &mut self.reasons;
        out.extend(self.order.drain(..).map(|id| {
            let queued = reasons
                .remove(&id)
                .expect("BUG: every queued id has its reasons");
            (id, queued)
        }));
        debug_assert!(reasons.is_empty(), "BUG: every id with reasons is queued");
    }
}

/// Shared external work and wake-retry state for one build owner.
#[derive(Default)]
pub(crate) struct ExternalBuildInbox {
    closed: AtomicBool,
    has_pending: AtomicBool,
    premise: AtomicU64,
    pending: CrossThreadMutex<PendingBuilds>,
    current_wake: CrossThreadMutex<WakeLedger>,
    wake_state: CrossThreadMutex<WakeState>,
}

impl ExternalBuildInbox {
    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Lock-free check for whether any external rebuild requests are queued.
    #[inline]
    pub(crate) fn has_pending(&self) -> bool {
        self.has_pending.load(Ordering::Acquire)
    }

    #[inline]
    fn advance_premise(&self) {
        let _ = self
            .premise
            .try_update(Ordering::AcqRel, Ordering::Acquire, |v| v.checked_add(1));
    }

    pub(crate) fn close(&self) {
        let mut pending = self.pending.lock();
        self.closed.store(true, Ordering::Release);
        pending.clear();
        self.has_pending.store(false, Ordering::Release);
        drop(pending);
        self.current_wake.lock().owed = None;
    }

    /// Move all queued requests into `out`, returning `true` if any were moved.
    ///
    /// Takes no lock when the inbox is empty.
    pub(crate) fn take_all_into(&self, out: &mut Vec<(ElementId, RebuildReasons)>) -> bool {
        if !self.has_pending.load(Ordering::Acquire) {
            return false;
        }
        let mut pending = self.pending.lock();
        if pending.is_empty() {
            self.has_pending.store(false, Ordering::Release);
            return false;
        }
        pending.take_into(out);
        self.has_pending.store(false, Ordering::Release);
        true
    }

    /// Return capped leftover requests to the inbox without advancing the build
    /// premise (transport only).
    pub(crate) fn restore_leftover(&self, leftover: &mut PendingBuilds) {
        if leftover.is_empty() {
            return;
        }
        let mut capped = Vec::new();
        leftover.take_into(&mut capped);
        let mut pending = self.pending.lock();
        for (id, reasons) in capped {
            pending.merge(id, reasons);
        }
        if !pending.is_empty() {
            self.has_pending.store(true, Ordering::Release);
        }
    }

    pub(crate) fn len(&self) -> usize {
        if !self.has_pending() {
            return 0;
        }
        self.pending.lock().len()
    }

    pub(crate) fn get(&self, id: ElementId) -> Option<RebuildReasons> {
        if !self.has_pending() {
            return None;
        }
        self.pending.lock().get(id)
    }

    #[cfg(test)]
    pub(crate) fn merge_transport(&self, id: ElementId, reasons: RebuildReasons) -> bool {
        let mut pending = self.pending.lock();
        let newly_queued = pending.merge(id, reasons);
        if !pending.is_empty() {
            self.has_pending.store(true, Ordering::Release);
        }
        newly_queued
    }

    #[cfg(test)]
    pub(crate) fn clear_for_test(&self) {
        let mut pending = self.pending.lock();
        pending.clear();
        self.has_pending.store(false, Ordering::Release);
    }

    #[cfg(test)]
    pub(crate) fn ids_for_test(&self) -> Vec<ElementId> {
        self.pending.lock().ids().to_vec()
    }

    pub(crate) fn try_len(&self) -> Option<usize> {
        self.pending.try_lock().map(|pending| pending.len())
    }

    pub(crate) fn premise(self: &Arc<Self>) -> BuildPremise {
        let stamp = BuildStamp::from_raw(self.premise.load(Ordering::Acquire));
        BuildPremise {
            inbox: Arc::downgrade(self),
            stamp,
        }
    }

    pub(crate) fn accepts_premise(self: &Arc<Self>, saved: &BuildPremise) -> bool {
        if !Weak::ptr_eq(&Arc::downgrade(self), &saved.inbox) {
            return false;
        }
        let now = BuildStamp::from_raw(self.premise.load(Ordering::Acquire));
        !self.is_closed() && now.compatible(saved.stamp)
    }

    /// Commit accepted local state independently of dirty-heap deduplication.
    #[inline]
    pub(crate) fn note_local_admission(&self) {
        if !self.is_closed() {
            self.advance_premise();
        }
    }

    /// Admit one complete batch before waking. A repeated queued element still
    /// changes the authored premise; queue transport uses `restore_leftover` instead.
    pub(crate) fn admit_batch(&self, ids: &[ElementId], reasons: RebuildReasons) -> bool {
        let mut pending = self.pending.lock();
        if self.is_closed() || ids.is_empty() {
            return false;
        }
        self.advance_premise();
        let mut newly_queued = false;
        for &id in ids {
            newly_queued |= pending.merge(id, reasons);
        }
        self.has_pending.store(true, Ordering::Release);
        newly_queued
    }

    fn request_claim(&self) -> WakeClaim {
        self.current_wake.lock().request()
    }

    /// Owe a frame for fresh work without waking now: the next
    /// [`request_frame_if_needed`](Self::request_frame_if_needed) delivers
    /// it, as it retries a wake that panicked.
    pub(crate) fn owe_frame(&self, has_fresh_work: bool) {
        if has_fresh_work && !self.is_closed() {
            let _owed = self.request_claim();
        }
    }

    fn pending_claim(&self) -> Option<WakeClaim> {
        self.current_wake.lock().owed
    }

    /// [`request_frame_if_needed`](Self::request_frame_if_needed) for a
    /// request made on behalf of user code (a listener, a callback, an event
    /// handler) that has accepted work and goes on after it: a failing wake
    /// never unwinds into that caller, which would lose what it does next.
    /// The work stays queued, the wake stays owed for the next request to
    /// retry, and the failure is reported, as the runtime reports a contained
    /// application callback.
    pub(crate) fn request_frame_contained(
        &self,
        has_fresh_work: bool,
        request_frame: Option<&(dyn Fn() + Send + Sync)>,
    ) {
        let mut wake = FirstPanic::new();
        wake.contain(|| self.request_frame_if_needed(has_fresh_work, request_frame));
        if let Some(payload) = wake.held() {
            // A panicking log is contained too, so the report never unwinds
            // into the caller either. Both payloads are destroyed under
            // containment when their collectors drop.
            FirstPanic::new().contain(|| {
                tracing::error!(
                    panic_message =
                        flui_foundation::panic::payload_text(payload).unwrap_or("<opaque>"),
                    "a frame request failed; the work stays queued and the wake owed"
                );
            });
        }
    }

    /// Request a frame for fresh work or retry a wake that previously
    /// panicked after work was committed.
    ///
    /// Calls never wait behind an arbitrary external wake hook. Concurrent
    /// callers may race delivery, and each successful hook acknowledges only
    /// the work ticket captured before that hook began. A same-thread
    /// reentrant caller cannot invoke the hook recursively, so its outer call
    /// makes at most one compensating attempt before returning or resuming the
    /// first panic.
    pub(crate) fn request_frame_if_needed(
        &self,
        has_fresh_work: bool,
        request_frame: Option<&(dyn Fn() + Send + Sync)>,
    ) {
        if self.is_closed() {
            return;
        }
        let Some(request_frame) = request_frame else {
            return;
        };
        let requested = has_fresh_work.then(|| self.request_claim());
        let Some(mut claim) = requested.or_else(|| self.pending_claim()) else {
            return;
        };

        let current_thread = std::thread::current().id();
        {
            let mut state = self.wake_state.lock();
            if !state.active_threads.insert(current_thread) {
                state.reentrant_threads.insert(current_thread);
                return;
            }
        }

        let mut first_panic = FirstPanic::new();
        let mut may_compensate = true;
        loop {
            // The hook runs contained so the wake state settles.
            let woke = first_panic.contain(request_frame).is_some();
            let reentered = {
                let mut state = self.wake_state.lock();
                state.reentrant_threads.remove(&current_thread)
            };

            if woke {
                self.current_wake.lock().acknowledge(claim);
            }

            let compensation = (reentered && may_compensate)
                .then(|| self.pending_claim())
                .flatten();
            if let Some(pending) = compensation {
                may_compensate = false;
                claim = pending;
                continue;
            }

            self.wake_state
                .lock()
                .active_threads
                .remove(&current_thread);
            first_panic.resume();
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ExternalBuildInbox, UNTRACKABLE_PREMISE, WakeClaim, WakeLedger};
    use flui_foundation::{ElementId, RebuildReason, RebuildReasons};
    use std::sync::{Arc, atomic::Ordering};

    // A terminal stamp cannot be reached with public scheduling in a finite
    // test. Seed only the initial counter, then exercise actual admission,
    // occupied-queue dedup, transport and local scheduling.
    #[test]
    fn exhausted_build_premise_keeps_work_deliverable() {
        let inbox = Arc::new(ExternalBuildInbox::default());
        inbox
            .premise
            .store(UNTRACKABLE_PREMISE - 2, Ordering::Relaxed);
        let first = ElementId::new(1);
        let second = ElementId::new(2);
        let reasons = RebuildReasons::from_reason(RebuildReason::StateChange);
        assert!(inbox.admit_batch(&[first], reasons));
        let last_tracked = inbox.premise();
        assert!(inbox.accepts_premise(&last_tracked));
        assert!(!inbox.admit_batch(&[first], reasons));
        let exhausted = inbox.premise();
        assert!(!inbox.accepts_premise(&exhausted));
        assert!(!inbox.accepts_premise(&last_tracked));
        let mut delivered = Vec::new();
        assert!(inbox.take_all_into(&mut delivered));
        assert_eq!(delivered.len(), 1);
        assert_eq!(delivered[0].0, first);
        inbox.merge_transport(first, reasons);
        inbox.note_local_admission();
        assert!(!inbox.accepts_premise(&exhausted));
        assert!(inbox.admit_batch(&[second], reasons));
        let mut delivered = Vec::new();
        assert!(inbox.take_all_into(&mut delivered));
        assert_eq!(delivered.len(), 2);
        assert_eq!(delivered[0].0, first);
        assert_eq!(delivered[1].0, second);
        assert!(!inbox.accepts_premise(&inbox.premise()));
    }

    #[test]
    fn a_wake_acknowledges_only_the_request_it_answered() {
        let mut ledger = WakeLedger::default();
        let older = ledger.request();
        let newer = ledger.request();
        ledger.acknowledge(older);
        assert_eq!(
            ledger.owed,
            Some(newer),
            "an older wake cleared a newer request"
        );
        ledger.acknowledge(newer);
        assert_eq!(ledger.owed, None);
    }

    #[test]
    fn an_exhausted_ledger_keeps_every_request_owed() {
        let mut ledger = WakeLedger::default();
        ledger.mint.reserve_through(u64::MAX - 1);
        let last = ledger.request();
        let unnumbered = ledger.request();
        assert_eq!(
            unnumbered,
            WakeClaim::Unnumbered,
            "the mint refuses at its end"
        );
        ledger.acknowledge(last);
        assert_eq!(
            ledger.owed,
            Some(WakeClaim::Unnumbered),
            "the wake of the last ticket cleared a request made after it"
        );
        ledger.acknowledge(unnumbered);
        assert_eq!(
            ledger.owed,
            Some(WakeClaim::Unnumbered),
            "an unnumbered request is acknowledged by no wake"
        );
    }
}
