//! Task, worker, and service lifecycles over the unified execution services
//! (ADR-0049).
//!
//! # Lifecycle taxonomy
//!
//! [`ExecutionServices`] (ADR-0047) answers *where* background work runs —
//! the bounded compute and IO lanes. This module answers *who owns it and
//! how it ends*. Work is classified by lifetime, and every class has an
//! explicit owner and an explicit shutdown story:
//!
//! | Class | Lifetime | Owner | Ends by |
//! |---|---|---|---|
//! | **Task** ([`TaskHandle`]) | one-shot | whoever holds the handle | completing, explicit [`TaskHandle::cancel`], the handle dropping (cancel-on-drop), or its application retiring |
//! | **Worker** ([`WorkerHandle`]) | recurring, submission-driven | whoever holds the handle | the handle dropping (cancel-on-drop), or its application retiring |
//! | **Service** ([`ServiceDefinition`]) | application-lifetime | the loop-scoped `AppRuntime` ([`ServiceRegistry`]) | staged registry shutdown at loop exit: cancel → bounded join → evidence |
//!
//! **There is no fire-and-forget spawn.** Every unit of work has a named
//! owner: a task or worker is owned by its `#[must_use]` handle (dropping
//! the handle is itself a decision — it cancels), and a service is owned by
//! the runtime's registry, which cancels and joins it at loop exit. There
//! is deliberately no `detach()`: work that must outlive its spawn site is
//! a *service*, with a name and a registry entry, not an orphan.
//!
//! # Cancellation is cooperative, delivery is guaranteed at boundaries
//!
//! Cancellation never preempts running code. It is delivered:
//!
//! - **before start** — a cancelled task whose closure has not begun is
//!   skipped entirely;
//! - **at every await point** — an IO task's future is raced against its
//!   token and dropped (destructors run) at whatever await it had reached;
//! - **at explicit checks** — a compute closure observes
//!   [`TaskContext::is_cancelled`] at the granularity it chooses; a
//!   compute job that never checks runs to completion (and reports
//!   `Completed`).
//!
//! # Completion paths are dedicated, never shared queues
//!
//! Every task and every service reports its outcome through its own
//! capacity-one channel, created at spawn. Completion can therefore never
//! be starved, coalesced away, or blocked by a full general-purpose inbox —
//! and shutdown never waits on a queue that optional work might have
//! filled. Optional event streams ([`service_events`]) are the opposite
//! trade by design: bounded, latest-wins, lossy, and **pull-only** — a
//! publisher can never wake, mutate, or revive UI state, which is what
//! makes a late service result after UI runtime teardown structurally inert
//! ([`PublishError::OwnerGone`]).
//!
//! # Reach
//!
//! - [`TaskSpawner`] reaches application code through [`ServiceContext`]
//!   only: there is no ambient spawner and no build-context capability for
//!   one.
//! - [`ServiceLifetime::KeepsAppAlive`] defers the process exit after the
//!   last window closes. Whether a window may close is a different
//!   question, asked strictly earlier, by the close-request router
//!   ([`CloseRequestRouter::consult`](flui_runtime::owner_turn::CloseRequestRouter::consult)).
//! - The module is native-only: `wasm32` does not build it, and an
//!   application there starts no services.

use flui_foundation::panic::catch;
use flui_foundation::sync::CrossThreadMutex;
use std::collections::VecDeque;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, TrySendError};
use std::sync::{Arc, Weak};
use std::task::Poll;

use tokio_util::sync::CancellationToken;
// The workspace's single monotonic-time source (root `Cargo.toml`'s TIME
// entry): `web_time::Duration` is std's `Duration` re-exported on every
// target, imported from here so this module's time vocabulary stays one
// crate even though the module itself is native-only today.
use web_time::{Duration, Instant};

use flui_runtime::execution::{ExecutionServices, SpawnError};

mod application_work;

use application_work::{ApplicationWork, WorkRef};

// ============================================================================
// Cancellation
// ============================================================================

/// A cooperative cancellation signal, scoped to one task, worker, or
/// service.
///
/// Wraps the runtime's internal cancellation machinery so the public
/// lifecycle surface stays runtime-neutral (the same reason
/// `HostExecutors` carries trait objects rather than executor types).
/// Signals form a tree under the execution services' root: a task's or a
/// worker's signal is a child of its application's node, itself a child of
/// the root, and a service's is a child of the root. The application's
/// retirement reaches each of its tasks and workers, and full loop-exit
/// shutdown every outstanding unit of work, without a registry walk.
///
/// Cancellation is **level, not edge**: once cancelled, a signal stays
/// cancelled forever, and observing it late is always safe.
#[derive(Clone, Debug)]
pub struct CancellationSignal {
    token: CancellationToken,
}

impl CancellationSignal {
    fn child_of(parent: &CancellationToken) -> Self {
        Self {
            token: parent.child_token(),
        }
    }

    /// Whether cancellation has been requested (by the owner's explicit
    /// cancel, the owner's drop, or runtime shutdown).
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.token.is_cancelled()
    }

    /// Resolves when cancellation is requested. Resolves immediately if it
    /// already was — safe to await at any point, any number of times.
    pub fn cancelled(&self) -> impl Future<Output = ()> + Send + '_ {
        self.token.cancelled()
    }

    fn cancel(&self) {
        self.token.cancel();
    }
}

// ============================================================================
// Panic containment for spawned work
// ============================================================================

/// Polls the inner future inside `catch`, converting a panic into
/// `Err(())` instead of unwinding into the executor. The caught payload is
/// discarded when it drops: the lifecycle layer reports *that* work
/// panicked ([`TaskOutcome::Panicked`]); the panic message itself reaches
/// the log through the panic hook at the panic site.
/// Opaque payloads and a future that failed while polling are destroyed under
/// containment before reporting, because their destruction can execute
/// arbitrary user code (ADR-0281 §3).
///
/// `F: Unpin` keeps the pin projection safe-code-only; callers box the
/// future first (they hand it to a boxed-future executor lane anyway).
struct CatchUnwind<F> {
    inner: Option<F>,
}

impl<F: Future + Unpin> Future for CatchUnwind<F> {
    type Output = Result<F::Output, ()>;

    fn poll(mut self: Pin<&mut Self>, context: &mut std::task::Context<'_>) -> Poll<Self::Output> {
        let inner = Pin::new(
            self.inner
                .as_mut()
                .expect("BUG: completed future polled again"),
        );
        match catch(|| inner.poll(context)) {
            Ok(Poll::Ready(value)) => Poll::Ready(Ok(value)),
            Ok(Poll::Pending) => Poll::Pending,
            Err(payload) => {
                drop(payload);
                // The failed future is destroyed under containment; a
                // destructor that panics is discarded (ADR-0281 §3).
                let failed = self.inner.take();
                contain_lifecycle_diagnostic(|| drop(failed));
                Poll::Ready(Err(()))
            }
        }
    }
}

// Diagnostics are user code too. A reporting failure cannot erase completion
// evidence or strand a worker's accepted tail.
pub(crate) fn contain_lifecycle_diagnostic(report: impl FnOnce()) {
    drop(catch(report));
}

// ============================================================================
// Task: one-shot background work with an owning handle
// ============================================================================

/// What a joined task reports — the join *evidence*. Exhaustive on
/// purpose: these three are a complete classification of how one-shot work
/// ends, and a caller should be forced to consider each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "one-shot work completes, is cancelled or panics, and a caller handles each"
)]
pub enum TaskOutcome<T> {
    /// The task ran to completion and produced its value.
    ///
    /// A compute task that never checks its [`TaskContext`] completes even
    /// if it was cancelled mid-run — cancellation is cooperative.
    Completed(T),
    /// The task observed cancellation and exited early, was skipped before
    /// its body started, or was dropped unrun at executor shutdown.
    Cancelled,
    /// The task's body panicked. The panic is contained at the task
    /// boundary (it does not unwind into the executor); the payload is
    /// logged at the panic site via the panic hook.
    Panicked,
}

/// Read access to a task's own cancellation state, passed to compute-task
/// and worker closures.
#[derive(Clone, Debug)]
pub struct TaskContext {
    signal: CancellationSignal,
}

impl TaskContext {
    /// Whether this task has been asked to stop. Long-running compute
    /// checks this at its natural step boundaries and returns early; the
    /// task then reports [`TaskOutcome::Cancelled`] if it exits via the
    /// spawn wrapper's pre-start check, or whatever it returns if it
    /// finishes normally after observing the flag.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.signal.is_cancelled()
    }

    /// The underlying signal, for handing to helper code.
    #[must_use]
    pub fn cancellation(&self) -> &CancellationSignal {
        &self.signal
    }
}

/// The owning handle of one spawned task.
///
/// **Ownership contract (explicit): cancel-on-drop, no detach.** Dropping
/// the handle requests cancellation — cooperatively for compute (delivered
/// at the pre-start check and at [`TaskContext`] checks), and at the next
/// await point for IO (the future is dropped, destructors run). Storing
/// the handle in a struct field *is* ownership and is the intended way to
/// keep a task alive; note that `#[must_use]` only fires on an ignored
/// return value — a handle parked in a field is a deliberate owner, not an
/// accident the lint can see. Work that must outlive every natural owner
/// is a *service* ([`ServiceDefinition`]), never an orphaned task.
///
/// Join evidence is delivered through a dedicated capacity-one completion
/// channel created at spawn — it cannot be starved or displaced by other
/// traffic, and every join wait is deadline-bounded
/// ([`Self::join_within`]); there is no unbounded blocking join.
#[must_use = "dropping a TaskHandle cancels its task; hold it, join it, or cancel it explicitly"]
pub struct TaskHandle<T> {
    name: &'static str,
    signal: CancellationSignal,
    completion: mpsc::Receiver<TaskOutcome<T>>,
}

impl<T> TaskHandle<T> {
    /// The diagnostic name given at spawn.
    #[must_use]
    pub fn name(&self) -> &'static str {
        self.name
    }

    /// Request cooperative cancellation without giving up the handle. The
    /// task reports [`TaskOutcome::Cancelled`] unless its body already ran
    /// to completion.
    pub fn cancel(&self) {
        self.signal.cancel();
    }

    /// The outcome, if the task has already finished; the handle back
    /// otherwise. Never blocks.
    pub fn try_join(self) -> Result<TaskOutcome<T>, Self> {
        match self.completion.try_recv() {
            Ok(outcome) => Ok(outcome),
            Err(mpsc::TryRecvError::Empty) => Err(self),
            // The spawn wrapper reports every outcome it can observe, so a
            // dropped-without-reporting sender means the work was discarded
            // unrun (executor shutdown) — cancellation by another name.
            Err(mpsc::TryRecvError::Disconnected) => Ok(TaskOutcome::Cancelled),
        }
    }

    /// Wait for the outcome, at most `deadline`. On timeout the handle
    /// comes back in [`JoinTimeout`] — keep waiting, cancel, or drop it
    /// (which cancels). The wait is always bounded; there is deliberately
    /// no unbounded `join()`.
    pub fn join_within(self, deadline: Duration) -> Result<TaskOutcome<T>, JoinTimeout<T>> {
        match self.completion.recv_timeout(deadline) {
            Ok(outcome) => Ok(outcome),
            Err(RecvTimeoutError::Timeout) => Err(JoinTimeout { handle: self }),
            // See `try_join` on why a vanished sender means "discarded
            // unrun".
            Err(RecvTimeoutError::Disconnected) => Ok(TaskOutcome::Cancelled),
        }
    }
}

impl<T> fmt::Debug for TaskHandle<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TaskHandle")
            .field("name", &self.name)
            .field("cancelled", &self.signal.is_cancelled())
            .finish_non_exhaustive()
    }
}

