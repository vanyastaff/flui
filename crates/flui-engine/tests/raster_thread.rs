//! The raster executor on its own thread (ADR-0305 §9, §10), on the testing
//! backend: no GPU, no window.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use flui_engine::{
    Error, ExecutorHandle, RasterExecutor, RasterSender,
    device::DeviceHealth,
    executor::{
        ExecutorFailure, ExecutorHealth, FrameStatus, PresentOutcome, RasterCommand, RasterOutcome,
        RasterSendError, SendOutcome, SlotChange, SlotConfig, SlotId, SlotPhase, SlotTarget,
        WEDGED_AFTER,
    },
    surface::SurfaceState,
    testing::{ScriptedAnswer, ScriptedSlots, SlotCall},
};
use flui_foundation::{
    FrameEpoch, FrameStamp, ManualClock, PresentationAddress, PresentationId, RasterCounters,
    SurfaceGeneration, UiRuntimeId,
    geometry::DeviceSize,
    memory::MemoryPressureLevel,
    sync::{CrossThreadCondvar, CrossThreadMutex},
    testing,
};
use flui_layer::{DamageRegion, Layer, LayerTree, Scene, SceneSnapshot};

/// How long a test waits for the raster thread before it calls the wait a
/// failure: far above a turn, far below a hung run.
const PATIENCE: Duration = Duration::from_secs(10);

/// A raster thread over the testing backend, its sender, a clone of the
/// backend and the owner's wakes.
struct Thread {
    handle: ExecutorHandle,
    sender: RasterSender,
    backend: ScriptedSlots,
    woken: mpsc::Receiver<()>,
}

fn spawn_with(wake: impl Fn() + Send + 'static) -> (ExecutorHandle, RasterSender, ScriptedSlots) {
    let backend = ScriptedSlots::new();
    let (handle, sender) =
        RasterExecutor::spawn(backend.clone(), Arc::new(ManualClock::new()), wake, None)
            .expect("the raster thread starts");
    (handle, sender, backend)
}

fn spawn() -> Thread {
    let (wake, woken) = mpsc::channel();
    let (handle, sender, backend) = spawn_with(move || {
        // The test may have stopped listening.
        let _told = wake.send(());
    });
    Thread {
        handle,
        sender,
        backend,
        woken,
    }
}

/// Asks `ready` until it holds, failing the test after [`PATIENCE`].
#[track_caller]
pub(super) fn eventually(what: &str, mut ready: impl FnMut() -> bool) {
    let what = format!("the raster thread {what}");
    testing::eventually(&what, PATIENCE, || ready().then_some(()));
}

/// Time for the raster thread to end its turn and wait, or for the owner to come to its wait on it:
/// what follows then finds it waiting.
pub(super) fn let_wait_begin(time: Duration) {
    #[expect(
        clippy::disallowed_methods,
        reason = "ADR-0634: a thread that began to wait tells nobody"
    )]
    std::thread::sleep(time);
}

/// Time in which nothing is to happen, before a test reads that nothing did.
pub(super) fn stay_quiet_for(time: Duration) {
    #[expect(
        clippy::disallowed_methods,
        reason = "ADR-0634: what does not happen tells nobody"
    )]
    std::thread::sleep(time);
}

/// What holds a thread of the executor inside the test's code: open until the test shuts it.
#[derive(Debug, Default)]
struct Gate {
    is_shut: CrossThreadMutex<bool>,
    opened: CrossThreadCondvar,
}

impl Gate {
    fn shut(&self) {
        *self.is_shut.lock() = true;
    }

    fn open(&self) {
        *self.is_shut.lock() = false;
        self.opened.notify_all();
    }

    /// Waits while the gate is shut, for [`PATIENCE`] at most.
    fn pass(&self) {
        let deadline = Instant::now() + PATIENCE;
        let mut is_shut = self.is_shut.lock();
        let _ = self
            .opened
            .wait_while_until(&mut is_shut, |is_shut| *is_shut, deadline);
    }
}

/// The attach of `slot` as an offscreen target for window `presentation`.
pub(super) fn attach_command(slot: SlotId, presentation: usize) -> RasterCommand {
    RasterCommand::Attach {
        slot,
        address: PresentationAddress {
            ui_runtime_id: UiRuntimeId::new(1),
            presentation_id: PresentationId::new(presentation),
        },
        target: SlotTarget::Offscreen {
            size: DeviceSize::new(8, 8),
            format: wgpu::TextureFormat::Rgba8Unorm,
        },
        config: SlotConfig::new(),
    }
}

/// A slot the thread attached, with what its frames are stamped with.
#[derive(Clone, Copy)]
pub(super) struct Attached {
    pub(super) slot: SlotId,
    pub(super) address: PresentationAddress,
    pub(super) generation: SurfaceGeneration,
}

fn attach(sender: &RasterSender) -> Attached {
    let slot = sender.mint_slot().expect("a slot id is left");
    let address = PresentationAddress {
        ui_runtime_id: UiRuntimeId::new(1),
        presentation_id: PresentationId::new(1),
    };
    let receipt = sender
        .send(attach_command(slot, 1))
        .expect("the attach is accepted");
    let SendOutcome::Configured(generation) = receipt else {
        panic!("a positive size configures the slot: {receipt:?}");
    };
    eventually("attached the slot", || {
        sender
            .slot_status(slot)
            .is_some_and(|record| record.phase == SlotPhase::Attached)
    });
    Attached {
        slot,
        address,
        generation,
    }
}

/// The `n`th epoch after zero.
pub(super) fn epoch(n: u64) -> FrameEpoch {
    (0..n).fold(FrameEpoch::ZERO, |epoch, _| epoch.next())
}

pub(super) fn frame(at: Attached, epoch: u64) -> RasterCommand {
    let frame_epoch = self::epoch(epoch);
    RasterCommand::Frame {
        slot: at.slot,
        snapshot: SceneSnapshot::new(
            FrameStamp::new(at.address, frame_epoch, at.generation),
            DamageRegion::Unchanged,
            Scene::default(),
        ),
    }
}

/// The settlements the thread wrote for `slot`, waiting on the owner's wake
/// for the first.
fn settled(thread: &Thread, slot: SlotId) -> Vec<RasterOutcome> {
    let started = Instant::now();
    let mut settled = Vec::new();
    while thread.sender.drain_outcomes(slot, &mut settled) == 0 {
        let left = PATIENCE.saturating_sub(started.elapsed());
        thread
            .woken
            .recv_timeout(left)
            .expect("the raster thread wakes its owner once a frame settles");
    }
    settled
}

/// A send wakes the thread, its frame settles into the owner's record and the
/// owner is woken; a stop takes the slot down and later sends come back.
///
/// Red-check: without the ring in `RasterSender::send` no ring wakes the thread,
/// and a frame sent once it waits is never drawn.
/// ```diff
/// src/executor/sender.rs
///      if sent.is_ok() {
/// -        self.shared.ring();
///      }
/// ```
#[test]
fn a_send_wakes_the_raster_thread_and_its_frame_settles_for_the_owner() {
    let mut thread = spawn();
    let at = attach(&thread.sender);
    for epoch in 1..=3 {
        thread
            .sender
            .send(frame(at, epoch))
            .expect("the frame is accepted");
        let settled = settled(&thread, at.slot);
        assert_eq!(settled.len(), 1);
        assert_eq!(settled[0].status, FrameStatus::Presented);
    }
    assert_eq!(
        thread
            .handle
            .shutdown(WEDGED_AFTER)
            .map(|()| thread.handle.health()),
        Ok(ExecutorHealth::ShutDown)
    );
    assert_eq!(
        thread
            .sender
            .slot_status(at.slot)
            .map(|record| record.phase),
        Some(SlotPhase::Detached),
        "the stop takes every slot down"
    );
    assert!(matches!(
        thread.sender.send(frame(at, 4)),
        Err(RasterSendError::Gone(_))
    ));
}

