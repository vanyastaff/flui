//! The threaded placement: one raster thread turns the executor, and the
//! owner holds an [`ExecutorHandle`] (ADR-0305 §9, §10).
//!
//! The thread builds the executor itself, so the owner-local parts (the
//! clock's `Rc`, the boxed wake) never cross a thread; only the backend, the
//! clock's `Arc`, the wake and the shared state do. It turns once per ring of
//! the doorbell, which every accepted send and every drain that frees a ring's
//! place rings, and once when a lost device's rebuild, a moving scene's next
//! tick or an idle executor's release of its transient pools is due.
//!
//! A turn's panic outside a slot's command cannot be resumed on the owner's
//! thread: the thread contains it, keeps serving, and hands its text to the
//! owner as [`ExecutorFailure::TurnPanicked`]. A thread that gets nothing done
//! for [`WEDGED_AFTER`] while its owner waits for an attach, a release, a detach or the stop
//! is marked [`ExecutorHealth::Died`] and left running: it holds the context, and the
//! owner neither joins it nor builds a second context beside it.

use std::{
    rc::Rc,
    sync::Arc,
    thread::{self, JoinHandle},
    time::Duration,
};

use crossbeam_channel::{Receiver, RecvTimeoutError, bounded};
use flui_foundation::{
    MonotonicClock,
    panic::{FirstPanic, discard_payload, payload_text},
};

use super::{
    ExecutorFailure, ExecutorHealth, LIFECYCLE_CAPACITY, RasterBackend, RasterCommand,
    RasterExecutor, RasterSendError, RasterSender, SlotId, SlotPhase, WEDGED_AFTER,
    shared::SharedState,
};
use crate::{device::DeviceWaker, surface::SurfaceState};

/// The name the raster thread carries in debuggers and profilers.
const THREAD_NAME: &str = "flui-raster";

/// The owner's hold on a raster thread: it stops the thread and waits for a
/// slot's attach, its surface's release, its detach or its frames. No wait outlasts a thread that is
/// stuck: dropping the handle gives one up after [`WEDGED_AFTER`], and at once
/// where the executor died already.
pub struct ExecutorHandle {
    shared: Arc<SharedState>,
    /// Answers once the thread finished stopping.
    stopped: Receiver<()>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for ExecutorHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExecutorHandle")
            .field("health", &self.shared.health())
            .finish_non_exhaustive()
    }
}

impl<B: RasterBackend + Send + 'static> RasterExecutor<B> {
    /// Start an executor over `backend` on its own raster thread, and answer
    /// the owner's handle and sender for it (ADR-0305 §10).
    ///
    /// `clock` paces the rebuilds of a lost device; `wake` is the host's,
    /// called on the raster thread once a turn wrote a settlement or moved
    /// the device's health, with no lock held and contained. A slot holds
    /// two settlements undrained, so a frame presents while the owner builds
    /// the next. `owner_wait` is the platform's wait for the owner's waits on
    /// the thread (for an attach, a surface let go, a detach, its frames, the stop), where it has one
    /// ([`flui_platform::OwnerWait`]): the thread notifies it once it answered a
    /// turn's lifecycle commands, after each turn and once it stopped.
    ///
    /// # Errors
    /// The operating system's refusal to start the thread; the backend is
    /// dropped with it.
    pub fn spawn(
        backend: B,
        clock: Arc<dyn MonotonicClock + Send + Sync>,
        wake: impl Fn() + Send + 'static,
        owner_wait: Option<Arc<dyn flui_platform::OwnerWait>>,
    ) -> std::io::Result<(ExecutorHandle, RasterSender)> {
        let (lifecycle_tx, lifecycle) = bounded(LIFECYCLE_CAPACITY);
        let shared = Arc::new(SharedState::threaded(lifecycle_tx, owner_wait));
        let sender = RasterSender::new(Arc::clone(&shared));
        let (stopped_tx, stopped) = bounded(1);
        let served = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name(THREAD_NAME.to_owned())
            .spawn(move || {
                // Told when the thread ends, an unwind past its last line
                // included, so an owner waiting through the platform's wait
                // learns of it then.
                let told = StopTold {
                    stopped: stopped_tx,
                    shared: Arc::clone(&served),
                };
                if let Some(pulse) = served.pulse() {
                    pulse.is_of_this_thread();
                }
                // Shared on this thread only: the executor's turns wake
                // through it, and so does a failure no turn reports.
                let wake: Rc<dyn Fn()> = Rc::new(wake);
                // The clock is the owner's code: a first read that panics
                // starts the executor at the thread's own time.
                let mut first_read = FirstPanic::new();
                let read_at = first_read
                    .contain(|| clock.now())
                    .unwrap_or_else(web_time::Instant::now);
                let owed = hand_over(first_read, &served);
                let mut caught = FirstPanic::new();
                caught.contain(|| {
                    let clock: Rc<dyn MonotonicClock> = Rc::new(SharedClock(clock));
                    let turned = Rc::clone(&wake);
                    // A device request answered on its worker rings the
                    // thread, which installs the device on its next turn.
                    let rung = Arc::downgrade(&served);
                    let executor = Self::assemble(
                        backend,
                        read_at,
                        clock,
                        Box::new(move || turned()),
                        DeviceWaker::new(Arc::new(move || {
                            if let Some(shared) = rung.upgrade() {
                                shared.ring();
                            }
                        })),
                        Arc::clone(&served),
                        lifecycle,
                    );
                    serve(executor, &served, &*wake, owed);
                });
                // `serve` contains every turn and the stop, and building runs
                // no code the executor does not own; a panic here left no
                // executor to answer the sends, so it is dead, not stopped.
                if let Some(failure) = turn_panicked(caught) {
                    served.die(failure);
                    wake_owner(&*wake, &served);
                }
                // The wake is the host's: its destructor runs before the stop is
                // told, so one that blocks is under the owner's deadline.
                let mut released = FirstPanic::new();
                released.contain(move || drop(wake));
                let _held = hand_over(released, &served);
                drop(told);
            })?;
        Ok((
            ExecutorHandle {
                shared,
                stopped,
                thread: Some(thread),
            },
            sender,
        ))
    }
}