impl<T> Drop for TaskHandle<T> {
    fn drop(&mut self) {
        // Cancel-on-drop: the handle IS the ownership; no owner, no task.
        // Harmless after completion (the signal is level-triggered and the
        // work already reported), so joins need no special casing.
        self.signal.cancel();
    }
}

/// [`TaskHandle::join_within`] hit its deadline; the task is still
/// running (or still queued). The handle is returned for another wait, an
/// explicit cancel, or a cancel-by-drop.
#[must_use = "the timed-out handle still owns the task; dropping it cancels"]
pub struct JoinTimeout<T> {
    /// The still-owning handle.
    pub handle: TaskHandle<T>,
}

impl<T> fmt::Debug for JoinTimeout<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JoinTimeout")
            .field("handle", &self.handle)
            .finish()
    }
}

// ============================================================================
// TaskSpawner: the capability that mints tasks and workers
// ============================================================================

/// The capability to spawn tasks and workers onto the loop's execution
/// services.
///
/// Never ambient: there is no global spawner. Application code receives it
/// through [`ServiceContext`] only. Holds the
/// services weakly, so a spawner outliving its loop refuses with
/// [`SpawnError::ShuttingDown`] instead of keeping dead pools alive or
/// silently dropping work.
///
/// Its work belongs to the application that was handed it: when that
/// application retires (the loop's exit, a development restart), every task
/// and worker it spawned is cancelled, whoever holds its handle, the running
/// ones are waited for by the shutdown deadline, and the spawner refuses
/// with [`SpawnError::ShuttingDown`] from then on.
#[derive(Clone, Debug)]
pub struct TaskSpawner {
    services: Weak<ExecutionServices>,
    work: WorkRef,
}

impl TaskSpawner {
    fn new(services: &Arc<ExecutionServices>, work: WorkRef) -> Self {
        Self {
            services: Arc::downgrade(services),
            work,
        }
    }

    /// The services, once the application's work is open to a new job.
    fn admit(&self) -> Result<Arc<ExecutionServices>, SpawnError> {
        self.work.check_open()?;
        self.services.upgrade().ok_or(SpawnError::ShuttingDown)
    }

    /// Spawn a one-shot **compute** task (a pure, possibly multi-frame CPU
    /// job) onto the bounded compute lane.
    ///
    /// The closure receives a [`TaskContext`] to observe cancellation at
    /// its own step boundaries. A panic in the closure is contained at the
    /// task boundary and reported as [`TaskOutcome::Panicked`].
    ///
    /// # Errors
    ///
    /// [`SpawnError`] when the lane refuses admission (`Saturated`), the
    /// services are shutting down or gone (`ShuttingDown`), or the pool
    /// could not start (`Unavailable`). The closure is dropped unrun.
    pub fn spawn_compute<T, F>(
        &self,
        name: &'static str,
        job: F,
    ) -> Result<TaskHandle<T>, SpawnError>
    where
        T: Send + 'static,
        F: FnOnce(&TaskContext) -> T + Send + 'static,
    {
        let services = self.admit()?;
        let signal = self.work.signal();
        let (report, completion) = mpsc::sync_channel(1);
        let task_signal = signal.clone();
        let work = self.work.clone();
        services.spawn_compute(Box::new(move || {
            // Counted from its start: a job still queued when the application
            // retires never starts, so the join does not wait on a queue the
            // joining thread may be the one to drain.
            let Some(_running) = work.enter() else {
                let _ = report.try_send(TaskOutcome::Cancelled);
                return;
            };
            // Bound after the hold, so the job and what it captured drop
            // before the hold is released.
            let (job, report, task_signal) = (job, report, task_signal);
            // Delivery point 1: cancelled before the body started.
            if task_signal.is_cancelled() {
                let _ = report.try_send(TaskOutcome::Cancelled);
                return;
            }
            let context = TaskContext {
                signal: task_signal,
            };
            match catch(|| job(&context)) {
                Ok(value) => {
                    let _ = report.try_send(TaskOutcome::Completed(value));
                }
                Err(payload) => {
                    drop(payload);
                    let _ = report.try_send(TaskOutcome::Panicked);
                    contain_lifecycle_diagnostic(|| {
                        tracing::error!(
                            task = name,
                            "background compute task panicked; reporting Panicked to its owner"
                        );
                    });
                }
            }
        }))?;
        Ok(TaskHandle {
            name,
            signal,
            completion,
        })
    }

    /// Spawn a one-shot **IO** task (an await-heavy future) onto the IO
    /// lane.
    ///
    /// `make` receives the task's own [`CancellationSignal`] and returns
    /// the future to run. The future is raced against that signal: on
    /// cancellation it is dropped at its current await point (destructors
    /// run) and the task reports [`TaskOutcome::Cancelled`]. A panic while
    /// polling is contained and reported as [`TaskOutcome::Panicked`].
    ///
    /// # Errors
    ///
    /// [`SpawnError`] as for [`Self::spawn_compute`]; the future is
    /// dropped unrun.
    pub fn spawn_io<T, F, Fut>(
        &self,
        name: &'static str,
        make: F,
    ) -> Result<TaskHandle<T>, SpawnError>
    where
        T: Send + 'static,
        F: FnOnce(CancellationSignal) -> Fut,
        Fut: Future<Output = T> + Send + 'static,
    {
        let services = self.admit()?;
        let signal = self.work.signal();
        let (report, completion) = mpsc::sync_channel(1);
        // Boxed so `CatchUnwind`'s safe `Unpin` projection applies; the IO
        // lane takes a boxed future anyway.
        let future: Pin<Box<dyn Future<Output = T> + Send>> = Box::pin(make(signal.clone()));
        let task_signal = signal.clone();
        let work = self.work.clone();
        services.spawn_io(Box::pin(async move {
            // As for a compute job: counted from its first poll, and its
            // future dropped before the hold.
            let Some(_running) = work.enter() else {
                let _ = report.try_send(TaskOutcome::Cancelled);
                return;
            };
            let (future, report, task_signal) = (future, report, task_signal);
            let raced = task_signal
                .token
                .run_until_cancelled(CatchUnwind {
                    inner: Some(future),
                })
                .await;
            let outcome = match raced {
                Some(Ok(value)) => TaskOutcome::Completed(value),
                Some(Err(())) => {
                    contain_lifecycle_diagnostic(|| {
                        tracing::error!(
                            task = name,
                            "background IO task panicked; reporting Panicked to its owner"
                        );
                    });
                    TaskOutcome::Panicked
                }
                None => TaskOutcome::Cancelled,
            };
            let _ = report.try_send(outcome);
        }))?;
        Ok(TaskHandle {
            name,
            signal,
            completion,
        })
    }

    /// Spawn a recurring **worker**: a reusable compute job driven by
    /// [`WorkerHandle::submit`]. See [`WorkerHandle`] for the coalescing
    /// and result contract.
    ///
    /// Nothing runs until the first submission; creating a worker claims
    /// no pool capacity.
    ///
    /// # Errors
    ///
    /// [`SpawnError::ShuttingDown`] when the services are already gone.
    pub fn spawn_worker<I, O, F>(
        &self,
        name: &'static str,
        run: F,
    ) -> Result<WorkerHandle<I, O>, SpawnError>
    where
        I: Send + 'static,
        O: Send + 'static,
        F: FnMut(I, &TaskContext) -> O + Send + 'static,
    {
        // Nothing runs yet: the admission only refuses a retired
        // application or a gone loop.
        drop(self.admit()?);
        let signal = self.work.signal();
        Ok(WorkerHandle {
            name,
            signal,
            shared: Arc::new(WorkerShared {
                inbox: CrossThreadMutex::new(WorkerInbox {
                    pending: None,
                    pump_active: false,
                }),
                latest: CrossThreadMutex::new(None),
                run: CrossThreadMutex::new(Box::new(run)),
            }),
            spawner: self.clone(),
            next_generation: 0,
        })
    }
}

// ============================================================================
// Worker: recurring compute with generation-stamped, latest-wins delivery
// ============================================================================

/// The generation stamp of one worker submission. Strictly increasing per
/// worker, in submission order — compare stamps to recognize a stale
/// result after a newer submission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WorkerGeneration(u64);

impl WorkerGeneration {
    /// The raw counter value.
    #[must_use]
    pub fn get(self) -> u64 {
        self.0
    }
}

/// A worker's closure, boxed for storage: owned input in, owned output
/// out, with the task context for cooperative cancellation checks.
type WorkerJob<I, O> = Box<dyn FnMut(I, &TaskContext) -> O + Send>;

struct WorkerInbox<I> {
    pending: Option<(WorkerGeneration, I)>,
    pump_active: bool,
}

struct WorkerShared<I: Send, O: Send> {
    /// The single-slot, latest-wins inbox: a submission REPLACES an
    /// unprocessed predecessor (inputs coalesce; submit never blocks and
    /// never queues without bound).
    inbox: CrossThreadMutex<WorkerInbox<I>>,
    /// The single-slot, latest-wins outbox: a newer result replaces an
    /// uncollected older one (stale results drop structurally).
    latest: CrossThreadMutex<Option<(WorkerGeneration, O)>>,
    /// The worker's closure. Locked only by the single active pump.
    run: CrossThreadMutex<WorkerJob<I, O>>,
}

/// The owning handle of one recurring worker.
///
/// **Ownership contract (explicit): cancel-on-drop, no detach** — same as
/// [`TaskHandle`]. Dropping the handle cancels the worker; an unprocessed
/// pending input is dropped with the shared state.
///
/// # Coalescing and staleness
///
/// The worker owns a capacity-one input slot and a capacity-one result
/// slot, both latest-wins:
///
/// - [`Self::submit`] **never blocks and never queues**: a submission that
///   arrives before the previous input was picked up replaces it
///   (invalidations coalesce). Every submission gets a strictly
///   increasing [`WorkerGeneration`].
/// - [`Self::try_latest`] returns the newest available result with its
///   generation; older uncollected results were already replaced. A
///   result older than the caller's latest submission is recognizable by
///   its stamp.
///
/// Results are **pull-only**: nothing wakes the UI — the owner collects at
/// its own anchor (e.g. from a post-frame callback), which is what keeps
/// cross-thread results from committing mid-frame.
///
/// The worker occupies a compute-lane admission slot only while it is
/// actually processing (the pump job exits when the input slot is empty
/// and is re-spawned by the next submission), so an idle worker costs no
/// pool capacity.
#[must_use = "dropping a WorkerHandle cancels the worker; hold it to keep submitting"]
pub struct WorkerHandle<I: Send, O: Send> {
    name: &'static str,
    signal: CancellationSignal,
    shared: Arc<WorkerShared<I, O>>,
    spawner: TaskSpawner,
    next_generation: u64,
}

