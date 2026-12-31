//! Shared cross-thread state between the owner's [`RasterSender`](super::RasterSender)
//! and the [`RasterExecutor`](super::RasterExecutor): lifecycle queue, coalesced trim,
//! executor/device health, and the raster thread's doorbell.

use std::sync::Arc;

use crossbeam_channel::{Sender, TrySendError};
use flui_foundation::panic::FirstPanic;
use flui_foundation::{
    SurfaceGeneration,
    geometry::DeviceRect,
    memory::MemoryPressureLevel,
    sync::{
        CrossThreadCondvar, CrossThreadMutex, CrossThreadMutexGuard,
        atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
        crossing, spin,
    },
};

#[cfg(windows)]
use flui_foundation::sync::is_explored;

#[cfg(not(target_arch = "wasm32"))]
use super::inbox::THREADED_DEPTH;
use super::{
    SlotId,
    command::{
        ExecutorFailure, ExecutorHealth, RasterCommand, RasterSendError, SlotConfig, SlotTarget,
    },
    inbox::{INLINE_DEPTH, SlotInbox},
    snapshot::SnapshotTicket,
};
use crate::{
    PendingSurface,
    device::{DeviceReport, DeviceSnapshot},
    error::Error,
};

/// A lifecycle command as it travels the queue: the owner's command plus the
/// inbox it shares with the executor.
pub(crate) enum Lifecycle {
    Attach {
        slot: SlotId,
        target: SlotTarget,
        config: SlotConfig,
        /// The generation the attach configured, minted at send.
        generation: SurfaceGeneration,
        inbox: Arc<SlotInbox>,
    },
    Release {
        slot: SlotId,
    },
    Restore {
        slot: SlotId,
        surface: PendingSurface,
        /// The generation the restore minted at send: frames stamped before
        /// it are refused.
        generation: SurfaceGeneration,
    },
    Detach {
        slot: SlotId,
        inbox: Arc<SlotInbox>,
    },
    RetryDevice(crate::device::GpuDevice),
    RegisterFragmentProgram(crate::ProgramDraws),
    UnregisterFragmentProgram(flui_painting::paint::FragmentProgram),
    Snapshot {
        slot: SlotId,
        ticket: SnapshotTicket,
        region: Option<DeviceRect>,
    },
}

impl Lifecycle {
    fn into_command(self) -> RasterCommand {
        match self {
            Self::Attach {
                slot,
                target,
                config,
                inbox,
                ..
            } => RasterCommand::Attach {
                slot,
                address: inbox.address,
                target,
                config,
            },
            Self::Release { slot } => RasterCommand::Release { slot },
            Self::Restore { slot, surface, .. } => RasterCommand::Restore { slot, surface },
            Self::Detach { slot, .. } => RasterCommand::Detach { slot },
            Self::RetryDevice(device) => RasterCommand::RetryDevice { device },
            Self::RegisterFragmentProgram(draws) => {
                RasterCommand::RegisterFragmentProgram { draws }
            }
            Self::UnregisterFragmentProgram(program) => {
                RasterCommand::UnregisterFragmentProgram { program }
            }
            Self::Snapshot {
                slot,
                ticket,
                region,
            } => RasterCommand::Snapshot {
                slot,
                ticket,
                region,
            },
        }
    }
}

/// The context's device as the executor last published it.
#[derive(Default)]
pub(crate) struct DeviceRecord {
    /// What the owner reads in one [`RasterSender::device`] call. The
    /// executor writes its health, its retry instant and a served retry's
    /// count in one critical section, so no read sees a served retry with the
    /// health before its adoption. The painter epoch moves before the
    /// settlement of the frame that let the painter go is written.
    ///
    /// [`RasterSender::device`]: super::RasterSender::device
    pub(crate) snapshot: DeviceSnapshot,
    /// Why the last rebuild failed, until the owner takes it.
    pub(crate) failure: Option<Error>,
    /// The device the backend draws on, as the executor last read it: read
    /// again each time the health it publishes moves, so a rebuilt or adopted
    /// device replaces it and a lost one clears it.
    pub(crate) report: Option<DeviceReport>,
}

/// Pending memory-budget update coalesced across the owner/executor crossing.
#[derive(Clone, Copy)]
pub(crate) enum PendingMemoryBudget {
    Unchanged,
    Set(Option<u64>),
}

