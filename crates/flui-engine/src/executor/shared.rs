//! Shared cross-thread state between the owner's [`RasterSender`](super::RasterSender)
//! and the [`RasterExecutor`](super::RasterExecutor): lifecycle queue, coalesced trim,
//! executor/device health, and the raster thread's doorbell.

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
};

use crossbeam_channel::{Sender, TrySendError};
#[cfg(not(target_arch = "wasm32"))]
use flui_foundation::panic::FirstPanic;
use flui_foundation::{SurfaceGeneration, memory::MemoryPressureLevel};
use parking_lot::{Condvar, Mutex, MutexGuard};
use web_time::Instant;

#[cfg(not(target_arch = "wasm32"))]
use super::inbox::THREADED_DEPTH;
use super::{
    DeviceHealth, SlotId,
    command::{
        ExecutorFailure, ExecutorHealth, RasterCommand, RasterSendError, SlotConfig, SlotTarget,
    },
    inbox::{INLINE_DEPTH, SlotInbox},
    sender::{DeviceRetryStats, PainterEpoch},
};
use crate::{PendingSurface, error::Error};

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
        }
    }
}

/// The context's device as the executor last published it.
#[derive(Default)]
pub(crate) struct DeviceRecord {
    pub(crate) health: DeviceHealth,
    /// When the executor must next turn for the device, for the owner's
    /// wake: the next rebuild, or the deadline of the request under way.
    pub(crate) next_attempt_at: Option<Instant>,
    /// Why the last rebuild failed, until the owner takes it.
    pub(crate) failure: Option<Error>,
    /// The `RetryDevice` commands the executor served, counted after the
    /// health their adoption left is published: an owner that reads these
    /// before the health never reads a served retry with the health before it.
    pub(crate) retries: DeviceRetryStats,
    /// The painter resets so far, counted before the settlement of the
    /// frame that caused one is written.
    pub(crate) painter_epoch: PainterEpoch,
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
    /// The strongest trim asked for since the last turn: 0 for none.
    trim: AtomicU8,
    /// Whether per-pass GPU `RenderGraph` profiling has been requested.
    pass_profiling: AtomicBool,
    /// Resolved per-pass GPU timings awaiting consumer drain, bounded to
    /// [`MAX_UNDRAINED_PASS_TIMINGS`].
    pass_timings: Mutex<Vec<crate::device::PassTiming>>,
    device: Mutex<DeviceRecord>,
    /// How many settlements a slot holds undrained (ADR-0305 §5).
    depth: usize,
    /// What wakes a raster thread: rung by every accepted send and every
    /// drain that frees a ring's place. `None` inline, where the owner turns.
    doorbell: Option<Doorbell>,
    /// Why the raster thread stopped serving or a turn of it failed, until
    /// the owner takes it.
    failure: Mutex<Option<ExecutorFailure>>,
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
    /// Runs inside a lifecycle send, between its health read and its
    /// queueing, so a test can land another thread's change in that window.
    #[cfg(test)]
    pub(crate) during_send: Mutex<Option<Box<dyn Fn() + Send>>>,
}