impl<I, O> WorkerHandle<I, O>
where
    I: Send + 'static,
    O: Send + 'static,
{
    /// The diagnostic name given at spawn.
    #[must_use]
    pub fn name(&self) -> &'static str {
        self.name
    }

    /// Submit an input, replacing any not-yet-processed predecessor
    /// (latest-wins; never blocks, never queues without bound). Returns
    /// this submission's generation stamp.
    ///
    /// # Errors
    ///
    /// [`SpawnError::ShuttingDown`] if the worker was cancelled or the
    /// services are gone; other [`SpawnError`]s if the compute lane
    /// refuses the pump job. The input is dropped on error.
    pub fn submit(&mut self, input: I) -> Result<WorkerGeneration, SpawnError> {
        if self.signal.is_cancelled() {
            return Err(SpawnError::ShuttingDown);
        }
        self.next_generation += 1;
        let generation = WorkerGeneration(self.next_generation);
        let (replaced, needs_pump) = {
            let mut inbox = self.shared.inbox.lock();
            let replaced = inbox.pending.replace((generation, input));
            let needs_pump = !inbox.pump_active;
            inbox.pump_active = true;
            (replaced, needs_pump)
        };
        // Admission and scheduling precede outgoing user destruction and
        // diagnostics. Either may re-enter submit or panic.
        let admission = if needs_pump {
            self.ensure_pump()
        } else {
            Ok(())
        };
        let refused = if admission.is_err() {
            let mut inbox = self.shared.inbox.lock();
            let refused = inbox.pending.take();
            inbox.pump_active = false;
            refused
        } else {
            None
        };
        if let Some((stale, _)) = &replaced {
            contain_lifecycle_diagnostic(|| {
                tracing::trace!(
                    worker = self.name,
                    stale_generation = stale.get(),
                    "worker input coalesced by a newer submission (latest-wins)"
                );
            });
        }
        if let Err(payload) = catch(|| drop(replaced)) {
            // The refused value is still destroyed, under containment; the
            // retirement failure stays the one resumed (ADR-0281 §3).
            flui_foundation::panic::drop_contained(refused);
            payload.raise();
        }
        drop(refused);
        admission?;
        Ok(generation)
    }

    /// The newest available result and its generation, if any. Taking it
    /// empties the slot; older results were already replaced (latest-wins).
    /// Never blocks.
    pub fn try_latest(&self) -> Option<(WorkerGeneration, O)> {
        self.shared.latest.lock().take()
    }

    /// Request cooperative cancellation without giving up the handle.
    /// Subsequent [`Self::submit`] calls refuse; an in-flight pump stops
    /// at its next between-items check.
    pub fn cancel(&self) {
        self.signal.cancel();
    }

    /// Schedule the pump already reserved by submission under the inbox
    /// mutex. Host execution is invoked outside that mutex. Refusal releases
    /// the reservation together with its pending input in the caller.
    fn ensure_pump(&self) -> Result<(), SpawnError> {
        let services = self.spawner.admit()?;
        let shared = Arc::clone(&self.shared);
        let signal = self.signal.clone();
        let name = self.name;
        let work = self.spawner.work.clone();
        services.spawn_compute(Box::new(move || {
            // As for a task: counted from its start, and the worker's shared
            // state released before the hold.
            let Some(_running) = work.enter() else {
                shared.inbox.lock().pump_active = false;
                return;
            };
            let (shared, signal) = (shared, signal);
            Self::pump(&shared, &signal, name);
        }))
    }

    fn pump(shared: &Arc<WorkerShared<I, O>>, signal: &CancellationSignal, name: &'static str) {
        loop {
            // Between-items cancellation point: a cancelled worker stops
            // before touching the next input.
            if signal.is_cancelled() {
                shared.inbox.lock().pump_active = false;
                return;
            }
            let item = {
                let mut inbox = shared.inbox.lock();
                let item = inbox.pending.take();
                if item.is_none() {
                    inbox.pump_active = false;
                }
                item
            };
            let Some((generation, input)) = item else {
                // Neither the executor nor the job runs between releasing
                // ownership and returning, so the handoff test pauses here.
                #[cfg(test)]
                tests::after_idle_handoff();
                return;
            };
            let context = TaskContext {
                signal: signal.clone(),
            };
            let output = catch(|| (shared.run.lock())(input, &context));
            match output {
                Ok(output) => {
                    let replaced = shared.latest.lock().replace((generation, output));
                    if let Some((stale, retired)) = replaced {
                        let retirement = catch(|| drop(retired));
                        if let Err(payload) = retirement {
                            drop(payload);
                            contain_lifecycle_diagnostic(|| {
                                tracing::error!(
                                    worker = name,
                                    stale_generation = stale.get(),
                                    "worker result retirement panicked; the committed result and pending input remain available"
                                );
                            });
                        }
                        contain_lifecycle_diagnostic(|| {
                            tracing::trace!(
                                worker = name,
                                stale_generation = stale.get(),
                                "uncollected worker result replaced by a newer one (latest-wins)"
                            );
                        });
                    }
                }
                Err(payload) => {
                    drop(payload);
                    contain_lifecycle_diagnostic(|| {
                        tracing::error!(
                            worker = name,
                            generation = generation.get(),
                            "worker job panicked; that submission's input is dropped, the worker \
                         stays usable"
                        );
                    });
                }
            }
        }
    }
}

impl<I: Send, O: Send> fmt::Debug for WorkerHandle<I, O> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkerHandle")
            .field("name", &self.name)
            .field("cancelled", &self.signal.is_cancelled())
            .field("last_generation", &self.next_generation)
            .finish_non_exhaustive()
    }
}

impl<I: Send, O: Send> Drop for WorkerHandle<I, O> {
    fn drop(&mut self) {
        // Cancel-on-drop; the pump observes the signal before its next
        // item. A pending input drops with the shared state.
        self.signal.cancel();
    }
}

// ============================================================================
// Service events: typed, bounded, pull-only publication
// ============================================================================

/// Why a publish was refused.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PublishError {
    /// The [`ServiceEvents`] receiver was dropped — the owner is gone and
    /// the event has nowhere to go. This is the mechanism that makes a
    /// late service result after teardown inert: publishing into a dead
    /// owner is an `Err`, never a wake, a queue, or a revived ui_runtime.
    #[error("the event receiver was dropped; the owning side is gone")]
    OwnerGone,
}

struct EventQueue<E: Send> {
    events: CrossThreadMutex<VecDeque<E>>,
    capacity: usize,
    /// Cleared when the [`ServiceEvents`] receiver is dropped, **under the
    /// same mutex** that guards ring mutation. An in-flight `publish` may
    /// still hold an upgraded `Arc` after that; this flag is what makes the
    /// next ring mutation observe [`PublishError::OwnerGone`] instead of
    /// silently succeeding into a queue nobody will drain.
    receiver_alive: AtomicBool,
}

/// The publishing half of a [`service_events`] channel. `Send + Sync` and
/// cheap to clone — hand it to OS callbacks, service futures, or worker
/// threads.
pub struct ServicePublisher<E: Send> {
    name: &'static str,
    queue: Weak<EventQueue<E>>,
}

impl<E: Send> Clone for ServicePublisher<E> {
    fn clone(&self) -> Self {
        Self {
            name: self.name,
            queue: Weak::clone(&self.queue),
        }
    }
}

impl<E: Send> fmt::Debug for ServicePublisher<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServicePublisher")
            .field("name", &self.name)
            .field("owner_alive", &(self.queue.strong_count() > 0))
            .finish()
    }
}

impl<E: Send> ServicePublisher<E> {
    /// Publish one event. **Never waits on consumer progress**: when the
    /// ring is full the oldest unconsumed event is retired (these are
    /// optional, latest-relevant events by contract — anything that must
    /// be delivered reliably belongs on a dedicated completion path, not
    /// here). Bounded capacity is a lossy policy, not a lock-free or
    /// wait-free guarantee: the publisher still takes a short mutex, and
    /// a payload `Drop` that re-enters [`Self::publish`] is supported only
    /// because retired events are destroyed *after* that mutex is
    /// released.
    ///
    /// Nested publish from an evicted event's destructor observes the
    /// newly enqueued event already in the ring, and may itself retire
    /// that newer event if capacity is still exhausted.
    ///
    /// # Errors
    ///
    /// [`PublishError::OwnerGone`] when the receiver was already dropped at
    /// upgrade time, **or** when it dies before this call commits a ring
    /// mutation (an outer `publish` can keep the queue `Arc` alive across
    /// that window). The refused event is discarded outside the mutex.
    pub fn publish(&self, event: E) -> Result<(), PublishError> {
        let Some(queue) = self.queue.upgrade() else {
            return Err(PublishError::OwnerGone);
        };
        // Keep retired / refused payloads out of the critical section: their
        // Drop is arbitrary user code and may publish again through a cloned
        // handle. Destroying them while `events` is locked deadlocks on the
        // non-reentrant mutex.
        let outcome = {
            let mut events = queue.events.lock();
            if queue.receiver_alive.load(Ordering::Acquire) {
                let evicted = if events.len() == queue.capacity {
                    events.pop_front()
                } else {
                    None
                };
                events.push_back(event);
                Ok(evicted)
            } else {
                Err(event)
            }
        };
        match outcome {
            Err(refused) => {
                drop(refused);
                Err(PublishError::OwnerGone)
            }
            Ok(evicted) => {
                if evicted.is_some() {
                    tracing::trace!(
                        service = self.name,
                        "event ring full; dropped the oldest unconsumed event"
                    );
                }
                drop(evicted);
                Ok(())
            }
        }
    }
}

/// The receiving half of a [`service_events`] channel — owned by the
/// consumer, **pull-only**: events sit in the bounded ring until drained
/// at an anchor of the owner's choosing; nothing here can wake or mutate
/// UI state. Dropping this receiver clears the queue's receiver-alive
/// flag so in-flight publishers that already upgraded their `Weak` still
/// observe [`PublishError::OwnerGone`] before committing a ring mutation.
pub struct ServiceEvents<E: Send> {
    name: &'static str,
    queue: Arc<EventQueue<E>>,
}

impl<E: Send> Drop for ServiceEvents<E> {
    fn drop(&mut self) {
        // Must serialize with `publish`'s ring mutation: clear liveness only
        // while holding the same mutex. Otherwise a publisher can load
        // `true`, lose the race to this Drop's store, then still `push_back`
        // and return `Ok(())` into a queue nobody will drain.
        let _guard = self.queue.events.lock();
        self.queue.receiver_alive.store(false, Ordering::Release);
    }
}

impl<E: Send> fmt::Debug for ServiceEvents<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServiceEvents")
            .field("name", &self.name)
            .field("pending", &self.queue.events.lock().len())
            .finish()
    }
}

impl<E: Send> ServiceEvents<E> {
    /// The oldest pending event, if any. Never blocks.
    ///
    /// The returned value is detached from the ring before this method
    /// returns, so dropping it (including a `Drop` that re-enters
    /// [`ServicePublisher::publish`]) cannot contend with the queue mutex.
    pub fn try_next(&self) -> Option<E> {
        let mut events = self.queue.events.lock();
        let event = events.pop_front();
        drop(events);
        event
    }

    /// Every pending event, oldest first. Never blocks.
    ///
    /// Same destructor-scope guarantee as [`Self::try_next`]: the drained
    /// values leave the mutex before their `Drop` can run.
    pub fn drain(&self) -> Vec<E> {
        let mut events = self.queue.events.lock();
        let drained: Vec<E> = events.drain(..).collect();
        drop(events);
        drained
    }
}

/// A typed, bounded, latest-relevant event channel for a service to
/// publish through — geolocation fixes, connectivity changes, download
/// progress. `capacity` is clamped to at least 1.
///
/// This is deliberately **not** a completion path: it is lossy under
/// pressure (oldest events drop) and inert after the receiver dies
/// ([`PublishError::OwnerGone`]). Completion evidence travels on each
/// task's and service's own dedicated channel instead.
#[must_use]
pub fn service_events<E: Send>(
    name: &'static str,
    capacity: usize,
) -> (ServicePublisher<E>, ServiceEvents<E>) {
    let queue = Arc::new(EventQueue {
        events: CrossThreadMutex::new(VecDeque::new()),
        capacity: capacity.max(1),
        receiver_alive: AtomicBool::new(true),
    });
    (
        ServicePublisher {
            name,
            queue: Arc::downgrade(&queue),
        },
        ServiceEvents { name, queue },
    )
}

// ============================================================================
// Service: application-lifetime work owned by the runtime
// ============================================================================

/// Whether a service's lifetime is bound to the windows or to the
/// application.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceLifetime {
    /// Editor-like: the service does not hold the application open — when
    /// the last window closes under the default exit policy, the loop exits
    /// and staged teardown cancels and joins this service. ExplicitQuit keeps
    /// the loop and service alive until an explicit quit request.
    StopsWithLastWindow,
    /// Messenger-like: while this service is running, closing the last
    /// window does not exit the loop (`AppRuntime::should_exit` consults
    /// running keep-alive services). The application ends when the service
    /// completes or the embedder quits explicitly
    /// (`Platform::quit`), and the same staged teardown then applies.
    KeepsAppAlive,
}