/// A slot on the raster thread holds two settlements undrained, so one frame
/// presents while the owner builds the next (ADR-0305 §5); a third waits for
/// the owner's drain, which wakes the thread to render it.
///
/// Red-check: at the inline depth the second frame waits for a drain that
/// never comes; without the ring in `drain_outcomes` the third frame waits
/// for a send that never comes. The second break rests on the pause after the
/// trim: a drain that lands inside the turn holding the third frame lets
/// that turn render it; the assertions hold either way.
/// ```diff
/// src/executor/shared.rs
/// -            THREADED_DEPTH,
/// +            THREADED_DEPTH.min(INLINE_DEPTH),
/// ```
/// ```diff
/// src/executor/sender.rs
///      // A full ring held the slot's next frame: a raster thread may start it.
/// -    self.shared.ring();
/// ```
#[test]
fn a_raster_thread_slot_renders_two_frames_before_the_owner_drains() {
    let thread = spawn();
    let at = attach(&thread.sender);
    let undrained = |count: usize| {
        thread
            .sender
            .slot_status(at.slot)
            .is_some_and(|record| record.undrained == count)
    };
    thread.sender.send(frame(at, 1)).expect("accepted");
    eventually("rendered the first frame", || undrained(1));
    thread.sender.send(frame(at, 2)).expect("accepted");
    eventually("rendered the second frame undrained", || undrained(2));
    thread.sender.send(frame(at, 3)).expect("accepted");
    // A trim sent after the frame is reclaimed in a turn that started after
    // the frame was in the inbox; that turn holds the frame behind the full
    // ring. The pause lets it end, so the drain's ring is the only one left.
    thread
        .sender
        .send(RasterCommand::Trim(MemoryPressureLevel::Moderate))
        .expect("accepted");
    eventually("turned after the third frame", || {
        thread
            .backend
            .calls()
            .iter()
            .any(|call| matches!(call, SlotCall::Reclaim(_)))
    });
    let_wait_begin(Duration::from_millis(100));
    assert_eq!(
        thread.backend.renders().len(),
        2,
        "a full ring holds the frame"
    );
    let mut drained = Vec::new();
    let asked = Instant::now();
    assert_eq!(thread.sender.drain_outcomes(at.slot, &mut drained), 2);
    eventually("rendered the held frame once drained", || undrained(1));
    // An idle thread wakes by itself in the end, to give its memory back.
    assert!(
        asked.elapsed() < PATIENCE / 2,
        "the drain itself wakes the thread"
    );
    assert_eq!(thread.backend.renders().len(), 3);
}

/// A lost device is rebuilt when its backoff ends, with no send to wake the
/// thread: the thread waits for the rebuild's due time, not only for a ring.
///
/// Red-check: with the thread waiting for a ring alone, the device stays
/// `Rebuilding` after its first failed rebuild.
/// ```diff
/// src/executor/thread.rs
/// -        shared.wait_for_ring([due, tick, idle, snapshot].into_iter().flatten().min());
/// +        let _ = (due, tick, idle, snapshot);
/// +        shared.wait_for_ring(None);
/// ```
#[test]
fn a_raster_thread_rebuilds_a_lost_device_when_its_backoff_ends() {
    let (wake, woken) = mpsc::channel();
    let backend = ScriptedSlots::new();
    let (handle, sender) = RasterExecutor::spawn(
        backend.clone(),
        Arc::new(flui_foundation::SystemClock),
        move || {
            let _told = wake.send(());
        },
        None,
    )
    .expect("the raster thread starts");
    let thread = Thread {
        handle,
        sender,
        backend,
        woken,
    };
    let at = attach(&thread.sender);
    thread
        .backend
        .script_rebuild(ScriptedAnswer::Fail(Error::NoSupportedGpu {
            tried: Vec::new(),
        }));
    thread.backend.lose_device();
    // One send, so the thread turns and meets the loss.
    thread.sender.send(frame(at, 1)).expect("accepted");
    eventually("rebuilt the device after its backoff", || {
        thread.sender.device().health == DeviceHealth::Healthy
            && thread
                .backend
                .calls()
                .iter()
                .filter(|call| matches!(call, SlotCall::RebuildDevice))
                .count()
                == 2
    });
}

/// A detach the thread does not answer in time marks the executor died:
/// every send comes back, the owner can take why, as it takes a device's
/// failure, and dropping the handle no longer waits for the wedged thread
/// (ADR-0305 §9). The frame queued behind the wedged render settles failed
/// only after that render settled, so the slot's settlements stay in order
/// and the render's answer folds no record.
///
/// Red-check: without `ExecutorHandle::die` the executor still reads
/// `Running`; with the handle's drop waiting again it takes another
/// `WEDGED_AFTER`.
/// ```diff
/// src/executor/thread.rs
/// -        self.shared.die(ExecutorFailure::Wedged { waited });
/// -        self.shared
/// -            .death()
/// -            .expect("BUG: a died executor keeps its cause")
/// +        ExecutorFailure::Wedged { waited }
/// ```
/// ```diff
/// src/executor/thread.rs
/// -        if let Some(death) = self.shared.death() {
/// +        if let Some(death) = self.shared.death().filter(|_| false) {
///              self.shared.shutdown();
/// ```
#[test]
fn a_raster_thread_that_does_not_answer_a_detach_dies_at_its_deadline() {
    let thread = spawn();
    let at = attach(&thread.sender);
    let hold = thread.backend.hold_next_render();
    thread.sender.send(frame(at, 1)).expect("accepted");
    assert!(
        hold.has_begun_within(PATIENCE),
        "the thread starts the render"
    );
    // Pending behind the held render, in the slot's inbox.
    thread.sender.send(frame(at, 2)).expect("accepted");
    let waited = Duration::from_millis(50);
    assert_eq!(
        thread.handle.detach(&thread.sender, at.slot, waited),
        Err(ExecutorFailure::Wedged { waited })
    );
    assert_eq!(thread.handle.health(), ExecutorHealth::Died);
    assert_eq!(thread.sender.health(), ExecutorHealth::Died);
    assert!(matches!(
        thread.sender.send(frame(at, 3)),
        Err(RasterSendError::Gone(_))
    ));
    let mut settled = Vec::new();
    thread.sender.drain_outcomes(at.slot, &mut settled);
    assert_eq!(
        settled,
        Vec::new(),
        "the queued frame waits for the render the wedged thread holds"
    );
    assert_eq!(
        thread.sender.take_executor_failure(),
        Some(ExecutorFailure::Wedged { waited })
    );
    let asked = Instant::now();
    assert_eq!(
        thread.handle.detach(&thread.sender, at.slot, WEDGED_AFTER),
        Err(ExecutorFailure::Wedged { waited }),
        "a dead executor answers the cause it died of"
    );
    assert!(
        asked.elapsed() < WEDGED_AFTER / 2,
        "a dead executor answers at once"
    );
    let Thread { handle, sender, .. } = thread;
    let dropped = Instant::now();
    drop(handle);
    assert!(
        dropped.elapsed() < WEDGED_AFTER / 2,
        "a dead executor's handle does not wait for its thread again"
    );
    // The render answers late and settles; the queued frame left with the
    // slot's detach, which needs no settlement (its presentation went).
    hold.release();
    eventually("settled the render", || {
        sender.drain_outcomes(at.slot, &mut settled);
        sender
            .slot_status(at.slot)
            .is_none_or(|record| record.in_flight == 0)
    });
    assert_eq!(
        settled
            .iter()
            .map(|settlement| (settlement.epoch, settlement.status))
            .collect::<Vec<_>>(),
        vec![(epoch(1), FrameStatus::Presented)],
        "the render's answer is the slot's only settlement"
    );
}

/// When the executor dies of another slot's detach while a render holds
/// this slot, this slot's queued frame settles failed only after that
/// render's own settlement: the slot's settlements stay in order, so the
/// render's answer folds no record and is not stale (ADR-0305 §9). A frame
/// pending in a slot no render holds settles failed at once, unless the
/// owner detached that slot: its frame leaves with its presentation.
///
/// Red-check: with the owner settling every pending inbox frame at the
/// death, the queued frame settles while the render still holds the slot,
/// ahead of it.
/// ```diff
/// src/executor/sender.rs
/// -                let behind_a_render = state.in_flight > 1;
/// +                let behind_a_render = false;
/// ```
#[test]
fn a_frame_queued_behind_a_wedged_render_settles_after_it() {
    let thread = spawn();
    let wedged = attach(&thread.sender);
    let other = attach(&thread.sender);
    let idle = attach(&thread.sender);
    let hold = thread.backend.hold_next_render();
    thread.sender.send(frame(wedged, 1)).expect("accepted");
    assert!(
        hold.has_begun_within(PATIENCE),
        "the thread starts the render"
    );
    thread.sender.send(frame(wedged, 2)).expect("accepted");
    thread.sender.send(frame(idle, 1)).expect("accepted");
    thread.sender.send(frame(other, 1)).expect("accepted");
    let waited = Duration::from_millis(50);
    assert_eq!(
        thread.handle.detach(&thread.sender, other.slot, waited),
        Err(ExecutorFailure::Wedged { waited })
    );
    let mut settled = Vec::new();
    thread.sender.drain_outcomes(wedged.slot, &mut settled);
    assert_eq!(
        settled,
        Vec::new(),
        "the queued frame waits for the render the wedged thread holds"
    );
    let mut other_settled = Vec::new();
    thread.sender.drain_outcomes(other.slot, &mut other_settled);
    assert_eq!(
        other_settled,
        Vec::new(),
        "the detached slot's frame leaves with its presentation, unsettled"
    );
    let mut idle_settled = Vec::new();
    thread.sender.drain_outcomes(idle.slot, &mut idle_settled);
    assert_eq!(
        idle_settled
            .iter()
            .map(|settlement| (settlement.epoch, settlement.status))
            .collect::<Vec<_>>(),
        vec![(epoch(1), FrameStatus::Failed)],
        "a frame no render holds settles failed at the death"
    );
    hold.release();
    eventually("settled both frames", || {
        thread.sender.drain_outcomes(wedged.slot, &mut settled);
        settled.len() >= 2
    });
    assert_eq!(
        settled
            .iter()
            .map(|settlement| (settlement.epoch, settlement.status))
            .collect::<Vec<_>>(),
        vec![
            (epoch(1), FrameStatus::Presented),
            (epoch(2), FrameStatus::Failed),
        ],
        "the slot's frames settle in the order they were sent"
    );
    // The stop's own detach of the given-up slot ends the dead executor's
    // work on it: whatever it did to that slot's frame is done by then.
    eventually("detached the given-up slot", || {
        thread
            .sender
            .slot_status(other.slot)
            .is_none_or(|record| record.phase == SlotPhase::Detached)
    });
    thread.sender.drain_outcomes(other.slot, &mut other_settled);
    assert_eq!(
        other_settled,
        Vec::new(),
        "a dead executor renders no frame after the held render returns"
    );
}

