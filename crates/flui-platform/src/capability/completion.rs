//! `Completion<T>`: the owner-thread result type for what the OS finishes later
//! (ADR-0152 §2, item 5); a request its caller can call off wraps it (ADR-0344).

use std::{
    cell::RefCell,
    fmt,
    future::Future,
    pin::Pin,
    rc::Rc,
    sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel},
    task::{Context, Poll, Waker},
};

use flui_foundation::panic::{FirstPanic, commit};

use super::owner::{OwnerJob, OwnerPoster, OwnerRetired, PendingCompletions, PendingSlot};

/// Why a [`Completion`] ended without a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum AbandonedReason {
    /// The provider dropped its [`Resolver`] without resolving it.
    #[error("the provider dropped the completion without answering")]
    ProviderDropped,
    /// The owner retired before the answer arrived.
    #[error("the owner retired before the answer arrived")]
    OwnerRetired,
}

type Outcome<T> = Result<T, AbandonedReason>;
// `FnMut`, called at most once: its captures outlive the call, so they are
// dropped after it under containment, a panic included (ADR-0281).
type Waiting<T> = Box<dyn FnMut(Outcome<T>)>;

/// The owner side of one completion.
struct Local<T> {
    /// Where the resolver hands the outcome over, from whichever thread it is
    /// on; read only by the settle job, on the owner thread. A channel, not a
    /// `CrossThreadMutex`, which needs `T: Send` (ADR-0418 §1): an owner-local
    /// answer is not `Send`, and the channel's sender is `Send` exactly when
    /// `T` is.
    arrived: Receiver<Outcome<T>>,
    /// Changed through [`commit`] wherever the change runs or destroys user
    /// code (the waiting closure, a waker): that code runs after the borrow
    /// ends (ADR-0287).
    state: RefCell<LocalState<T>>,
}

/// What the owner keeps of one completion.
struct LocalState<T> {
    /// The outcome once it settled at an owner turn, until it is taken.
    settled: Option<Outcome<T>>,
    /// Whether the outcome was handed out; a completion settles once.
    taken: bool,
    on_complete: Option<Waiting<T>>,
    waker: Option<Waker>,
}

/// The owner-local half a settle job reaches through the owner's
/// [`PendingCompletions`].
/// Both take `&self`: the caller holds the owning reference and drops it
/// after the call, under containment when the call panicked (ADR-0281).
pub(super) trait Settle {
    /// The outcome arrived: run the waiting closure, or keep the outcome for
    /// `poll`. Runs at an owner turn with no borrow of the table held.
    fn settle(&self);
    /// The owner retired first: drop the waiting closure unrun.
    fn abandon_on_retire(&self);
}