/// The future a service runs — its whole lifetime, cancellation observance
/// included.
pub type ServiceFuture = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

/// What a service receives when started: its cancellation signal, the
/// capability to spawn tasks and workers, and the application's lifecycle.
///
/// The shutdown contract lives here: a service **must** observe
/// [`Self::cancellation`] and return within the registry's deadline —
/// cancel is the request, returning is the acknowledgment, and the flush
/// window in between is the service's chance to write final state. A
/// service that ignores cancellation is force-abandoned when the pools
/// close and is reported as having exceeded the deadline.
#[derive(Debug)]
pub struct ServiceContext {
    signal: CancellationSignal,
    spawner: TaskSpawner,
    lifecycle: LifecycleWatch,
}

impl ServiceContext {
    /// This service's cancellation signal (clone it into the future).
    #[must_use]
    pub fn cancellation(&self) -> &CancellationSignal {
        &self.signal
    }

    /// The capability to spawn tasks and workers — the sanctioned,
    /// non-ambient route by which application code reaches the background
    /// lanes.
    #[must_use]
    pub fn spawner(&self) -> &TaskSpawner {
        &self.spawner
    }

    /// The application's lifecycle, as the service reads it from its own
    /// thread (clone it into the future): a service that polls or keeps
    /// timers pauses them while the application is
    /// [`Paused`](flui_scheduler::AppLifecycleState::Paused) or
    /// [`Hidden`](flui_scheduler::AppLifecycleState::Hidden), as a phone
    /// expects of work its user no longer sees.
    #[must_use]
    pub fn lifecycle(&self) -> &LifecycleWatch {
        &self.lifecycle
    }
}

/// The application's lifecycle as a service reads it: the most active state
/// any of the application's UI runtimes is in, `Detached` while none is.
///
/// Latest-wins and pull-only, like the other service streams: a reader sees
/// the state now ([`current`](Self::current)) or waits for the next change
/// ([`changed`](Self::changed)), and a state that came and went between two
/// reads is not replayed. `Send` and cheap to clone; publishing never waits
/// for a reader.
#[derive(Clone, Debug)]
pub struct LifecycleWatch {
    state: tokio::sync::watch::Receiver<flui_scheduler::AppLifecycleState>,
}

impl LifecycleWatch {
    /// The application's lifecycle now.
    #[must_use]
    pub fn current(&self) -> flui_scheduler::AppLifecycleState {
        *self.state.borrow()
    }

    /// Wait for the lifecycle to change from the state this watch last
    /// returned, and return the new one; `None` once the application's loop
    /// has ended and no change can follow.
    pub async fn changed(&mut self) -> Option<flui_scheduler::AppLifecycleState> {
        self.state.changed().await.ok()?;
        Some(*self.state.borrow_and_update())
    }
}

/// The owner's side of [`LifecycleWatch`]: the state each live UI runtime's
/// scheduler last reported, folded into the most active one and published to
/// every watch.
///
/// Owner-thread state; the watches it publishes to are read from any thread.
#[derive(Debug)]
pub(crate) struct ServiceLifecycle {
    /// Where the lifecycle is published, until the loop ends: dropping it
    /// ends every watch's [`changed`](LifecycleWatch::changed).
    published:
        std::cell::RefCell<Option<tokio::sync::watch::Sender<flui_scheduler::AppLifecycleState>>>,
    runtimes: std::cell::RefCell<
        rustc_hash::FxHashMap<flui_foundation::UiRuntimeId, flui_scheduler::AppLifecycleState>,
    >,
    /// Each live runtime's subscription to its scheduler's lifecycle, held
    /// until the runtime retires ([`forget`](Self::forget)) or the loop ends.
    listening: std::cell::RefCell<
        rustc_hash::FxHashMap<flui_foundation::UiRuntimeId, flui_foundation::Subscription>,
    >,
}

impl ServiceLifecycle {
    fn new() -> Self {
        let (published, _) =
            tokio::sync::watch::channel(flui_scheduler::AppLifecycleState::Detached);
        Self {
            published: std::cell::RefCell::new(Some(published)),
            runtimes: std::cell::RefCell::default(),
            listening: std::cell::RefCell::default(),
        }
    }

    /// A watch of the published lifecycle; once the loop has ended, a watch
    /// that reads `Detached` and whose `changed` answers `None` at once.
    pub(crate) fn watch(&self) -> LifecycleWatch {
        let state = match self.published.borrow().as_ref() {
            Some(published) => published.subscribe(),
            None => tokio::sync::watch::channel(flui_scheduler::AppLifecycleState::Detached).1,
        };
        LifecycleWatch { state }
    }

    /// The loop ends: `Detached` is published last, and every watch's
    /// `changed` answers `None` from then on. Later notes publish nothing.
    pub(crate) fn close(&self) {
        let published = self.published.borrow_mut().take();
        self.runtimes.borrow_mut().clear();
        // Detached with no borrow held: a listener's captures retire here.
        let listening = std::mem::take(&mut *self.listening.borrow_mut());
        drop(listening);
        if let Some(published) = published {
            // Told with no borrow held: a reader's waker runs here.
            published.send_if_modified(|state| {
                std::mem::replace(state, flui_scheduler::AppLifecycleState::Detached)
                    != flui_scheduler::AppLifecycleState::Detached
            });
            drop(published);
        }
    }

    /// Whether the loop this lifecycle belonged to has ended.
    pub(crate) fn is_closed(&self) -> bool {
        self.published.borrow().is_none()
    }

    /// `runtime`'s scheduler is in `state` now.
    pub(crate) fn note(
        &self,
        runtime: flui_foundation::UiRuntimeId,
        state: flui_scheduler::AppLifecycleState,
    ) {
        self.runtimes.borrow_mut().insert(runtime, state);
        self.publish();
    }

    /// Hold `runtime`'s subscription to its scheduler's lifecycle until the
    /// runtime retires ([`forget`](Self::forget)) or the loop ends.
    pub(crate) fn hold(
        &self,
        runtime: flui_foundation::UiRuntimeId,
        subscription: flui_foundation::Subscription,
    ) {
        let replaced = self.listening.borrow_mut().insert(runtime, subscription);
        // Detached with no borrow held: a listener's captures retire here.
        drop(replaced);
    }

    /// `runtime` has retired.
    pub(crate) fn forget(&self, runtime: flui_foundation::UiRuntimeId) {
        self.runtimes.borrow_mut().remove(&runtime);
        let listening = self.listening.borrow_mut().remove(&runtime);
        drop(listening);
        self.publish();
    }

    /// Publish the most active state of the live runtimes, when it changed.
    /// The table's borrow ends before the watches are told.
    fn publish(&self) {
        let most_active = flui_scheduler::AppLifecycleState::most_active(
            self.runtimes.borrow().values().copied(),
        );
        let Some(published) = self.published.borrow().clone() else {
            return;
        };
        published
            .send_if_modified(|published| std::mem::replace(published, most_active) != most_active);
    }
}

/// The declaration of one application service: a name, a lifetime policy,
/// and a factory for its future.
///
/// Registered through `AppConfig::service` and started by the
/// bootstrap once the loop's execution services exist; owned thereafter by
/// the runtime's `ServiceRegistry`, which is the *named owner* every
/// unit of background work must have.
#[derive(Clone)]
pub struct ServiceDefinition {
    name: &'static str,
    lifetime: ServiceLifetime,
    run: Arc<dyn Fn(ServiceContext) -> ServiceFuture + Send + Sync>,
}

impl ServiceDefinition {
    /// Declare a service. `run` is called once, at start, with the
    /// service's [`ServiceContext`].
    pub fn new(
        name: &'static str,
        lifetime: ServiceLifetime,
        run: impl Fn(ServiceContext) -> ServiceFuture + Send + Sync + 'static,
    ) -> Self {
        Self {
            name,
            lifetime,
            run: Arc::new(run),
        }
    }

    /// The service's diagnostic name.
    #[must_use]
    pub fn name(&self) -> &'static str {
        self.name
    }

    /// The declared lifetime policy.
    #[must_use]
    pub fn lifetime(&self) -> ServiceLifetime {
        self.lifetime
    }
}

impl fmt::Debug for ServiceDefinition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServiceDefinition")
            .field("name", &self.name)
            .field("lifetime", &self.lifetime)
            .finish_non_exhaustive()
    }
}

/// Why a service could not be started.
#[non_exhaustive]
#[derive(Debug, thiserror::Error)]
pub enum ServiceStartError {
    /// The service's factory (the closure given to
    /// [`ServiceDefinition::new`]) panicked while constructing the
    /// service's future. Contained at the lifecycle boundary like every
    /// other panic here — the panic message reaches the log through the
    /// panic hook at the panic site; the service is not registered.
    #[error("the service's factory panicked while constructing its future")]
    FactoryPanicked,
    /// The execution lane refused the service's future.
    #[error(transparent)]
    Spawn(#[from] SpawnError),
}

/// How one service ended, as observed by the staged shutdown — the join
/// evidence the teardown log carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServiceShutdownOutcome {
    /// The service returned (either before shutdown or within the flush
    /// window after cancellation).
    Completed,
    /// The service's future panicked at some point before or during
    /// shutdown.
    Panicked,
    /// The service did not return within the shutdown deadline. It will be
    /// force-abandoned when the execution pools close right after.
    DeadlineExceeded,
    /// The executor discarded the service's future without it reporting —
    /// it never ran, or the pools closed under it. Seeing this in a
    /// correctly ordered teardown is a bug signal: services must be joined
    /// BEFORE the pools shut down.
    Abandoned,
}

/// One service's line in the [`ServiceShutdownReport`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct ServiceShutdownEntry {
    pub(crate) name: &'static str,
    pub(crate) outcome: ServiceShutdownOutcome,
}

/// The staged shutdown's evidence: one entry per registered service.
#[derive(Debug, Clone)]
pub(crate) struct ServiceShutdownReport {
    pub(crate) entries: Vec<ServiceShutdownEntry>,
    /// The application's tasks and workers still running at the deadline.
    pub(crate) unfinished_jobs: usize,
}

impl ServiceShutdownReport {
    /// Whether every service completed (or had already completed).
    #[cfg(test)]
    pub(crate) fn all_completed(&self) -> bool {
        self.entries
            .iter()
            .all(|entry| entry.outcome == ServiceShutdownOutcome::Completed)
    }
}

/// How one service reported its own exit through its dedicated completion
/// channel.
enum ServiceExit {
    Completed,
    Panicked,
}

struct ServiceSlot {
    name: &'static str,
    lifetime: ServiceLifetime,
    signal: CancellationSignal,
    completion: mpsc::Receiver<ServiceExit>,
    /// Cached exit, once observed — the completion channel is read at most
    /// once per exit.
    finished: Option<ServiceShutdownOutcome>,
}

impl ServiceSlot {
    /// The service's exit if it has already reported one; caches the
    /// answer. Never blocks.
    fn poll_finished(&mut self) -> Option<ServiceShutdownOutcome> {
        if self.finished.is_none() {
            self.finished = match self.completion.try_recv() {
                Ok(ServiceExit::Completed) => Some(ServiceShutdownOutcome::Completed),
                Ok(ServiceExit::Panicked) => Some(ServiceShutdownOutcome::Panicked),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => Some(ServiceShutdownOutcome::Abandoned),
            };
        }
        self.finished
    }
}