/// What the owner and the executor share: the lifecycle queue, the coalesced
/// trim, the executor's health and the device's. The queue is a bounded
/// channel and the executor's state atomics; the device's record has a lock,
/// held only to swap values, since its failure is an error value.
pub(crate) struct SharedState {
    lifecycle: Sender<Lifecycle>,
    health: AtomicU8,
    /// Lifecycle sends under way: each saw the executor running, and its
    /// message is queued once it leaves.
    sending: AtomicUsize,
    /// The latest explicit memory budget sent since the last turn, if any.
    memory_budget: CrossThreadMutex<PendingMemoryBudget>,
    /// The strongest trim asked for since the last turn: 0 for none.
    trim: AtomicU8,
    /// Whether an asynchronous GPU error scope reported a late fault since the
    /// executor last drained its slots' scope events (ADR-0460 §1).
    late_answers: AtomicBool,
    device: CrossThreadMutex<DeviceRecord>,
    /// How many settlements a slot holds undrained (ADR-0305 §5).
    depth: usize,
    /// What wakes a raster thread: rung by every accepted send and every
    /// drain that frees a ring's place. `None` inline, where the owner turns.
    doorbell: Option<Doorbell>,
    /// Why the raster thread stopped serving or a turn of it failed, until
    /// the owner takes it.
    failure: CrossThreadMutex<Option<ExecutorFailure>>,
    /// Why the executor died, once it did: kept for every later wait.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            dead_code,
            reason = "the web has no raster thread: its executor turns inline (ADR-0305 §10)"
        )
    )]
    death: std::sync::OnceLock<ExecutorFailure>,
    /// The owner took the death's cause.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            dead_code,
            reason = "the web has no raster thread: its executor turns inline (ADR-0305 §10)"
        )
    )]
    death_reported: AtomicBool,
}

const RUNNING: u8 = 0;
const SHUT_DOWN: u8 = 1;
#[cfg_attr(
    target_arch = "wasm32",
    expect(
        dead_code,
        reason = "the web has no raster thread: its executor turns inline (ADR-0305 §10)"
    )
)]
const DIED: u8 = 2;

impl SharedState {
    /// The state of an inline executor, which its owner turns.
    pub(crate) fn new(lifecycle: Sender<Lifecycle>) -> Self {
        Self::with_placement(lifecycle, INLINE_DEPTH, None)
    }