/// Tells the owner the raster thread ended, as the thread's last act or as
/// it unwinds: the stop channel answers, and an owner waiting through the
/// platform's wait is notified.
struct StopTold {
    stopped: crossbeam_channel::Sender<()>,
    shared: Arc<SharedState>,
}

impl Drop for StopTold {
    fn drop(&mut self) {
        // The owner may have stopped waiting; nobody to tell then.
        let _told = self.stopped.send(());
        let _held = self.shared.note_step();
    }
}

/// Turn the executor until it is stopped, then stop it. `owed` says a failure
/// was held before the first turn, with no wake yet.
///
/// A turn's own wake, if it ran, came before its failure was held, and a turn
/// that settled nothing woke nobody: whenever a failure is newly held, the
/// owner is woken once it is there to take.
fn serve<B: RasterBackend>(
    mut executor: RasterExecutor<B>,
    shared: &SharedState,
    wake: &dyn Fn(),
    mut owed: bool,
) {
    while shared.health() == ExecutorHealth::Running {
        let mut caught = FirstPanic::new();
        let _outcome = caught.contain(|| executor.step());
        owed |= hand_over(caught, shared);
        owed |= shared.note_step();
        let due = rebuild_due_in(&executor, shared, &mut owed);
        let tick = tick_due_in(&executor, shared, &mut owed);
        let idle = idle_due_in(&executor, shared, &mut owed);
        let snapshot = (shared.work_goes_on() && executor.has_pending_snapshots())
            .then_some(super::SNAPSHOT_POLL_INTERVAL);
        if std::mem::take(&mut owed) {
            wake_owner(wake, shared);
        }
        // The earliest of the four: a tracked scene is drawn at its next tick,
        // an idle executor gives its transient pools back, and a pending
        // snapshot map polls every 1 ms until its callback rings the doorbell
        // or the map deadline elapses (ADR-0439 §3, ADR-0472 §3).
        shared.wait_for_ring([due, tick, idle, snapshot].into_iter().flatten().min());
    }
    let mut caught = FirstPanic::new();
    caught.contain(|| executor.shutdown());
    caught.contain(|| drop(executor));
    // A failure owed from before a stop that came ahead of the first turn is
    // woken for here, and so is a panic of the platform's wait the last
    // notification raised.
    let owed = hand_over(caught, shared) || owed;
    if shared.note_step() || owed {
        wake_owner(wake, shared);
    }
}