impl<T: 'static> Settle for Local<T> {
    fn settle(&self) {
        commit(&self.state, |state, out| {
            let Some(outcome) = state
                .settled
                .take()
                .or_else(|| self.arrived.try_recv().ok())
            else {
                return;
            };
            if let Some(mut on_complete) = state.on_complete.take() {
                state.taken = true;
                let mut outcome = Some(outcome);
                out.call(move || {
                    if let Some(outcome) = outcome.take() {
                        on_complete(outcome);
                    }
                });
            } else {
                state.settled = Some(outcome);
                if let Some(waker) = state.waker.take() {
                    out.wake(waker);
                }
            }
        });
    }

    fn abandon_on_retire(&self) {
        commit(&self.state, |state, out| {
            if let Some(on_complete) = state.on_complete.take() {
                out.release(on_complete);
            }
            if let Some(waker) = state.waker.take() {
                out.wake(waker);
            }
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SlotId {
    index: u32,
    generation: u32,
}

impl PendingCompletions {
    fn insert(&self, settle: Rc<dyn Settle>) -> Option<SlotId> {
        let mut state = self.inner.borrow_mut();
        if state.retired {
            return None;
        }
        if let Some(index) = state.free.pop() {
            let slot = &mut state.slots[index as usize];
            slot.generation = slot
                .generation
                .checked_add(1)
                .expect("BUG: a slot whose generation is exhausted is never freed");
            slot.settle = Some(settle);
            return Some(SlotId {
                index,
                generation: slot.generation,
            });
        }
        let index = u32::try_from(state.slots.len())
            .expect("BUG: fewer than u32::MAX slots, each good for u32::MAX completions");
        state.slots.push(PendingSlot {
            generation: 0,
            settle: Some(settle),
        });
        Some(SlotId {
            index,
            generation: 0,
        })
    }

    fn take(&self, id: SlotId) -> Option<Rc<dyn Settle>> {
        let mut state = self.inner.borrow_mut();
        let slot = state.slots.get_mut(id.index as usize)?;
        if slot.generation != id.generation {
            return None;
        }
        let settle = slot.settle.take()?;
        let exhausted = slot.generation == u32::MAX;
        // A slot whose generation is exhausted is retired, not reused: a
        // wrapped generation would let a stale id reach a later completion.
        if !exhausted {
            state.free.push(id.index);
        }
        Some(settle)
    }
}

/// Where an owner's [`Completion`]s are made: its poster and its
/// [`PendingCompletions`]. Owner-local; a handle keeps one to answer each
/// call it finishes later.
#[derive(Clone, Debug)]
pub struct CompletionSource {
    poster: OwnerPoster,
    pending: PendingCompletions,
}

impl CompletionSource {
    /// Completions settled through `poster` and kept in `pending` until then.
    #[must_use]
    pub fn new(poster: OwnerPoster, pending: PendingCompletions) -> Self {
        Self { poster, pending }
    }

    /// The owner's poster.
    #[must_use]
    pub fn poster(&self) -> &OwnerPoster {
        &self.poster
    }

    /// A pending completion and the resolver that answers it.
    ///
    /// The resolver is `Send` when `T` is: an answer the operating system
    /// gives on another thread moves there, and an owner-local answer (a
    /// scenario's, a value holding an `Rc`) stays on the owner. Either way the
    /// completion settles at the owner's next turn after
    /// [`Resolver::resolve`], never inline. Once the owner has retired, the
    /// completion is born
    /// [`OwnerRetired`](AbandonedReason::OwnerRetired).
    pub fn pending<T: 'static>(&self) -> (Completion<T>, Resolver<T>) {
        let (answer, arrived) = sync_channel(1);
        let local = Rc::new(Local {
            arrived,
            state: RefCell::new(LocalState {
                settled: None,
                taken: false,
                on_complete: None,
                waker: None,
            }),
        });
        let id = self.pending.insert(Rc::clone(&local) as Rc<dyn Settle>);
        let completion = Completion {
            inner: Some(Inner {
                local,
                id,
                source: self.clone(),
            }),
        };
        let resolver = Resolver {
            answer,
            id,
            poster: self.poster.clone(),
            done: false,
        };
        (completion, resolver)
    }
}

struct Inner<T> {
    local: Rc<Local<T>>,
    /// `None` when the owner had already retired at creation.
    id: Option<SlotId>,
    source: CompletionSource,
}

impl<T: 'static> Inner<T> {
    fn retired(&self) -> bool {
        self.id.is_none() || self.source.pending.is_retired()
    }

    /// The outcome, once: the settled value, or `OwnerRetired` when the owner
    /// retired before it settled.
    fn take(&self) -> Option<Outcome<T>> {
        let mut state = self.local.state.borrow_mut();
        if state.taken {
            return None;
        }
        let outcome = state
            .settled
            .take()
            .or_else(|| self.retired().then_some(Err(AbandonedReason::OwnerRetired)));
        state.taken = outcome.is_some();
        outcome
    }
}

/// The result of an operation the operating system finishes later.
///
/// Owner-thread only (`!Send`). It settles at an owner turn boundary: never
/// inline in the call that created it, never on the thread the operating
/// system called back on, and never with a borrow of the owner's state held.
/// Consume it with [`on_complete`](Self::on_complete) or
/// [`poll`](Self::poll); [`into_future`](Self::into_future) adapts it for
/// code outside the frame path.
///
/// It always ends: with the value, with
/// [`ProviderDropped`](AbandonedReason::ProviderDropped) when the provider drops its
/// resolver unanswered, or with [`OwnerRetired`](AbandonedReason::OwnerRetired)
/// when the owner retires first. At retirement a closure still waiting is
/// dropped unrun, since there is no owner left to run it; `poll` and the
/// future answer `OwnerRetired`.
#[must_use = "a completion delivers its result only to on_complete, poll or its future"]
pub struct Completion<T: 'static> {
    inner: Option<Inner<T>>,
}