    /// The state of an executor on a raster thread, which a send wakes. The
    /// owner waits for the thread through `owner_wait` where its platform has
    /// one (ADR-0305 §9), and on a condition variable otherwise.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn threaded(
        lifecycle: Sender<Lifecycle>,
        owner_wait: Option<Arc<dyn flui_platform::OwnerWait>>,
    ) -> Self {
        Self::with_placement(
            lifecycle,
            THREADED_DEPTH,
            Some(Doorbell {
                owner_wait,
                ..Doorbell::default()
            }),
        )
    }

    /// Whether the executor runs on a thread of its own.
    pub(super) const fn is_threaded(&self) -> bool {
        self.doorbell.is_some()
    }

    fn with_placement(
        lifecycle: Sender<Lifecycle>,
        depth: usize,
        doorbell: Option<Doorbell>,
    ) -> Self {
        Self {
            lifecycle,
            health: AtomicU8::new(RUNNING),
            sending: AtomicUsize::new(0),
            memory_budget: CrossThreadMutex::new(PendingMemoryBudget::Unchanged),
            trim: AtomicU8::new(0),
            late_answers: AtomicBool::new(false),
            device: CrossThreadMutex::new(DeviceRecord::default()),
            depth,
            doorbell,
            failure: CrossThreadMutex::new(None),
            death: std::sync::OnceLock::new(),
            death_reported: AtomicBool::new(false),
        }
    }

    /// The device's record, locked to swap a value.
    pub(crate) fn device(&self) -> CrossThreadMutexGuard<'_, DeviceRecord> {
        self.device.lock()
    }

    /// The executor let its painter go with a frame that failed, or with its device: counted for
    /// every window's owner ([`DeviceSnapshot::painter_epoch`]). A panic a frame was shown without
    /// is not counted (ADR-0540 §5).
    pub(crate) fn note_painter_reset(&self) {
        let mut record = self.device.lock();
        record.snapshot.painter_epoch = record.snapshot.painter_epoch.next();
    }

    pub(crate) fn health(&self) -> ExecutorHealth {
        match self.health.load(Ordering::Acquire) {
            RUNNING => ExecutorHealth::Running,
            SHUT_DOWN => ExecutorHealth::ShutDown,
            _ => ExecutorHealth::Died,
        }
    }

    /// Between two calls of a turn: shows that the thread is alive ([`pulse`]),
    /// and answers whether it goes on. An executor that died during the call
    /// before leaves the rest to its stop (ADR-0305 §9).
    ///
    /// [`pulse`]: crate::pulse
    pub(crate) fn work_goes_on(&self) -> bool {
        crate::pulse::beat();
        self.health() != ExecutorHealth::Died
    }

    /// The next backend call of a turn: contained in `caught`, and not made where the executor
    /// died during a call before it (ADR-0305 §9), or while its caller got here. `None` for a call
    /// that was not made, and for one that panicked, whose panic `caught` then holds.
    pub(crate) fn ask_backend<T>(
        &self,
        caught: &mut FirstPanic,
        call: impl FnOnce() -> T,
    ) -> Option<T> {
        if self.work_goes_on() {
            caught.contain(call)
        } else {
            None
        }
    }

    pub(crate) fn depth(&self) -> usize {
        self.depth
    }

    /// Wake the raster thread, if there is one.
    pub(crate) fn ring(&self) {
        if let Some(doorbell) = &self.doorbell {
            doorbell.ring();
        }
    }

    /// Wait until a send rings or `timeout` passes; `None` waits for a ring.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn wait_for_ring(&self, timeout: Option<std::time::Duration>) {
        if let Some(doorbell) = &self.doorbell {
            doorbell.wait(timeout);
        }
    }

    /// A raster thread made a step: it answered the lifecycle commands of a turn,
    /// finished the turn, or stopped. An owner waiting on a slot's record or on the
    /// stop looks again. Answers whether a panic of the platform's wait was newly
    /// held for the owner, which the thread then wakes the owner for.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use = "a panic it held is owed a wake of the owner"]
    pub(crate) fn note_step(&self) -> bool {
        let Some(doorbell) = &self.doorbell else {
            return false;
        };
        *doorbell.steps.lock() += 1;
        doorbell.stepped.notify_all();
        if let Some(wait) = &doorbell.owner_wait {
            let mut caught = FirstPanic::new();
            caught.contain(|| wait.notify());
            if let Some(caught) = caught.into_caught() {
                return self.hold_failure(ExecutorFailure::of_panic(caught));
            }
        }
        false
    }

    /// The raster thread ends: an owner waiting for its stop looks again. Answers
    /// as [`note_step`](Self::note_step).
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use = "a panic it held is owed a wake of the owner"]
    pub(crate) fn note_end(&self) -> bool {
        if let Some(doorbell) = &self.doorbell {
            doorbell.ended.store(true, Ordering::Release);
        }
        self.note_step()
    }

    /// Whether the raster thread ended.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn has_ended(&self) -> bool {
        self.doorbell
            .as_ref()
            .is_some_and(|doorbell| doorbell.ended.load(Ordering::Acquire))
    }

    /// The pulse of the raster thread, if there is one.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn pulse(&self) -> Option<&Arc<crate::pulse::Pulse>> {
        self.doorbell.as_ref().map(|doorbell| &doorbell.pulse)
    }

    /// How long the raster thread has got nothing done, for an owner that has
    /// waited for it since `asked`.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn still_since(&self, asked: web_time::Instant) -> std::time::Duration {
        self.pulse()
            .map_or_else(|| asked.elapsed(), |pulse| pulse.still_since(asked))
    }

    /// How many times the raster thread had its owner look again.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn steps(&self) -> u64 {
        self.doorbell
            .as_ref()
            .map_or(0, |doorbell| *doorbell.steps.lock())
    }

    /// Wait for a step after the `seen`th, at most `timeout`, or less: through the
    /// platform's wait, which serves what the owner thread owes meanwhile and may
    /// return early, where it has one.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn wait_for_step(&self, seen: u64, timeout: std::time::Duration) {
        let Some(doorbell) = &self.doorbell else {
            return;
        };
        if let Some(wait) = &doorbell.owner_wait {
            if *doorbell.steps.lock() == seen {
                wait.wait(timeout);
            }
            return;
        }
        let mut steps = doorbell.steps.lock();
        if *steps == seen {
            let _end = doorbell.stepped.wait_for(&mut steps, timeout);
        }
    }

    /// Keep `failure` for the owner unless an earlier one waits there; the
    /// later one is dropped outside the lock. Answers whether `failure` is
    /// the one kept.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            dead_code,
            reason = "the web has no raster thread: its executor turns inline (ADR-0305 §10)"
        )
    )]
    pub(crate) fn hold_failure(&self, failure: ExecutorFailure) -> bool {
        let refused = {
            let mut held = self.failure.lock();
            if held.is_some() {
                Some(failure)
            } else {
                *held = Some(failure);
                None
            }
        };
        let kept = refused.is_none();
        drop(refused);
        kept
    }

    /// The held failure, then the death's cause once: a turn's panic held
    /// before the death does not hide it.
    pub(crate) fn take_failure(&self) -> Option<ExecutorFailure> {
        let held = self.failure.lock().take();
        #[cfg(not(target_arch = "wasm32"))]
        if held.is_none() {
            return self.take_death();
        }
        held
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn take_death(&self) -> Option<ExecutorFailure> {
        if self.death_reported.swap(true, Ordering::AcqRel) {
            return None;
        }
        let death = self.death.get().cloned();
        if death.is_none() {
            self.death_reported.store(false, Ordering::Release);
        }
        death
    }

    /// The raster thread is wedged past its deadline, or ended without an
    /// executor: every send answers `Gone` from now on, whatever the thread
    /// does next (ADR-0305 §9). The first cause is kept.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn die(&self, failure: ExecutorFailure) {
        let first = self.death.set(failure).is_ok();
        self.health.store(DIED, Ordering::SeqCst);
        let _held = self.note_step();
        if first && let Some(cause) = self.death.get() {
            let mut logged = FirstPanic::new();
            logged.contain(|| {
                tracing::error!(%cause, "the raster executor died; rendering stopped for every window");
            });
            if let Some(caught) = logged.into_caught() {
                let _kept = self.hold_failure(ExecutorFailure::of_panic(caught));
            }
        }
    }

    /// Why the executor died; `None` while it has not.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn death(&self) -> Option<ExecutorFailure> {
        self.death.get().cloned()
    }

    /// Stop taking lifecycle commands. Returns once every send that saw the
    /// executor running has queued its message, so the queue the stop then
    /// drains holds every command a send accepted, and every later send
    /// answers `Gone` (ADR-0305 §9).
    pub(crate) fn shutdown(&self) {
        let _was_running =
            self.health
                .compare_exchange(RUNNING, SHUT_DOWN, Ordering::SeqCst, Ordering::SeqCst);
        while self.sending.load(Ordering::SeqCst) != 0 {
            spin();
        }
        self.ring();
    }

    /// Queue `message` while the executor runs, or hand its command back:
    /// `Full` while the queue is full, `Gone` once the executor stopped.
    pub(crate) fn send_lifecycle(&self, message: Lifecycle) -> Result<(), RasterSendError> {
        self.sending.fetch_add(1, Ordering::SeqCst);
        let sent = if self.health.load(Ordering::SeqCst) == RUNNING {
            crossing();
            self.lifecycle.try_send(message)
        } else {
            Err(TrySendError::Disconnected(message))
        };
        self.sending.fetch_sub(1, Ordering::SeqCst);
        sent.map_err(|refused| {
            let full = matches!(refused, TrySendError::Full(_));
            let command = refused.into_inner().into_command();
            if full {
                RasterSendError::full(command)
            } else {
                RasterSendError::gone(command)
            }
        })
    }

    pub(crate) fn ask_memory_budget(&self, budget: Option<u64>) {
        *self.memory_budget.lock() = PendingMemoryBudget::Set(budget);
    }

    pub(crate) fn take_memory_budget(&self) -> PendingMemoryBudget {
        std::mem::replace(
            &mut *self.memory_budget.lock(),
            PendingMemoryBudget::Unchanged,
        )
    }

    pub(crate) fn ask_trim(&self, level: MemoryPressureLevel) {
        let rank = match level {
            MemoryPressureLevel::Moderate => 1,
            MemoryPressureLevel::Critical | _ => 2,
        };
        self.trim.fetch_max(rank, Ordering::AcqRel);
    }

    pub(crate) fn take_trim(&self) -> Option<MemoryPressureLevel> {
        match self.trim.swap(0, Ordering::AcqRel) {
            0 => None,
            1 => Some(MemoryPressureLevel::Moderate),
            _ => Some(MemoryPressureLevel::Critical),
        }
    }

    pub(crate) fn note_late_answer(&self) {
        self.late_answers.store(true, Ordering::Release);
    }

    pub(crate) fn has_late_answers(&self) -> bool {
        self.late_answers.load(Ordering::Acquire)
    }

    pub(crate) fn clear_late_answers(&self) {
        self.late_answers.store(false, Ordering::Release);
    }
}