/// The runtime-owned registry of running services — the named owner of
/// every application-lifetime unit of work, and the seat of the staged
/// shutdown (stop admission → cancel all → deadline-bounded join →
/// evidence).
///
/// Held in the application scope (ADR-0393 §4), beside the rest of what the
/// loop builds from the application; the pools its services run on are the
/// loop's.
pub(crate) struct ServiceRegistry {
    accepting: bool,
    services: Vec<ServiceSlot>,
    /// Fired (from whatever worker thread the service ran on) when a
    /// `KeepsAppAlive` service reports its exit — the runner wires this to
    /// the platform's coalesced exit-policy re-evaluation request
    /// (`PlatformProxy::request_exit_policy_reevaluation`). Without it, a
    /// last-window close vetoed by a running keep-alive service would
    /// never be re-decided once that service completes: no window remains
    /// to produce the close event that consults the policy, so the veto
    /// would be permanent and the process would linger forever.
    ///
    /// A shared slot (not a value captured at `start`) so installation
    /// order cannot silently disarm the mechanism: a service started
    /// before the notifier is installed still fires it at completion.
    /// Read-and-clone at fire time, lock never held across the call.
    exit_notifier: ExitNotifierSlot,
    /// The application's lifecycle, which each service's context watches.
    lifecycle: std::cell::RefCell<std::rc::Rc<ServiceLifecycle>>,
    /// The node every task and worker of this application's services hangs
    /// under, made under the loop's root when the first service is
    /// prepared, closed and joined by [`Self::shutdown`].
    work: std::cell::RefCell<Option<ApplicationWork>>,
}

/// The shared exit-notifier slot — see [`ServiceRegistry::exit_notifier`].
type ExitNotifierSlot = Arc<CrossThreadMutex<Option<Arc<dyn Fn() + Send + Sync>>>>;

impl fmt::Debug for ServiceRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServiceRegistry")
            .field("accepting", &self.accepting)
            .field("services", &self.services.len())
            .field("exit_notifier", &self.exit_notifier.lock().is_some())
            .field("lifecycle", &self.lifecycle)
            .field("work", &self.work)
            .finish()
    }
}

impl Default for ServiceRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ServiceRegistry {
    #[cfg(test)]
    fn start(
        &mut self,
        definition: &ServiceDefinition,
        services: &Arc<ExecutionServices>,
    ) -> Result<(), ServiceStartError> {
        let admission = self.prepare(definition, services)?;
        let prepared = admission.construct(definition)?;
        match self.commit(prepared) {
            Ok(launch) => launch.spawn(),
            Err(prepared) => {
                prepared.refuse();
                Err(ServiceStartError::Spawn(SpawnError::ShuttingDown))
            }
        }
    }
    pub(crate) fn new() -> Self {
        Self {
            accepting: true,
            services: Vec::new(),
            exit_notifier: Arc::new(CrossThreadMutex::new(None)),
            lifecycle: std::cell::RefCell::new(std::rc::Rc::new(ServiceLifecycle::new())),
            work: std::cell::RefCell::new(None),
        }
    }

    /// The application's work node, made under `services`' root when there
    /// is none, or when the one there was closed (a later loop on this
    /// thread reopened the registry).
    fn work(&self, services: &ExecutionServices) -> WorkRef {
        let mut work = self.work.borrow_mut();
        match work.as_ref() {
            Some(open) if !open.is_closed() => open.work_ref(),
            _ => work
                .insert(ApplicationWork::child_of(services.cancellation_root()))
                .work_ref(),
        }
    }

    /// The application's lifecycle the services watch, for the runner to
    /// feed from each UI runtime it builds: the current loop's, a fresh one
    /// once the last loop's ended with its [`shutdown`](Self::shutdown).
    pub(crate) fn lifecycle(&self) -> std::rc::Rc<ServiceLifecycle> {
        let mut lifecycle = self.lifecycle.borrow_mut();
        if lifecycle.is_closed() {
            *lifecycle = std::rc::Rc::new(ServiceLifecycle::new());
        }
        std::rc::Rc::clone(&lifecycle)
    }

    /// Install the keep-alive completion notifier — see the
    /// `exit_notifier` field's doc. Installed once by the bootstrap,
    /// alongside the exit-policy hook itself; a later install replaces the
    /// earlier one (the platform request it wraps is idempotent and
    /// coalesced, so which instance fires is immaterial).
    #[cfg_attr(
        all(test, target_os = "android"),
        expect(
            dead_code,
            reason = "desktop exit-policy wiring tests are excluded on Android"
        )
    )]
    pub(crate) fn set_exit_notifier(&mut self, notifier: Arc<dyn Fn() + Send + Sync>) {
        let _prev = self.exit_notifier.lock().replace(notifier);
    }

    /// A clone of the installed notifier, for a caller that has its own
    /// reason to ask the platform to re-consult the exit policy.
    ///
    /// Cloned out rather than invoked here, because every caller must fire it
    /// with no lock and no `APP_RUNTIME` borrow held: the hook it triggers
    /// borrows `APP_RUNTIME` itself.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn exit_notifier(&self) -> Option<Arc<dyn Fn() + Send + Sync>> {
        self.exit_notifier.lock().clone()
    }

    /// Start `definition`'s future on the IO lane and take ownership of
    /// its lifetime. The service's completion travels on its own dedicated
    /// capacity-one channel — never a shared queue — so the staged
    /// shutdown's join cannot be starved by other traffic.
    pub(crate) fn prepare(
        &self,
        definition: &ServiceDefinition,
        services: &Arc<ExecutionServices>,
    ) -> Result<ServiceAdmission, ServiceStartError> {
        if !self.accepting {
            return Err(ServiceStartError::Spawn(SpawnError::ShuttingDown));
        }
        let signal = CancellationSignal::child_of(services.cancellation_root());
        let context = ServiceContext {
            signal,
            spawner: TaskSpawner::new(services, self.work(services)),
            lifecycle: self.lifecycle().watch(),
        };
        Ok(ServiceAdmission {
            name: definition.name,
            lifetime: definition.lifetime,
            context,
            services: Arc::clone(services),
            exit_notifier: matches!(definition.lifetime, ServiceLifetime::KeepsAppAlive)
                .then(|| Arc::clone(&self.exit_notifier)),
        })
    }

    pub(crate) fn commit(
        &mut self,
        prepared: PreparedService,
    ) -> Result<ServiceLaunch, PreparedService> {
        if !self.accepting || prepared.launch.services.cancellation_root().is_cancelled() {
            // A factory may have stopped or replaced its owner. Never retire its
            // opaque future while the composition root is borrowed.
            return Err(prepared);
        }
        self.services.push(prepared.slot);
        Ok(prepared.launch)
    }
}

/// Owned factory capabilities; construction runs after the app borrow ends.
pub(crate) struct ServiceAdmission {
    name: &'static str,
    lifetime: ServiceLifetime,
    context: ServiceContext,
    services: Arc<ExecutionServices>,
    exit_notifier: Option<ExitNotifierSlot>,
}

pub(crate) struct PreparedService {
    slot: ServiceSlot,
    launch: ServiceLaunch,
}

impl PreparedService {
    pub(crate) fn refuse(self) {
        flui_foundation::panic::drop_contained(self);
    }
}

/// Already registered work. Executor calls run outside the app borrow.
pub(crate) struct ServiceLaunch {
    name: &'static str,
    future: ServiceFuture,
    report: mpsc::SyncSender<ServiceExit>,
    services: Arc<ExecutionServices>,
    exit_notifier: Option<ExitNotifierSlot>,
}

impl ServiceAdmission {
    pub(crate) fn construct(
        self,
        definition: &ServiceDefinition,
    ) -> Result<PreparedService, ServiceStartError> {
        let Self {
            name,
            lifetime,
            context,
            services,
            exit_notifier,
        } = self;
        let signal = context.signal.clone();
        // The factory is application code and gets the same panic
        // containment as every body this module runs: a panic here must
        // become a typed start failure, never an unwind through the
        // bootstrap (or through whatever non-bootstrap caller starts a
        // service later).
        let future = match catch(|| (definition.run)(context)) {
            Ok(future) => future,
            Err(payload) => {
                drop(payload);
                contain_lifecycle_diagnostic(|| {
                    tracing::error!(
                        service = definition.name,
                        "service factory panicked while constructing its future; \
                         the service is not registered"
                    );
                });
                return Err(ServiceStartError::FactoryPanicked);
            }
        };
        let (report, completion) = mpsc::sync_channel(1);
        Ok(PreparedService {
            slot: ServiceSlot {
                name,
                lifetime,
                signal,
                completion,
                finished: None,
            },
            launch: ServiceLaunch {
                name,
                future,
                report,
                services,
                exit_notifier,
            },
        })
    }
}

impl ServiceLaunch {
    pub(crate) fn spawn(self) -> Result<(), ServiceStartError> {
        let Self {
            name,
            future,
            report,
            services,
            exit_notifier,
        } = self;
        // Deliberately NOT raced against the service's own token here: the
        // service observes cancellation itself and uses the window between
        // cancel and the registry's deadline to flush. The hard stop is the
        // pools' own shutdown afterwards.
        services.spawn_io(Box::pin(async move {
            let exit = if (CatchUnwind {
                inner: Some(future),
            })
            .await
            .is_ok()
            {
                ServiceExit::Completed
            } else {
                contain_lifecycle_diagnostic(|| {
                    tracing::error!(
                        service = name,
                        "service future panicked; reporting Panicked to the registry"
                    );
                });
                ServiceExit::Panicked
            };
            match report.try_send(exit) {
                Ok(()) | Err(TrySendError::Disconnected(_)) => {}
                Err(TrySendError::Full(_)) => {
                    // Capacity one, exactly one send per service: full means
                    // a double-send, which this wrapper cannot produce.
                    tracing::error!(
                        service = name,
                        "BUG: service completion channel full on its single send"
                    );
                }
            }
            // AFTER the completion send above: the owner-thread re-check
            // this wakes reads the registry through `keeps_app_alive`,
            // which must be able to observe this very exit. Clone out of
            // the shared slot, lock released before the call.
            if let Some(notifier) = exit_notifier {
                let notify = notifier.lock().clone();
                if let Some(notify) = notify {
                    notify();
                }
            }
        }))?;
        tracing::debug!(service = name, "application service started");
        Ok(())
    }
}

impl ServiceRegistry {
    /// Whether admission is open (no [`Self::shutdown`] since construction
    /// or the last [`Self::reopen`]). Checked before resolving execution
    /// services so a refused late start cannot resurrect a torn-down
    /// loop's pools as a side effect.
    pub(crate) fn is_accepting(&self) -> bool {
        self.accepting
    }

    /// Reopen admission after a prior loop's [`Self::shutdown`] closed it
    /// — called at UI runtime install, the same known point that re-resolves
    /// the execution services for a second loop on this thread. A no-op
    /// when admission is already open; never touches running services.
    pub(crate) fn reopen(&mut self) {
        self.accepting = true;
    }

    /// Whether any still-running service declared
    /// [`ServiceLifetime::KeepsAppAlive`] — the messenger-like veto
    /// `AppRuntime::should_exit` consults after the last window closes.
    pub(crate) fn keeps_app_alive(&mut self) -> bool {
        self.services.iter_mut().any(|slot| {
            matches!(slot.lifetime, ServiceLifetime::KeepsAppAlive)
                && slot.poll_finished().is_none()
        })
    }