const RUNNING: u8 = 0;
const SHUT_DOWN: u8 = 1;
/// Bound on undrained [`PassTiming`](crate::device::PassTiming) records kept in [`SharedState`].
const MAX_UNDRAINED_PASS_TIMINGS: usize = 256;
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
    /// one (ADR-0305 §9), and on the turns' condition variable otherwise.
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

    fn with_placement(
        lifecycle: Sender<Lifecycle>,
        depth: usize,
        doorbell: Option<Doorbell>,
    ) -> Self {
        Self {
            lifecycle,
            health: AtomicU8::new(RUNNING),
            sending: AtomicUsize::new(0),
            trim: AtomicU8::new(0),
            pass_profiling: AtomicBool::new(false),
            pass_timings: Mutex::new(Vec::new()),
            device: Mutex::new(DeviceRecord::default()),
            depth,
            doorbell,
            failure: Mutex::new(None),
            death: std::sync::OnceLock::new(),
            death_reported: AtomicBool::new(false),
            #[cfg(test)]
            during_send: Mutex::new(None),
        }
    }

    /// The device's record, locked to swap a value.
    pub(crate) fn device(&self) -> MutexGuard<'_, DeviceRecord> {
        self.device.lock()
    }

    /// The executor let its painter go: counted for every window's owner
    /// ([`RasterSender::painter_epoch`](super::RasterSender::painter_epoch)).
    pub(crate) fn note_painter_reset(&self) {
        let mut record = self.device.lock();
        record.painter_epoch = record.painter_epoch.next();
    }

    pub(crate) fn health(&self) -> ExecutorHealth {
        match self.health.load(Ordering::Acquire) {
            RUNNING => ExecutorHealth::Running,
            SHUT_DOWN => ExecutorHealth::ShutDown,
            _ => ExecutorHealth::Died,
        }
    }

    pub(crate) fn depth(&self) -> usize {
        self.depth
    }

    pub(crate) fn set_pass_profiling(&self, enabled: bool) {
        self.pass_profiling.store(enabled, Ordering::Release);
        if !enabled {
            self.pass_timings.lock().clear();
        }
        self.ring();
    }

    pub(crate) fn is_pass_profiling(&self) -> bool {
        self.pass_profiling.load(Ordering::Acquire)
    }

    pub(crate) fn push_pass_timings(&self, timings: Vec<crate::device::PassTiming>) {
        if timings.is_empty() {
            return;
        }
        let mut held = self.pass_timings.lock();
        held.extend(timings);
        if held.len() > MAX_UNDRAINED_PASS_TIMINGS {
            let excess = held.len() - MAX_UNDRAINED_PASS_TIMINGS;
            held.drain(..excess);
        }
    }

    pub(crate) fn drain_pass_timings(&self, into: &mut Vec<crate::device::PassTiming>) -> usize {
        let mut held = self.pass_timings.lock();
        let count = held.len();
        into.append(&mut *held);
        count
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

    /// A raster thread finished a turn, or stopped: an owner waiting on a
    /// slot's record or on the stop looks again. Answers whether a panic of
    /// the platform's wait was newly held for the owner, which the thread
    /// then wakes the owner for.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use = "a panic it held is owed a wake of the owner"]
    pub(crate) fn note_step(&self) -> bool {
        let Some(doorbell) = &self.doorbell else {
            return false;
        };
        *doorbell.turns.lock() += 1;
        doorbell.turned.notify_all();
        if let Some(wait) = &doorbell.owner_wait {
            let mut caught = FirstPanic::new();
            caught.contain(|| wait.notify());
            if let Some(payload) = caught.into_payload() {
                let message = flui_foundation::panic::payload_text(&*payload)
                    .unwrap_or("a panic without a message")
                    .to_owned();
                flui_foundation::panic::discard_payload(payload);
                return self.hold_failure(ExecutorFailure::TurnPanicked { message });
            }
        }
        false
    }

    /// How many turns the raster thread finished.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn steps(&self) -> u64 {
        self.doorbell
            .as_ref()
            .map_or(0, |doorbell| *doorbell.turns.lock())
    }

    /// Wait until a turn after the `seen`th finished, at most `timeout`, or
    /// less: through the platform's wait, which serves what the owner thread
    /// owes meanwhile and may return early, where it has one.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn wait_for_step(&self, seen: u64, timeout: std::time::Duration) {
        let Some(doorbell) = &self.doorbell else {
            return;
        };
        if let Some(wait) = &doorbell.owner_wait {
            if *doorbell.turns.lock() == seen {
                wait.wait(timeout);
            }
            return;
        }
        let mut turns = doorbell.turns.lock();
        if *turns == seen {
            let _timed_out = doorbell.turned.wait_for(&mut turns, timeout);
        }
    }

    /// The platform's wait the owner waits for the thread through, if any.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn owner_wait(&self) -> Option<&dyn flui_platform::OwnerWait> {
        self.doorbell.as_ref()?.owner_wait.as_deref()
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
            if let Some(payload) = logged.into_payload() {
                let message = flui_foundation::panic::payload_text(&*payload)
                    .unwrap_or("a panic without a message")
                    .to_owned();
                flui_foundation::panic::discard_payload(payload);
                let _kept = self.hold_failure(ExecutorFailure::TurnPanicked { message });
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
            std::hint::spin_loop();
        }
        self.ring();
    }

    /// Queue `message` while the executor runs, or hand its command back:
    /// `Full` while the queue is full, `Gone` once the executor stopped.
    pub(crate) fn send_lifecycle(&self, message: Lifecycle) -> Result<(), RasterSendError> {
        self.sending.fetch_add(1, Ordering::SeqCst);
        #[cfg(test)]
        if let Some(during) = &*self.during_send.lock() {
            during();
        }
        let sent = if self.health.load(Ordering::SeqCst) == RUNNING {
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
}

/// A raster thread's wake: a flag a send sets and the thread clears when it
/// wakes, so a ring between the thread's turn and its wait is not lost; and
/// the count of its turns, which an owner waiting on a slot's record watches.
#[derive(Default)]
pub(crate) struct Doorbell {
    rung: Mutex<bool>,
    bell: Condvar,
    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            dead_code,
            reason = "the web has no raster thread: its executor turns inline (ADR-0305 §10)"
        )
    )]
    turns: Mutex<u64>,
    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            dead_code,
            reason = "the web has no raster thread: its executor turns inline (ADR-0305 §10)"
        )
    )]
    turned: Condvar,
    /// The platform's wait the owner waits on the thread through, notified
    /// after each turn and the stop (ADR-0305 §9).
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
        *self.rung.lock() = true;
        self.bell.notify_one();
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn wait(&self, timeout: Option<std::time::Duration>) {
        let mut rung = self.rung.lock();
        if !*rung {
            match timeout {
                Some(timeout) => {
                    let _timed_out = self.bell.wait_for(&mut rung, timeout);
                }
                None => self.bell.wait(&mut rung),
            }
        }
        *rung = false;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    use crossbeam_channel::bounded;

    use super::{Lifecycle, SharedState};
    use crate::executor::{LIFECYCLE_CAPACITY, SlotMint};

    #[test]
    fn a_send_racing_the_stop_is_drained_or_handed_back() {
        let slot = SlotMint::default().mint().expect("an index is left");
        let (queue, drain) = bounded(LIFECYCLE_CAPACITY);
        let shared = Arc::new(SharedState::new(queue));
        shared.sending.fetch_add(1, Ordering::SeqCst);
        assert_eq!(shared.health.load(Ordering::SeqCst), super::RUNNING);
        let stopped = Arc::new(AtomicBool::new(false));
        let stop = {
            let shared = Arc::clone(&shared);
            let stopped = Arc::clone(&stopped);
            std::thread::spawn(move || {
                shared.shutdown();
                stopped.store(true, Ordering::SeqCst);
            })
        };
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(
            !stopped.load(Ordering::SeqCst),
            "the stop waits for the send under way"
        );
        assert!(
            shared
                .lifecycle
                .try_send(Lifecycle::Release { slot })
                .is_ok()
        );
        shared.sending.fetch_sub(1, Ordering::SeqCst);
        stop.join().expect("the stop does not panic");
        assert_eq!(
            drain.try_iter().count(),
            1,
            "the accepted command is in the queue the stop drains"
        );
        assert!(
            matches!(
                shared.send_lifecycle(Lifecycle::Release { slot }),
                Err(crate::executor::RasterSendError::Gone(_))
            ),
            "a send after the stop gets its command back"
        );
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod death_log {
    use std::time::Duration;

    use crossbeam_channel::bounded;
    use tracing::{
        Event, Metadata, Subscriber,
        span::{Attributes, Id, Record},
    };

    use super::SharedState;
    use crate::executor::{ExecutorFailure, LIFECYCLE_CAPACITY};

    struct PanickingSubscriber;

    impl Subscriber for PanickingSubscriber {
        fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
            true
        }

        fn new_span(&self, _span: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }

        fn record(&self, _span: &Id, _values: &Record<'_>) {}

        fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

        fn event(&self, _event: &Event<'_>) {
            panic!("the subscriber fails on purpose");
        }

        fn enter(&self, _span: &Id) {}

        fn exit(&self, _span: &Id) {}
    }

    #[test]
    fn a_subscriber_that_panics_on_the_deaths_log_is_held_for_the_owner() {
        let (lifecycle, _queue) = bounded(LIFECYCLE_CAPACITY);
        let shared = SharedState::threaded(lifecycle, None);
        let waited = Duration::from_millis(50);
        tracing::subscriber::with_default(PanickingSubscriber, || {
            shared.die(ExecutorFailure::Wedged { waited });
        });
        assert_eq!(shared.death(), Some(ExecutorFailure::Wedged { waited }));
        let Some(ExecutorFailure::TurnPanicked { message }) = shared.take_failure() else {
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