/// Give a contained panic to the owner as its text; answers whether it is
/// newly held, so the owner is owed a wake.
fn hand_over(caught: FirstPanic, shared: &SharedState) -> bool {
    turn_panicked(caught).is_some_and(|failure| shared.hold_failure(failure))
}

/// Wake the owner for a failure it has to take, contained. A wake that panics
/// is held behind the failure it woke for, and not woken for again.
fn wake_owner(wake: &dyn Fn(), shared: &SharedState) {
    let mut caught = FirstPanic::new();
    caught.contain(wake);
    let _behind = hand_over(caught, shared);
}

/// The failure a contained panic is reported as; its payload is discarded
/// here, since no one resumes it on another thread.
fn turn_panicked(caught: FirstPanic) -> Option<ExecutorFailure> {
    let payload = caught.into_payload()?;
    let message = payload_text(&*payload)
        .unwrap_or("a panic without a message")
        .to_owned();
    discard_payload(payload);
    Some(ExecutorFailure::TurnPanicked { message })
}

/// How long until the lost device's next rebuild may run; `None` while
/// nothing is due, so the thread waits for a ring.
///
/// The wait is the clock's distance in real time. A clock that panics paces
/// nothing, so the thread waits for a ring rather than turning on it in a
/// loop; a manual clock's owner rings by sending once it moved the clock. A
/// panic newly held sets `owed`, so the owner is woken to take it.
fn rebuild_due_in<B: RasterBackend>(
    executor: &RasterExecutor<B>,
    shared: &SharedState,
    owed: &mut bool,
) -> Option<Duration> {
    let due = shared.device().snapshot.retry_at?;
    let mut caught = FirstPanic::new();
    let now = caught.contain(|| executor.clock.now());
    *owed |= hand_over(caught, shared);
    Some(due.saturating_duration_since(now?))
}

/// How long until the earliest tracked scene's next tick (ADR-0439 §3); `None` while no
/// track moves, so the thread waits for a ring.
///
/// The wait is the clock's distance in real time, as a rebuild's is: a manual clock that
/// stands still is read again once an interval while a track moves, and a clock that
/// panics paces nothing.
fn tick_due_in<B: RasterBackend>(
    executor: &RasterExecutor<B>,
    shared: &SharedState,
    owed: &mut bool,
) -> Option<Duration> {
    let tick = executor.next_track_tick()?;
    let mut caught = FirstPanic::new();
    let now = caught.contain(|| flui_layer::TrackTime::now(&*executor.clock));
    *owed |= hand_over(caught, shared);
    Some(tick.saturating_duration_since(now?))
}

/// How long until an idle executor gives its backend's transient pools back; `None` once it
/// did and before any slot drew, so the thread waits for a ring.
///
/// The wait is the clock's distance in real time, as a rebuild's is, and a clock that panics
/// paces nothing. The turn at or past the deadline gives the pools back and owes no other, so a
/// deadline already past wakes the thread once, not in a loop.
fn idle_due_in<B: RasterBackend>(
    executor: &RasterExecutor<B>,
    shared: &SharedState,
    owed: &mut bool,
) -> Option<Duration> {
    let due = executor.idle_release_at()?;
    let mut caught = FirstPanic::new();
    let now = caught.contain(|| executor.clock.now());
    *owed |= hand_over(caught, shared);
    Some(due.saturating_duration_since(now?))
}

impl ExecutorHandle {
    /// Where the raster thread stands.
    #[must_use]
    pub fn health(&self) -> ExecutorHealth {
        self.shared.health()
    }