/// An executor that dies while a slot's resize is wedged does not render
/// that slot's frame once the resize returns: the frame settles failed, and
/// the window the owner gave up gets no present (ADR-0305 §9).
///
/// Red-check: without the health check before the render in `Turn::draw`, the
/// frame settles as not shown in place of failed.
/// ```diff
/// src/executor/turn.rs
/// -        if self.died() {
/// +        if self.died() && false {
/// ```
#[test]
fn a_frame_whose_resize_the_executor_died_during_is_not_rendered() {
    let thread = spawn();
    let busy = attach(&thread.sender);
    let resized = attach(&thread.sender);
    let other = attach(&thread.sender);
    // The thread is held in another slot's render while the resize and its
    // frame queue, so one service takes both.
    let render = thread.backend.hold_next_render();
    thread.sender.send(frame(busy, 1)).expect("accepted");
    assert!(
        render.has_begun_within(PATIENCE),
        "the thread starts the render"
    );
    let SendOutcome::Configured(generation) = thread
        .sender
        .send(RasterCommand::Configure {
            slot: resized.slot,
            change: SlotChange::Size(DeviceSize::new(16, 16)),
        })
        .expect("accepted")
    else {
        panic!("a positive size mints a generation");
    };
    let resized = Attached {
        generation,
        ..resized
    };
    // The frame carries a texture upload, the call after the resize.
    let registry = flui_layer::TextureRegistry::new(Arc::new(|| {}));
    let texture = registry.register().expect("an id is left");
    texture.submit_frame(flui_painting::paint::Image::from_rgba8(
        1,
        1,
        vec![9, 9, 9, 255],
    ));
    let RasterCommand::Frame { slot, snapshot } = frame(resized, 1) else {
        unreachable!("BUG: frame() builds a frame");
    };
    thread
        .sender
        .send(RasterCommand::Frame {
            slot,
            snapshot: snapshot.textures(registry.take_updates()),
        })
        .expect("accepted");
    let resize = thread.backend.hold_next_resize();
    render.release();
    assert!(
        resize.has_begun_within(PATIENCE),
        "the thread starts the resize"
    );
    let waited = Duration::from_millis(50);
    assert_eq!(
        thread.handle.detach(&thread.sender, other.slot, waited),
        Err(ExecutorFailure::Wedged { waited })
    );
    resize.release();
    let mut settled = Vec::new();
    eventually("settled the resized slot's frame", || {
        thread.sender.drain_outcomes(resized.slot, &mut settled);
        !settled.is_empty()
    });
    assert_eq!(
        settled
            .iter()
            .map(|settlement| (settlement.epoch, settlement.status))
            .collect::<Vec<_>>(),
        vec![(epoch(1), FrameStatus::Failed)],
        "the frame settles failed"
    );
    assert!(
        thread
            .backend
            .renders()
            .iter()
            .all(|(slot, _)| *slot != resized.slot),
        "the dead executor presents nothing to the slot"
    );
    let calls = thread.backend.calls();
    let resize_at = calls
        .iter()
        .position(|call| matches!(call, SlotCall::Resize(slot, _) if *slot == resized.slot))
        .expect("the resize ran");
    assert!(
        calls[resize_at + 1..]
            .iter()
            .all(|call| matches!(call, SlotCall::Detach(_))),
        "after the call it died during, the executor only takes its slots down: {calls:?}"
    );
}

/// An executor that dies while a render holds its slot asks the backend for nothing more once the
/// render returns, whatever it answers: not what the frame left out or was presented with, not for
/// a GPU time, and not to tell a window the owner gave up that nothing was presented (ADR-0305 §9).
/// The frame settles all the same.
///
/// Red-check: contain the calls after the draw without asking whether the executor lives, and the
/// first of them panics into the settlement.
/// ```diff
/// src/executor/turn.rs
/// -        let answer = self
/// -            .shared
/// -            .ask_backend(&mut caught, || call(self.backend, self.slot.id));
/// +        let answer = caught.contain(|| call(self.backend, self.slot.id));
/// ```
#[test]
fn a_dead_executor_asks_nothing_about_the_render_it_died_during() {
    type Answer = fn() -> ScriptedAnswer;
    let rows: [(Answer, FrameStatus); 4] = [
        (
            || ScriptedAnswer::Answer(PresentOutcome::Presented),
            FrameStatus::Presented,
        ),
        (
            || ScriptedAnswer::Answer(PresentOutcome::NoDamage),
            FrameStatus::NoPresent,
        ),
        (
            || ScriptedAnswer::Fail(Error::DeviceLost),
            FrameStatus::DeviceLost,
        ),
        (|| ScriptedAnswer::Panic, FrameStatus::Retry),
    ];
    for (answer, status) in rows {
        let thread = spawn();
        let wedged = attach(&thread.sender);
        let other = attach(&thread.sender);
        // Each call after the render would leave a panic or an answer behind.
        thread.backend.script_render(answer());
        thread.backend.panic_in_next_owes_redraw();
        thread.backend.panic_in_next_lose_device();
        thread.backend.panic_in_next_present_grant();
        thread.backend.panic_taking_gpu_time(wedged.slot);
        thread.backend.leave_an_entry_out("an entry was left out");
        thread
            .backend
            .report_counters(Some(RasterCounters::default()));
        let hold = thread.backend.hold_next_render();
        thread.sender.send(frame(wedged, 1)).expect("accepted");
        assert!(
            hold.has_begun_within(PATIENCE),
            "the thread starts the render"
        );
        let waited = Duration::from_millis(50);
        assert_eq!(
            thread.handle.detach(&thread.sender, other.slot, waited),
            Err(ExecutorFailure::Wedged { waited })
        );
        hold.release();
        let mut settled = Vec::new();
        eventually("settled the wedged frame", || {
            thread.sender.drain_outcomes(wedged.slot, &mut settled);
            !settled.is_empty()
        });
        let [settled] = settled[..] else {
            panic!("one frame was sent: {settled:?}");
        };
        assert_eq!(settled.status, status);
        assert_eq!(
            settled.panicked,
            status == FrameStatus::Retry,
            "{status:?}: only the render itself may panic"
        );
        assert_eq!(settled.counters, None, "{status:?}");
        assert!(
            thread.sender.take_left_out_panic(wedged.slot).is_none(),
            "{status:?}: the backend was asked what the frame left out"
        );
        // The stop's detach of the other slot ends what the executor does.
        eventually("detached the other slot", || {
            thread
                .sender
                .slot_status(other.slot)
                .is_none_or(|record| record.phase == SlotPhase::Detached)
        });
        let calls = thread.backend.calls();
        let render_at = calls
            .iter()
            .position(|call| matches!(call, SlotCall::Render(..)))
            .expect("the render ran");
        assert!(
            !calls[render_at + 1..].is_empty()
                && calls[render_at + 1..]
                    .iter()
                    .all(|call| matches!(call, SlotCall::Detach(_))),
            "{status:?}: after the call it died during, the executor only takes its slots down: \
             {calls:?}"
        );
    }
}