    /// The staged shutdown: stop admission, cancel **every** service
    /// first (so all flush windows overlap instead of serializing), then
    /// join each against one shared deadline; then cancel every task and
    /// worker the application spawned and join the running ones against
    /// the same deadline. Every wait is bounded; work that ignores
    /// cancellation costs at most the remaining deadline and is reported,
    /// never waited on unboundedly.
    ///
    /// Runs BEFORE `ExecutionServices::shutdown` at loop-exit teardown —
    /// the pools' own cancellation hard-drops any future still running, so
    /// this cooperative pass must come first or no service ever gets its
    /// flush window.
    pub(crate) fn shutdown(&mut self, join_by: Instant) -> ServiceShutdownReport {
        self.accepting = false;
        // The loop is over: a service waiting on the lifecycle hears it end
        // before it is asked to stop, and a next loop starts a fresh one.
        let lifecycle = std::rc::Rc::clone(&self.lifecycle.borrow());
        lifecycle.close();
        for slot in &self.services {
            slot.signal.cancel();
        }
        let mut entries = Vec::with_capacity(self.services.len());
        for mut slot in self.services.drain(..) {
            let outcome = if let Some(outcome) = slot.poll_finished() {
                outcome
            } else {
                let remaining = join_by.saturating_duration_since(Instant::now());
                match slot.completion.recv_timeout(remaining) {
                    Ok(ServiceExit::Completed) => ServiceShutdownOutcome::Completed,
                    Ok(ServiceExit::Panicked) => ServiceShutdownOutcome::Panicked,
                    Err(RecvTimeoutError::Timeout) => ServiceShutdownOutcome::DeadlineExceeded,
                    Err(RecvTimeoutError::Disconnected) => ServiceShutdownOutcome::Abandoned,
                }
            };
            match outcome {
                ServiceShutdownOutcome::Completed => {
                    tracing::debug!(service = slot.name, "service completed during shutdown");
                }
                ServiceShutdownOutcome::Panicked => {
                    tracing::warn!(service = slot.name, "service had panicked before shutdown");
                }
                ServiceShutdownOutcome::DeadlineExceeded => {
                    tracing::warn!(
                        service = slot.name,
                        ?join_by,
                        "service ignored cancellation past the shutdown deadline; it will be \
                         force-abandoned when the execution pools close"
                    );
                }
                ServiceShutdownOutcome::Abandoned => {
                    tracing::warn!(
                        service = slot.name,
                        "service future was discarded without reporting (executor closed \
                         under it?)"
                    );
                }
            }
            entries.push(ServiceShutdownEntry {
                name: slot.name,
                outcome,
            });
        }
        // After the services' flush windows, in which a service may still
        // spawn: the application's tasks and workers end with it.
        let unfinished_jobs = self
            .work
            .get_mut()
            .take()
            .map_or(0, |work| work.close_and_join(join_by));
        ServiceShutdownReport {
            entries,
            unfinished_jobs,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use std::cell::RefCell;

    use super::*;
    use crate::hold::hold_for;
    use flui_foundation::testing::eventually;
    use flui_runtime::execution::{
        ComputeJob, DeterministicExecutors, HostComputePool, HostExecutors,
    };

    /// Compute jobs the fixture admits in flight.
    const COMPUTE_ADMISSION: usize = 8;
    /// IO futures the fixture admits in flight.
    const IO_ADMISSION: usize = 8;

    /// Deterministic fixture: services routed to an injected
    /// [`DeterministicExecutors`], so spawned work runs only when the test
    /// drives it.
    fn deterministic_services() -> (Arc<ExecutionServices>, DeterministicExecutors) {
        let deterministic = DeterministicExecutors::new();
        let services = Arc::new(ExecutionServices::with_limits(
            Some(deterministic.host_executors()),
            COMPUTE_ADMISSION,
            IO_ADMISSION,
        ));
        (services, deterministic)
    }

    /// A spawner under an application node of its own, which no test closes.
    fn spawner_for(services: &Arc<ExecutionServices>) -> TaskSpawner {
        TaskSpawner::new(
            services,
            ApplicationWork::child_of(services.cancellation_root()).work_ref(),
        )
    }

    thread_local! {
        static AFTER_IDLE_HANDOFF: RefCell<Option<Box<dyn FnMut()>>> = const { RefCell::new(None) };
    }

    /// Runs the calling thread's hook, if any, where a pump has released
    /// inbox ownership and is about to return.
    pub(super) fn after_idle_handoff() {
        AFTER_IDLE_HANDOFF.with(|hook| {
            if let Some(hook) = hook.borrow_mut().as_mut() {
                hook();
            }
        });
    }

    // ── Task: completion, join evidence, deadlines ──────────────────────────

    // ── Task: cancel-on-drop and explicit cancel ────────────────────────────

    // ── Task: panic containment and shutdown interaction ────────────────────

    /// A panicking task reports `Panicked` instead of unwinding into the
    /// executor: the deterministic drive survives, and the owner gets
    /// evidence rather than silence.
    fn task_panic_is_contained_and_reported() {
        let (services, deterministic) = deterministic_services();
        let spawner = spawner_for(&services);
        let handle = spawner
            .spawn_compute("panics", |_context| -> u32 {
                panic!("task panic (expected by this test)")
            })
            .expect("spawn must be admitted");
        deterministic.run_until_idle();
        assert_eq!(
            handle.join_within(Duration::from_secs(1)).ok(),
            Some(TaskOutcome::Panicked)
        );
    }

    // ── Worker: coalescing, generations, latest-wins delivery ───────────────

    /// A panicking worker job drops that submission but leaves the worker
    /// usable for the next one.
    fn worker_survives_a_panicking_job() {
        let (services, deterministic) = deterministic_services();
        let spawner = spawner_for(&services);
        let mut worker = spawner
            .spawn_worker("flaky", |input: u32, _context| {
                assert!(input != 13, "worker panic (expected by this test)");
                input
            })
            .expect("worker must be created");
        worker.submit(13).expect("submit");
        deterministic.run_until_idle();
        assert_eq!(
            worker.try_latest(),
            None,
            "the panicked submission has no result"
        );
        let generation = worker.submit(7).expect("the worker must remain usable");
        deterministic.run_until_idle();
        assert_eq!(worker.try_latest(), Some((generation, 7)));
    }

    struct RetiredOutput {
        value: u32,
        retire: Option<Box<dyn FnOnce() + Send>>,
    }

    impl Drop for RetiredOutput {
        fn drop(&mut self) {
            if let Some(retire) = self.retire.take() {
                retire();
            }
        }
    }

    fn worker_retirement_keeps_accepted_tail(reenter: bool, fail_diagnostics: bool) {
        let (services, deterministic) = deterministic_services();
        let spawner = spawner_for(&services);
        let owner = Arc::new(flui_foundation::sync::CrossThreadMutex::new(
            None::<WorkerHandle<u32, RetiredOutput>>,
        ));
        let callback_owner = Arc::downgrade(&owner);
        let retired = Arc::new(AtomicBool::new(false));
        let callback_retired = Arc::clone(&retired);
        let worker = spawner
            .spawn_worker("retirement", move |value, _context| {
                let retire = (value == 1).then(|| {
                    let owner = Weak::clone(&callback_owner);
                    let retired = Arc::clone(&callback_retired);
                    Box::new(move || -> () {
                        retired.store(true, Ordering::Release);
                        if reenter {
                            owner
                                .upgrade()
                                .expect("live owner")
                                .lock()
                                .as_mut()
                                .expect("live worker")
                                .submit(3)
                                .expect("tail admitted");
                        }
                        panic!("old result retirement");
                    }) as Box<dyn FnOnce() + Send>
                });
                RetiredOutput { value, retire }
            })
            .expect("worker");
        *owner.lock() = Some(worker);
        owner
            .lock()
            .as_mut()
            .expect("worker")
            .submit(1)
            .expect("first");
        deterministic.run_until_idle();
        owner
            .lock()
            .as_mut()
            .expect("worker")
            .submit(2)
            .expect("replacement");
        let reported = Arc::new(AtomicBool::new(false));
        let report_payload_retired = Arc::new(AtomicBool::new(false));
        if fail_diagnostics {
            tracing::subscriber::with_default(
                FailingDiagnostics {
                    reported: Arc::clone(&reported),
                    retired: Arc::clone(&report_payload_retired),
                },
                || deterministic.run_until_idle(),
            );
            assert!(
                reported.load(Ordering::Acquire),
                "retirement failure reported"
            );
            assert!(
                report_payload_retired.load(Ordering::Acquire),
                "competing reporting payload dropped"
            );
        } else {
            deterministic.run_until_idle();
        }
        assert!(retired.load(Ordering::Acquire));
        let result = owner
            .lock()
            .as_ref()
            .expect("worker")
            .try_latest()
            .expect("result");
        assert_eq!(result.1.value, if reenter { 3 } else { 2 });
        owner
            .lock()
            .as_mut()
            .expect("worker")
            .submit(4)
            .expect("following operation");
        deterministic.run_until_idle();
        assert_eq!(
            owner
                .lock()
                .as_ref()
                .expect("worker")
                .try_latest()
                .expect("following result")
                .1
                .value,
            4
        );
        drop(owner.lock().take());
    }

    fn worker_survives_result_retirement() {
        worker_retirement_keeps_accepted_tail(false, false);
    }

    fn worker_retirement_reentry_delivers_accepted_tail() {
        worker_retirement_keeps_accepted_tail(true, false);
    }

    fn worker_retirement_and_reporting_failure_keep_accepted_tail() {
        worker_retirement_keeps_accepted_tail(true, true);
    }

    fn outgoing_worker_input_failure_preserves_accepted_replacement() {
        let (services, deterministic) = deterministic_services();
        let spawner = spawner_for(&services);
        let mut worker = spawner
            .spawn_worker("input retirement", |input: RetiredOutput, _context| {
                input.value
            })
            .expect("worker");
        worker
            .submit(RetiredOutput {
                value: 1,
                retire: Some(Box::new(|| panic!("outgoing input retirement"))),
            })
            .expect("first input");
        let failure = flui_foundation::panic::catch(|| {
            worker
                .submit(RetiredOutput {
                    value: 2,
                    retire: None,
                })
                .expect("replacement");
        })
        .expect_err("outgoing retirement propagates");
        assert_eq!(failure.text(), Some("outgoing input retirement"));
        deterministic.run_until_idle();
        assert_eq!(worker.try_latest().map(|(_, value)| value), Some(2));
        let generation = worker
            .submit(RetiredOutput {
                value: 3,
                retire: None,
            })
            .expect("next submission");
        deterministic.run_until_idle();
        assert_eq!(worker.try_latest(), Some((generation, 3)));
    }

    struct RetirementProbe(Arc<AtomicBool>);

    impl Drop for RetirementProbe {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    struct FailingDiagnostics {
        reported: Arc<AtomicBool>,
        retired: Arc<AtomicBool>,
    }

    impl tracing::Subscriber for FailingDiagnostics {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            if *event.metadata().level() == tracing::Level::ERROR {
                self.reported.store(true, Ordering::Release);
                std::panic::panic_any(RetirementProbe(Arc::clone(&self.retired)));
            }
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    fn failed_future_drops_opaque_payload() {
        let payload_retired = Arc::new(AtomicBool::new(false));
        let future_retired = Arc::new(AtomicBool::new(false));
        let capture = RetirementProbe(Arc::clone(&future_retired));
        let payload = Arc::clone(&payload_retired);
        let future = Box::pin(std::future::poll_fn(move |_ctx| -> Poll<()> {
            let _capture = &capture;
            std::panic::panic_any(RetirementProbe(Arc::clone(&payload)));
        }));
        let mut future = CatchUnwind {
            inner: Some(future),
        };
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(matches!(
            Pin::new(&mut future).poll(&mut context),
            Poll::Ready(Err(()))
        ));
        drop(future);
        assert!(
            payload_retired.load(Ordering::Acquire),
            "opaque payload dropped"
        );
        assert!(
            future_retired.load(Ordering::Acquire),
            "a failed future's captures are destroyed with it"
        );

        let healthy_retired = Arc::new(AtomicBool::new(false));
        let capture = RetirementProbe(Arc::clone(&healthy_retired));
        let future = Box::pin(std::future::poll_fn(move |_ctx| {
            let _capture = &capture;
            Poll::Ready(7)
        }));
        let mut future = CatchUnwind {
            inner: Some(future),
        };
        assert!(matches!(
            Pin::new(&mut future).poll(&mut context),
            Poll::Ready(Ok(7))
        ));
        drop(future);
        assert!(
            healthy_retired.load(Ordering::Acquire),
            "healthy future retires normally"
        );
    }

    fn task_reports_opaque_panic_before_retirement() {
        let (services, deterministic) = deterministic_services();
        let spawner = spawner_for(&services);
        let retired = Arc::new(AtomicBool::new(false));
        let payload = Arc::clone(&retired);
        let task = spawner
            .spawn_compute::<(), _>("opaque", move |_context| {
                std::panic::panic_any(RetirementProbe(payload));
            })
            .expect("task");
        deterministic.run_until_idle();
        assert!(matches!(task.try_join(), Ok(TaskOutcome::Panicked)));
        assert!(retired.load(Ordering::Acquire), "opaque payload dropped");
        let next = spawner
            .spawn_compute("following", |_context| 7)
            .expect("following task");
        deterministic.run_until_idle();
        assert!(matches!(next.try_join(), Ok(TaskOutcome::Completed(7))));
    }

    fn refused_worker_input_retires_and_next_submission_runs() {
        let (services, deterministic) = deterministic_services();
        for _ in 0..COMPUTE_ADMISSION {
            services
                .spawn_compute(Box::new(|| {}))
                .expect("fill compute admission");
        }
        let spawner = spawner_for(&services);
        let mut worker = spawner
            .spawn_worker(
                "refusal",
                |(value, _probe): (u32, RetirementProbe), _context| value,
            )
            .expect("worker");
        let refused_retired = Arc::new(AtomicBool::new(false));
        assert!(matches!(
            worker.submit((1, RetirementProbe(Arc::clone(&refused_retired)))),
            Err(SpawnError::Saturated)
        ));
        assert!(
            refused_retired.load(Ordering::Acquire),
            "refused input destroyed before returning error"
        );
        deterministic.run_until_idle();
        assert_eq!(worker.try_latest(), None);
        let accepted_retired = Arc::new(AtomicBool::new(false));
        let generation = worker
            .submit((2, RetirementProbe(Arc::clone(&accepted_retired))))
            .expect("capacity restored");
        deterministic.run_until_idle();
        assert_eq!(worker.try_latest(), Some((generation, 2)));
        assert!(accepted_retired.load(Ordering::Acquire));
    }

    /// Queues jobs on a deterministic executor; once armed, runs the hook
    /// and refuses the next job.
    struct RefusingPool {
        queue: DeterministicExecutors,
        on_refuse: flui_foundation::sync::CrossThreadMutex<Option<Box<dyn FnOnce() + Send>>>,
    }

    impl HostComputePool for RefusingPool {
        fn spawn_job(&self, job: ComputeJob) -> Result<(), SpawnError> {
            let on_refuse = self.on_refuse.lock().take();
            match on_refuse {
                Some(on_refuse) => {
                    on_refuse();
                    Err(SpawnError::Saturated)
                }
                None => self.queue.spawn_job(job),
            }
        }

        fn room(&self) -> flui_runtime::execution::RoomFuture {
            flui_runtime::execution::RoomFuture::ready(Ok(()))
        }
    }

    fn idle_worker_handoff_cannot_execute_refused_input() {
        let deterministic = DeterministicExecutors::new();
        let pool = Arc::new(RefusingPool {
            queue: deterministic.clone(),
            on_refuse: flui_foundation::sync::CrossThreadMutex::new(None),
        });
        let services = Arc::new(ExecutionServices::with_limits(
            Some(HostExecutors::new(
                Arc::clone(&pool) as Arc<dyn HostComputePool>,
                Arc::new(deterministic.clone()),
            )),
            COMPUTE_ADMISSION,
            IO_ADMISSION,
        ));
        let spawner = spawner_for(&services);
        let executed = Arc::new(flui_foundation::sync::CrossThreadMutex::new(Vec::new()));
        let record = Arc::clone(&executed);
        let mut worker = spawner
            .spawn_worker("handoff", move |value: u32, _context| {
                record.lock().push(value);
                value
            })
            .expect("worker");
        let (idle, reached_idle) = mpsc::sync_channel(1);
        let (release, resume) = mpsc::sync_channel(1);
        worker.submit(1).expect("first input");
        let driver = deterministic.clone();
        let (finished, observed_finish) = mpsc::sync_channel(1);
        let driving = std::thread::spawn(move || {
            let mut first = true;
            AFTER_IDLE_HANDOFF.with(|hook| {
                *hook.borrow_mut() = Some(Box::new(move || {
                    if std::mem::take(&mut first) {
                        idle.send(()).expect("test driver waiting");
                        resume
                            .recv_timeout(Duration::from_secs(5))
                            .expect("handoff released");
                    }
                }));
            });
            driver.run_until_idle();
            finished.send(()).expect("finish observed");
        });
        reached_idle
            .recv_timeout(Duration::from_secs(5))
            .expect("real pump became idle");
        *pool.on_refuse.lock() = Some(Box::new(move || {
            // Let the former pump finish while the refused input is still in
            // the inbox. It has handed ownership back and must not reclaim it.
            release
                .send(())
                .expect("resume old pump before refusal cleanup");
            observed_finish
                .recv_timeout(Duration::from_secs(5))
                .expect("former pump completed");
        }));
        assert!(matches!(worker.submit(2), Err(SpawnError::Saturated)));
        driving.join().expect("driver finishes");
        assert_eq!(
            *executed.lock(),
            vec![1],
            "a refused input must never execute"
        );
        let generation = worker
            .submit(3)
            .expect("next submission after the pool accepts again");
        deterministic.run_until_idle();
        assert_eq!(*executed.lock(), vec![1, 3]);
        assert_eq!(worker.try_latest(), Some((generation, 3)));
    }

    // ── Service events: bounded, pull-only, inert after owner death ─────────

    fn service_events_ring_drops_oldest_and_never_blocks() {
        let (publisher, events) = service_events::<u32>("positions", 3);
        for value in 0..5 {
            publisher.publish(value).expect("receiver alive");
        }
        assert_eq!(
            events.drain(),
            vec![2, 3, 4],
            "the ring must keep the newest events and drop the oldest"
        );
        assert_eq!(events.try_next(), None);
    }

    /// R19: a worker outliving its execution services refuses a submission
    /// with `ShuttingDown`, and holds nothing that keeps them alive.
    fn worker_handle_refuses_after_the_services_drop() {
        let (services, _deterministic) = deterministic_services();
        let gone = Arc::downgrade(&services);
        let mut worker = spawner_for(&services)
            .spawn_worker("stale", |input: u32, _context| input)
            .expect("worker must be created");
        drop(services);
        assert_eq!(gone.strong_count(), 0, "the worker holds no services");
        assert_eq!(worker.submit(1), Err(SpawnError::ShuttingDown));
        assert_eq!(worker.try_latest(), None);
    }

    /// R19: a publisher outliving its receiver refuses with `OwnerGone`.
    fn service_publisher_refuses_after_the_receiver_drops() {
        let (publisher, events) = service_events::<u32>("positions", 3);
        drop(events);
        assert_eq!(publisher.publish(1), Err(PublishError::OwnerGone));
    }

    // ── Service registry: lifetime policy, staged shutdown, deadlines ───────

    fn until_cancelled_service(
        name: &'static str,
        lifetime: ServiceLifetime,
        flushed: Arc<AtomicBool>,
    ) -> ServiceDefinition {
        ServiceDefinition::new(name, lifetime, move |context| {
            let signal = context.cancellation().clone();
            let flushed = Arc::clone(&flushed);
            Box::pin(async move {
                signal.cancelled().await;
                // The flush window: state written AFTER cancellation was
                // observed but BEFORE the future returns.
                flushed.store(true, Ordering::Release);
            })
        })
    }

    /// The staged shutdown delivers cancellation and then joins: a service
    /// that waits for its signal gets its flush window and reports
    /// `Completed`. Fails if the cancel stage is skipped (the join would
    /// time out) or if the join is skipped (the flush would be unobserved).
    fn shutdown_cancels_then_joins_and_the_flush_window_is_real() {
        // Real pools: the service future must run CONCURRENTLY with the
        // registry's blocking join.
        let services = Arc::new(ExecutionServices::with_defaults());
        let mut registry = ServiceRegistry::new();
        let flushed = Arc::new(AtomicBool::new(false));
        registry
            .start(
                &until_cancelled_service(
                    "flushing",
                    ServiceLifetime::StopsWithLastWindow,
                    Arc::clone(&flushed),
                ),
                &services,
            )
            .expect("service must start");

        let report = registry.shutdown(Instant::now() + Duration::from_secs(10));
        assert!(report.all_completed(), "report: {report:?}");
        assert!(
            flushed.load(Ordering::Acquire),
            "the service must have used its flush window before shutdown returned"
        );
        services.shutdown(std::time::Instant::now() + Duration::from_secs(5));
    }

    /// A factory that panics while building its future is contained into a
    /// typed start failure: the service is not registered, so a later start
    /// of the same name runs, and the shutdown waits only for that one.
    ///
    /// If reverted: call the factory outside containment and its panic
    /// unwinds through whoever started the service.
    fn a_panicking_factory_is_a_typed_start_failure() {
        let services = Arc::new(ExecutionServices::with_defaults());
        let mut registry = ServiceRegistry::new();
        let failed = registry.start(
            &ServiceDefinition::new("flaky", ServiceLifetime::StopsWithLastWindow, |_| {
                panic!("the factory fails")
            }),
            &services,
        );
        assert!(
            matches!(failed, Err(ServiceStartError::FactoryPanicked)),
            "{failed:?}"
        );

        let flushed = Arc::new(AtomicBool::new(false));
        registry
            .start(
                &until_cancelled_service(
                    "flaky",
                    ServiceLifetime::StopsWithLastWindow,
                    Arc::clone(&flushed),
                ),
                &services,
            )
            .expect("the failed start registered nothing");
        let report = registry.shutdown(Instant::now() + Duration::from_secs(10));
        assert!(report.all_completed(), "report: {report:?}");
        assert!(
            flushed.load(Ordering::Acquire),
            "the shutdown joined the service that started"
        );
        services.shutdown(std::time::Instant::now() + Duration::from_secs(5));
    }

    /// Runs each job and future on a thread of its own, so a test's jobs
    /// all run at once whatever the machine's core count.
    struct ThreadPerJob;

    impl HostComputePool for ThreadPerJob {
        fn spawn_job(&self, job: ComputeJob) -> Result<(), SpawnError> {
            std::thread::spawn(job);
            Ok(())
        }

        fn room(&self) -> flui_runtime::execution::RoomFuture {
            flui_runtime::execution::RoomFuture::ready(Ok(()))
        }
    }

    impl flui_runtime::execution::HostIoPool for ThreadPerJob {
        fn spawn_future(
            &self,
            future: flui_runtime::execution::IoFuture,
        ) -> Result<(), SpawnError> {
            std::thread::spawn(move || pollster::block_on(future));
            Ok(())
        }

        fn room(&self) -> flui_runtime::execution::RoomFuture {
            flui_runtime::execution::RoomFuture::ready(Ok(()))
        }
    }

    /// Services whose jobs each run on a thread of their own.
    fn thread_per_job_services() -> Arc<ExecutionServices> {
        let pool = Arc::new(ThreadPerJob);
        Arc::new(ExecutionServices::with_limits(
            Some(HostExecutors::new(
                Arc::clone(&pool) as Arc<dyn HostComputePool>,
                pool,
            )),
            COMPUTE_ADMISSION,
            IO_ADMISSION,
        ))
    }

    /// A host whose pools refuse every job and future.
    struct Refusing;

    impl HostComputePool for Refusing {
        fn spawn_job(&self, _job: ComputeJob) -> Result<(), SpawnError> {
            Err(SpawnError::Unavailable)
        }

        fn room(&self) -> flui_runtime::execution::RoomFuture {
            flui_runtime::execution::RoomFuture::ready(Ok(()))
        }
    }

    impl flui_runtime::execution::HostIoPool for Refusing {
        fn spawn_future(
            &self,
            _future: flui_runtime::execution::IoFuture,
        ) -> Result<(), SpawnError> {
            Err(SpawnError::Unavailable)
        }

        fn room(&self) -> flui_runtime::execution::RoomFuture {
            flui_runtime::execution::RoomFuture::ready(Ok(()))
        }
    }

    /// A service whose future the IO lane refuses fails to start with the
    /// lane's own refusal, so the caller knows the service never ran.
    ///
    /// If reverted: drop the refusal and the start reports a service that
    /// will never run as started.
    fn a_refused_service_spawn_is_the_starts_error() {
        let pool = Arc::new(Refusing);
        let services = Arc::new(ExecutionServices::with_limits(
            Some(HostExecutors::new(
                Arc::clone(&pool) as Arc<dyn HostComputePool>,
                pool,
            )),
            COMPUTE_ADMISSION,
            IO_ADMISSION,
        ));
        let mut registry = ServiceRegistry::new();
        let started = registry.start(
            &until_cancelled_service(
                "refused",
                ServiceLifetime::StopsWithLastWindow,
                Arc::default(),
            ),
            &services,
        );
        assert!(
            matches!(
                started,
                Err(ServiceStartError::Spawn(SpawnError::Unavailable))
            ),
            "{started:?}"
        );
        drop(registry.shutdown(Instant::now() + Duration::from_secs(1)));
        services.shutdown(Instant::now() + Duration::from_secs(1));
    }

    /// How long a job of these tests takes to wind down once cancelled, so
    /// a shutdown that does not wait for it returns before it ends.
    const WIND_DOWN: Duration = Duration::from_millis(50);

    /// Sets its flag once dropped, after winding down for [`WIND_DOWN`].
    struct SetOnDrop(Arc<AtomicBool>);

    impl Drop for SetOnDrop {
        fn drop(&mut self) {
            hold_for(WIND_DOWN);
            self.0.store(true, Ordering::SeqCst);
        }
    }

    /// A worker whose handle dropped while its job ran: the pump holds the
    /// last of the worker's state, and drops it, the worker's closure and
    /// what it captured included, before it releases its hold, so the
    /// shutdown returns after they are gone.
    fn a_dropped_workers_state_goes_before_its_hold() {
        let services = thread_per_job_services();
        let mut registry = ServiceRegistry::new();
        let spawner = TaskSpawner::new(&services, registry.work(&services));
        let (started, starts) = mpsc::channel::<()>();
        let (release, released) = mpsc::channel::<()>();
        let dropped = Arc::new(AtomicBool::new(false));
        let captured = SetOnDrop(Arc::clone(&dropped));
        let mut worker = spawner
            .spawn_worker("held state", move |(): (), _: &TaskContext| {
                let _captured = &captured;
                let _ = started.send(());
                let _ = released.recv();
            })
            .expect("the worker spawns");
        worker.submit(()).expect("the worker takes its input");
        starts
            .recv_timeout(Duration::from_secs(10))
            .expect("the worker's job started");
        drop(worker);
        release.send(()).expect("the job waits for its release");

        let report = registry.shutdown(Instant::now() + Duration::from_secs(10));
        assert_eq!(report.unfinished_jobs, 0);
        assert!(
            dropped.load(Ordering::SeqCst),
            "the worker's closure dropped before the pump released its hold"
        );
        services.shutdown(std::time::Instant::now() + Duration::from_secs(5));
    }

    /// The registry's shutdown ends the application's work: a compute task,
    /// an IO task and a worker, each alone, are cancelled whoever holds
    /// their handles and have wound down when the shutdown returns; the
    /// spawner refuses from then on.
    fn shutdown_ends_the_applications_tasks_and_workers() {
        fn until_cancelled(task: &TaskContext, ended: &AtomicBool) {
            eventually("the job is cancelled", Duration::from_secs(20), || {
                task.is_cancelled().then_some(())
            });
            hold_for(WIND_DOWN);
            ended.store(true, Ordering::SeqCst);
        }
        type Spawn = fn(&TaskSpawner, mpsc::Sender<()>, Arc<AtomicBool>) -> Box<dyn std::any::Any>;
        let cases: [(&str, Spawn); 3] = [
            ("a compute task", |spawner, started, ended| {
                Box::new(
                    spawner
                        .spawn_compute("compute", move |task| {
                            let _ = started.send(());
                            until_cancelled(task, &ended);
                        })
                        .expect("the compute lane admits the task"),
                )
            }),
            ("an IO task", |spawner, started, ended| {
                let dropped = SetOnDrop(ended);
                Box::new(
                    spawner
                        .spawn_io("pending", move |_| async move {
                            let _dropped = dropped;
                            let _ = started.send(());
                            std::future::pending::<()>().await;
                        })
                        .expect("the IO lane admits the task"),
                )
            }),
            ("a worker", |spawner, started, ended| {
                let mut worker = spawner
                    .spawn_worker("worker", move |(): (), task: &TaskContext| {
                        let _ = started.send(());
                        until_cancelled(task, &ended);
                    })
                    .expect("the worker spawns");
                worker.submit(()).expect("the worker takes its input");
                Box::new(worker)
            }),
        ];
        for (job, spawn) in cases {
            let services = thread_per_job_services();
            let mut registry = ServiceRegistry::new();
            let spawner = TaskSpawner::new(&services, registry.work(&services));
            let (started, starts) = mpsc::channel::<()>();
            let ended = Arc::new(AtomicBool::new(false));
            let handle = spawn(&spawner, started, Arc::clone(&ended));
            starts
                .recv_timeout(Duration::from_secs(10))
                .expect("the job started");

            let report = registry.shutdown(Instant::now() + Duration::from_secs(10));
            assert_eq!(report.unfinished_jobs, 0, "{job} wound down");
            assert!(
                ended.load(Ordering::SeqCst),
                "{job} ended before the shutdown returned"
            );
            assert!(
                matches!(
                    spawner.spawn_compute("late", |_| ()),
                    Err(SpawnError::ShuttingDown)
                ),
                "the spawner refuses once its application's work closed"
            );
            drop(handle);
            services.shutdown(std::time::Instant::now() + Duration::from_secs(5));
        }
    }

    /// A job that does not check its cancellation is reported still running
    /// at the deadline, and the shutdown returns there.
    fn a_job_that_ignores_cancellation_is_reported_at_the_deadline() {
        let services = thread_per_job_services();
        let mut registry = ServiceRegistry::new();
        let spawner = TaskSpawner::new(&services, registry.work(&services));
        let (started, starts) = mpsc::channel::<()>();
        let (release, released) = mpsc::channel::<()>();
        let stubborn = spawner
            .spawn_compute("ignores cancellation", move |_| {
                let _ = started.send(());
                let _ = released.recv();
            })
            .expect("the compute lane admits the job");
        starts
            .recv_timeout(Duration::from_secs(10))
            .expect("the job started");

        let report = registry.shutdown(Instant::now() + WIND_DOWN);
        assert_eq!(report.unfinished_jobs, 1, "the job runs past the deadline");
        release.send(()).expect("the job waits for its release");
        drop(stubborn);
        services.shutdown(std::time::Instant::now() + Duration::from_secs(5));
    }

    /// A job the pool still holds queued when the application's work closes
    /// is not waited for and never starts: the owner thread that joins may
    /// be the one that drains the queue.
    fn a_queued_job_is_not_waited_for_and_never_starts() {
        let (services, deterministic) = deterministic_services();
        let mut registry = ServiceRegistry::new();
        let spawner = TaskSpawner::new(&services, registry.work(&services));
        let ran = Arc::new(AtomicBool::new(false));
        let task = {
            let ran = Arc::clone(&ran);
            spawner.spawn_compute("queued", move |_| ran.store(true, Ordering::SeqCst))
        }
        .expect("the deterministic lane queues the job");

        let asked = Instant::now();
        let report = registry.shutdown(asked + Duration::from_secs(10));
        assert_eq!(report.unfinished_jobs, 0, "a queued job is not running");
        assert!(
            asked.elapsed() < Duration::from_secs(5),
            "the shutdown did not wait for the queue"
        );
        deterministic.run_until_idle();
        assert!(
            !ran.load(Ordering::SeqCst),
            "the queued job never ran its body"
        );
        assert_eq!(task.try_join().ok(), Some(TaskOutcome::Cancelled));
    }

    #[test]
    fn service_lifecycle_matrix() {
        crate::table_test::run_table(
            "service_lifecycle_matrix",
            &[
                (
                    "task_panic_is_contained_and_reported",
                    task_panic_is_contained_and_reported as fn(),
                ),
                (
                    "worker_survives_a_panicking_job",
                    worker_survives_a_panicking_job as fn(),
                ),
                (
                    "worker_survives_result_retirement",
                    worker_survives_result_retirement as fn(),
                ),
                (
                    "worker_retirement_reentry_delivers_accepted_tail",
                    worker_retirement_reentry_delivers_accepted_tail as fn(),
                ),
                (
                    "worker_retirement_and_reporting_failure_keep_accepted_tail",
                    worker_retirement_and_reporting_failure_keep_accepted_tail as fn(),
                ),
                (
                    "outgoing_worker_input_failure_preserves_accepted_replacement",
                    outgoing_worker_input_failure_preserves_accepted_replacement as fn(),
                ),
                (
                    "failed_future_drops_opaque_payload",
                    failed_future_drops_opaque_payload as fn(),
                ),
                (
                    "task_reports_opaque_panic_before_retirement",
                    task_reports_opaque_panic_before_retirement as fn(),
                ),
                (
                    "refused_worker_input_retires_and_next_submission_runs",
                    refused_worker_input_retires_and_next_submission_runs as fn(),
                ),
                (
                    "idle_worker_handoff_cannot_execute_refused_input",
                    idle_worker_handoff_cannot_execute_refused_input as fn(),
                ),
                (
                    "service_events_ring_drops_oldest_and_never_blocks",
                    service_events_ring_drops_oldest_and_never_blocks as fn(),
                ),
                (
                    "stale_handles_refuse_after_the_runtime_drops::worker_handle",
                    worker_handle_refuses_after_the_services_drop as fn(),
                ),
                (
                    "stale_handles_refuse_after_the_runtime_drops::service_publisher",
                    service_publisher_refuses_after_the_receiver_drops as fn(),
                ),
                (
                    "shutdown_cancels_then_joins_and_the_flush_window_is_real",
                    shutdown_cancels_then_joins_and_the_flush_window_is_real as fn(),
                ),
                (
                    "a_panicking_factory_is_a_typed_start_failure",
                    a_panicking_factory_is_a_typed_start_failure as fn(),
                ),
                (
                    "a_refused_service_spawn_is_the_starts_error",
                    a_refused_service_spawn_is_the_starts_error as fn(),
                ),
                (
                    "shutdown_ends_the_applications_tasks_and_workers",
                    shutdown_ends_the_applications_tasks_and_workers as fn(),
                ),
                (
                    "a_queued_job_is_not_waited_for_and_never_starts",
                    a_queued_job_is_not_waited_for_and_never_starts as fn(),
                ),
                (
                    "a_job_that_ignores_cancellation_is_reported_at_the_deadline",
                    a_job_that_ignores_cancellation_is_reported_at_the_deadline as fn(),
                ),
                (
                    "a_dropped_workers_state_goes_before_its_hold",
                    a_dropped_workers_state_goes_before_its_hold as fn(),
                ),
            ],
        );
    }
}