    /// Take `slot` down and wait until the thread did, as long as it gets
    /// something done every `timeout`: a window's surface is given back only
    /// after its slot's detach completed (ADR-0305 §9). Sends the slot's [`RasterCommand::Detach`] unless the
    /// owner sent it already, and sends it again after a turn while the
    /// lifecycle queue is full. The owner holds no borrow of its host or a
    /// runtime while it waits.
    ///
    /// Answers at once for a slot the sender does not hold, which no surface
    /// is behind.
    ///
    /// # Errors
    /// [`ExecutorFailure::Wedged`] when the thread got nothing done in that time:
    /// the executor is then [`ExecutorHealth::Died`], and the owner keeps
    /// the window and its target until the process exits. The cause the
    /// executor died of, when it was dead already.
    ///
    /// [`RasterCommand::Detach`]: super::RasterCommand::Detach
    pub fn detach(
        &self,
        sender: &RasterSender,
        slot: SlotId,
        timeout: Duration,
    ) -> Result<(), ExecutorFailure> {
        let started = std::time::Instant::now();
        loop {
            // Read before the record: a step the thread makes between the check and
            // the wait is not missed.
            let seen = self.shared.steps();
            // The record before the death: a slot the thread took down before
            // it died has its surface back.
            let detached = sender
                .slot_status(slot)
                .is_none_or(|record| record.phase == SlotPhase::Detached);
            if detached {
                return Ok(());
            }
            if let Some(death) = self.shared.death() {
                return Err(death);
            }
            if !sender.is_detach_sent(slot) {
                // Accepted, or refused because the queue is full (the thread's
                // next turn makes room) or the executor stops (the stop takes
                // every slot down; a death is read above): wait for the record.
                // Not held under this id: no surface is behind it.
                if let Err(RasterSendError::StaleSlot(_)) =
                    sender.send(RasterCommand::Detach { slot })
                {
                    return Ok(());
                }
            }
            let waited = self.shared.still_since(started);
            if waited >= timeout {
                return Err(self.die(timeout));
            }
            self.shared
                .wait_for_step(seen, timeout.saturating_sub(waited));
        }
    }

    /// Take `slot`'s surface from the thread and wait until the thread let go of it, as
    /// long as it gets something done every `timeout`: a platform that takes a window's
    /// surface back, or the window its place on the screen, does so once this returns, and no
    /// frame is presented to that surface after it. The slot stays, for a
    /// [`RasterCommand::Restore`] to give it another surface. Sends the slot's
    /// [`RasterCommand::Release`] unless one is on its way or carried out already. The owner holds
    /// no borrow of its host or a runtime while it waits.
    ///
    /// Answers at once for a slot the sender does not hold and for one taken down, which
    /// no surface is behind.
    ///
    /// # Errors
    /// As [`detach`](Self::detach): [`ExecutorFailure::Wedged`] when the thread got
    /// nothing done in that time, and the thread may then still draw to the surface.
    ///
    /// [`RasterCommand::Restore`]: super::RasterCommand::Restore
    /// [`RasterCommand::Release`]: super::RasterCommand::Release
    pub fn release(
        &self,
        sender: &RasterSender,
        slot: SlotId,
        timeout: Duration,
    ) -> Result<(), ExecutorFailure> {
        let started = std::time::Instant::now();
        loop {
            // Read before the record: a step the thread makes between the check and
            // the wait is not missed.
            let seen = self.shared.steps();
            let Some(record) = sender.slot_status(slot) else {
                return Ok(());
            };
            let on_its_way = record.pending_releases > 0;
            let let_go = !on_its_way && record.surface.state == SurfaceState::Released;
            if let_go || matches!(record.phase, SlotPhase::Detached | SlotPhase::Refused) {
                return Ok(());
            }
            if let Some(death) = self.shared.death() {
                return Err(death);
            }
            // Refused for a full queue or a stop, as a detach's send is: the
            // record says what came of it. A detach on its way takes the surface too.
            if !on_its_way
                && !sender.is_detach_sent(slot)
                && let Err(RasterSendError::StaleSlot(_)) =
                    sender.send(RasterCommand::Release { slot })
            {
                return Ok(());
            }
            let waited = self.shared.still_since(started);
            if waited >= timeout {
                return Err(self.die(timeout));
            }
            self.shared
                .wait_for_step(seen, timeout.saturating_sub(waited));
        }
    }