impl<T: 'static> Completion<T> {
    /// Runs `f` once, with the outcome, at an owner turn boundary.
    ///
    /// `f` is an `FnMut` called at most once, so its captures outlive its call
    /// and are dropped contained after it, a panic included (ADR-0281).
    ///
    /// When the outcome has already settled, `f` runs at the owner's next
    /// turn, not inside this call.
    pub fn on_complete(mut self, f: impl FnMut(Result<T, AbandonedReason>) + 'static) {
        let Some(inner) = self.inner.take() else {
            return;
        };
        let (taken, ready) = {
            let state = inner.local.state.borrow();
            (state.taken, state.settled.is_some())
        };
        if taken || (!ready && inner.retired()) {
            // Handed out already, or no owner is left to run `f`.
            return;
        }
        // Nothing waits yet: a completion is consumed by its one wait.
        inner.local.state.borrow_mut().on_complete = Some(Box::new(f));
        if ready {
            // Settled before anyone waited: deliver at the next turn.
            if let Some(id) = inner
                .source
                .pending
                .insert(Rc::clone(&inner.local) as Rc<dyn Settle>)
            {
                let posted = inner.source.poster.post_job(settle_job(id));
                if posted.is_err() {
                    drop(inner.source.pending.take(id));
                    // The owner retired meanwhile: `f` is destroyed unrun,
                    // after the borrow ends.
                    commit(&inner.local.state, |state, out| {
                        if let Some(refused) = state.on_complete.take() {
                            out.release(refused);
                        }
                    });
                }
            }
        }
    }

    /// Takes the outcome if it has settled: `None` while it is pending, and
    /// after it was taken.
    pub fn poll(&mut self) -> Option<Result<T, AbandonedReason>> {
        self.inner.as_ref().and_then(Inner::take)
    }

    /// The outcome as a future, for code outside the frame path. Polled on
    /// the owner thread; it is woken when the outcome settles.
    pub fn into_future(mut self) -> impl Future<Output = Result<T, AbandonedReason>> {
        CompletionFuture {
            inner: self.inner.take(),
        }
    }
}

impl<T: 'static> Drop for Completion<T> {
    fn drop(&mut self) {
        // Nobody waits: free the slot, so a later settle finds nothing.
        if let Some(Inner {
            id: Some(id),
            source,
            ..
        }) = self.inner.take()
        {
            drop(source.pending.take(id));
        }
    }
}

impl<T: 'static> fmt::Debug for Completion<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = match &self.inner {
            None => "consumed",
            Some(inner) => match &*inner.local.state.borrow() {
                LocalState { taken: true, .. } => "taken",
                LocalState {
                    settled: Some(_), ..
                } => "settled",
                _ if inner.retired() => "owner retired",
                _ => "pending",
            },
        };
        f.debug_struct("Completion").field("state", &state).finish()
    }
}

struct CompletionFuture<T: 'static> {
    inner: Option<Inner<T>>,
}