/// An executor that dies while a memory budget holds it reclaims nothing once the budget is set,
/// though a trim was asked for meanwhile (ADR-0305 §9).
///
/// Red-check: contain the reclaim without asking whether the executor lives.
/// ```diff
/// src/executor.rs
/// -            self.shared
/// -                .ask_backend(&mut first, || self.backend.reclaim(level));
/// +            first.contain(|| self.backend.reclaim(level));
/// ```
#[test]
fn an_executor_that_died_on_a_memory_budget_reclaims_nothing() {
    let thread = spawn();
    let at = attach(&thread.sender);
    let hold = thread.backend.hold_next_memory_budget();
    thread
        .sender
        .send(RasterCommand::SetMemoryBudget(Some(1)))
        .expect("accepted");
    assert!(hold.has_begun_within(PATIENCE), "the budget is being set");
    thread
        .sender
        .send(RasterCommand::Trim(MemoryPressureLevel::Critical))
        .expect("accepted");
    let waited = Duration::from_millis(50);
    assert_eq!(
        thread.handle.detach(&thread.sender, at.slot, waited),
        Err(ExecutorFailure::Wedged { waited })
    );
    hold.release();
    eventually("stopped", || {
        thread
            .sender
            .slot_status(at.slot)
            .is_none_or(|record| record.phase == SlotPhase::Detached)
    });
    let calls = thread.backend.calls();
    assert!(
        !calls
            .iter()
            .any(|call| matches!(call, SlotCall::Reclaim(_))),
        "a dead executor reclaims nothing: {calls:?}"
    );
}

/// The owner's clock, whose reads wait while its gate is shut.
#[derive(Debug, Default)]
struct HeldClock {
    time: ManualClock,
    gate: Gate,
    reads: std::sync::atomic::AtomicUsize,
}

impl flui_foundation::MonotonicClock for HeldClock {
    fn now(&self) -> web_time::Instant {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.gate.pass();
        self.time.now()
    }

    fn epoch(&self) -> web_time::Instant {
        self.time.epoch()
    }
}

/// An executor that dies while the owner's clock holds it, between finding its device lost and
/// asking for another, asks for none (ADR-0305 §9).
///
/// Red-check: ask for the device whenever one is due.
/// ```diff
/// src/executor.rs
/// -        if self.shared.work_goes_on() && self.rebuilds.is_due(now) {
/// +        if self.rebuilds.is_due(now) {
/// ```
#[test]
fn an_executor_that_died_at_the_clock_asks_for_no_device() {
    let clock = Arc::new(HeldClock::default());
    let backend = ScriptedSlots::new();
    let (handle, sender) =
        RasterExecutor::spawn(backend.clone(), Arc::clone(&clock) as _, || {}, None)
            .expect("the raster thread starts");
    let at = attach(&sender);
    eventually("attached the slot", || {
        sender
            .slot_status(at.slot)
            .is_some_and(|record| record.phase == SlotPhase::Attached)
    });
    // The attach's turn may still be reading the clock.
    let_wait_begin(Duration::from_millis(50));
    backend.hold_device_requests();
    backend.lose_device();
    clock.gate.shut();
    let reads = clock.reads.load(Ordering::SeqCst);
    sender.send(frame(at, 1)).expect("accepted");
    eventually("read the clock", || {
        clock.reads.load(Ordering::SeqCst) > reads
    });
    let waited = Duration::from_millis(50);
    assert_eq!(
        handle.detach(&sender, at.slot, waited),
        Err(ExecutorFailure::Wedged { waited })
    );
    clock.gate.open();
    eventually("detached the slot", || {
        sender
            .slot_status(at.slot)
            .is_none_or(|record| record.phase == SlotPhase::Detached)
    });
    assert_eq!(backend.held_device_requests(), 0);
}

/// A turn's panic outside a slot's command (here the host's wake) is
/// contained on the raster thread and reaches the owner as a failure it
/// reports; the thread serves on.
///
/// Red-check: without the containment in `serve` the thread unwinds, and the
/// executor reads died.
/// ```diff
/// src/executor/thread.rs
/// -        let _outcome = caught.contain(|| executor.step());
/// +        let _outcome = executor.step();
/// ```
#[test]
fn a_panic_in_the_hosts_wake_reaches_the_owner_and_the_thread_serves_on() {
    flui_foundation::panic::location::install_hook();
    let panicked = Arc::new(AtomicBool::new(false));
    let (wake, woken) = mpsc::channel();
    let first = Arc::clone(&panicked);
    let (handle, sender, backend) = spawn_with(move || {
        assert!(
            first.swap(true, Ordering::SeqCst),
            "the first wake fails on purpose"
        );
        let _told = wake.send(());
    });
    let thread = Thread {
        handle,
        sender,
        backend,
        woken,
    };
    let at = attach(&thread.sender);
    thread.sender.send(frame(at, 1)).expect("accepted");
    let mut failure = None;
    eventually("handed the wake's panic over", || {
        failure = thread.sender.take_executor_failure();
        failure.is_some()
    });
    let told = failure.as_ref().map(ToString::to_string);
    let Some(ExecutorFailure::TurnPanicked { message, location }) = failure else {
        panic!("a turn's panic is reported as one: {failure:?}");
    };
    assert!(
        message.contains("the first wake fails on purpose"),
        "the panic's own text reaches the owner: {message}"
    );
    // Its text names a line in a debug build alone (ADR-0537).
    assert_eq!(
        location
            .as_ref()
            .map(flui_foundation::panic::PanicLocation::file),
        cfg!(debug_assertions).then_some(file!())
    );
    let place = location.map_or_else(String::new, |place| format!(" at {place}"));
    assert_eq!(
        told,
        Some(format!("a raster turn panicked{place}: {message}"))
    );
    assert_eq!(thread.sender.health(), ExecutorHealth::Running);
    let _first = settled(&thread, at.slot);
    thread.sender.send(frame(at, 2)).expect("accepted");
    assert_eq!(
        settled(&thread, at.slot)
            .iter()
            .map(|settlement| settlement.status)
            .collect::<Vec<_>>(),
        vec![FrameStatus::Presented]
    );
}

/// A panic in a turn that settles nothing (here a trim's reclaim) still wakes
/// the owner once the failure is there to take, since the turn's own wake
/// never ran.
///
/// Red-check: without the wake after `hand_over` in `serve`, no wake comes and
/// the owner never learns of the panic until something else settles.
/// ```diff
/// src/executor/thread.rs
/// -        if std::mem::take(&mut owed) {
/// +        if std::mem::take(&mut owed) && false {
/// ```
#[test]
fn a_panic_in_a_turn_that_settles_nothing_wakes_the_owner() {
    let thread = spawn();
    let _at = attach(&thread.sender);
    thread.backend.script_reclaim(ScriptedAnswer::Panic);
    thread
        .sender
        .send(RasterCommand::Trim(MemoryPressureLevel::Critical))
        .expect("accepted");
    thread
        .woken
        .recv_timeout(PATIENCE)
        .expect("the owner is woken for the turn's panic");
    let failure = thread.sender.take_executor_failure();
    let Some(ExecutorFailure::TurnPanicked { message, .. }) = failure else {
        panic!("the reclaim's panic is reported: {failure:?}");
    };
    assert!(message.contains("scripted reclaim panic"), "{message}");
    assert_eq!(thread.sender.health(), ExecutorHealth::Running);
}

/// The owner's clock, panicking on every read and counting the reads.
#[derive(Debug, Default)]
struct BrokenClock {
    reads: std::sync::atomic::AtomicUsize,
}

impl flui_foundation::MonotonicClock for BrokenClock {
    fn now(&self) -> web_time::Instant {
        self.reads.fetch_add(1, Ordering::SeqCst);
        panic!("the clock fails on purpose");
    }

    fn epoch(&self) -> web_time::Instant {
        panic!("the clock fails on purpose");
    }
}