/// A raster thread's wake: a flag a send sets and the thread clears when it
/// wakes, so a ring between the thread's turn and its wait is not lost; and
/// the count of its steps ([`SharedState::note_step`]), which an owner waiting on
/// a slot's record watches.
#[derive(Default)]
pub(crate) struct Doorbell {
    rung: CrossThreadMutex<bool>,
    /// `std`'s, so that it is no step of an explored run: a seed gives the same
    /// order on every system.
    #[cfg(windows)]
    signalled: std::sync::atomic::AtomicBool,
    bell: CrossThreadCondvar,
    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            dead_code,
            reason = "the web has no raster thread: its executor turns inline (ADR-0305 §10)"
        )
    )]
    steps: CrossThreadMutex<u64>,
    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            dead_code,
            reason = "the web has no raster thread: its executor turns inline (ADR-0305 §10)"
        )
    )]
    stepped: CrossThreadCondvar,
    /// The thread ran its last line, or unwound past it.
    #[cfg(not(target_arch = "wasm32"))]
    ended: AtomicBool,
    /// What the thread gets done inside a turn.
    #[cfg(not(target_arch = "wasm32"))]
    pulse: Arc<crate::pulse::Pulse>,
    /// The platform's wait the owner waits on the thread through, notified
    /// with each step.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            dead_code,
            reason = "the web has no raster thread: its executor turns inline (ADR-0305 §10)"
        )
    )]
    owner_wait: Option<Arc<dyn flui_platform::OwnerWait>>,
}