impl<T: 'static> Future for CompletionFuture<T> {
    type Output = Result<T, AbandonedReason>;

    fn poll(self: Pin<&mut Self>, ctx: &mut Context<'_>) -> Poll<Self::Output> {
        let Some(inner) = self.inner.as_ref() else {
            return Poll::Pending;
        };
        if let Some(outcome) = inner.take() {
            return Poll::Ready(outcome);
        }
        // The new waker is cloned before the borrow, and the replaced one is
        // destroyed after it ends: either may re-enter the owner and settle
        // this completion, so the outcome is read again after both.
        let waker = ctx.waker().clone();
        commit(&inner.local.state, |state, out| {
            if let Some(replaced) = state.waker.replace(waker) {
                out.release(replaced);
            }
        });
        match inner.take() {
            Some(outcome) => Poll::Ready(outcome),
            None => Poll::Pending,
        }
    }
}

impl<T: 'static> Drop for CompletionFuture<T> {
    fn drop(&mut self) {
        if let Some(Inner {
            id: Some(id),
            source,
            ..
        }) = self.inner.take()
        {
            drop(source.pending.take(id));
        }
    }
}

fn settle_job(id: SlotId) -> OwnerJob {
    OwnerJob::scoped(move |scope| {
        let settle = scope.completions().take(id);
        // The table's borrow ended above: the waiting closure may create
        // completions of its own.
        if let Some(settle) = settle {
            let mut first = FirstPanic::new();
            first.contain(|| settle.settle());
            first.contain(|| drop(settle));
            first.resume();
        }
    })
}

/// The provider's half of a [`Completion`]: it answers it once, from any
/// thread when `T: Send`.
///
/// Dropping it unanswered ends the completion as
/// [`ProviderDropped`](AbandonedReason::ProviderDropped), so a completion never
/// waits on a provider that has gone.
#[must_use = "a dropped resolver ends its completion as ProviderDropped"]
pub struct Resolver<T> {
    answer: SyncSender<Outcome<T>>,
    id: Option<SlotId>,
    poster: OwnerPoster,
    done: bool,
}

impl<T> Resolver<T> {
    fn deliver(&mut self, outcome: Outcome<T>) -> Result<(), OwnerRetired> {
        self.done = true;
        // `done` makes this the one send, so the slot has room. A completion
        // already dropped hands the outcome back, and it is destroyed here,
        // under no lock or borrow.
        drop(self.answer.try_send(outcome));
        match self.id {
            Some(id) => self.poster.post_job(settle_job(id)),
            None => Err(OwnerRetired),
        }
    }
}

impl<T: 'static> Resolver<T> {
    /// Answers the completion with `value`; it settles at the owner's next
    /// turn.
    ///
    /// # Errors
    ///
    /// [`OwnerRetired`] when the owner has retired: nothing will receive the
    /// value, and an operating-system subscription that answers here should
    /// end.
    pub fn resolve(mut self, value: T) -> Result<(), OwnerRetired> {
        self.deliver(Ok(value))
    }

    /// Sends `value` to the completion while it is still held, and leaves
    /// settling it to the returned [`ResolvedValue`].
    ///
    /// Sending runs no code the provider does not own, so a provider that
    /// picks the completion under its own lock sends under it too and drops
    /// the [`ResolvedValue`] after the lock: each value reaches the completion it
    /// was picked for, in the order the lock gave. Settling, and so the
    /// completions' callbacks, follows the order the [`ResolvedValue`] values drop.
    ///
    /// # Errors
    ///
    /// `value`, back, when the completion was dropped: nothing would receive
    /// it, so a provider that serves several completions in turn hands it to
    /// the next. A completion whose owner has retired takes the value and
    /// never settles, as with `resolve`; unlike `resolve`, the provider is
    /// not told, so `try_resolve` serves a provider whose subscription ends
    /// on its own, such as one the retired owner's handle unbinds.
    pub fn try_resolve(mut self, value: T) -> Result<ResolvedValue, T> {
        self.done = true;
        match self.answer.try_send(Ok(value)) {
            Ok(()) => Ok(ResolvedValue {
                settle: self.id.map(|id| (self.poster.clone(), id)),
            }),
            // `done` makes this the one send, so the slot has room: the only
            // refusal is a dropped completion, which hands the value back.
            Err(TrySendError::Disconnected(outcome) | TrySendError::Full(outcome)) => match outcome
            {
                Ok(value) => Err(value),
                Err(_) => unreachable!("BUG: try_resolve sent a value, not an abandonment"),
            },
        }
    }
}