/// A clock that panics is the owner's failure, not the thread's: the first
/// read is contained and reported, the thread serves, and a lost device's
/// rebuild, which the clock can no longer pace, does not spin the thread on
/// it. The owner is woken once a failure is held, the first read's included.
///
/// Red-check: without the containment of the first read the thread never
/// builds its executor, and the attach is never applied; without the wake
/// for a failure held before the first turn, the owner is never woken; with
/// `rebuild_due_in` answering a zero wait for a clock that panics, the thread
/// turns in a loop and the reads climb.
/// ```diff
/// src/executor/thread.rs
/// -            let read_at = first_read
/// -                .contain(|| clock.now())
/// -                .unwrap_or_else(web_time::Instant::now);
/// +            let read_at = clock.now();
/// ```
/// ```diff
/// src/executor/thread.rs
/// -            let owed = hand_over(first_read, &served);
/// +            let owed = hand_over(first_read, &served) && false;
/// ```
/// ```diff
/// src/executor/thread.rs
///      let due = shared.device().snapshot.retry_at?;
///      let mut caught = FirstPanic::new();
///      let now = caught.contain(|| executor.clock.now());
///      *owed |= hand_over(caught, shared);
/// -    Some(due.saturating_duration_since(now?))
/// +    Some(now.map_or(Duration::ZERO, |now| due.saturating_duration_since(now)))
/// ```
#[test]
fn a_clock_that_panics_is_reported_and_does_not_spin_the_raster_thread() {
    let clock = Arc::new(BrokenClock::default());
    let (wake, woken) = mpsc::channel();
    let backend = ScriptedSlots::new();
    let (handle, sender) = RasterExecutor::spawn(
        backend.clone(),
        Arc::clone(&clock) as _,
        move || {
            let _told = wake.send(());
        },
        None,
    )
    .expect("the raster thread starts");
    let thread = Thread {
        handle,
        sender,
        backend,
        woken,
    };
    let at = attach(&thread.sender);
    thread
        .woken
        .recv_timeout(PATIENCE)
        .expect("the owner is woken for the first read's panic");
    let failure = thread.sender.take_executor_failure();
    let Some(ExecutorFailure::TurnPanicked { message, .. }) = failure else {
        panic!("the clock's panic is reported: {failure:?}");
    };
    assert!(message.contains("the clock fails on purpose"), "{message}");
    // The first rebuild fails, so the next one waits on a backoff the clock
    // would pace.
    thread
        .backend
        .script_rebuild(ScriptedAnswer::Fail(Error::NoSupportedGpu {
            tried: Vec::new(),
        }));
    thread.backend.lose_device();
    thread.sender.send(frame(at, 1)).expect("accepted");
    eventually("published the loss", || {
        thread.sender.device().health != DeviceHealth::Healthy
    });
    // Time for the turn that published the loss to end and the thread to
    // wait; a thread that spins reads the clock thousands of times by then.
    let_wait_begin(Duration::from_millis(50));
    let settled = clock.reads.load(Ordering::SeqCst);
    stay_quiet_for(Duration::from_millis(100));
    let later = clock.reads.load(Ordering::SeqCst);
    assert!(
        later <= settled + 2,
        "the thread waits for a ring, not on the clock: {settled} reads, then {later}"
    );
    assert_eq!(thread.sender.health(), ExecutorHealth::Running);
}

/// A turn's panic the owner has not taken yet does not hide a later death:
/// the owner takes the panic, then the cause the executor died of, once.
///
/// Red-check: with the death read only from the held failure, the second take
/// answers `None` and the owner never learns the executor died.
/// ```diff
/// src/executor/shared.rs
/// -        if held.is_none() {
/// +        if held.is_none() && false {
/// ```
#[test]
fn a_held_panic_does_not_hide_the_executors_death() {
    let thread = spawn();
    let at = attach(&thread.sender);
    thread.backend.script_reclaim(ScriptedAnswer::Panic);
    thread
        .sender
        .send(RasterCommand::Trim(MemoryPressureLevel::Critical))
        .expect("accepted");
    thread
        .woken
        .recv_timeout(PATIENCE)
        .expect("the owner is woken for the turn's panic");
    let hold = thread.backend.hold_next_render();
    thread.sender.send(frame(at, 1)).expect("accepted");
    assert!(
        hold.has_begun_within(PATIENCE),
        "the thread starts the render"
    );
    let waited = Duration::from_millis(50);
    assert_eq!(
        thread.handle.detach(&thread.sender, at.slot, waited),
        Err(ExecutorFailure::Wedged { waited })
    );
    assert!(matches!(
        thread.sender.take_executor_failure(),
        Some(ExecutorFailure::TurnPanicked { .. })
    ));
    assert_eq!(
        thread.sender.take_executor_failure(),
        Some(ExecutorFailure::Wedged { waited })
    );
    assert_eq!(thread.sender.take_executor_failure(), None, "reported once");
    let Thread { handle, .. } = thread;
    drop(handle);
    hold.release();
}

/// A panic while the thread stops (here a slot's detach) settles nothing, yet
/// wakes the owner, and reaches it as the turns' panics do.
///
/// Red-check: without the wake on the stop path the owner is never woken for
/// it.
/// ```diff
/// src/executor/thread.rs
/// -    if shared.note_step() || owed {
/// +    if (shared.note_step() || owed) && false {
/// ```
#[test]
fn a_panic_in_the_stop_wakes_the_owner_and_reaches_it() {
    let mut thread = spawn();
    let _at = attach(&thread.sender);
    thread.backend.script_detach(ScriptedAnswer::Panic);
    assert_eq!(thread.handle.shutdown(WEDGED_AFTER), Ok(()));
    thread
        .woken
        .recv_timeout(PATIENCE)
        .expect("the owner is woken for the stop's panic");
    let failure = thread.sender.take_executor_failure();
    let Some(ExecutorFailure::TurnPanicked { message, .. }) = failure else {
        panic!("the detach's panic is reported: {failure:?}");
    };
    assert!(message.contains("scripted detach panic"), "{message}");
}

/// The owner's clock, whose first read waits for its gate and then panics.
#[derive(Debug, Default)]
struct GatedClock {
    gate: Gate,
}

impl flui_foundation::MonotonicClock for GatedClock {
    fn now(&self) -> web_time::Instant {
        self.gate.pass();
        panic!("the gated clock fails on purpose");
    }

    fn epoch(&self) -> web_time::Instant {
        panic!("the gated clock fails on purpose");
    }
}

/// A failure held before the first turn still wakes the owner when the stop
/// comes before that turn.
///
/// Red-check: without the stop path's wake for a failure owed from before the
/// first turn, the owner is never woken for the first read's panic.
/// ```diff
/// src/executor/thread.rs
/// -    let owed = hand_over(caught, shared) || owed;
/// +    let owed = hand_over(caught, shared);
/// ```
#[test]
fn a_failure_held_before_a_stop_that_comes_first_wakes_the_owner() {
    let clock = Arc::new(GatedClock::default());
    clock.gate.shut();
    let (wake, woken) = mpsc::channel();
    let (mut handle, sender) = RasterExecutor::spawn(
        ScriptedSlots::new(),
        Arc::clone(&clock) as _,
        move || {
            let _told = wake.send(());
        },
        None,
    )
    .expect("the raster thread starts");
    let stopping = std::thread::spawn(move || handle.shutdown(WEDGED_AFTER));
    eventually("saw the stop", || {
        sender.health() == ExecutorHealth::ShutDown
    });
    clock.gate.open();
    assert_eq!(stopping.join().expect("the stop returns"), Ok(()));
    woken
        .recv_timeout(PATIENCE)
        .expect("the owner is woken for the first read's panic");
    assert!(matches!(
        sender.take_executor_failure(),
        Some(ExecutorFailure::TurnPanicked { .. })
    ));
}

/// A capture whose destructor blocks until its gate opens.
struct BlockingDrop(Arc<Gate>);

impl Drop for BlockingDrop {
    fn drop(&mut self) {
        self.0.pass();
    }
}

/// The host's wake is dropped on the raster thread before the stop is told,
/// so a destructor that blocks there falls under the stop's deadline instead
/// of holding the owner in a join.
///
/// Red-check: with the wake dropped after the thread tells the stop, the
/// stop answers `Ok` only once the destructor ends.
/// ```diff
/// src/executor/thread.rs
/// -            let mut released = FirstPanic::new();
/// -            released.contain(move || drop(wake));
/// -            let _held = hand_over(released, &served);
/// -            drop(told);
/// +            drop(told);
/// +            drop(wake);
/// ```
#[test]
fn a_wake_whose_destructor_blocks_does_not_hold_the_stop_past_its_deadline() {
    let gate = Arc::new(Gate::default());
    gate.shut();
    let blocking = BlockingDrop(Arc::clone(&gate));
    let (mut handle, _sender) = RasterExecutor::spawn(
        ScriptedSlots::new(),
        Arc::new(ManualClock::new()),
        move || {
            let _held = &blocking;
        },
        None,
    )
    .expect("the raster thread starts");
    let waited = Duration::from_millis(50);
    let asked = Instant::now();
    assert_eq!(
        handle.shutdown(waited),
        Err(ExecutorFailure::Wedged { waited })
    );
    assert!(
        asked.elapsed() < WEDGED_AFTER,
        "the stop keeps its deadline"
    );
    gate.open();
}