    /// Wait until the thread answered `slot`'s attach, as long as it gets
    /// something done every `timeout`, so
    /// the owner refuses a window the thread refused as an inline owner
    /// does, before the window is shown: returns once the slot's record is
    /// [`SlotPhase::Attached`] or [`SlotPhase::Refused`], when
    /// [`RasterSender::take_failure`] says why it was refused, and at once
    /// for a slot the sender does not hold. The deadline is a detach's
    /// (§9): a thread that draws another window's first frame for longer is
    /// slow, and one that got nothing done within it is wedged, and every send
    /// answers `Gone` from then on.
    ///
    /// # Errors
    /// [`ExecutorFailure::Wedged`] when the thread got nothing done in that time:
    /// the executor is then [`ExecutorHealth::Died`], and the thread may still
    /// hold the slot's target, so the owner keeps the window. The cause the executor
    /// died of, when it was dead already.
    pub fn await_attach(
        &self,
        sender: &RasterSender,
        slot: SlotId,
        timeout: Duration,
    ) -> Result<(), ExecutorFailure> {
        let started = std::time::Instant::now();
        loop {
            // Read before the record: a step the thread makes between the check and
            // the wait is not missed.
            let seen = self.shared.steps();
            let answered = sender
                .slot_status(slot)
                .is_none_or(|record| record.phase != SlotPhase::Attaching);
            if answered {
                return Ok(());
            }
            if let Some(death) = self.shared.death() {
                return Err(death);
            }
            let waited = self.shared.still_since(started);
            if waited >= timeout {
                return Err(self.die(timeout));
            }
            self.shared
                .wait_for_step(seen, timeout.saturating_sub(waited));
        }
    }

    /// Wait until the thread settled every frame `slot` accepted, at most
    /// `timeout`, and answer whether none is left in flight. What each became,
    /// presented or not, is its settlement's to say. At once, and `true`, for a
    /// slot the sender does not hold and on a dead executor, which settle no
    /// more. A thread that takes longer is slow, not wedged: it goes on, and the
    /// settlement reaches the owner by the executor's wake as any does.
    #[must_use = "a frame that did not settle in time is still to be drawn"]
    pub fn await_frames(&self, sender: &RasterSender, slot: SlotId, timeout: Duration) -> bool {
        let started = std::time::Instant::now();
        loop {
            // Read before the record: a step the thread makes between the check and
            // the wait is not missed.
            let seen = self.shared.steps();
            let settled = sender
                .slot_status(slot)
                .is_none_or(|record| record.in_flight == 0);
            if settled || self.shared.death().is_some() {
                return true;
            }
            let waited = started.elapsed();
            if waited >= timeout {
                return false;
            }
            self.shared
                .wait_for_step(seen, timeout.saturating_sub(waited));
        }
    }

    /// Stop the thread and wait for it, as long as it gets something done every
    /// `timeout`. Every send answers
    /// [`RasterSendError::Gone`] from the
    /// call on; the thread settles every pending frame and takes every slot
    /// down before it ends. A second call answers at once. A panic the stop
    /// contained reaches the owner as the turns' do, through
    /// [`RasterSender::take_executor_failure`].
    ///
    /// # Errors
    /// [`ExecutorFailure::Wedged`] when the thread stopped getting on: the
    /// executor is then [`ExecutorHealth::Died`], and the thread is left to
    /// the process. The cause the executor died of, at once and without a
    /// wait, when it was dead already.
    pub fn shutdown(&mut self, timeout: Duration) -> Result<(), ExecutorFailure> {
        let thread = self.thread.take();
        // A dead executor is not waited for again: its thread is left to the
        // process, and a thread that is only slow still stops, since a dead
        // executor's loop ends.
        if let Some(death) = self.shared.death() {
            self.shared.shutdown();
            drop(thread);
            return Err(death);
        }
        let Some(thread) = thread else {
            return Ok(());
        };
        self.shared.shutdown();
        match self.await_stop(timeout) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => {
                // The thread ran its last line or unwound past it; either way
                // it is ending, and its panic was contained.
                let _ended = thread.join();
                Ok(())
            }
            Err(RecvTimeoutError::Timeout) => {
                // Dropping the join handle leaves the thread to the process.
                drop(thread);
                Err(self.die(timeout))
            }
        }
    }

    /// Wait for the thread to tell its stop, for `timeout` from the last thing
    /// it got done: through the
    /// platform's wait where it has one, which serves what the owner thread
    /// owes meanwhile (a stop's detaches can send it a message), and on the
    /// stop channel otherwise.
    fn await_stop(&self, timeout: Duration) -> Result<(), RecvTimeoutError> {
        let wait = self.shared.owner_wait();
        let started = std::time::Instant::now();
        loop {
            let left = timeout.saturating_sub(self.shared.still_since(started));
            // The platform's wait looks at the channel between two messages.
            let blocks_for = if wait.is_some() { Duration::ZERO } else { left };
            match self.stopped.recv_timeout(blocks_for) {
                Err(RecvTimeoutError::Timeout) if !left.is_zero() => {}
                told => return told,
            }
            if let Some(wait) = wait {
                wait.wait(left);
            }
        }
    }

    /// Mark the executor died of a wedge, and answer the cause it died of: the
    /// first one, which a death the thread itself reached may have set.
    fn die(&self, waited: Duration) -> ExecutorFailure {
        self.shared.die(ExecutorFailure::Wedged { waited });
        self.shared
            .death()
            .expect("BUG: a died executor keeps its cause")
    }
}