/// A value [`Resolver::try_resolve`] sent: dropping it posts the job that
/// settles the completion at its owner's next turn.
#[must_use = "dropping it settles the completion; drop it after the provider's lock"]
pub struct ResolvedValue {
    settle: Option<(OwnerPoster, SlotId)>,
}

impl Drop for ResolvedValue {
    fn drop(&mut self) {
        if let Some((poster, id)) = self.settle.take() {
            // A retired owner leaves nothing to settle.
            let _ = poster.post_job(settle_job(id));
        }
    }
}

impl fmt::Debug for ResolvedValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedValue")
            .field("settles", &self.settle.is_some())
            .finish_non_exhaustive()
    }
}

impl<T> Drop for Resolver<T> {
    fn drop(&mut self) {
        if !self.done {
            // The owner may have retired too; then nothing is waiting.
            let _ = self.deliver(Err(AbandonedReason::ProviderDropped));
        }
    }
}

impl<T> fmt::Debug for Resolver<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Resolver")
            .field("answered", &self.done)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // It settles at its owner's turn, so it never reaches another thread (ADR-0152 §3).
    static_assertions::assert_not_impl_any!(Completion<u32>: Send, Sync);

    #[test]
    fn a_slot_whose_generation_is_exhausted_is_retired_not_reused() {
        let pending = PendingCompletions::new();
        let source = CompletionSource::new(OwnerPoster::new(|_| Ok(())), pending.clone());
        let (first, _first_answer) = source.pending::<u32>();
        drop(first);
        pending.inner.borrow_mut().slots[0].generation = u32::MAX - 1;

        let (last_of_slot, _last_answer) = source.pending::<u32>();
        assert_eq!(pending.inner.borrow().slots[0].generation, u32::MAX);
        drop(last_of_slot);
        assert!(
            pending.inner.borrow().free.is_empty(),
            "an exhausted slot is not handed out again"
        );

        let (next, _next_answer) = source.pending::<u32>();
        let state = pending.inner.borrow();
        assert_eq!(state.slots.len(), 2, "the next completion takes a new slot");
        assert!(state.slots[0].settle.is_none());
        assert!(state.slots[1].settle.is_some());
        drop(state);
        drop(next);
    }

    #[test]
    fn try_resolve_hands_the_value_back_only_when_the_completion_was_dropped() {
        let posted = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = std::sync::Arc::clone(&posted);
        let source = CompletionSource::new(
            OwnerPoster::new(move |_| {
                counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Ok(())
            }),
            PendingCompletions::new(),
        );
        let jobs = || posted.load(std::sync::atomic::Ordering::Relaxed);

        let (dropped, unheard) = source.pending::<u32>();
        drop(dropped);
        assert_eq!(unheard.try_resolve(7).err(), Some(7));
        assert_eq!(jobs(), 0, "a value handed back settles nothing");

        let (held, heard) = source.pending::<u32>();
        let resolved_value = heard.try_resolve(8).expect("the completion is held");
        assert_eq!(
            format!("{resolved_value:?}"),
            "ResolvedValue { settles: true, .. }"
        );
        assert_eq!(jobs(), 0, "settling waits for the drop");
        drop(resolved_value);
        assert_eq!(jobs(), 1, "the drop posts one settle job");
        drop(held);
    }
}