impl Doorbell {
    fn ring(&self) {
        let mut rung = self.rung.lock();
        *rung = true;
        #[cfg(windows)]
        self.signalled.store(true, Ordering::Release);
        drop(rung);
        self.bell.notify_all();
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn wait(&self, timeout: Option<std::time::Duration>) {
        let mut rung = self.rung.lock();
        if !*rung {
            match timeout {
                // In an explored run no time passes, so there is no tail to finish.
                #[cfg(windows)]
                Some(timeout) if !is_explored() => {
                    // `CrossThreadCondvar::wait_for` on Windows blocks in `WaitOnAddress`,
                    // whose timeout is quantized to the ~15.6 ms system clock
                    // tick and overshoots a 120 Hz (8.33 ms) track cadence.
                    // Wait on the condvar up to one coarse tick before the
                    // deadline, then finish the sub-tick tail with
                    // `std::thread::sleep` (`CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`,
                    // ~0.5 ms) in at most 500 us slices so an intervening
                    // `ring()` wakes promptly.
                    const COARSE_TICK: std::time::Duration = std::time::Duration::from_millis(16);
                    const SLICE: std::time::Duration = std::time::Duration::from_micros(500);
                    if let Some(deadline) = std::time::Instant::now().checked_add(timeout) {
                        if let Some(coarse) = timeout.checked_sub(COARSE_TICK)
                            && !coarse.is_zero()
                        {
                            let _end = self.bell.wait_for(&mut rung, coarse);
                        }
                        if !*rung {
                            drop(rung);
                            while !self.signalled.load(Ordering::Acquire) {
                                let Some(left) =
                                    deadline.checked_duration_since(std::time::Instant::now())
                                else {
                                    break;
                                };
                                if left.is_zero() {
                                    break;
                                }
                                #[expect(
                                    clippy::disallowed_methods,
                                    reason = "ADR-0634: a condvar's timeout is a coarse tick on Windows, too long for a display's cadence"
                                )]
                                std::thread::sleep(left.min(SLICE));
                            }
                            rung = self.rung.lock();
                        }
                    } else {
                        self.bell.wait(&mut rung);
                    }
                }
                Some(timeout) => {
                    let _end = self.bell.wait_for(&mut rung, timeout);
                }
                None => self.bell.wait(&mut rung),
            }
        }
        #[cfg(windows)]
        self.signalled.store(false, Ordering::Release);
        *rung = false;
        drop(rung);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::sync::Arc;