/// The owner waits for the thread's answer to an attach: an attach the
/// backend takes leaves the slot attached, one it refuses leaves it refused
/// with the reason to take, each before the wait returns.
///
/// Red-check: answer `ExecutorHandle::await_attach` at once and the record
/// is still `Attaching` when it returns.
/// ```diff
/// src/executor/thread.rs
/// -            if answered {
/// +            if answered || true {
/// ```
#[test]
fn the_owner_waits_for_the_threads_answer_to_an_attach() {
    for refused in [false, true] {
        let thread = spawn();
        // Held, so the attach cannot be answered before the wait begins.
        let held = thread.backend.hold_next_render();
        let first = attach(&thread.sender);
        thread
            .sender
            .send(frame(first, 1))
            .expect("the frame is accepted");
        assert!(held.has_begun_within(PATIENCE), "the thread renders");
        if refused {
            thread
                .backend
                .script_attach(ScriptedAnswer::Fail(Error::surface_creation(
                    std::io::Error::other("scripted refusal"),
                )));
        }
        let slot = thread.sender.mint_slot().expect("a slot id is left");
        thread
            .sender
            .send(attach_command(slot, 2))
            .expect("the attach is accepted");
        let release = std::thread::spawn(move || {
            let_wait_begin(Duration::from_millis(50));
            held.release();
        });
        thread
            .handle
            .await_attach(&thread.sender, slot, WEDGED_AFTER)
            .expect("the thread answers within the deadline");
        let phase = thread.sender.slot_status(slot).expect("held").phase;
        assert_eq!(
            phase,
            if refused {
                SlotPhase::Refused
            } else {
                SlotPhase::Attached
            },
            "refused: {refused}"
        );
        assert_eq!(
            thread.sender.take_failure(slot).is_some(),
            refused,
            "refused: {refused}"
        );
        release.join().expect("the release thread ends");
    }
}

/// A window's surface goes back to the platform once the thread let go of it: the owner's
/// wait outlasts a frame the thread is in the middle of, whether the owner sent the release
/// itself or leaves it to the wait, and the slot takes another surface afterwards. A
/// thread that does not get on is given up at the deadline, as for a detach.
///
/// Red-check: answer `ExecutorHandle::release` once the record reads `Released`, and the wait
/// for a release already sent ends with the frame still in the thread's hands.
/// ```diff
/// src/executor/thread.rs
/// -            let let_go = !on_its_way && record.surface.state == SurfaceState::Released;
/// +            let let_go = record.surface.state == SurfaceState::Released;
/// ```
#[test]
fn the_owner_waits_for_the_thread_to_let_go_of_a_surface() {
    for sent_before in [false, true] {
        let thread = spawn();
        let at = attach(&thread.sender);
        let held = thread.backend.hold_next_render();
        thread
            .sender
            .send(frame(at, 1))
            .expect("the frame is accepted");
        assert!(held.has_begun_within(PATIENCE), "the thread renders");
        if sent_before {
            thread
                .sender
                .send(RasterCommand::Release { slot: at.slot })
                .expect("the release is accepted");
        }
        let let_go = Arc::new(AtomicBool::new(false));
        let ending = Arc::clone(&let_go);
        let release = std::thread::spawn(move || {
            let_wait_begin(Duration::from_millis(50));
            ending.store(true, Ordering::SeqCst);
            held.release();
        });
        assert_eq!(
            thread.handle.release(&thread.sender, at.slot, WEDGED_AFTER),
            Ok(())
        );
        assert!(
            let_go.load(Ordering::SeqCst),
            "the wait ended inside the frame; sent before: {sent_before}"
        );
        let record = thread.sender.slot_status(at.slot).expect("held");
        assert_eq!(record.phase, SlotPhase::Attached);
        assert_eq!(record.surface.state, SurfaceState::Released);
        assert_eq!(record.pending_releases, 0);
        assert_eq!(record.in_flight, 0, "the frame settled before the release");
        release.join().expect("the releasing thread ends");
        // Nothing is left to let go of: no wait, and no second release.
        assert_eq!(
            thread
                .handle
                .release(&thread.sender, at.slot, Duration::ZERO),
            Ok(())
        );
    }

    let thread = spawn();
    let at = attach(&thread.sender);
    let held = thread.backend.hold_next_render();
    thread
        .sender
        .send(frame(at, 1))
        .expect("the frame is accepted");
    assert!(held.has_begun_within(PATIENCE), "the thread renders");
    let waited = Duration::from_millis(50);
    assert_eq!(
        thread.handle.release(&thread.sender, at.slot, waited),
        Err(ExecutorFailure::Wedged { waited })
    );
    assert_eq!(thread.handle.health(), ExecutorHealth::Died);
    held.release();
}

/// The owner waits until its window's frames are settled, for as long as it says
/// and no longer: a frame that takes longer is slow, and the thread draws on. A
/// slot without a frame, or one the sender does not hold, is waited for by
/// nobody.
///
/// Red-check: answer `ExecutorHandle::await_frames` at once, and the frame is
/// still in flight when it returns; let its deadline mark the executor died,
/// and the executor no longer reads running.
/// ```diff
/// src/executor/thread.rs
/// -            if settled || self.shared.death().is_some() {
/// +            if settled || self.shared.death().is_some() || true {
/// ```
/// ```diff
/// src/executor/thread.rs
///      if settled || self.shared.death().is_some() {
///          return true;
///      }
///      if waited >= timeout {
/// +        let _ = self.die(timeout);
///          return false;
/// ```
#[test]
fn the_owner_waits_for_its_frames_no_longer_than_it_says() {
    let thread = spawn();
    let at = attach(&thread.sender);
    assert!(
        thread
            .handle
            .await_frames(&thread.sender, at.slot, Duration::ZERO),
        "no frame is in flight"
    );
    let unknown = thread.sender.mint_slot().expect("a slot id is left");
    assert!(
        thread
            .handle
            .await_frames(&thread.sender, unknown, Duration::ZERO),
        "no slot"
    );

    let held = thread.backend.hold_next_render();
    thread
        .sender
        .send(frame(at, 1))
        .expect("the frame is accepted");
    assert!(held.has_begun_within(PATIENCE), "the thread renders it");
    assert!(
        !thread
            .handle
            .await_frames(&thread.sender, at.slot, Duration::from_millis(20)),
        "the render is held"
    );
    assert_eq!(thread.handle.health(), ExecutorHealth::Running);

    thread
        .sender
        .send(frame(at, 2))
        .expect("the frame is accepted");
    let release = std::thread::spawn(move || {
        let_wait_begin(Duration::from_millis(20));
        held.release();
    });
    assert!(
        thread
            .handle
            .await_frames(&thread.sender, at.slot, PATIENCE),
        "both frames settle"
    );
    let status = thread.sender.slot_status(at.slot).expect("held");
    assert_eq!((status.in_flight, status.undrained), (0, 2));
    release.join().expect("the release thread ends");
}

/// A frame whose render panicked settles marked so, and the frame after it
/// does not: the owner tells which frame a slot's panic came with however
/// late it drains.
///
/// Red-check: settle every frame unmarked and the panicked frame reads as
/// an ordinary retry.
/// ```diff
/// src/executor/inbox.rs
/// -            panicked: std::mem::take(&mut self.panicked),
/// +            panicked: std::mem::take(&mut self.panicked) && false,
/// ```
#[test]
fn a_frame_that_panicked_settles_marked_so() {
    let thread = spawn();
    let at = attach(&thread.sender);
    thread.backend.script_render(ScriptedAnswer::Panic);
    thread
        .sender
        .send(frame(at, 1))
        .expect("the frame is accepted");
    let first = settled(&thread, at.slot);
    thread
        .sender
        .send(frame(at, 2))
        .expect("the frame is accepted");
    let second = settled(&thread, at.slot);
    let marks: Vec<_> = first
        .iter()
        .chain(&second)
        .map(|settlement| (settlement.status, settlement.panicked))
        .collect();
    assert_eq!(
        marks,
        vec![(FrameStatus::Retry, true), (FrameStatus::Presented, false)]
    );
}

/// A thread that does not answer an attach within its deadline is wedged,
/// as one that does not answer a detach is: the wait marks the executor
/// died, so the owner refuses the window instead of showing one whose
/// frames would wait for an answer that may never come.
///
/// Red-check: answer the deadline without the death and the executor is
/// still running when the wait returns; wait for the frames of a dead executor,
/// and the one it held is still in flight.
/// ```diff
/// src/executor/thread.rs
///      if let Some(death) = self.shared.death() {
///          return Err(death);
///      }
///      if waited >= timeout {
/// -        return Err(self.die(timeout));
/// +        return Err(ExecutorFailure::Wedged { waited: timeout });
/// ```
/// ```diff
/// src/executor/thread.rs
/// -            if settled || self.shared.death().is_some() {
/// +            if settled {
/// ```
#[test]
fn a_raster_thread_that_does_not_answer_an_attach_dies_at_its_deadline() {
    let thread = spawn();
    let held = thread.backend.hold_next_render();
    let first = attach(&thread.sender);
    thread
        .sender
        .send(frame(first, 1))
        .expect("the frame is accepted");
    assert!(held.has_begun_within(PATIENCE), "the thread renders");
    let slot = thread.sender.mint_slot().expect("a slot id is left");
    thread
        .sender
        .send(attach_command(slot, 2))
        .expect("the attach is accepted");
    let waited = Duration::from_millis(20);
    assert_eq!(
        thread.handle.await_attach(&thread.sender, slot, waited),
        Err(ExecutorFailure::Wedged { waited })
    );
    assert_eq!(thread.handle.health(), ExecutorHealth::Died);
    assert!(
        thread
            .handle
            .await_frames(&thread.sender, first.slot, Duration::ZERO),
        "no wait for the frame of a dead executor"
    );
    held.release();
}