impl Drop for ExecutorHandle {
    fn drop(&mut self) {
        // A death is in the shared record for any sender still held, and was
        // logged when it began.
        let _stopped = self.shutdown(WEDGED_AFTER);
    }
}

/// The owner's clock as the executor reads it on the raster thread.
#[derive(Debug)]
struct SharedClock(Arc<dyn MonotonicClock + Send + Sync>);

impl MonotonicClock for SharedClock {
    fn now(&self) -> web_time::Instant {
        self.0.now()
    }

    fn epoch(&self) -> web_time::Instant {
        self.0.epoch()
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use std::{rc::Rc, time::Duration};

    use flui_foundation::{
        FrameEpoch, FrameStamp, ManualClock, PresentationAddress, PresentationId, UiRuntimeId,
        geometry::DeviceSize,
    };
    use flui_layer::{DamageRegion, Scene, SceneSnapshot};

    use super::{super::idle::IDLE_RECLAIM_AFTER, idle_due_in};
    use crate::{
        RasterExecutor,
        executor::{RasterCommand, SendOutcome, SlotConfig, SlotTarget},
        testing::ScriptedSlots,
    };

    /// The raster thread waits for an idle release as long as the executor's clock says is
    /// left, waits no time once it is due, and stops waiting for it once the turn released.
    ///
    /// Red-check: with `idle_due_in` measured from the draw instead of the clock's reading the
    /// wait does not shrink as time passes; with the release left owed the last wait is zero
    /// and the thread turns in a loop.
    #[test]
    fn the_thread_waits_for_the_idle_release_by_the_executors_clock() {
        let clock = ManualClock::new();
        let (mut executor, sender) =
            RasterExecutor::new(ScriptedSlots::new(), Rc::new(clock.clone()), || {}, || {});
        let slot = sender.mint_slot().expect("a slot id is left");
        let address = PresentationAddress {
            ui_runtime_id: UiRuntimeId::new(1),
            presentation_id: PresentationId::new(1),
        };
        let receipt = sender
            .send(RasterCommand::Attach {
                slot,
                address,
                target: SlotTarget::Offscreen {
                    size: DeviceSize::new(8, 8),
                    format: wgpu::TextureFormat::Rgba8Unorm,
                },
                config: SlotConfig::new(),
            })
            .expect("the attach is accepted");
        let SendOutcome::Configured(generation) = receipt else {
            panic!("a positive size configures the slot: {receipt:?}");
        };
        let _ = executor.step();
        let shared = std::sync::Arc::clone(&executor.shared);
        let mut owed = false;
        assert_eq!(
            idle_due_in(&executor, &shared, &mut owed),
            None,
            "nothing drew"
        );

        let _ = sender
            .send(RasterCommand::Frame {
                slot,
                snapshot: SceneSnapshot::new(
                    FrameStamp::new(address, FrameEpoch::ZERO.next(), generation),
                    DamageRegion::Unchanged,
                    Scene::default(),
                ),
            })
            .expect("the frame is accepted");
        let _ = executor.step();
        assert_eq!(
            idle_due_in(&executor, &shared, &mut owed),
            Some(IDLE_RECLAIM_AFTER)
        );
        clock.advance(Duration::from_secs(4));
        assert_eq!(
            idle_due_in(&executor, &shared, &mut owed),
            IDLE_RECLAIM_AFTER.checked_sub(Duration::from_secs(4))
        );
        clock.advance(IDLE_RECLAIM_AFTER);
        assert_eq!(
            idle_due_in(&executor, &shared, &mut owed),
            Some(Duration::ZERO),
            "a deadline past is due at once"
        );
        let _ = executor.step();
        assert_eq!(
            idle_due_in(&executor, &shared, &mut owed),
            None,
            "the turn past the deadline released"
        );
        assert!(!owed, "the clock read cleanly");
    }
}