    use crossbeam_channel::bounded;
    use flui_foundation::{
        sync::{crossing, thread},
        testing::schedules::Schedules,
    };

    use super::{Lifecycle, SharedState};
    use crate::executor::{LIFECYCLE_CAPACITY, RasterSendError, SlotMint};

    /// In whatever order a send and the stop meet, a command the send accepted
    /// is in the queue once the stop returns, and one it did not is handed back.
    ///
    /// Red-check: with no wait for `sending` in `shutdown`, an accepted command comes
    /// after the drain.
    /// ```diff
    /// src/executor/shared.rs
    /// -        while self.sending.load(Ordering::SeqCst) != 0 {
    /// -            spin();
    /// -        }
    /// ```
    /// Red-check: with the health read before `sending` counts the send, an accepted
    /// command comes after the drain.
    /// ```diff
    /// src/executor/shared.rs
    /// -        self.sending.fetch_add(1, Ordering::SeqCst);
    /// -        let sent = if self.health.load(Ordering::SeqCst) == RUNNING {
    /// +        let health = self.health.load(Ordering::SeqCst);
    /// +        self.sending.fetch_add(1, Ordering::SeqCst);
    /// +        let sent = if health == RUNNING {
    /// ```
    #[test]
    fn a_send_racing_the_stop_is_drained_or_handed_back() {
        let explored = Schedules::new(500).run(|| {
            let slot = SlotMint::default().mint().expect("an index is left");
            let (queue, drain) = bounded(LIFECYCLE_CAPACITY);
            let shared = Arc::new(SharedState::new(queue));
            let stops = Arc::clone(&shared);
            let stop = thread::start("stop", move || {
                stops.shutdown();
                let drained = drain.try_iter().count();
                // The queue is still open here, as it is after an executor's drain.
                crossing();
                drained
            })
            .expect("a thread starts");
            let sent = shared.send_lifecycle(Lifecycle::Release { slot });
            let drained = stop.join().expect("the stop does not panic");
            match sent {
                Ok(()) => assert_eq!(drained, 1, "an accepted command is not in the queue"),
                Err(refused) => {
                    assert!(matches!(refused, RasterSendError::Gone(_)), "{refused:?}");
                    assert_eq!(drained, 0, "a refused command is in the queue");
                }
            }
            assert!(matches!(
                shared.send_lifecycle(Lifecycle::Release { slot }),
                Err(RasterSendError::Gone(_))
            ));
        });
        assert!(explored.orders > 5, "{explored:?}");
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod death_log {
    use std::time::Duration;

    use crate::tests::support::PanickingSubscriber;
    use crossbeam_channel::bounded;

    use super::SharedState;
    use crate::executor::{ExecutorFailure, LIFECYCLE_CAPACITY};

    #[test]
    fn a_subscriber_that_panics_on_the_deaths_log_is_held_for_the_owner() {
        let (lifecycle, _queue) = bounded(LIFECYCLE_CAPACITY);
        let shared = SharedState::threaded(lifecycle, None);
        let waited = Duration::from_millis(50);
        tracing::subscriber::with_default(PanickingSubscriber, || {
            shared.die(ExecutorFailure::Wedged { waited });
        });
        assert_eq!(shared.death(), Some(ExecutorFailure::Wedged { waited }));
        let Some(ExecutorFailure::TurnPanicked { message, .. }) = shared.take_failure() else {
            panic!("the subscriber's panic is held");
        };
        assert!(
            message.contains("the subscriber fails on purpose"),
            "{message}"
        );
        assert_eq!(
            shared.take_failure(),
            Some(ExecutorFailure::Wedged { waited })
        );
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod doorbell {
    use std::sync::{Arc, Barrier};
    use std::time::{Duration, Instant};

    use super::Doorbell;

    fn waiter_comes_to_wait() {
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: a thread that began to wait tells nobody"
        )]
        std::thread::sleep(Duration::from_millis(2));
    }

    #[test]
    fn doorbell_sub_tick_wait_paces_120hz_and_wakes_on_ring() {
        const ATTEMPTS: usize = 5;

        let bell = Arc::new(Doorbell::default());

        // Consume a prior `ring()` first so any stale `signalled` flag that
        // `wait` failed to clear would turn subsequent timed waits into 0 ns
        // spins.
        bell.ring();
        let pre_rung_start = Instant::now();
        bell.wait(Some(Duration::from_millis(500)));
        assert!(
            pre_rung_start.elapsed() < Duration::from_millis(50),
            "pre-rung wait returns without blocking"
        );

        // Nine 8.333 ms waits take >= 70 ms (proving `signalled` was cleared
        // and the thread did not spin) and < 120 ms (below the ~140 ms a
        // 15.6 ms coarse clock tick takes on Windows). macOS alone gives way: a
        // guest on a hosted runner coalesces timers to tens of milliseconds, so
        // its own sleeps pace no better, and there the waits are held to half
        // again what nine sleeps took.
        const TRACK: Duration = Duration::from_micros(8_333);
        let mut paced = false;
        let mut last = (Duration::ZERO, Duration::ZERO);
        for _ in 0..ATTEMPTS {
            let bound = if cfg!(target_os = "macos") {
                let start = Instant::now();
                for _ in 0..9 {
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "ADR-0634: the host's own sleep is what the bell is measured against"
                    )]
                    std::thread::sleep(TRACK);
                }
                Duration::from_millis(120).max(start.elapsed() * 3 / 2)
            } else {
                Duration::from_millis(120)
            };
            let start = Instant::now();
            for _ in 0..9 {
                bell.wait(Some(TRACK));
            }
            let elapsed = start.elapsed();
            last = (elapsed, bound);
            assert!(
                elapsed >= Duration::from_millis(70),
                "nine 120 Hz waits returned too early after a consumed ring: {elapsed:?}"
            );
            if elapsed < bound {
                paced = true;
                break;
            }
        }
        assert!(
            paced,
            "nine 120 Hz waits must not quantize to 15.6 ms ticks (took, bound): {last:?}"
        );

        // An intervening `ring()` interrupts a sub-`COARSE_TICK` (<= 16 ms)
        // wait via `signalled` without waiting out the 16 ms deadline.
        let mut woke_sub_tick = false;
        let mut last_sub_tick = Duration::ZERO;
        for _ in 0..ATTEMPTS {
            let waiter_bell = Arc::clone(&bell);
            let ready = Arc::new(Barrier::new(2));
            let ringer_ready = Arc::clone(&ready);
            let ringer = std::thread::spawn(move || {
                ringer_ready.wait();
                // Spun, not slept: a coalesced sleep would ring past the
                // deadline the wait is to be woken before.
                let rung_from = Instant::now();
                while rung_from.elapsed() < Duration::from_millis(1) {
                    std::hint::spin_loop();
                }
                waiter_bell.ring();
            });
            ready.wait();
            let sub_start = Instant::now();
            bell.wait(Some(Duration::from_millis(16)));
            last_sub_tick = sub_start.elapsed();
            ringer.join().expect("sub-tick ringer joins");
            if last_sub_tick < Duration::from_millis(10) {
                woke_sub_tick = true;
                break;
            }
        }
        assert!(
            woke_sub_tick,
            "ring() interrupts a <= 16 ms sub-tick wait before the deadline: {last_sub_tick:?}"
        );

        // An intervening `ring()` interrupts a > 16 ms coarse wait via `bell`.
        let waiter_bell = Arc::clone(&bell);
        let ring_start = Instant::now();
        let ringer = std::thread::spawn(move || {
            waiter_comes_to_wait();
            waiter_bell.ring();
        });
        bell.wait(Some(Duration::from_millis(500)));
        ringer.join().expect("coarse ringer joins");
        assert!(
            ring_start.elapsed() < Duration::from_millis(100),
            "ring() interrupts a coarse timed wait promptly"
        );

        // Un-rung `Duration::MAX` falls back to an unbounded condvar wait
        // instead of overflowing `Instant::checked_add`.
        let waiter_bell = Arc::clone(&bell);
        let max_start = Instant::now();
        let ringer = std::thread::spawn(move || {
            waiter_comes_to_wait();
            waiter_bell.ring();
        });
        bell.wait(Some(Duration::MAX));
        ringer.join().expect("Duration::MAX ringer joins");
        assert!(
            max_start.elapsed() < Duration::from_millis(100),
            "ring() wakes an un-rung Duration::MAX wait"
        );

        // Unbounded `None` wait wakes on `ring()`.
        let waiter_bell = Arc::clone(&bell);
        let ringer = std::thread::spawn(move || {
            waiter_comes_to_wait();
            waiter_bell.ring();
        });
        bell.wait(None);
        ringer.join().expect("unbounded ringer joins");
    }
}