/// The answer to an attach reaches the owner as it is there, not with the end of a
/// turn that goes on to draw another window.
///
/// Red-check: tell the owner of a turn's end alone, and the turn that took the
/// attach has told it nothing while its frame is held.
/// ```diff
/// src/executor.rs
/// -        let mut told = outcome.commands > 0 && self.shared.note_step();
/// +        let mut told = false;
/// ```
#[test]
fn an_answered_attach_waits_for_no_frame_drawn_after_it() {
    let backend = ScriptedSlots::new();
    let owner_wait = Arc::new(flui_engine::testing::ScriptedOwnerWait::default());
    let (handle, sender) = RasterExecutor::spawn(
        backend.clone(),
        Arc::new(ManualClock::new()),
        || {},
        Some(Arc::clone(&owner_wait) as Arc<dyn flui_platform::OwnerWait>),
    )
    .expect("the raster thread starts");
    let window = attach(&sender);
    let first = backend.hold_next_render();
    sender.send(frame(window, 1)).expect("accepted");
    assert!(first.has_begun_within(PATIENCE), "the thread draws");
    let notified = owner_wait.notifications();
    // The next turn takes both: the attach, then the frame.
    let second = backend.hold_next_render();
    let opened = sender.mint_slot().expect("a slot id is left");
    sender
        .send(attach_command(opened, 2))
        .expect("the attach is accepted");
    sender.send(frame(window, 2)).expect("accepted");
    first.release();
    assert!(second.has_begun_within(PATIENCE), "the frame is held");
    assert_eq!(
        owner_wait.notifications(),
        notified + 2,
        "the end of the first turn, and the answer in the second"
    );
    assert_eq!(handle.await_attach(&sender, opened, WEDGED_AFTER), Ok(()));
    second.release();
}

/// A thread that draws for longer than the deadline is slow, not wedged: the
/// owner that opens or closes a window meanwhile waits while the thread gets on
/// from one window to the next, and rendering goes on.
///
/// Red-check: count the deadline from the start of the wait, and the executor is
/// dead with the thread still drawing.
/// ```diff
/// src/executor/shared.rs
/// -        self.pulse()
/// -            .map_or_else(|| asked.elapsed(), |pulse| pulse.still_since(asked))
/// +        asked.elapsed()
/// ```
#[test]
fn a_raster_thread_that_gets_on_is_waited_for_past_the_deadline() {
    const WINDOWS: usize = 8;
    const DRAWS_FOR: Duration = Duration::from_millis(60);
    // Several draws long, so that a loaded machine wedges none, and a part of them all.
    const DEADLINE: Duration = Duration::from_millis(300);
    let thread = spawn();
    let windows: Vec<_> = (0..WINDOWS).map(|_| attach(&thread.sender)).collect();
    // Answers when the drawing began. A wait is timed from there: a loaded machine may start it
    // late, and the drawing alone outlasts the deadline.
    let draw_all = |epoch| {
        let first = thread.backend.hold_next_render();
        for at in &windows {
            // The thread holds a frame back while two settlements wait undrained.
            thread.sender.drain_outcomes(at.slot, &mut Vec::new());
            thread.sender.send(frame(*at, epoch)).expect("accepted");
        }
        assert!(first.has_begun_within(PATIENCE), "the thread draws");
        thread.backend.slow_next_renders(WINDOWS, DRAWS_FOR);
        let drawing_since = Instant::now();
        first.release();
        drawing_since
    };

    let drawing_since = draw_all(1);
    let opened = thread.sender.mint_slot().expect("a slot id is left");
    thread
        .sender
        .send(attach_command(opened, 2))
        .expect("the attach is accepted");
    assert_eq!(
        thread.handle.await_attach(&thread.sender, opened, DEADLINE),
        Ok(())
    );
    assert!(
        drawing_since.elapsed() > DEADLINE,
        "the wait outlasted the deadline"
    );

    let drawing_since = draw_all(2);
    assert_eq!(
        thread.handle.detach(&thread.sender, opened, DEADLINE),
        Ok(())
    );
    assert!(
        drawing_since.elapsed() > DEADLINE,
        "the wait outlasted the deadline"
    );

    let drawing_since = draw_all(3);
    let Thread { mut handle, .. } = thread;
    assert_eq!(handle.shutdown(DEADLINE), Ok(()));
    assert!(
        drawing_since.elapsed() > DEADLINE,
        "the wait outlasted the deadline"
    );
}

/// A value whose destructor panics: the user code a scene can carry.
#[derive(Debug)]
struct PanicsOnDrop;

impl Drop for PanicsOnDrop {
    fn drop(&mut self) {
        panic!("a scene's destructor panicked");
    }
}

/// A frame whose scene's destructor panics.
fn frame_that_panics_on_drop(at: Attached, epoch: u64) -> RasterCommand {
    let scene = Scene::new(LayerTree::new(Layer::from(
        flui_layer::AnnotatedRegionLayer::new(
            flui_foundation::geometry::Rect::from_ltrb(0.0, 0.0, 1.0, 1.0),
            Arc::new(PanicsOnDrop),
        ),
    )));
    RasterCommand::Frame {
        slot: at.slot,
        snapshot: SceneSnapshot::new(
            FrameStamp::new(at.address, self::epoch(epoch), at.generation),
            DamageRegion::Unchanged,
            scene,
        ),
    }
}

/// A frame that takes the place of one waiting for the thread is accepted, and
/// its owner told which it replaced, though the replaced scene's destructor
/// panics: the panic is the slot's failure, held for the owner's next drain.
///
/// Red-check: drop the replaced scene uncontained in `RasterSender::frame`, and
/// the send unwinds with the new frame in the slot and nobody told of it.
/// ```diff
/// src/executor/sender.rs
/// -        caught.contain(move || drop(superseded));
/// +        drop(superseded);
/// ```
#[test]
fn a_replaced_scene_that_panics_leaves_the_send_its_answer() {
    let thread = spawn();
    let at = attach(&thread.sender);
    let hold = thread.backend.hold_next_render();
    thread.sender.send(frame(at, 1)).expect("accepted");
    assert!(hold.has_begun_within(PATIENCE), "the first frame renders");
    thread
        .sender
        .send(frame_that_panics_on_drop(at, 2))
        .expect("accepted");
    let receipt = thread.sender.send(frame(at, 3)).expect("accepted");
    assert_eq!(receipt, SendOutcome::Replaced(epoch(2)));
    hold.release();

    let (mut settled, mut failure) = (Vec::new(), None);
    eventually("settled both frames", || {
        failure = failure.take().or(thread
            .sender
            .drain_outcomes_and_failure(at.slot, &mut settled));
        settled.len() == 2
    });
    let epochs: Vec<_> = settled.iter().map(|outcome| outcome.epoch).collect();
    assert_eq!(epochs, [epoch(1), epoch(3)]);
    assert!(
        matches!(
            failure,
            Some(flui_engine::executor::SlotFailure::Panicked(_))
        ),
        "the scene's panic is its slot's failure: {failure:?}"
    );
}

/// When the executor dies, a frame it settles failed in a slot no render
/// holds has its scene dropped by whichever window's drain came first; a
/// destructor that panics there is that frame's slot's failure, held with
/// its settlement's mark, and never the draining window's (ADR-0305 §9).
///
/// Red-check: drop the frames uncontained in `settle_after_death`
/// and the wedged slot's drain unwinds with the other slot's panic.
/// ```diff
/// src/executor/sender.rs
/// -            let _dropped = dropped.contain(move || drop(frame));
/// +            drop(frame);
/// ```
#[test]
fn a_scene_dropped_at_the_death_panics_into_its_own_slot() {
    let thread = spawn();
    let wedged = attach(&thread.sender);
    let other = attach(&thread.sender);
    let idle = attach(&thread.sender);
    let hold = thread.backend.hold_next_render();
    thread.sender.send(frame(wedged, 1)).expect("accepted");
    assert!(
        hold.has_begun_within(PATIENCE),
        "the thread starts the render"
    );
    thread
        .sender
        .send(frame_that_panics_on_drop(idle, 1))
        .expect("accepted");
    let waited = Duration::from_millis(50);
    assert_eq!(
        thread.handle.detach(&thread.sender, other.slot, waited),
        Err(ExecutorFailure::Wedged { waited })
    );
    let mut settled = Vec::new();
    let failure = thread
        .sender
        .drain_outcomes_and_failure(wedged.slot, &mut settled);
    assert!(
        failure.is_none(),
        "the wedged slot's drain holds no failure"
    );
    assert_eq!(settled, Vec::new(), "the wedged render has not settled");
    let failure = thread
        .sender
        .drain_outcomes_and_failure(idle.slot, &mut settled);
    let Some(flui_engine::executor::SlotFailure::Panicked(payload)) = failure else {
        panic!("the dropped scene's panic is its slot's failure: {failure:?}");
    };
    assert_eq!(payload.text(), Some("a scene's destructor panicked"));
    drop(payload);
    assert_eq!(
        settled
            .iter()
            .map(|settlement| (settlement.epoch, settlement.status, settlement.panicked))
            .collect::<Vec<_>>(),
        vec![(epoch(1), FrameStatus::Failed, true)],
        "the frame settles failed, marked with the panic it came with"
    );
    hold.release();
}

/// A raster thread whose render waits on the owner thread (as a DXGI present
/// waits for the window's thread to handle the message it sent) is answered
/// when the owner waits through its platform's wait, which serves that
/// message: the wait for a window's frames ends, the detach completes and the
/// stop is told through the same wait, where a plain wait would hold the two
/// threads on each other until the deadline (ADR-0305 §9, ADR-0523 §3).
///
/// Red-check: have `SharedState::wait_for_step` wait on its condition
/// variable whatever the platform's wait, and the wait for the frames times out;
/// have `ExecutorHandle::await_end` only sleep between its reads, and the stop
/// answers `Wedged`.
/// ```diff
/// src/executor/shared.rs
/// -        if let Some(wait) = &doorbell.owner_wait {
/// +        if let Some(wait) = &None::<Arc<dyn flui_platform::OwnerWait>> {
///              if *doorbell.steps.lock() == seen {
/// ```
/// ```diff
/// src/executor/thread.rs
///      if self.shared.has_ended() {
///          return true;
///      }
///      if waited >= timeout {
///          return false;
///      }
/// -    self.shared
/// -        .wait_for_step(seen, timeout.saturating_sub(waited));
/// +    std::thread::sleep(std::time::Duration::from_millis(1));
/// ```
#[test]
fn an_owner_that_waits_through_its_platforms_wait_serves_the_raster_thread() {
    let backend = ScriptedSlots::new();
    let owner_wait = Arc::new(flui_engine::testing::ScriptedOwnerWait::default());
    let (mut handle, sender) = RasterExecutor::spawn(
        backend.clone(),
        Arc::new(ManualClock::new()),
        || {},
        Some(Arc::clone(&owner_wait) as Arc<dyn flui_platform::OwnerWait>),
    )
    .expect("the raster thread starts");
    let at = attach(&sender);
    let render = backend.hold_next_render();
    sender.send(frame(at, 1)).expect("accepted");
    assert!(
        render.has_begun_within(PATIENCE),
        "the thread starts the render"
    );
    // The render answers only once the owner thread serves it.
    owner_wait.serve_next_wait(move || render.release());
    assert!(
        handle.await_frames(&sender, at.slot, WEDGED_AFTER),
        "the frame settles"
    );
    let render = backend.hold_next_render();
    sender.send(frame(at, 2)).expect("accepted");
    assert!(
        render.has_begun_within(PATIENCE),
        "the thread starts the render"
    );
    owner_wait.serve_next_wait(move || render.release());
    assert_eq!(handle.detach(&sender, at.slot, WEDGED_AFTER), Ok(()));
    assert!(
        owner_wait.waits() > 0,
        "the owner waited through the platform"
    );
    let notified = owner_wait.notifications();
    assert!(notified > 0, "the thread's turns end the owner's waits");
    // The stop waits the same way: a render held until the owner serves it
    // is under way when the owner stops the thread.
    let other = attach(&sender);
    let render = backend.hold_next_render();
    sender.send(frame(other, 1)).expect("accepted");
    assert!(
        render.has_begun_within(PATIENCE),
        "the thread starts the render"
    );
    owner_wait.serve_next_wait(move || render.release());
    assert_eq!(handle.shutdown(WEDGED_AFTER), Ok(()));
    assert!(
        owner_wait.notifications() > notified,
        "the stop is told through the platform's wait"
    );
}

/// A platform's wait whose notification panics on the raster thread does not
/// take the thread down: the panic is held for the owner as a turn's, and the
/// owner is woken to take it.
///
/// Red-check: have `SharedState::note_step` not say it newly held the panic, and
/// no wake is owed: the owner is never woken.
/// ```diff
/// src/executor/shared.rs
/// -                return self.hold_failure(ExecutorFailure::of_panic(caught));
/// +                let _ = self.hold_failure(ExecutorFailure::of_panic(caught));
/// ```
#[test]
fn a_panic_in_the_platforms_wait_reaches_the_owner() {
    let (wake, woken) = mpsc::channel();
    let owner_wait = Arc::new(flui_engine::testing::ScriptedOwnerWait::default());
    owner_wait.panic_next_notify();
    let (handle, sender) = RasterExecutor::spawn(
        ScriptedSlots::new(),
        Arc::new(ManualClock::new()),
        move || {
            let _told = wake.send(());
        },
        Some(Arc::clone(&owner_wait) as Arc<dyn flui_platform::OwnerWait>),
    )
    .expect("the raster thread starts");
    let at = attach(&sender);
    assert!(
        woken.recv_timeout(PATIENCE).is_ok(),
        "the owner is woken for the panic"
    );
    let Some(ExecutorFailure::TurnPanicked { message, .. }) = sender.take_executor_failure() else {
        panic!("the panic is held for the owner");
    };
    assert!(
        message.contains("scripted owner wait notification panic"),
        "{message}"
    );
    // The thread serves on.
    assert_eq!(handle.detach(&sender, at.slot, WEDGED_AFTER), Ok(()));
}

/// A clock an hour further on at each read, past any idle time between two
/// reads; counts the reads.
#[derive(Debug)]
struct LeapingClock {
    start: web_time::Instant,
    reads: std::sync::atomic::AtomicU32,
}

impl flui_foundation::MonotonicClock for LeapingClock {
    fn now(&self) -> web_time::Instant {
        let reads = self.reads.fetch_add(1, Ordering::SeqCst);
        self.start + Duration::from_secs(3600) * reads
    }

    fn epoch(&self) -> web_time::Instant {
        self.start
    }
}

/// The raster thread gives its transient pools back by itself once no slot
/// has drawn for the idle time, with nothing sent after the frame, and then
/// waits for a ring: the release owes no further wake, so the thread does not
/// turn on the clock in a loop.
///
/// Red-check: without the idle deadline in the thread's wait the thread
/// sleeps until a ring and never releases; with the deadline left set after
/// the release the thread turns again at once and the release repeats.
/// ```diff
/// src/executor/thread.rs
/// -        shared.wait_for_ring([due, tick, idle, snapshot].into_iter().flatten().min());
/// +        let _ = idle;
/// +        shared.wait_for_ring([due, tick, snapshot].into_iter().flatten().min());
/// ```
/// ```diff
/// src/executor/idle.rs
/// -            *self = Self::Released;
/// +            let _ = Self::Released;
/// ```
#[test]
fn a_raster_thread_gives_its_transient_pools_back_once_its_slots_stand_idle() {
    let clock = Arc::new(LeapingClock {
        start: web_time::Instant::now(),
        reads: std::sync::atomic::AtomicU32::new(0),
    });
    let backend = ScriptedSlots::new();
    let (_handle, sender) =
        RasterExecutor::spawn(backend.clone(), Arc::clone(&clock) as _, || {}, None)
            .expect("the raster thread starts");
    let at = attach(&sender);
    sender.send(frame(at, 1)).expect("accepted");
    let released = || {
        backend
            .calls()
            .iter()
            .filter(|call| matches!(call, SlotCall::ReclaimTransient))
            .count()
    };
    eventually("gave its transient pools back", || released() == 1);
    // Time for the turn that released to end and the thread to wait; a thread
    // that turns on a past deadline reads the clock thousands of times by then.
    let_wait_begin(Duration::from_millis(50));
    let settled = clock.reads.load(Ordering::SeqCst);
    stay_quiet_for(Duration::from_millis(100));
    assert_eq!(
        clock.reads.load(Ordering::SeqCst),
        settled,
        "the thread waits for a ring once the release is taken"
    );
    assert_eq!(released(), 1, "released once");
}
