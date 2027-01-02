//! The raster executor's command protocol, on the testing backend
//! (ADR-0305 §3–§6): no GPU, no window.

use std::{
    cell::{Cell, RefCell},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use flui_engine::{
    DeviceRequestRefusal, Error, RasterExecutor, RasterSender,
    device::DeviceHealth,
    executor::{
        ExecutorHealth, FrameStatus, LIFECYCLE_CAPACITY, PresentOutcome, RasterCommand,
        RasterOutcome, RasterSendError, SendOutcome, SlotChange, SlotConfig, SlotFailure, SlotId,
        SlotPhase, SlotTarget, SlotVisibility,
    },
    surface::SurfaceState,
    testing::{ScriptedAnswer, ScriptedSlots, SlotCall},
};
use flui_foundation::{
    FrameEpoch, FrameStamp, ManualClock, MonotonicClock, PresentationAddress, PresentationId,
    SurfaceGeneration, UiRuntimeId,
    geometry::{DeviceSize, Rect},
    memory::MemoryPressureLevel,
    panic::FirstPanic,
    sync::CrossThreadMutex,
};
use flui_layer::{
    AnnotatedRegionLayer, DamageRect, DamageRegion, FullReason, Layer, LayerTree, Region,
    ResyncReason, Scene, SceneSnapshot,
};
use flui_platform::SettledFrames;

/// An executor over the testing backend, its sender, a clone of the backend
/// and the count of host wakes.
struct Rig {
    executor: RasterExecutor<ScriptedSlots>,
    sender: RasterSender,
    backend: ScriptedSlots,
    wakes: Arc<AtomicUsize>,
    /// The clock the device's rebuilds are paced on.
    clock: ManualClock,
}

fn rig() -> Rig {
    let clock = ManualClock::new();
    rig_on(std::rc::Rc::new(clock.clone()), clock)
}

/// A rig whose executor reads `paced`, a clock over `clock`'s timeline.
fn rig_on(paced: std::rc::Rc<dyn MonotonicClock>, clock: ManualClock) -> Rig {
    let backend = ScriptedSlots::new();
    let wakes = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&wakes);
    let answered = Arc::clone(&wakes);
    let (executor, sender) = RasterExecutor::new(
        backend.clone(),
        paced,
        move || {
            counted.fetch_add(1, Ordering::SeqCst);
        },
        // A device request's answer wakes the owner as a settlement does.
        move || {
            answered.fetch_add(1, Ordering::SeqCst);
        },
    );
    Rig {
        executor,
        sender,
        backend,
        wakes,
        clock,
    }
}

fn address(presentation: usize) -> PresentationAddress {
    PresentationAddress {
        ui_runtime_id: UiRuntimeId::new(1),
        presentation_id: PresentationId::new(presentation),
    }
}

/// A slot the executor attached, with what its frames are stamped with.
#[derive(Clone, Copy)]
struct Attached {
    slot: SlotId,
    address: PresentationAddress,
    generation: SurfaceGeneration,
}

fn attach_command(slot: SlotId, address: PresentationAddress) -> RasterCommand {
    RasterCommand::Attach {
        slot,
        address,
        target: SlotTarget::Offscreen {
            size: DeviceSize::new(8, 8),
            format: wgpu::TextureFormat::Rgba8Unorm,
        },
        config: SlotConfig::new(),
    }
}

/// Mint, attach and turn: a slot ready for frames.
fn attached(rig: &mut Rig, presentation: usize) -> Attached {
    let slot = rig.sender.mint_slot().expect("a slot id is left");
    let address = address(presentation);
    let receipt = rig
        .sender
        .send(attach_command(slot, address))
        .expect("the attach is accepted");
    let SendOutcome::Configured(generation) = receipt else {
        panic!("a positive size configures the slot: {receipt:?}");
    };
    let _ = rig.executor.step();
    assert_eq!(phase(&rig.sender, slot), SlotPhase::Attached);
    Attached {
        slot,
        address,
        generation,
    }
}

fn scene() -> Scene {
    Scene::default()
}

fn snapshot(at: Attached, epoch: u64, damage: DamageRegion, scene: Scene) -> SceneSnapshot {
    let mut frame_epoch = FrameEpoch::ZERO;
    for _ in 0..epoch {
        frame_epoch = frame_epoch.next();
    }
    SceneSnapshot::new(
        FrameStamp::new(at.address, frame_epoch, at.generation),
        damage,
        scene,
    )
}

fn frame(at: Attached, epoch: u64) -> RasterCommand {
    RasterCommand::Frame {
        slot: at.slot,
        snapshot: snapshot(at, epoch, DamageRegion::Unchanged, scene()),
    }
}

fn drain(sender: &RasterSender, slot: SlotId) -> Vec<RasterOutcome> {
    let mut settled = Vec::new();
    sender.drain_outcomes(slot, &mut settled);
    settled
}

fn verdicts(sender: &RasterSender, slot: SlotId) -> Vec<(u64, FrameStatus)> {
    drain(sender, slot)
        .into_iter()
        .map(|settlement| (settlement.epoch.get(), settlement.status))
        .collect()
}

fn phase(sender: &RasterSender, slot: SlotId) -> SlotPhase {
    sender
        .slot_status(slot)
        .expect("the owner holds the slot")
        .phase
}

/// The full repaint a slot owes after a frame of it failed or it was hidden.
const RESET: DamageRegion = DamageRegion::Full(FullReason::Resync(ResyncReason::RasterReset));

fn partial(left: f64, top: f64, right: f64, bottom: f64) -> DamageRegion {
    let rect = DamageRect::try_covering(Rect::from_ltrb(left, top, right, bottom), (100, 100))
        .expect("a finite rect")
        .expect("a rect on the surface");
    DamageRegion::Region(Region::new(rect))
}

/// The lifecycle queue holds 64 commands; the 65th comes back whole, and
/// every accepted one is applied by the next turn.
#[test]
fn a_full_lifecycle_queue_returns_the_command() {
    let mut rig = rig();
    let accepted: Vec<SlotId> = (1..=LIFECYCLE_CAPACITY)
        .map(|presentation| {
            let slot = rig.sender.mint_slot().expect("a slot id is left");
            let _ = rig
                .sender
                .send(attach_command(slot, address(presentation)))
                .expect("the queue has room");
            slot
        })
        .collect();
    let overflow = rig.sender.mint_slot().expect("a slot id is left");
    let refused = rig
        .sender
        .send(attach_command(overflow, address(LIFECYCLE_CAPACITY + 1)))
        .expect_err("the queue is full");
    let RasterSendError::Full(command) = refused else {
        panic!("a full queue answers Full: {refused:?}");
    };
    assert!(
        matches!(*command, RasterCommand::Attach { slot, .. } if slot == overflow),
        "the refused attach comes back whole"
    );
    assert_eq!(
        rig.sender.slot_status(overflow),
        None,
        "a refused attach leaves no slot behind"
    );

    let applied = rig.executor.step();
    assert_eq!(applied.commands, LIFECYCLE_CAPACITY);
    assert!(
        accepted
            .iter()
            .all(|slot| phase(&rig.sender, *slot) == SlotPhase::Attached),
        "every accepted attach is applied"
    );
    let _ = rig
        .sender
        .send(*command)
        .expect("sent again after the turn, it is accepted");
    let _ = rig.executor.step();
    assert_eq!(phase(&rig.sender, overflow), SlotPhase::Attached);
}

/// A detached slot's id is refused for every command, and the index it
/// frees comes back under a new id the old one never names.
#[test]
fn a_stale_slot_id_is_refused_after_detach() {
    let mut rig = rig();
    let old = attached(&mut rig, 1);
    let _ = rig
        .sender
        .send(RasterCommand::Detach { slot: old.slot })
        .expect("the detach is accepted");
    let refused = rig
        .sender
        .send(frame(old, 1))
        .expect_err("a detaching slot takes no frame");
    assert!(matches!(refused, RasterSendError::StaleSlot(_)));
    let _ = rig.executor.step();
    assert_eq!(phase(&rig.sender, old.slot), SlotPhase::Detached);

    let reused = rig.sender.mint_slot().expect("a slot id is left");
    assert_eq!(reused.index(), old.slot.index(), "the index is reused");
    assert_ne!(reused, old.slot, "under a new id");
    let _ = rig
        .sender
        .send(attach_command(reused, address(2)))
        .expect("the new id attaches");
    let _ = rig.executor.step();

    for command in [
        frame(old, 2),
        RasterCommand::Configure {
            slot: old.slot,
            change: SlotChange::Size(DeviceSize::new(4, 4)),
        },
        RasterCommand::Detach { slot: old.slot },
        attach_command(old.slot, address(1)),
    ] {
        let refused = rig.sender.send(command).expect_err("the old id is stale");
        assert!(
            matches!(refused, RasterSendError::StaleSlot(_)),
            "{refused:?}"
        );
    }
    assert_eq!(phase(&rig.sender, reused), SlotPhase::Attached);
    assert_eq!(rig.backend.renders(), [], "nothing rendered for the old id");
}

thread_local! {
    /// What a [`SendsOnDrop`] sends when it drops, and whether its send was
    /// accepted.
    static RESEND: RefCell<Option<(RasterSender, Attached)>> = const { RefCell::new(None) };
    static RESENT: Cell<Option<bool>> = const { Cell::new(None) };
}

/// A value whose destructor sends a frame to the slot its scene was for.
#[derive(Debug)]
struct SendsOnDrop;

impl Drop for SendsOnDrop {
    fn drop(&mut self) {
        if let Some((sender, at)) = RESEND.with_borrow_mut(Option::take) {
            let accepted = sender.send(frame(at, 99)).is_ok();
            RESENT.set(Some(accepted));
        }
    }
}

/// A scene whose destructor sends to the same slot.
fn scene_that_sends_on_drop() -> Scene {
    Scene::new(LayerTree::new(Layer::from(AnnotatedRegionLayer::new(
        Rect::from_ltrb(0.0, 0.0, 1.0, 1.0),
        Arc::new(SendsOnDrop),
    ))))
}

/// A scene's destructor is user code: a superseded scene (dropped by the
/// owner's send) and a settled one (dropped by the executor's turn) are
/// dropped with the inbox lock released, so a destructor that sends to the
/// same slot is accepted instead of waiting on the lock.
///
/// A scene dropped inside its `inbox.lock()` block would leave the destructor's send waiting on the
/// lock it is called under.
#[test]
fn a_superseded_scene_is_dropped_after_the_inbox_lock_is_released() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);

    // Superseded at send.
    let _ = rig
        .sender
        .send(RasterCommand::Frame {
            slot: at.slot,
            snapshot: snapshot(
                at,
                1,
                DamageRegion::Full(FullReason::FirstFrame),
                scene_that_sends_on_drop(),
            ),
        })
        .expect("the first frame is accepted");
    RESEND.set(Some((rig.sender.clone(), at)));
    let _ = rig
        .sender
        .send(frame(at, 2))
        .expect("the superseding frame is accepted");
    assert_eq!(
        RESENT.take(),
        Some(true),
        "the superseded scene's destructor sent"
    );
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(99, FrameStatus::Presented)],
        "the destructor's frame superseded the second and settled"
    );

    // Settled by the turn.
    let _ = rig
        .sender
        .send(RasterCommand::Frame {
            slot: at.slot,
            snapshot: snapshot(
                at,
                3,
                DamageRegion::Full(FullReason::FirstFrame),
                scene_that_sends_on_drop(),
            ),
        })
        .expect("the frame is accepted");
    RESEND.set(Some((rig.sender.clone(), at)));
    let _ = rig.executor.step();
    assert_eq!(
        RESENT.take(),
        Some(true),
        "the settled scene's destructor sent"
    );
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(3, FrameStatus::Presented)]
    );
    assert_eq!(
        rig.sender
            .slot_status(at.slot)
            .expect("the owner holds the slot")
            .in_flight,
        1,
        "the destructor's frame is in flight"
    );
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(99, FrameStatus::Presented)]
    );
}

/// An inline slot holds one undrained settlement: while it is undrained the
/// executor starts no frame of the slot, and the frame waits in the inbox.
#[test]
fn a_full_settlement_ring_holds_the_next_frame() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let _ = rig.sender.send(frame(at, 1)).expect("accepted");
    let _ = rig.executor.step();
    let _ = rig.sender.send(frame(at, 2)).expect("accepted");
    let held = rig.executor.step();
    assert_eq!(held.settled, 0, "the ring is full");
    assert_eq!(rig.backend.renders().len(), 1, "the second frame waits");
    let record = rig
        .sender
        .slot_status(at.slot)
        .expect("the owner holds the slot");
    assert_eq!((record.in_flight, record.undrained), (1, 1));

    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(1, FrameStatus::Presented)]
    );
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(2, FrameStatus::Presented)]
    );
    assert_eq!(rig.backend.renders().len(), 2);
}

/// Each frame reaches the backend with its own stamp, which a window slot
/// hands its surface target with the present: the presentation report of a
/// frame names that frame, whatever frame is newest by then.
#[test]
fn each_frame_reaches_the_backend_with_its_own_stamp() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let _ = rig.sender.send(frame(at, 1)).expect("accepted");
    let _ = rig.executor.step();
    let _ = rig.executor.step();
    let _ = verdicts(&rig.sender, at.slot);
    let _ = rig.sender.send(frame(at, 2)).expect("accepted");
    let _ = rig.executor.step();
    let rendered: Vec<(PresentationAddress, u64)> = rig
        .backend
        .rendered_frames()
        .into_iter()
        .map(|stamp| (stamp.address, stamp.epoch.get()))
        .collect();
    assert_eq!(rendered, [(at.address, 1), (at.address, 2)]);
}

/// Shutting down settles every pending frame `Failed`, those of a slot whose
/// attach is still queued included, and every later send comes back `Gone`.
#[test]
fn a_stopped_executor_settles_every_pending_frame_failed() {
    let mut rig = rig();
    let shown = attached(&mut rig, 1);
    let queued_slot = rig.sender.mint_slot().expect("a slot id is left");
    let SendOutcome::Configured(generation) = rig
        .sender
        .send(attach_command(queued_slot, address(2)))
        .expect("accepted")
    else {
        panic!("a positive size configures the slot");
    };
    let queued = Attached {
        slot: queued_slot,
        address: address(2),
        generation,
    };
    let _ = rig.sender.send(frame(shown, 1)).expect("accepted");
    let _ = rig.sender.send(frame(queued, 1)).expect("accepted");

    rig.executor.shutdown();
    assert_eq!(rig.executor.health(), ExecutorHealth::ShutDown);
    assert_eq!(rig.sender.health(), ExecutorHealth::ShutDown);
    for at in [shown, queued] {
        assert_eq!(verdicts(&rig.sender, at.slot), [(1, FrameStatus::Failed)]);
        let record = rig
            .sender
            .slot_status(at.slot)
            .expect("the owner holds the slot");
        assert_eq!((record.phase, record.in_flight), (SlotPhase::Detached, 0));
    }
    assert_eq!(
        rig.wakes.load(Ordering::SeqCst),
        1,
        "the stop woke the host for its settlements"
    );
    assert!(
        rig.backend.calls().contains(&SlotCall::Detach(shown.slot)),
        "the attached slot is taken down"
    );

    for command in [
        frame(shown, 2),
        RasterCommand::Trim(MemoryPressureLevel::Critical),
        attach_command(
            rig.sender.mint_slot().expect("a slot id is left"),
            address(3),
        ),
    ] {
        let refused = rig.sender.send(command).expect_err("stopped");
        assert!(matches!(refused, RasterSendError::Gone(_)), "{refused:?}");
    }
    assert_eq!(
        rig.executor.step().commands,
        0,
        "a stopped executor does nothing"
    );
}

/// A lifecycle command sent while the stop runs (here from the host's wake,
/// which the stop calls for its settlements) comes back `Gone` with its
/// command, and its slot id is the owner's again: no command is accepted into
/// a queue the stop has already drained (ADR-0305 §9).
#[test]
fn a_command_sent_during_the_stop_comes_back_gone() {
    let owner: std::rc::Rc<std::cell::OnceCell<RasterSender>> = std::rc::Rc::default();
    let answers: std::rc::Rc<RefCell<Vec<Result<SendOutcome, RasterSendError>>>> =
        std::rc::Rc::default();
    let (mut executor, sender) = RasterExecutor::new(
        ScriptedSlots::new(),
        std::rc::Rc::new(flui_foundation::SystemClock),
        {
            let owner = std::rc::Rc::clone(&owner);
            let answers = std::rc::Rc::clone(&answers);
            move || {
                let sender = owner.get().expect("the owner's sender is set");
                let slot = sender.mint_slot().expect("a slot id is left");
                answers
                    .borrow_mut()
                    .push(sender.send(attach_command(slot, address(9))));
            }
        },
        || {},
    );
    let queued = sender.mint_slot().expect("a slot id is left");
    let SendOutcome::Configured(generation) = sender
        .send(attach_command(queued, address(1)))
        .expect("accepted")
    else {
        panic!("a positive size configures the slot");
    };
    let _ = sender
        .send(frame(
            Attached {
                slot: queued,
                address: address(1),
                generation,
            },
            1,
        ))
        .expect("accepted");
    assert!(owner.set(sender).is_ok());

    executor.shutdown();
    let answers = answers.borrow();
    assert_eq!(answers.len(), 1, "the stop woke the host once");
    assert!(
        matches!(&answers[0], Err(RasterSendError::Gone(command)) if matches!(**command, RasterCommand::Attach { .. })),
        "{:?}",
        answers[0]
    );
    let sender = owner.get().expect("set above");
    assert_eq!(
        sender.slot_status(queued).map(|record| record.phase),
        Some(SlotPhase::Detached),
        "the attach queued before the stop is answered"
    );
}

/// A later frame supersedes a pending one: the send names the superseded
/// frame's stamp, and one render, of the survivor, with
/// the superseded frame's damage folded in, and one settlement naming it.
#[test]
fn latest_frame_wins_and_superseded_damage_folds_into_the_survivor() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let _ = rig.sender.send(frame(at, 1)).expect("accepted");
    let _ = rig.executor.step();
    let _ = verdicts(&rig.sender, at.slot);

    let receipts = [
        (2, partial(0.0, 0.0, 10.0, 10.0)),
        (3, partial(20.0, 20.0, 30.0, 30.0)),
    ]
    .map(|(epoch, damage)| {
        rig.sender
            .send(RasterCommand::Frame {
                slot: at.slot,
                snapshot: snapshot(at, epoch, damage, scene()),
            })
            .expect("accepted")
    });
    assert!(
        matches!(
            receipts,
            [SendOutcome::Accepted, SendOutcome::Replaced(replaced)] if replaced.get() == 2
        ),
        "the owner learns the stamp of the frame the inbox replaced: {receipts:?}"
    );
    assert_eq!(
        rig.sender
            .slot_status(at.slot)
            .expect("the owner holds the slot")
            .in_flight,
        1,
        "a superseded frame is not counted twice"
    );
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(3, FrameStatus::Presented)]
    );
    assert_eq!(
        rig.backend.renders().last(),
        Some(&(
            at.slot,
            partial(20.0, 20.0, 30.0, 30.0).union(partial(0.0, 0.0, 10.0, 10.0))
        )),
        "the survivor repaints both frames' damage"
    );
}

/// A frame's texture updates reach the backend before it renders, those of
/// a frame it superseded with them, and a hidden slot's too; a refused or
/// panicking update leaves the frame to render, the panic in the record.
///
/// Red-check: drop the merged updates in `RasterSender::frame` and the frame that renders applies
/// none.
/// ```diff
/// src/executor/sender.rs
/// - snapshot.textures = textures;
/// ```
/// Red-check: apply them only to a shown slot and the hidden frame's retirement is never applied.
/// ```diff
/// src/executor/turn.rs
/// - turn.apply_textures(&mut frame);
/// + if turn.slot.visibility.is_shown() {
/// +     turn.apply_textures(&mut frame);
/// + }
/// ```
#[test]
fn a_frames_texture_updates_apply_before_it_whether_shown_or_superseded() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let registry = flui_layer::TextureRegistry::new(Arc::new(|| {}));
    let first = registry.register().expect("an id is left");
    let second = registry.register().expect("an id is left");
    let (first_id, second_id) = (first.id(), second.id());
    let image = || flui_painting::paint::Image::from_rgba8(1, 1, vec![9, 9, 9, 255]);
    let textured = |epoch: u64| RasterCommand::Frame {
        slot: at.slot,
        snapshot: snapshot(at, epoch, DamageRegion::Unchanged, scene())
            .textures(registry.take_updates()),
    };

    first.submit_frame(image());
    let _ = rig.sender.send(textured(1)).expect("accepted");
    second.submit_frame(image());
    let _ = rig.sender.send(textured(2)).expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(2, FrameStatus::Presented)]
    );
    let applied = rig.backend.textures();
    assert_eq!(applied.len(), 1, "one update for the frame that rendered");
    assert_eq!(applied[0].slot, at.slot);
    assert_eq!(applied[0].frames, [first_id, second_id]);
    let calls = rig.backend.calls();
    let applied_at = calls
        .iter()
        .position(|call| *call == SlotCall::Textures(at.slot));
    let rendered_at = calls
        .iter()
        .position(|call| matches!(call, SlotCall::Render(slot, _) if *slot == at.slot));
    assert!(
        applied_at < rendered_at,
        "the textures apply before the render: {calls:?}"
    );

    let _ = rig
        .sender
        .send(RasterCommand::Configure {
            slot: at.slot,
            change: SlotChange::Visibility(SlotVisibility::Hidden),
        })
        .expect("accepted");
    drop(first);
    let _ = rig.sender.send(textured(3)).expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(verdicts(&rig.sender, at.slot), [(3, FrameStatus::NotShown)]);
    assert_eq!(
        rig.backend
            .textures()
            .last()
            .map(|applied| applied.retired.clone()),
        Some(vec![first_id]),
        "a hidden slot's retirement is applied"
    );
    let _ = rig
        .sender
        .send(RasterCommand::Configure {
            slot: at.slot,
            change: SlotChange::Visibility(SlotVisibility::Shown),
        })
        .expect("accepted");

    rig.backend
        .script_textures(ScriptedAnswer::Fail(Error::DeviceLost));
    second.submit_frame(image());
    let _ = rig.sender.send(textured(4)).expect("accepted");
    rig.backend.script_textures(ScriptedAnswer::Panic);
    second.submit_frame(image());
    let _ = rig.executor.step();
    let mut settled = verdicts(&rig.sender, at.slot);
    let _ = rig.sender.send(textured(5)).expect("accepted");
    let _ = rig.executor.step();
    settled.extend(verdicts(&rig.sender, at.slot));
    assert_eq!(
        settled,
        [(4, FrameStatus::Presented), (5, FrameStatus::Presented)],
        "a refused or panicking texture update leaves its frame to render"
    );
    assert!(
        matches!(
            rig.sender.take_failure(at.slot),
            Some(SlotFailure::Panicked(_))
        ),
        "the panic is held in the slot's record"
    );
}

/// When a turn's resize fails and its frame's texture update then panics,
/// the slot's record holds the panic and the frame settles marked with it:
/// the owner reports a panic and only logs a refusal, so a refusal earlier
/// in the turn must not hide it.
///
/// Red-check: keep the first failure of the turn and the record holds the resize's refusal, the
/// settlement unmarked.
/// ```diff
/// src/executor/turn.rs
/// - (None, _) | (Some(SlotFailure::Refused(_)), SlotFailure::Panicked(_)) => {
/// + (None, _) => {
/// ```
#[test]
fn a_texture_panic_after_a_failed_resize_is_the_failure_held() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let registry = flui_layer::TextureRegistry::new(Arc::new(|| {}));
    let texture = registry.register().expect("an id is left");
    texture.submit_frame(flui_painting::paint::Image::from_rgba8(
        1,
        1,
        vec![9, 9, 9, 255],
    ));
    rig.backend
        .script_resize(ScriptedAnswer::Fail(Error::DeviceLost));
    rig.backend.script_textures(ScriptedAnswer::Panic);
    let receipt = rig
        .sender
        .send(RasterCommand::Configure {
            slot: at.slot,
            change: SlotChange::Size(DeviceSize::new(16, 16)),
        })
        .expect("accepted");
    let SendOutcome::Configured(generation) = receipt else {
        panic!("a positive size mints a generation: {receipt:?}");
    };
    let resized = Attached { generation, ..at };
    let _ = rig
        .sender
        .send(RasterCommand::Frame {
            slot: at.slot,
            snapshot: snapshot(resized, 1, DamageRegion::Unchanged, scene())
                .textures(registry.take_updates()),
        })
        .expect("accepted");
    let _ = rig.executor.step();
    let settled = drain(&rig.sender, at.slot);
    assert!(
        !settled.is_empty() && settled.iter().all(|settlement| settlement.panicked),
        "the frame's settlement is marked with the turn's panic: {settled:?}"
    );
    assert!(
        matches!(
            rig.sender.take_failure(at.slot),
            Some(SlotFailure::Panicked(_))
        ),
        "the panic is the failure held"
    );
}

/// A panic takes the place of a refusal the slot held from an earlier turn
/// the owner has not taken yet: the owner reports a panic and only logs a
/// refusal.
///
/// Red-check: keep a held failure whatever comes after it and the record holds the earlier turn's
/// refusal.
/// ```diff
/// src/executor/inbox.rs
/// - Some(SlotFailure::Refused(_)) if panic => self.failure.replace(failure),
/// ```
#[test]
fn a_panic_takes_the_place_of_a_refusal_held_from_an_earlier_turn() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    rig.backend
        .script_resize(ScriptedAnswer::Fail(Error::DeviceLost));
    let SendOutcome::Configured(generation) = rig
        .sender
        .send(RasterCommand::Configure {
            slot: at.slot,
            change: SlotChange::Size(DeviceSize::new(16, 16)),
        })
        .expect("accepted")
    else {
        panic!("a positive size mints a generation");
    };
    let resized = Attached { generation, ..at };
    let _ = rig.sender.send(frame(resized, 1)).expect("accepted");
    let _ = rig.executor.step();
    let _ = drain(&rig.sender, at.slot);
    let registry = flui_layer::TextureRegistry::new(Arc::new(|| {}));
    let texture = registry.register().expect("an id is left");
    texture.submit_frame(flui_painting::paint::Image::from_rgba8(
        1,
        1,
        vec![9, 9, 9, 255],
    ));
    rig.backend.script_textures(ScriptedAnswer::Panic);
    let _ = rig
        .sender
        .send(RasterCommand::Frame {
            slot: at.slot,
            snapshot: snapshot(resized, 2, DamageRegion::Unchanged, scene())
                .textures(registry.take_updates()),
        })
        .expect("accepted");
    let _ = rig.executor.step();
    assert!(
        matches!(
            rig.sender.take_failure(at.slot),
            Some(SlotFailure::Panicked(_))
        ),
        "the later turn's panic is the failure held"
    );
}

/// A panic of a turn with no frame (a resize the owner configured) marks
/// the slot's next settlement while the owner has not taken it, and not once
/// it has, whether or not a frame is in flight: a panic the owner took and
/// reported is not a later frame's (the owner treats a frame it held at the
/// take as tainted instead).
///
/// Red-check: leave the mark set when the owner takes the panic and the frame settles marked.
/// ```diff
/// src/executor/sender.rs
///   let mut state = inbox.lock();
/// - state.panicked = false;
/// ```
#[test]
fn a_panic_marks_the_next_settlement_until_the_owner_takes_it() {
    // (when the owner takes the panic, whether the frame settles marked)
    for (take, marked) in [(None, true), (Some(false), false), (Some(true), false)] {
        let mut rig = rig();
        let at = attached(&mut rig, 1);
        rig.backend.script_resize(ScriptedAnswer::Panic);
        let SendOutcome::Configured(generation) = rig
            .sender
            .send(RasterCommand::Configure {
                slot: at.slot,
                change: SlotChange::Size(DeviceSize::new(16, 16)),
            })
            .expect("accepted")
        else {
            panic!("a positive size mints a generation");
        };
        let _ = rig.executor.step();
        let taken = |rig: &Rig| {
            assert!(
                matches!(
                    rig.sender.take_failure(at.slot),
                    Some(SlotFailure::Panicked(_))
                ),
                "the resize's panic is held"
            );
        };
        if take == Some(false) {
            taken(&rig);
        }
        let resized = Attached { generation, ..at };
        let _ = rig.sender.send(frame(resized, 1)).expect("accepted");
        if take == Some(true) {
            taken(&rig);
        }
        let _ = rig.executor.step();
        let settled = drain(&rig.sender, at.slot);
        assert!(!settled.is_empty(), "the frame settles");
        assert!(
            settled
                .iter()
                .all(|settlement| settlement.panicked == marked),
            "taken {take:?}: {settled:?}"
        );
    }
}

/// Draining a slot with its failure answers both from one moment: the
/// settlements written before a panic was held, unmarked, with the panic,
/// and the panic's mark ended, so a frame settled after carries none.
///
/// Red-check: leave the mark set in `drain_outcomes_and_failure` and the later frame settles
/// marked.
/// ```diff
/// src/executor/sender.rs
///   let failure = if take {
/// -     state.panicked = false;
/// ```
#[test]
fn a_slot_drains_with_its_failure_in_one_take() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let _ = rig.sender.send(frame(at, 1)).expect("accepted");
    let _ = rig.executor.step();
    rig.backend.script_resize(ScriptedAnswer::Panic);
    let SendOutcome::Configured(generation) = rig
        .sender
        .send(RasterCommand::Configure {
            slot: at.slot,
            change: SlotChange::Size(DeviceSize::new(16, 16)),
        })
        .expect("accepted")
    else {
        panic!("a positive size mints a generation");
    };
    let _ = rig.executor.step();
    let mut settled = Vec::new();
    let failure = rig.sender.drain_outcomes_and_failure(at.slot, &mut settled);
    assert!(
        matches!(failure, Some(SlotFailure::Panicked(_))),
        "the resize's panic is taken: {failure:?}"
    );
    assert!(
        settled.len() == 1 && !settled[0].panicked,
        "the frame settled before the panic is unmarked: {settled:?}"
    );
    let resized = Attached { generation, ..at };
    let _ = rig.sender.send(frame(resized, 2)).expect("accepted");
    let _ = rig.executor.step();
    let later = drain(&rig.sender, at.slot);
    assert!(
        !later.is_empty() && later.iter().all(|settlement| !settlement.panicked),
        "a panic the owner took marks no later frame: {later:?}"
    );
}

/// A frame renders only against the generation the slot's configuration
/// has: one stamped zero, or before a resize the executor applied, settles
/// `SurfaceStale` without reaching the backend.
#[test]
fn stale_surface_generation_is_rejected_before_render() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let receipt = rig
        .sender
        .send(RasterCommand::Configure {
            slot: at.slot,
            change: SlotChange::Size(DeviceSize::new(16, 16)),
        })
        .expect("accepted");
    let SendOutcome::Configured(resized) = receipt else {
        panic!("a positive size mints a generation: {receipt:?}");
    };
    assert!(resized > at.generation);
    let unstamped = Attached {
        generation: SurfaceGeneration::ZERO,
        ..at
    };
    for stale in [at, unstamped] {
        let _ = rig.sender.send(frame(stale, 1)).expect("accepted");
        let _ = rig.executor.step();
        assert_eq!(
            verdicts(&rig.sender, at.slot),
            [(1, FrameStatus::SurfaceStale)]
        );
    }
    assert_eq!(
        rig.backend.renders(),
        [],
        "no stale frame reached the backend"
    );

    let current = Attached {
        generation: resized,
        ..at
    };
    let _ = rig.sender.send(frame(current, 2)).expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(2, FrameStatus::Presented)]
    );
    assert_eq!(
        rig.backend.renders(),
        [(at.slot, DamageRegion::Full(FullReason::FirstFrame))],
        "a resized slot redraws in full"
    );

    let unchanged = rig
        .sender
        .send(RasterCommand::Configure {
            slot: at.slot,
            change: SlotChange::Size(DeviceSize::new(0, 16)),
        })
        .expect("accepted");
    assert_eq!(unchanged, SendOutcome::Unconfigured);
    assert_eq!(
        rig.sender
            .slot_status(at.slot)
            .expect("the owner holds the slot")
            .required_generation,
        resized,
        "a zero side mints nothing"
    );
}

/// Trims coalesce to the strongest level and apply before the turn's frames.
#[test]
fn trims_coalesce_to_the_strongest_level_and_apply_before_the_frame() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let _ = rig.sender.send(frame(at, 1)).expect("accepted");
    for level in [
        MemoryPressureLevel::Moderate,
        MemoryPressureLevel::Critical,
        MemoryPressureLevel::Moderate,
    ] {
        let _ = rig
            .sender
            .send(RasterCommand::Trim(level))
            .expect("accepted");
    }
    let _ = rig.executor.step();
    let calls = rig.backend.calls();
    let after_attach = &calls[1..];
    assert_eq!(
        after_attach,
        [
            SlotCall::Reclaim(MemoryPressureLevel::Critical),
            SlotCall::Render(at.slot, DamageRegion::Full(FullReason::FirstFrame)),
        ]
    );
}

/// Each answer of the backend settles the frame by its own verdict, a failed
/// or unshown frame makes the next one repaint in full, and a lost surface or
/// a rebuilt device mints the generation the owner restamps with. A frame that settles
/// without a present tells the backend (`RasterBackend::frame_not_presented`), and whether
/// what it drew is on the screen already.
#[test]
fn every_render_outcome_settles_its_frame() {
    struct Case {
        answer: ScriptedAnswer,
        verdict: FrameStatus,
        next_damage: DamageRegion,
        restamp: bool,
    }
    let small = partial(0.0, 0.0, 4.0, 4.0);
    let cases = [
        Case {
            answer: ScriptedAnswer::Answer(PresentOutcome::Presented),
            verdict: FrameStatus::Presented,
            next_damage: small,
            restamp: false,
        },
        Case {
            answer: ScriptedAnswer::Answer(PresentOutcome::NoDamage),
            verdict: FrameStatus::NoPresent,
            next_damage: small,
            restamp: false,
        },
        Case {
            answer: ScriptedAnswer::Answer(PresentOutcome::NotShown),
            verdict: FrameStatus::NotShown,
            next_damage: RESET,
            restamp: false,
        },
        Case {
            answer: ScriptedAnswer::Fail(Error::Timeout),
            verdict: FrameStatus::Retry,
            next_damage: RESET,
            restamp: false,
        },
        Case {
            answer: ScriptedAnswer::Fail(Error::DeviceLost),
            verdict: FrameStatus::DeviceLost,
            next_damage: RESET,
            restamp: true,
        },
        Case {
            answer: ScriptedAnswer::Fail(Error::SurfaceLost),
            verdict: FrameStatus::SurfaceStale,
            next_damage: RESET,
            restamp: true,
        },
        Case {
            answer: ScriptedAnswer::Fail(Error::DeviceRequestRefused {
                cause: DeviceRequestRefusal::Overdue,
            }),
            verdict: FrameStatus::DeviceLost,
            next_damage: RESET,
            restamp: true,
        },
        Case {
            answer: ScriptedAnswer::Fail(Error::SurfaceValidation),
            verdict: FrameStatus::SurfaceStale,
            next_damage: RESET,
            restamp: true,
        },
        Case {
            answer: ScriptedAnswer::Fail(Error::SurfaceReplacementNeeded),
            verdict: FrameStatus::NotShown,
            next_damage: RESET,
            restamp: true,
        },
        Case {
            answer: ScriptedAnswer::Fail(Error::UnsupportedMaskShader),
            verdict: FrameStatus::Failed,
            next_damage: RESET,
            restamp: false,
        },
        Case {
            answer: ScriptedAnswer::Panic,
            verdict: FrameStatus::Retry,
            next_damage: RESET,
            restamp: false,
        },
    ];
    for case in cases {
        let mut rig = rig();
        let at = attached(&mut rig, 1);
        // A first presented frame, so the case's frame is not the slot's
        // first full redraw.
        let _ = rig.sender.send(frame(at, 1)).expect("accepted");
        let _ = rig.executor.step();
        let _ = verdicts(&rig.sender, at.slot);
        let panicked = matches!(case.answer, ScriptedAnswer::Panic);
        rig.backend.script_render(case.answer);
        let _ = rig
            .sender
            .send(RasterCommand::Frame {
                slot: at.slot,
                snapshot: snapshot(at, 2, small, scene()),
            })
            .expect("accepted");
        let _ = rig.executor.step();
        assert_eq!(
            verdicts(&rig.sender, at.slot),
            [(2, case.verdict)],
            "{:?}",
            case.verdict
        );
        let told: Vec<SettledFrames> = (rig.backend.calls().iter())
            .filter_map(|call| match call {
                SlotCall::NotPresented(slot, settled) if *slot == at.slot => Some(*settled),
                _ => None,
            })
            .filter(|settled| settled.frame().is_some_and(|frame| frame.epoch.get() == 2))
            .collect();
        let frame = snapshot(at, 2, small, scene()).stamp;
        let expected = match case.verdict {
            FrameStatus::Presented => None,
            FrameStatus::NoPresent => Some(SettledFrames::Unchanged(frame)),
            _ => Some(SettledFrames::Undrawn(frame)),
        };
        assert_eq!(
            told,
            Vec::from_iter(expected),
            "{:?}: a frame that settles without a present, and only one, tells its window",
            case.verdict
        );
        let failure = rig.sender.take_failure(at.slot);
        assert_eq!(
            matches!(failure, Some(SlotFailure::Panicked(_))),
            panicked,
            "a panic, and only a panic, goes into the record: {failure:?}"
        );
        let record = rig
            .sender
            .slot_status(at.slot)
            .expect("the owner holds the slot");
        assert_eq!(
            record.in_flight, 0,
            "a settled frame is no longer in flight, a panicking one too: {:?}",
            case.verdict
        );
        // A frame that settles `DeviceLost` marks the device lost, and the
        // next turn rebuilds it, which re-attaches the slot under a new
        // generation (ADR-0460 §2).
        let required = if case.verdict == FrameStatus::DeviceLost {
            assert_eq!(
                rig.sender.device().health,
                DeviceHealth::Rebuilding { attempts: 0 }
            );
            let _ = rig.executor.step();
            assert_eq!(rig.sender.device().health, DeviceHealth::Healthy);
            rig.sender
                .slot_status(at.slot)
                .expect("the owner holds the slot")
                .required_generation
        } else {
            record.required_generation
        };
        assert_eq!(
            required != at.generation,
            case.restamp,
            "{:?}",
            case.verdict
        );
        let next = Attached {
            generation: required,
            ..at
        };
        let _ = rig
            .sender
            .send(RasterCommand::Frame {
                slot: at.slot,
                snapshot: snapshot(next, 3, small, scene()),
            })
            .expect("accepted");
        let _ = rig.executor.step();
        assert_eq!(
            verdicts(&rig.sender, at.slot),
            [(3, FrameStatus::Presented)],
            "the next frame renders after {:?}",
            case.verdict
        );
        assert_eq!(
            rig.backend.renders().last(),
            Some(&(at.slot, case.next_damage)),
            "{:?}",
            case.verdict
        );
    }
}

/// The GPU's refusal of a frame's work, as `Error::Gpu` carries it.
fn gpu_error(fault: flui_foundation::GpuFault) -> Error {
    Error::Gpu {
        fault,
        message: format!("the device refused the frame ({fault})"),
    }
}

/// Send `at` its frame `epoch`, answered by `answer` when given, turn the
/// executor once and answer what the frame settled as.
fn settle_one(
    rig: &mut Rig,
    at: Attached,
    epoch: u64,
    answer: Option<ScriptedAnswer>,
) -> RasterOutcome {
    if let Some(answer) = answer {
        rig.backend.script_render(answer);
    }
    let _ = rig
        .sender
        .send(RasterCommand::Frame {
            slot: at.slot,
            snapshot: snapshot(at, epoch, partial(0.0, 0.0, 4.0, 4.0), scene()),
        })
        .expect("accepted");
    let _ = rig.executor.step();
    let mut settled = drain(&rig.sender, at.slot);
    assert_eq!(settled.len(), 1, "frame {epoch} settles once");
    settled.remove(0)
}

/// Each step of ADR-0460 §2's escalation, by the frame's place in the run of
/// frames the GPU refused: the first settles `Retry` with its fault, lets the
/// painter go and the next frame repaints in full, the second settles
/// `Failed`, the third `DeviceLost` with the device marked lost. A shown
/// frame ends the run, and so does the device's rebuild.
///
/// Red-check: keep the streak over a shown frame and the run after it starts at its second step.
/// ```diff
/// src/executor/draw.rs
/// - slot.faults.reset();
///   rebuilds.presented();
/// ```
/// Red-check: skip `lose_device` and the device is not marked lost.
/// ```diff
/// src/executor/draw.rs
/// - shared.ask_backend(&mut after, || backend.lose_device());
/// ```
/// Red-check: skip the painter reset of a fault and the painter epoch stays.
/// ```diff
/// src/executor/draw.rs
///   Some(fault) => {
/// -     shared.note_painter_reset();
/// ```
/// Red-check: keep the streak over a rebuild and the new device's first fault settles `DeviceLost`.
/// ```diff
/// src/executor.rs
/// - slot.faults.reset();
///   let mut state = slot.inbox.lock();
/// ```
#[test]
fn a_gpu_fault_streak_retries_then_fails_then_loses_the_device() {
    use flui_engine::executor::RasterBackend;
    use flui_foundation::GpuFault;

    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let warm = settle_one(&mut rig, at, 1, None);
    assert_eq!((warm.status, warm.fault), (FrameStatus::Presented, None));

    let painter = rig.sender.device().painter_epoch;
    let first = settle_one(
        &mut rig,
        at,
        2,
        Some(ScriptedAnswer::Fail(gpu_error(GpuFault::OutOfMemory))),
    );
    assert_eq!(
        (first.status, first.fault),
        (FrameStatus::Retry, Some(GpuFault::OutOfMemory))
    );
    assert_ne!(
        rig.sender.device().painter_epoch,
        painter,
        "a faulted frame lets the painter go"
    );
    let shown = settle_one(&mut rig, at, 3, None);
    assert_eq!(shown.status, FrameStatus::Presented);
    assert_eq!(
        rig.backend.renders().last(),
        Some(&(at.slot, RESET)),
        "the frame after a refused one repaints in full"
    );

    let mut statuses = Vec::new();
    for epoch in 4..7 {
        let settled = settle_one(
            &mut rig,
            at,
            epoch,
            Some(ScriptedAnswer::Fail(gpu_error(GpuFault::Validation))),
        );
        assert_eq!(settled.fault, Some(GpuFault::Validation));
        statuses.push(settled.status);
    }
    assert_eq!(
        statuses,
        [
            FrameStatus::Retry,
            FrameStatus::Failed,
            FrameStatus::DeviceLost
        ],
        "a shown frame ended the first run"
    );
    assert!(
        RasterBackend::is_device_lost(&rig.backend),
        "the third refused frame marks the device lost"
    );

    let _ = rig.executor.step();
    assert_eq!(rebuilds(&rig.backend), 1, "the lost device is rebuilt");
    assert_eq!(rig.sender.device().health, DeviceHealth::Healthy);
    let at = restamped(&rig, at);
    let fresh = settle_one(
        &mut rig,
        at,
        7,
        Some(ScriptedAnswer::Fail(gpu_error(GpuFault::Validation))),
    );
    assert_eq!(
        fresh.status,
        FrameStatus::Retry,
        "a fault of the old device does not count against the new one"
    );
}

/// Keeps the text a device log prints of each event's fields: those marked `.public`, since
/// logcat and Apple's unified log withhold the rest (`flui_log::privacy`).
struct KeepsPublishedFields(Arc<CrossThreadMutex<Vec<String>>>);

impl tracing::Subscriber for KeepsPublishedFields {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        struct Published<'a>(&'a mut Vec<String>);
        impl tracing::field::Visit for Published<'_> {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                if field.name().ends_with(".public") {
                    self.0.push(format!("{}={value:?}", field.name()));
                }
            }
        }
        event.record(&mut Published(&mut self.0.lock()));
    }

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

/// A frame the GPU refused names its cause in a phone's log, which is all a report from a device
/// has: the fault's kind and the driver's words reach the published fields.
///
/// Red-check: log the failed frame's error without `.public` and the log reads `<private>`.
/// ```diff
/// src/executor.rs
/// - error.public = %error,
/// + error = %error,
/// ```
#[test]
fn a_device_log_names_why_the_gpu_refused_a_frame() {
    use flui_foundation::GpuFault;

    let kept = Arc::new(CrossThreadMutex::new(Vec::<String>::new()));
    tracing::subscriber::with_default(KeepsPublishedFields(Arc::clone(&kept)), || {
        let mut rig = rig();
        let at = attached(&mut rig, 1);
        let refused = settle_one(
            &mut rig,
            at,
            1,
            Some(ScriptedAnswer::Fail(gpu_error(GpuFault::OutOfMemory))),
        );
        assert_eq!(refused.status, FrameStatus::Retry);
    });

    let cause = gpu_error(GpuFault::OutOfMemory).to_string();
    let kept = kept.lock();
    assert!(
        kept.contains(&format!("error.public={cause}")),
        "{cause:?} is in {kept:?}"
    );
}

/// A fault every frame raises, whatever device draws it, asks for two device
/// rebuilds and no third (ADR-0460 §2): the third run's third frame fails with
/// the device kept, and the slot holds `GpuFaultPersists` once. Frames that
/// fault on stay `Failed`, and a presented frame gives the rebuilds back.
///
/// Red-check: give the rebuilds back on a rebuild and the third run loses the device again.
/// ```diff
/// src/executor.rs
///   self.shared.note_painter_reset();
/// + self.fault_rebuilds.presented();
/// ```
/// Red-check: hold the error on every failed frame and the fourth run's slot holds it again.
/// ```diff
/// src/executor/verdict.rs
/// - rebuilds.told = true;
/// ```
#[test]
fn a_fault_every_frame_raises_fails_its_frames_after_two_rebuilds() {
    use flui_engine::executor::RasterBackend;
    use flui_foundation::GpuFault;

    let refused = || Some(ScriptedAnswer::Fail(gpu_error(GpuFault::Validation)));
    let mut rig = rig();
    let mut at = attached(&mut rig, 1);
    let _ = settle_one(&mut rig, at, 1, None);
    let epoch = Cell::new(1);
    let next = || {
        epoch.set(epoch.get() + 1);
        epoch.get()
    };
    let run = |rig: &mut Rig, at: Attached| -> Vec<FrameStatus> {
        (0..3)
            .map(|_| settle_one(rig, at, next(), refused()).status)
            .collect()
    };
    for rebuilt in 1..=2 {
        assert_eq!(
            run(&mut rig, at),
            [
                FrameStatus::Retry,
                FrameStatus::Failed,
                FrameStatus::DeviceLost
            ],
            "run {rebuilt}"
        );
        let _ = rig.executor.step();
        assert_eq!(rebuilds(&rig.backend), rebuilt);
        at = restamped(&rig, at);
    }
    assert_eq!(
        run(&mut rig, at),
        [FrameStatus::Retry, FrameStatus::Failed, FrameStatus::Failed],
        "no third rebuild"
    );
    assert!(!RasterBackend::is_device_lost(&rig.backend));
    let Some(SlotFailure::Refused(Error::GpuFaultPersists { fault, rebuilds: 2 })) =
        rig.sender.take_failure(at.slot)
    else {
        panic!("the slot holds why its frames fail");
    };
    assert_eq!(fault, GpuFault::Validation);
    assert_eq!(
        run(&mut rig, at),
        [FrameStatus::Failed; 3],
        "the faults go on failing"
    );
    assert!(rig.sender.take_failure(at.slot).is_none(), "told once");

    assert_eq!(
        settle_one(&mut rig, at, next(), None).status,
        FrameStatus::Presented
    );
    assert_eq!(
        run(&mut rig, at),
        [
            FrameStatus::Retry,
            FrameStatus::Failed,
            FrameStatus::DeviceLost
        ],
        "a presented frame gives the rebuilds back"
    );
}

/// On browser WebGPU, a frame settles optimistically as `Presented` while its
/// three error scopes remain pending (ADR-0460 §1). A late fault wakes the
/// executor, runs §2's escalation (`Retry`, `Failed`, `DeviceLost`), resets
/// the painter, marks full-surface damage debt for the next frame, and records
/// a `LateFrameFault` for the owner. A device rebuild ignores stale late
/// answers from the replaced device, and a clean scope completion
/// (`CleanPresented`) resets the streak.
#[test]
fn a_late_error_scope_fault_wakes_escalates_and_repaints_in_full() {
    use flui_engine::executor::RasterBackend;
    use flui_engine::testing::SlotCall;
    use flui_foundation::{FrameEpoch, GpuFault};

    let mut rig = rig();
    rig.backend.set_async_error_scopes(true);
    let at = attached(&mut rig, 1);

    // Frame 1 presents optimistically with scopes still pending.
    let first = settle_one(&mut rig, at, 1, None);
    assert_eq!((first.status, first.fault), (FrameStatus::Presented, None));
    assert_eq!(rig.backend.pending_error_scope_draws(at.slot), 1);
    assert!(!rig.sender.has_pending_late_answers());

    // First scope reports OutOfMemory, second reports Validation: first wins.
    let painter_before = rig.sender.device().painter_epoch;
    let wakes_before = rig.wakes.load(Ordering::SeqCst);
    rig.backend.answer_error_scopes(
        at.slot,
        FrameEpoch::from_raw(1),
        [
            Some(GpuFault::OutOfMemory),
            Some(GpuFault::Validation),
            None,
        ],
    );
    assert!(
        rig.sender.has_pending_late_answers(),
        "late fault marks pending answers for an inline owner"
    );
    let _ = rig.executor.step();
    assert!(!rig.sender.has_pending_late_answers());
    assert!(
        rig.wakes.load(Ordering::SeqCst) > wakes_before,
        "late fault wakes the owner"
    );
    assert_ne!(
        rig.sender.device().painter_epoch,
        painter_before,
        "late fault resets the painter"
    );
    assert!(
        rig.backend
            .calls()
            .contains(&SlotCall::LateFault(at.slot, GpuFault::OutOfMemory)),
        "backend resets retained state for the late fault"
    );
    let mut late = Vec::new();
    assert_eq!(rig.sender.drain_late_faults(at.slot, &mut late), 1);
    assert_eq!(late[0].address, at.address);
    assert_eq!(late[0].epoch, FrameEpoch::from_raw(1));
    assert_eq!(late[0].status, FrameStatus::Retry);
    assert_eq!(late[0].fault, GpuFault::OutOfMemory);

    // Frame 2 must repaint in full (`RESET`) due to the late fault's damage debt.
    let second = settle_one(&mut rig, at, 2, None);
    assert_eq!(second.status, FrameStatus::Presented);
    assert_eq!(
        rig.backend.renders().last(),
        Some(&(at.slot, RESET)),
        "the frame after a late fault repaints in full"
    );

    // Frame 2 and Frame 3 fault late: streak escalates to Failed, then DeviceLost.
    rig.backend.answer_error_scopes(
        at.slot,
        FrameEpoch::from_raw(2),
        [None, Some(GpuFault::Validation), None],
    );
    let _ = rig.executor.step();
    late.clear();
    assert_eq!(rig.sender.drain_late_faults(at.slot, &mut late), 1);
    assert_eq!(late[0].status, FrameStatus::Failed);
    assert_eq!(late[0].fault, GpuFault::Validation);

    let third = settle_one(&mut rig, at, 3, None);
    assert_eq!(third.status, FrameStatus::Presented);
    // Queue a 4th draw on the old device whose scope stays unresolved across rebuild.
    let stale_old = settle_one(&mut rig, at, 4, None);
    assert_eq!(stale_old.status, FrameStatus::Presented);

    rig.backend.answer_error_scopes(
        at.slot,
        FrameEpoch::from_raw(3),
        [None, None, Some(GpuFault::Internal)],
    );
    let _ = rig.executor.step();
    late.clear();
    assert_eq!(rig.sender.drain_late_faults(at.slot, &mut late), 1);
    assert_eq!(late[0].status, FrameStatus::DeviceLost);
    assert!(
        RasterBackend::is_device_lost(&rig.backend),
        "third late fault marks the device lost"
    );

    // Rebuild the device; resolving epoch 4 from the old device must be ignored.
    let _ = rig.executor.step();
    assert_eq!(rebuilds(&rig.backend), 1);
    assert_eq!(rig.sender.device().health, DeviceHealth::Healthy);
    rig.backend.answer_error_scopes(
        at.slot,
        FrameEpoch::from_raw(4),
        [Some(GpuFault::Validation), None, None],
    );
    assert!(
        !rig.sender.has_pending_late_answers(),
        "stale scope from replaced device must not wake"
    );
    let _ = rig.executor.step();
    late.clear();
    assert_eq!(rig.sender.drain_late_faults(at.slot, &mut late), 0);

    // On the new device, a clean draw resets the fault streak.
    let at = restamped(&rig, at);
    let clean = settle_one(&mut rig, at, 5, None);
    assert_eq!(clean.status, FrameStatus::Presented);
    rig.backend
        .answer_error_scopes(at.slot, FrameEpoch::from_raw(5), [None, None, None]);
    let _ = rig.executor.step();
    assert_eq!(rig.backend.pending_error_scope_draws(at.slot), 0);

    let after_clean = settle_one(&mut rig, at, 6, None);
    assert_eq!(after_clean.status, FrameStatus::Presented);
    rig.backend.answer_error_scopes(
        at.slot,
        FrameEpoch::from_raw(6),
        [Some(GpuFault::Validation), None, None],
    );
    let _ = rig.executor.step();
    late.clear();
    assert_eq!(rig.sender.drain_late_faults(at.slot, &mut late), 1);
    assert_eq!(
        late[0].status,
        FrameStatus::Retry,
        "a clean frame on the new device starts a fresh streak"
    );
}

/// An asynchronous error-scope answer arriving after its slot detached is
/// silently dropped and wakes nobody (ADR-0460 §1).
#[test]
fn a_late_error_scope_answer_for_a_detached_slot_is_dropped() {
    use flui_foundation::{FrameEpoch, GpuFault};

    let mut rig = rig();
    rig.backend.set_async_error_scopes(true);
    let at = attached(&mut rig, 1);
    let first = settle_one(&mut rig, at, 1, None);
    assert_eq!(first.status, FrameStatus::Presented);

    rig.sender
        .send(RasterCommand::Detach { slot: at.slot })
        .expect("detach queues");
    let _ = rig.executor.step();

    let wakes_before = rig.wakes.load(Ordering::SeqCst);
    rig.backend.answer_error_scopes(
        at.slot,
        FrameEpoch::from_raw(1),
        [Some(GpuFault::Validation), None, None],
    );
    assert!(!rig.sender.has_pending_late_answers());
    assert_eq!(rig.wakes.load(Ordering::SeqCst), wakes_before);
    let _ = rig.executor.step();
    let mut late = Vec::new();
    assert_eq!(rig.sender.drain_late_faults(at.slot, &mut late), 0);
}

/// When a late error-scope fault arrives before the owner has drained the
/// frame's initial optimistic settlement, the settlement in the inbox is
/// corrected in place and no separate `LateFrameFault` is queued.
#[test]
fn a_late_fault_for_an_undrained_settlement_corrects_it_in_place() {
    use flui_foundation::{FrameEpoch, GpuFault};

    let mut rig = rig();
    rig.backend.set_async_error_scopes(true);
    let at = attached(&mut rig, 1);
    let _ = rig
        .sender
        .send(RasterCommand::Frame {
            slot: at.slot,
            snapshot: snapshot(at, 1, partial(0.0, 0.0, 4.0, 4.0), scene()),
        })
        .expect("submit queues");
    let _ = rig.executor.step();

    rig.backend.answer_error_scopes(
        at.slot,
        FrameEpoch::from_raw(1),
        [None, Some(GpuFault::Validation), None],
    );
    let _ = rig.executor.step();

    let mut late = Vec::new();
    assert_eq!(
        rig.sender.drain_late_faults(at.slot, &mut late),
        0,
        "corrected in place rather than duplicated as a late fault"
    );
    let mut outcomes = Vec::new();
    assert_eq!(rig.sender.drain_outcomes(at.slot, &mut outcomes), 1);
    assert_eq!(outcomes[0].status, FrameStatus::Retry);
    assert_eq!(outcomes[0].fault, Some(GpuFault::Validation));
}

/// A frame that presents nothing (not shown, no damage, hidden) between two
/// faulted frames neither ends the run nor adds to it: the second fault
/// settles `Failed`. A presented frame ends it.
///
/// Red-check: reset the streak on any shown frame and the second fault after a no-damage frame
/// settles `Retry`.
/// ```diff
/// src/executor/draw.rs
/// - DrawResult::Shown {
/// -     outcome: PresentOutcome::Presented,
/// -     ..
/// - } => {
/// + DrawResult::Shown { .. } => {
/// ```
/// Red-check: count a not-shown frame into the run and the second fault settles `DeviceLost`.
/// ```diff
/// src/executor/draw.rs
/// - DrawResult::Shown { .. } | DrawResult::NotShown => None,
/// + DrawResult::NotShown => {
/// +     let _counted = escalate(slot, rebuilds, GpuFault::OutOfMemory);
/// +     None
/// + }
/// + DrawResult::Shown { .. } => None,
/// ```
#[test]
fn an_unshown_frame_neither_breaks_nor_extends_a_fault_run() {
    use flui_foundation::GpuFault;

    let refused = || Some(ScriptedAnswer::Fail(gpu_error(GpuFault::OutOfMemory)));
    let hidden = |rig: &Rig, at: Attached, visibility: SlotVisibility| {
        let _ = rig
            .sender
            .send(RasterCommand::Configure {
                slot: at.slot,
                change: SlotChange::Visibility(visibility),
            })
            .expect("accepted");
    };
    for between in ["not shown", "no damage", "hidden"] {
        let mut rig = rig();
        let at = attached(&mut rig, 1);
        let _ = settle_one(&mut rig, at, 1, None);
        assert_eq!(
            settle_one(&mut rig, at, 2, refused()).status,
            FrameStatus::Retry
        );
        let unshown = match between {
            "not shown" => settle_one(
                &mut rig,
                at,
                3,
                Some(ScriptedAnswer::Answer(PresentOutcome::NotShown)),
            ),
            "no damage" => settle_one(
                &mut rig,
                at,
                3,
                Some(ScriptedAnswer::Answer(PresentOutcome::NoDamage)),
            ),
            _ => {
                hidden(&rig, at, SlotVisibility::Hidden);
                let settled = settle_one(&mut rig, at, 3, None);
                hidden(&rig, at, SlotVisibility::Shown);
                settled
            }
        };
        assert_ne!(unshown.status, FrameStatus::Presented, "{between}");
        assert_eq!(
            settle_one(&mut rig, at, 4, refused()).status,
            FrameStatus::Failed,
            "{between}"
        );
        assert_eq!(
            settle_one(&mut rig, at, 5, None).status,
            FrameStatus::Presented
        );
        assert_eq!(
            settle_one(&mut rig, at, 6, refused()).status,
            FrameStatus::Retry,
            "{between}: a presented frame ends the run"
        );
    }
}

/// An error that settles `DeviceLost` marks the device lost, whichever path
/// it came back by, so the executor's loss handling rebuilds it.
///
/// Red-check: skip `lose_device` for a `DeviceLost` verdict and a frame that failed with
/// `DeviceLost` or `DeviceRequestRefused` leaves the device standing.
/// ```diff
/// src/executor/draw.rs
/// - shared.ask_backend(&mut after, || backend.lose_device());
/// ```
#[test]
fn status_of_device_lost_variants_mark_the_domain_lost() {
    use flui_engine::executor::RasterBackend;

    for error in [
        Error::DeviceRequestRefused {
            cause: DeviceRequestRefusal::Overdue,
        },
        Error::DeviceLost,
    ] {
        let mut rig = rig();
        let at = attached(&mut rig, 1);
        let _ = settle_one(&mut rig, at, 1, None);
        let name = format!("{error:?}");
        let settled = settle_one(&mut rig, at, 2, Some(ScriptedAnswer::Fail(error)));
        assert_eq!(settled.status, FrameStatus::DeviceLost, "{name}");
        assert!(RasterBackend::is_device_lost(&rig.backend), "{name}");
    }
}

/// Frames that panic after their work raised a GPU fault settle by the fault,
/// step by step through the run as refused ones do, and each panic stays the
/// slot's held failure.
///
/// Red-check: ignore `take_unwound_fault` after a contained panic and the frames settle `Retry`
/// with no fault.
/// ```diff
/// src/executor/draw.rs
/// - let fault = shared
/// -     .ask_backend(&mut after, || backend.take_unwound_fault())
/// -     .flatten();
/// + let fault: Option<GpuFault> = None;
/// ```
/// Red-check: settle an unwound fault `Retry` instead of escalating it and the third leaves the
/// device standing.
/// ```diff
/// src/executor/draw.rs
/// - Some(fault) => escalate(slot, rebuilds, fault),
/// - None => FrameStatus::Retry,
/// + Some(_) | None => FrameStatus::Retry,
/// ```
#[test]
fn a_frame_that_panics_after_a_fault_settles_by_the_fault_and_holds_the_panic() {
    use flui_engine::executor::RasterBackend;
    use flui_foundation::GpuFault;

    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let _ = settle_one(&mut rig, at, 1, None);
    for (epoch, status) in [
        (2, FrameStatus::Retry),
        (3, FrameStatus::Failed),
        (4, FrameStatus::DeviceLost),
    ] {
        let settled = settle_one(
            &mut rig,
            at,
            epoch,
            Some(ScriptedAnswer::PanicAfterFault(GpuFault::OutOfMemory)),
        );
        assert_eq!(
            (settled.status, settled.fault),
            (status, Some(GpuFault::OutOfMemory))
        );
        assert_eq!(
            held_panic(&rig, at),
            "scripted render panic after a GPU fault"
        );
    }
    assert!(RasterBackend::is_device_lost(&rig.backend));
}

/// The text of the panic `at` holds, its payload discarded.
fn held_panic(rig: &Rig, at: Attached) -> String {
    let Some(SlotFailure::Panicked(payload)) = rig.sender.take_failure(at.slot) else {
        panic!("a panic is the slot's held failure");
    };
    let text = payload
        .text()
        .expect("a scripted panic carries its text")
        .to_owned();
    drop(payload);
    text
}

/// A backend call made after a frame's draw that panics (taking the fault an
/// unwound frame left, losing the device) is contained: alone, its panic is
/// the slot's held failure and the frame still settles; after the draw's own
/// panic, the draw's is held and the later one goes. The executor draws the
/// next frame.
///
/// Red-check: drop the panic of a call after the draw instead of holding it and the single-panic
/// rows hold nothing.
/// ```diff
/// src/executor/turn.rs
/// - if let Some(payload) = after {
/// -     self.failures.join(SlotFailure::Panicked(payload));
/// - }
/// + drop(after);
/// ```
/// Red-check: hold it in place of the draw's and the two-panic rows hold the later text.
/// ```diff
/// src/executor/turn.rs
/// -        let ending = self.end_draw(draw_result, frame.stamp);
/// + if let Some(payload) = after {
/// +     self.failures.join(SlotFailure::Panicked(payload));
/// + }
/// + let after: Option<flui_foundation::panic::CaughtPanic> = None;
/// + let ending = self.end_draw(draw_result, frame.stamp);
/// ```
#[test]
fn a_panic_in_a_backend_call_after_the_draw_is_held_after_the_draws_own() {
    use flui_foundation::GpuFault;

    let refused = || Some(ScriptedAnswer::Fail(gpu_error(GpuFault::Validation)));
    let unwound = || Some(ScriptedAnswer::PanicAfterFault(GpuFault::Validation));
    // (what the third faulted frame does, which call after it panics, the
    // status it settles with, the panic held)
    let rows = [
        (
            refused(),
            "lose_device",
            FrameStatus::DeviceLost,
            "scripted lose_device panic",
        ),
        (
            unwound(),
            "lose_device",
            FrameStatus::DeviceLost,
            "scripted render panic after a GPU fault",
        ),
        (
            unwound(),
            "take_unwound_fault",
            FrameStatus::Retry,
            "scripted render panic after a GPU fault",
        ),
    ];
    for (answer, call, status, held) in rows {
        let mut rig = rig();
        let at = attached(&mut rig, 1);
        let _ = settle_one(&mut rig, at, 1, None);
        let _ = settle_one(&mut rig, at, 2, refused());
        let _ = settle_one(&mut rig, at, 3, refused());
        match call {
            "lose_device" => rig.backend.panic_in_next_lose_device(),
            _ => rig.backend.panic_in_next_take_unwound_fault(),
        }
        let settled = settle_one(&mut rig, at, 4, answer);
        assert_eq!(settled.status, status, "{call}");
        assert_eq!(held_panic(&rig, at), held, "{call}");
        assert_eq!(
            settle_one(&mut rig, at, 5, None).status,
            FrameStatus::Presented,
            "{call}: the executor draws on"
        );
    }
}

/// A scene lent to `render_immediate` whose work the device refused answers
/// the fault, lets the painter go, owes the slot a full repaint and counts in
/// the slot's run; a panic of the device's loss after it is the slot's held
/// failure, and keeps where it was raised in a debug build that records it (ADR-0537).
///
/// Red-check: drop the panic of a call after a lent draw and the slot holds nothing.
/// ```diff
/// src/executor.rs
/// - if let Some(payload) = after {
/// -     hold(&held.inbox, SlotFailure::Panicked(payload), &mut first);
/// - }
/// + drop(after);
/// ```
/// Red-check: leave a lent fault out of the run and the next faulted frame settles `Retry`.
/// ```diff
/// src/executor.rs
/// + held.faults.reset();
///          if draw_result.painted() {
/// ```
#[test]
fn a_lent_scene_the_device_refused_counts_in_the_slots_run() {
    use flui_engine::executor::FontReset;
    use flui_foundation::GpuFault;

    flui_foundation::panic::location::install_hook();
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let _ = settle_one(&mut rig, at, 1, None);
    let painter = rig.sender.device().painter_epoch;
    rig.backend
        .script_render(ScriptedAnswer::Fail(gpu_error(GpuFault::OutOfMemory)));
    let lent = rig
        .executor
        .render_immediate(at.slot, &scene(), FontReset::Keep);
    assert!(
        matches!(
            lent,
            Err(Error::Gpu {
                fault: GpuFault::OutOfMemory,
                ..
            })
        ),
        "{lent:?}"
    );
    assert_ne!(rig.sender.device().painter_epoch, painter);
    let second = settle_one(
        &mut rig,
        at,
        2,
        Some(ScriptedAnswer::Fail(gpu_error(GpuFault::OutOfMemory))),
    );
    assert_eq!(
        second.status,
        FrameStatus::Failed,
        "the lent fault was the first"
    );
    assert_eq!(rig.backend.renders().last(), Some(&(at.slot, RESET)));

    rig.backend.panic_in_next_lose_device();
    rig.backend
        .script_render(ScriptedAnswer::Fail(gpu_error(GpuFault::OutOfMemory)));
    let third = rig
        .executor
        .render_immediate(at.slot, &scene(), FontReset::Keep);
    assert!(matches!(third, Err(Error::Gpu { .. })), "{third:?}");
    let Some(SlotFailure::Panicked(held)) = rig.sender.take_failure(at.slot) else {
        panic!("a panic is the slot's held failure");
    };
    assert_eq!(held.text(), Some("scripted lose_device panic"));
    // `Location::file` spells the path with the host's separator, so it is read as a path.
    assert_eq!(
        held.location()
            .map(|location| std::path::Path::new(location.file())
                .ends_with("crates/flui-engine/src/testing/scripted_slots.rs")),
        cfg!(debug_assertions).then_some(true),
        "the held panic keeps the scripted backend's line"
    );
}

/// An attach the backend refuses or panics in leaves the slot `Refused`
/// with its failure: a frame sent before the refusal settles `Failed`, later
/// commands are refused, and a detach frees its id.
#[test]
fn a_refused_attach_settles_its_pending_frame_failed() {
    for answer in [
        ScriptedAnswer::Fail(Error::InvalidTargetSize {
            width: 8,
            height: 8,
        }),
        ScriptedAnswer::Panic,
    ] {
        let mut rig = rig();
        let panicked = matches!(answer, ScriptedAnswer::Panic);
        rig.backend.script_attach(answer);
        let slot = rig.sender.mint_slot().expect("a slot id is left");
        let SendOutcome::Configured(generation) = rig
            .sender
            .send(attach_command(slot, address(1)))
            .expect("accepted")
        else {
            panic!("a positive size configures the slot");
        };
        let at = Attached {
            slot,
            address: address(1),
            generation,
        };
        let _ = rig
            .sender
            .send(frame(at, 1))
            .expect("accepted before the refusal");
        let _ = rig.executor.step();
        assert_eq!(phase(&rig.sender, slot), SlotPhase::Refused);
        assert_eq!(verdicts(&rig.sender, slot), [(1, FrameStatus::Failed)]);
        let failure = rig.sender.take_failure(slot);
        assert_eq!(
            matches!(failure, Some(SlotFailure::Panicked(_))),
            panicked,
            "{failure:?}"
        );
        assert!(failure.is_some());
        let refused = rig.sender.send(frame(at, 2)).expect_err("refused slot");
        assert!(matches!(refused, RasterSendError::StaleSlot(_)));

        let _ = rig
            .sender
            .send(RasterCommand::Detach { slot })
            .expect("a refused slot detaches");
        let _ = rig.executor.step();
        assert_eq!(phase(&rig.sender, slot), SlotPhase::Detached);
        assert_eq!(
            rig.sender.mint_slot().expect("a slot id is left").index(),
            slot.index(),
            "its index is free again"
        );
    }
}

/// A slot that is not shown renders nothing: its frames settle `NotShown`,
/// and its first frame once shown again repaints in full.
#[test]
fn a_slot_that_is_not_shown_settles_not_shown_and_redraws_in_full_when_shown() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let _ = rig.sender.send(frame(at, 1)).expect("accepted");
    let _ = rig.executor.step();
    let _ = verdicts(&rig.sender, at.slot);
    for visibility in [
        SlotVisibility::Hidden,
        SlotVisibility::Minimized,
        SlotVisibility::Occluded,
    ] {
        let _ = rig
            .sender
            .send(RasterCommand::Configure {
                slot: at.slot,
                change: SlotChange::Visibility(visibility),
            })
            .expect("accepted");
        let _ = rig.sender.send(frame(at, 2)).expect("accepted");
        let _ = rig.executor.step();
        assert_eq!(
            verdicts(&rig.sender, at.slot),
            [(2, FrameStatus::NotShown)],
            "{visibility:?}"
        );
    }
    assert_eq!(rig.backend.renders().len(), 1, "no hidden frame rendered");
    let _ = rig
        .sender
        .send(RasterCommand::Configure {
            slot: at.slot,
            change: SlotChange::Visibility(SlotVisibility::Shown),
        })
        .expect("accepted");
    let _ = rig
        .sender
        .send(RasterCommand::Frame {
            slot: at.slot,
            snapshot: snapshot(at, 3, partial(0.0, 0.0, 2.0, 2.0), scene()),
        })
        .expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(3, FrameStatus::Presented)]
    );
    assert_eq!(rig.backend.renders().last(), Some(&(at.slot, RESET)));
}

/// A window hidden and shown again with no frame between is painted in full:
/// what its system kept of it while it was hidden is not known.
///
/// Red-check: the shown window owes nothing, and its frame paints its damage alone.
/// ```diff
/// src/executor/turn.rs
///              if !self.slot.visibility.is_shown() && visibility.is_shown() {
/// -                self.slot.owe_full(RESET);
///              }
/// ```
#[test]
fn a_window_shown_again_with_no_frame_between_redraws_in_full() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let _ = rig.sender.send(frame(at, 1)).expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(1, FrameStatus::Presented)]
    );
    for visibility in [SlotVisibility::Hidden, SlotVisibility::Shown] {
        let _ = rig
            .sender
            .send(RasterCommand::Configure {
                slot: at.slot,
                change: SlotChange::Visibility(visibility),
            })
            .expect("accepted");
        let _ = rig.executor.step();
    }
    let _ = rig
        .sender
        .send(RasterCommand::Frame {
            slot: at.slot,
            snapshot: snapshot(at, 2, partial(0.0, 0.0, 2.0, 2.0), scene()),
        })
        .expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(rig.backend.renders().last(), Some(&(at.slot, RESET)));
}

/// The host is woken once per turn that settled a frame, and a wake that
/// panics is resumed after the turn committed: the settlement is there and
/// the next turn runs.
#[test]
fn a_panicking_host_wake_is_resumed_after_the_turn_committed() {
    let backend = ScriptedSlots::new();
    let wakes = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&wakes);
    let (executor, sender) = RasterExecutor::new(
        backend.clone(),
        std::rc::Rc::new(flui_foundation::SystemClock),
        move || {
            assert!(
                counted.fetch_add(1, Ordering::SeqCst) != 0,
                "the first wake panics"
            );
        },
        || {},
    );
    let mut rig = Rig {
        executor,
        sender,
        backend,
        wakes,
        clock: ManualClock::new(),
    };
    let at = attached(&mut rig, 1);
    assert_eq!(
        rig.wakes.load(Ordering::SeqCst),
        0,
        "an attach settles nothing"
    );
    let _ = rig.sender.send(frame(at, 1)).expect("accepted");
    let mut caught = FirstPanic::new();
    let turn = caught.contain(|| rig.executor.step());
    assert!(
        turn.is_none() && caught.into_payload().is_some(),
        "the wake's panic is resumed"
    );
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(1, FrameStatus::Presented)]
    );
    let _ = rig.sender.send(frame(at, 2)).expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(2, FrameStatus::Presented)]
    );
    assert_eq!(rig.wakes.load(Ordering::SeqCst), 2);
}

/// A resize the backend refuses for now or panics in is held in the slot's
/// record, and stays pending: frames stamped with the minted generation settle
/// `SurfaceStale` until a later turn applies it, and then render.
#[test]
fn a_failed_resize_is_held_in_the_record_and_retried_next_turn() {
    for answer in [ScriptedAnswer::Fail(Error::Timeout), ScriptedAnswer::Panic] {
        let mut rig = rig();
        let panicked = matches!(answer, ScriptedAnswer::Panic);
        let at = attached(&mut rig, 1);
        rig.backend.script_resize(answer);
        let SendOutcome::Configured(resized) = rig
            .sender
            .send(RasterCommand::Configure {
                slot: at.slot,
                change: SlotChange::Size(DeviceSize::new(16, 16)),
            })
            .expect("accepted")
        else {
            panic!("a positive size mints a generation");
        };
        let current = Attached {
            generation: resized,
            ..at
        };
        let _ = rig.sender.send(frame(current, 1)).expect("accepted");
        let _ = rig.executor.step();
        assert_eq!(
            verdicts(&rig.sender, at.slot),
            [(1, FrameStatus::SurfaceStale)]
        );
        let failure = rig.sender.take_failure(at.slot);
        match failure {
            Some(SlotFailure::Panicked(_)) => assert!(panicked),
            Some(SlotFailure::Refused(_)) => assert!(!panicked),
            Some(_) => panic!("the failed resize is a refusal or a panic"),
            None => panic!("the failed resize is held in the record"),
        }

        let _ = rig.sender.send(frame(current, 2)).expect("accepted");
        let _ = rig.executor.step();
        assert_eq!(
            verdicts(&rig.sender, at.slot),
            [(2, FrameStatus::Presented)],
            "the next turn retries the resize"
        );
        let resizes = rig
            .backend
            .calls()
            .into_iter()
            .filter(|call| matches!(call, SlotCall::Resize(..)))
            .count();
        assert_eq!(resizes, 2);
    }
}

/// Counts the `WARN` events of the executor's resize refusals.
#[derive(Default)]
struct CountsResizeWarnings(Arc<AtomicUsize>);

impl tracing::Subscriber for CountsResizeWarnings {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        struct Message(bool);
        impl tracing::field::Visit for Message {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                if field.name() == "message" {
                    self.0 |= format!("{value:?}").contains("resize refused");
                }
            }
        }
        let mut message = Message(false);
        event.record(&mut message);
        if *event.metadata().level() == tracing::Level::WARN && message.0 {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

/// A size the backend always refuses (over the device's limit) is not retried:
/// the record holds why, frames stamped for it settle `SurfaceStale`, and the
/// refusal warns once however many turns and sends repeat it. A later size the
/// backend accepts configures the slot again.
///
/// Red-check: retry every refused resize, and the backend sees the size on every turn.
/// ```diff
/// src/executor/turn.rs
/// - if !past_the_limit {
/// + if true {
/// ```
#[test]
fn a_size_the_backend_always_refuses_is_not_retried_and_warns_once() {
    let warnings = Arc::new(AtomicUsize::new(0));
    let subscriber = CountsResizeWarnings(Arc::clone(&warnings));
    tracing::subscriber::with_default(subscriber, || {
        let mut rig = rig();
        let at = attached(&mut rig, 1);
        let refused_size = DeviceSize::new(1 << 20, 16);
        let refusal = || {
            ScriptedAnswer::Fail(Error::InvalidTargetSize {
                width: 1 << 20,
                height: 16,
            })
        };
        rig.backend.script_resize(refusal());
        rig.backend.script_resize(refusal());
        let resize = |rig: &Rig, size| {
            let receipt = rig
                .sender
                .send(RasterCommand::Configure {
                    slot: at.slot,
                    change: SlotChange::Size(size),
                })
                .expect("accepted");
            let SendOutcome::Configured(generation) = receipt else {
                panic!("a positive size mints a generation: {receipt:?}");
            };
            Attached { generation, ..at }
        };
        let refused = resize(&rig, refused_size);
        for epoch in 1..=3 {
            let _ = rig.sender.send(frame(refused, epoch)).expect("accepted");
            let _ = rig.executor.step();
            assert_eq!(
                verdicts(&rig.sender, at.slot),
                [(epoch, FrameStatus::SurfaceStale)]
            );
        }
        assert!(matches!(
            rig.sender.take_failure(at.slot),
            Some(SlotFailure::Refused(Error::InvalidTargetSize { .. }))
        ));
        let resizes = |rig: &Rig| {
            rig.backend
                .calls()
                .into_iter()
                .filter(|call| matches!(call, SlotCall::Resize(..)))
                .count()
        };
        assert_eq!(resizes(&rig), 1, "a lasting refusal is not retried");

        // The owner asks for the same size again: tried once more, not warned.
        let again = resize(&rig, refused_size);
        let _ = rig.sender.send(frame(again, 4)).expect("accepted");
        let _ = rig.executor.step();
        assert_eq!(
            verdicts(&rig.sender, at.slot),
            [(4, FrameStatus::SurfaceStale)]
        );
        assert_eq!(resizes(&rig), 2);
        assert_eq!(
            warnings.load(Ordering::SeqCst),
            1,
            "one warning for the size"
        );

        let accepted = resize(&rig, DeviceSize::new(16, 16));
        let _ = rig.sender.send(frame(accepted, 5)).expect("accepted");
        let _ = rig.executor.step();
        assert_eq!(
            verdicts(&rig.sender, at.slot),
            [(5, FrameStatus::Presented)]
        );
    });
}

/// A subscriber that panics at every event.
struct PanicsAtEvents;

impl tracing::Subscriber for PanicsAtEvents {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn event(&self, _: &tracing::Event<'_>) {
        panic!("the subscriber panics");
    }

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

/// A `tracing` subscriber is user code: one that panics while the executor
/// reports a refused attach is resumed after the turn, with the slot already
/// `Refused` and its pending frame settled.
#[test]
fn a_panicking_subscriber_cannot_strand_a_refused_slot() {
    let mut rig = rig();
    rig.backend
        .script_attach(ScriptedAnswer::Fail(Error::InvalidTargetSize {
            width: 8,
            height: 8,
        }));
    let slot = rig.sender.mint_slot().expect("a slot id is left");
    let SendOutcome::Configured(generation) = rig
        .sender
        .send(attach_command(slot, address(1)))
        .expect("accepted")
    else {
        panic!("a positive size configures the slot");
    };
    let at = Attached {
        slot,
        address: address(1),
        generation,
    };
    let _ = rig.sender.send(frame(at, 1)).expect("accepted");
    let mut caught = FirstPanic::new();
    let turn = tracing::subscriber::with_default(PanicsAtEvents, || {
        caught.contain(|| rig.executor.step())
    });
    assert!(
        turn.is_none() && caught.into_payload().is_some(),
        "the subscriber's panic is resumed"
    );
    assert_eq!(phase(&rig.sender, slot), SlotPhase::Refused);
    assert_eq!(verdicts(&rig.sender, slot), [(1, FrameStatus::Failed)]);
}

thread_local! {
    /// The sender a payload's destructor mints through, and what it got.
    static MINTER: RefCell<Option<RasterSender>> = const { RefCell::new(None) };
    static REMINTED: Cell<bool> = const { Cell::new(false) };
}

/// A panic payload whose destructor mints a slot through [`MINTER`].
struct MintsOnDrop;

impl Drop for MintsOnDrop {
    fn drop(&mut self) {
        let sender = MINTER.with_borrow(Clone::clone);
        if let Some(sender) = sender {
            REMINTED.set(sender.mint_slot().is_ok());
        }
    }
}

/// A backend whose attach panics with a [`MintsOnDrop`] payload.
struct PanicsAtAttach;

impl flui_engine::executor::RasterBackend for PanicsAtAttach {
    fn attach(&mut self, _: SlotId, _: SlotTarget, _: SlotConfig) -> flui_engine::Result<()> {
        std::panic::panic_any(MintsOnDrop)
    }

    fn resize(&mut self, _: SlotId, _: DeviceSize) -> flui_engine::Result<()> {
        Ok(())
    }

    fn render(
        &mut self,
        _: SlotId,
        _: flui_foundation::FrameStamp,
        _: &Scene,
        _: DamageRegion,
        _: flui_layer::TrackTime,
    ) -> flui_engine::Result<PresentOutcome> {
        Ok(PresentOutcome::Presented)
    }

    fn render_immediate(
        &mut self,
        _: SlotId,
        _: &Scene,
        _: flui_engine::executor::FontReset,
    ) -> flui_engine::Result<PresentOutcome> {
        Ok(PresentOutcome::Presented)
    }

    fn release(&mut self, _: SlotId) {}

    fn restore(&mut self, _: SlotId, _: flui_engine::PendingSurface) -> flui_engine::Result<()> {
        Ok(())
    }

    fn set_display_color(
        &mut self,
        _: SlotId,
        _: flui_platform::DisplayColor,
    ) -> flui_engine::Result<()> {
        Ok(())
    }

    fn set_subpixels(
        &mut self,
        _slot: flui_engine::executor::SlotId,
        _order: Option<flui_platform::SubpixelOrder>,
    ) {
    }

    fn set_frame_latency(&mut self, _: SlotId, _: flui_engine::FrameLatency) {}

    fn set_swap_mode(&mut self, _: SlotId, _: flui_engine::SwapMode) {}

    fn set_debug_overlays(
        &mut self,
        _: SlotId,
        _: flui_foundation::DebugOverlays,
    ) -> flui_engine::Result<()> {
        Ok(())
    }

    fn apply_textures(
        &mut self,
        _: SlotId,
        _: flui_layer::TextureUpdates,
    ) -> flui_engine::Result<()> {
        Ok(())
    }

    fn detach(&mut self, _: SlotId) {}

    fn kept_textures(&self, _: SlotId) -> flui_layer::TextureUpdates {
        flui_layer::TextureUpdates::default()
    }

    fn reclaim(&mut self, _: MemoryPressureLevel) {}

    fn reclaim_transient(&mut self) {}

    fn is_device_lost(&self) -> bool {
        false
    }

    fn lose_device(&mut self) {}

    fn request_device(
        &mut self,
        _: flui_engine::device::DeviceRequestId,
        _: flui_engine::device::DeviceWaker,
    ) -> flui_engine::Result<()> {
        Ok(())
    }

    fn install_requested_device(
        &mut self,
        _: flui_engine::device::DeviceRequestId,
    ) -> Option<flui_engine::Result<Vec<(SlotId, flui_engine::Error)>>> {
        Some(Ok(Vec::new()))
    }

    fn adopt_device(
        &mut self,
        device: flui_engine::device::GpuDevice,
    ) -> Vec<(SlotId, flui_engine::Error)> {
        drop(device);
        Vec::new()
    }

    fn device_request_refusal(&self) -> Option<DeviceRequestRefusal> {
        None
    }

    fn frame_not_presented(
        &mut self,
        _slot: flui_engine::executor::SlotId,
        _settled: SettledFrames,
    ) {
    }

    fn tick_has_room(&mut self, _slot: flui_engine::executor::SlotId, _interval: Duration) -> bool {
        true
    }

    fn tick_not_presented(&mut self, _slot: flui_engine::executor::SlotId) {}

    fn take_gpu_time(&mut self, _slot: SlotId) -> Option<flui_foundation::GpuFrameTime> {
        None
    }
}

/// A panic payload the owner never took is dropped when its detached slot's
/// index is collected, with the owner's slot table released: its destructor
/// can mint through the same sender.
#[test]
fn an_untaken_panic_payload_is_dropped_outside_the_slot_table() {
    let (mut executor, sender) = RasterExecutor::new(
        PanicsAtAttach,
        std::rc::Rc::new(flui_foundation::SystemClock),
        || {},
        || {},
    );
    let slot = sender.mint_slot().expect("a slot id is left");
    let _ = sender
        .send(attach_command(slot, address(1)))
        .expect("accepted");
    let _ = executor.step();
    assert_eq!(phase(&sender, slot), SlotPhase::Refused);
    let _ = sender
        .send(RasterCommand::Detach { slot })
        .expect("a refused slot detaches");
    let _ = executor.step();
    MINTER.set(Some(sender.clone()));
    REMINTED.set(false);
    let minted = sender.mint_slot().expect("a slot id is left");
    MINTER.set(None);
    assert!(REMINTED.get(), "the payload's destructor minted a slot");
    assert_eq!(
        minted.index(),
        slot.index(),
        "the collected index is reused"
    );
}

/// An error whose `Debug` and `Display` panic: a backend error can carry
/// user code.
struct PanicsWhenFormatted;

impl std::fmt::Debug for PanicsWhenFormatted {
    fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        panic!("the error's Debug panics")
    }
}

impl std::fmt::Display for PanicsWhenFormatted {
    fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        panic!("the error's Display panics")
    }
}

impl std::error::Error for PanicsWhenFormatted {}

fn unformattable() -> Error {
    Error::SurfaceCreation(Box::new(PanicsWhenFormatted))
}

/// The executor never formats a failure it hands to the owner: an attach or
/// resize refused with an error that panics when formatted still commits the
/// refusal, settles the pending frame and holds the refusal in the record.
#[test]
fn a_refusal_whose_error_panics_when_formatted_still_commits() {
    let mut rig = rig();
    rig.backend
        .script_attach(ScriptedAnswer::Fail(unformattable()));
    let slot = rig.sender.mint_slot().expect("a slot id is left");
    let SendOutcome::Configured(generation) = rig
        .sender
        .send(attach_command(slot, address(1)))
        .expect("accepted")
    else {
        panic!("a positive size configures the slot");
    };
    let refused = Attached {
        slot,
        address: address(1),
        generation,
    };
    let _ = rig.sender.send(frame(refused, 1)).expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(phase(&rig.sender, slot), SlotPhase::Refused);
    assert_eq!(verdicts(&rig.sender, slot), [(1, FrameStatus::Failed)]);
    assert!(matches!(
        rig.sender.take_failure(slot),
        Some(SlotFailure::Refused(Error::SurfaceCreation(_)))
    ));

    let at = attached(&mut rig, 2);
    rig.backend
        .script_resize(ScriptedAnswer::Fail(unformattable()));
    let SendOutcome::Configured(resized) = rig
        .sender
        .send(RasterCommand::Configure {
            slot: at.slot,
            change: SlotChange::Size(DeviceSize::new(16, 16)),
        })
        .expect("accepted")
    else {
        panic!("a positive size mints a generation");
    };
    let current = Attached {
        generation: resized,
        ..at
    };
    let _ = rig.sender.send(frame(current, 1)).expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(1, FrameStatus::SurfaceStale)]
    );
    assert!(
        matches!(
            rig.sender.take_failure(at.slot),
            Some(SlotFailure::Refused(Error::SurfaceCreation(_)))
        ),
        "the refused resize is held in the record, unformatted"
    );
}

/// A surface lost while a resize is still pending keeps the resize's
/// barrier: a frame stamped with the generation the owner is told to use
/// does not render into the old-sized target until a resize succeeds.
#[test]
fn a_surface_loss_keeps_the_barrier_of_a_pending_resize() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let _ = rig.sender.send(frame(at, 1)).expect("accepted");
    let _ = rig
        .sender
        .send(RasterCommand::Configure {
            slot: at.slot,
            change: SlotChange::Size(DeviceSize::new(16, 16)),
        })
        .expect("accepted");
    rig.backend
        .script_resize(ScriptedAnswer::Fail(Error::Timeout));
    rig.backend
        .script_render(ScriptedAnswer::Fail(Error::SurfaceLost));
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(1, FrameStatus::SurfaceStale)]
    );

    let required = Attached {
        generation: rig
            .sender
            .slot_status(at.slot)
            .expect("the owner holds the slot")
            .required_generation,
        ..at
    };
    rig.backend
        .script_resize(ScriptedAnswer::Fail(Error::Timeout));
    let _ = rig.sender.send(frame(required, 2)).expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(2, FrameStatus::SurfaceStale)],
        "no frame renders before the resize it is stamped for"
    );
    assert_eq!(
        rig.backend.renders().len(),
        1,
        "only the first frame rendered"
    );

    let _ = rig.sender.send(frame(required, 3)).expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(3, FrameStatus::Presented)],
        "the resize that succeeds authorises the frame"
    );
}

/// A surface lost after the backend refused a size keeps that size's barrier,
/// as a pending one does: the generation the loss mints is not authorised
/// while the slot keeps its old configuration.
///
/// Red-check: let a surface loss authorise its generation when no size is pending, ignoring a
/// refused one, and the frame renders.
/// ```diff
/// src/executor.rs
/// - if state.surface.size.is_settled() {
/// -     *applied = state.generation;
/// + if !matches!(state.surface.size, SlotSize::Pending(_)) {
/// +     *applied = state.generation;
/// ```
#[test]
fn a_surface_loss_keeps_the_barrier_of_a_refused_size() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let _ = rig.sender.send(frame(at, 1)).expect("accepted");
    let _ = rig
        .sender
        .send(RasterCommand::Configure {
            slot: at.slot,
            change: SlotChange::Size(DeviceSize::new(1 << 20, 16)),
        })
        .expect("accepted");
    rig.backend
        .script_resize(ScriptedAnswer::Fail(Error::InvalidTargetSize {
            width: 1 << 20,
            height: 16,
        }));
    rig.backend
        .script_render(ScriptedAnswer::Fail(Error::SurfaceLost));
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(1, FrameStatus::SurfaceStale)]
    );
    let required = Attached {
        generation: rig
            .sender
            .slot_status(at.slot)
            .expect("the owner holds the slot")
            .required_generation,
        ..at
    };
    let _ = rig.sender.send(frame(required, 2)).expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(2, FrameStatus::SurfaceStale)],
        "no frame renders laid out for a size the slot does not have"
    );
}

/// The slot's frame as the owner stamps it now: with the generation its
/// record requires.
fn restamped(rig: &Rig, at: Attached) -> Attached {
    Attached {
        generation: rig
            .sender
            .slot_status(at.slot)
            .expect("the owner holds the slot")
            .required_generation,
        ..at
    }
}

fn rebuilds(backend: &ScriptedSlots) -> usize {
    backend
        .calls()
        .iter()
        .filter(|call| **call == SlotCall::RebuildDevice)
        .count()
}

/// A rebuilt device refuses every frame stamped before it on its generation,
/// as a restore does, and the next frame repaints in full.
#[test]
fn a_device_rebuild_refuses_the_frames_stamped_before_it_and_redraws_in_full() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let _ = rig.sender.send(frame(at, 1)).expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(1, FrameStatus::Presented)]
    );
    let wakes = rig.wakes.load(Ordering::SeqCst);

    rig.backend.lose_device();
    let _ = rig.sender.send(frame(at, 2)).expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(rebuilds(&rig.backend), 1, "the first rebuild runs at once");
    assert_eq!(rig.sender.device().health, DeviceHealth::Healthy);
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(2, FrameStatus::SurfaceStale)],
        "a frame stamped before the rebuild is refused"
    );
    assert!(
        rig.wakes.load(Ordering::SeqCst) > wakes,
        "the owner is woken"
    );

    let _ = rig
        .sender
        .send(frame(restamped(&rig, at), 3))
        .expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(3, FrameStatus::Presented)]
    );
    assert_eq!(
        rig.backend.renders().last(),
        Some(&(
            at.slot,
            DamageRegion::Full(FullReason::Resync(ResyncReason::RasterReset))
        )),
        "the first frame on the new device repaints in full"
    );
}

/// The device's report reaches any thread from the executor's first turn,
/// is withdrawn while the device is lost, names the device a rebuild
/// installed, and is withdrawn once the executor stopped; a turn that moves
/// nothing reads it again for nothing.
#[test]
fn the_device_report_follows_the_device_the_executor_draws_on() {
    use flui_engine::device::{AdapterKind, GpuBackend};
    use flui_engine::testing::{device_report, limit_reduction};

    let mut rig = rig();
    let reader = rig.sender.device_report_reader();
    let first = device_report(
        GpuBackend::Vulkan,
        "first",
        AdapterKind::Discrete,
        Vec::new(),
    );
    let rebuilt = device_report(
        GpuBackend::Vulkan,
        "rebuilt",
        AdapterKind::Software,
        vec![limit_reduction("max_inter_stage_shader_variables", 16, 15)],
    );
    rig.backend.report_device(Some(first.clone()));
    assert_eq!(reader.current(), None, "no turn read it yet");
    let _ = rig.executor.step();
    let from_thread = {
        let reader = reader.clone();
        std::thread::spawn(move || reader.current())
            .join()
            .expect("the reader reads off the owner's thread")
    };
    assert_eq!(from_thread, Some(first.clone()));

    // The backend's answer moves, the device's health does not.
    rig.backend.report_device(Some(rebuilt.clone()));
    let _ = rig.executor.step();
    assert_eq!(reader.current(), Some(first), "a turn that moves nothing");

    // A device lost and rebuilt within one turn leaves the health healthy,
    // and the report still names the device installed.
    let at_once = device_report(
        GpuBackend::Vulkan,
        "rebuilt at once",
        AdapterKind::Integrated,
        Vec::new(),
    );
    rig.backend.report_device(Some(at_once.clone()));
    rig.backend.lose_device();
    let _ = rig.executor.step();
    assert_eq!(
        rebuilds(&rig.backend),
        1,
        "rebuilt in the turn that saw the loss"
    );
    assert_eq!(rig.sender.device().health, DeviceHealth::Healthy);
    assert_eq!(
        reader.current(),
        Some(at_once),
        "the device installed in the turn"
    );
    rig.backend.report_device(Some(rebuilt.clone()));

    rig.backend.hold_device_requests();
    rig.backend.lose_device();
    let _ = rig.executor.step();
    assert_eq!(
        rig.sender.device().health,
        DeviceHealth::Rebuilding { attempts: 0 }
    );
    assert_eq!(reader.current(), None, "no device draws while it is lost");

    assert!(rig.backend.answer_device_request());
    let _ = rig.executor.step();
    assert_eq!(rig.sender.device().health, DeviceHealth::Healthy);
    assert_eq!(
        reader.current(),
        Some(rebuilt),
        "the device the rebuild installed"
    );

    rig.executor.shutdown();
    assert_eq!(
        reader.current(),
        None,
        "a stopped executor draws on nothing"
    );
}

/// A size still pending when the device is rebuilt keeps its barrier: frames
/// laid out for a size the slot does not have are not rendered.
#[test]
fn a_device_rebuild_keeps_the_barrier_of_a_refused_size() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let _ = rig
        .sender
        .send(RasterCommand::Configure {
            slot: at.slot,
            change: SlotChange::Size(DeviceSize::new(1 << 20, 16)),
        })
        .expect("accepted");
    rig.backend
        .script_resize(ScriptedAnswer::Fail(Error::InvalidTargetSize {
            width: 1 << 20,
            height: 16,
        }));
    rig.backend.lose_device();
    let _ = rig.executor.step();
    assert_eq!(rig.sender.device().health, DeviceHealth::Healthy);
    let _ = rig
        .sender
        .send(frame(restamped(&rig, at), 1))
        .expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(1, FrameStatus::SurfaceStale)],
        "the rebuild authorises no frame laid out for the refused size"
    );
}

/// A failed rebuild settles the frame `DeviceLost`, leaves its error for the
/// owner, and the next one waits out the backoff on the executor's clock
/// (ADR-0267).
#[test]
fn a_failed_rebuild_is_reported_and_the_next_waits_out_its_backoff() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    rig.backend.lose_device();
    rig.backend
        .script_rebuild(ScriptedAnswer::Fail(Error::NoSupportedGpu {
            tried: Vec::new(),
        }));
    let _ = rig.sender.send(frame(at, 1)).expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(1, FrameStatus::DeviceLost)]
    );
    assert_eq!(
        rig.sender.device().health,
        DeviceHealth::Rebuilding { attempts: 1 }
    );
    assert!(matches!(
        rig.sender.take_device_failure(),
        Some(Error::NoSupportedGpu { .. })
    ));
    assert!(rig.sender.take_device_failure().is_none(), "taken once");
    let retry_at = rig
        .sender
        .device()
        .retry_at
        .expect("a failed rebuild arms the next");

    let _ = rig.executor.step();
    assert_eq!(rebuilds(&rig.backend), 1, "no rebuild before the deadline");
    rig.clock
        .advance(retry_at.duration_since(MonotonicClock::now(&rig.clock)));
    let _ = rig
        .sender
        .send(frame(restamped(&rig, at), 2))
        .expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(rebuilds(&rig.backend), 2);
    assert_eq!(rig.sender.device().health, DeviceHealth::Healthy);
    assert_eq!(rig.sender.device().retry_at, None);
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(2, FrameStatus::SurfaceStale)]
    );
}

/// An install that takes time before it fails arms the next attempt from when
/// it ended, so a slow driver is not asked again the moment it answers.
#[test]
fn a_slow_failed_rebuild_waits_its_backoff_from_when_it_ended() {
    let mut rig = rig();
    let _at = attached(&mut rig, 1);
    rig.backend.lose_device();
    rig.backend
        .set_rebuild_duration(&rig.clock, Duration::from_millis(500));
    rig.backend
        .script_rebuild(ScriptedAnswer::Fail(Error::NoSupportedGpu {
            tried: Vec::new(),
        }));
    let _ = rig.executor.step();
    let retry_at = rig
        .sender
        .device()
        .retry_at
        .expect("a failed rebuild arms the next");
    assert_eq!(
        retry_at.duration_since(MonotonicClock::now(&rig.clock)),
        Duration::from_millis(16),
        "the first wait runs from the attempt's end"
    );
    let _ = rig.executor.step();
    assert_eq!(rebuilds(&rig.backend), 1, "no rebuild before the deadline");
}

/// The owner's probe answers a device for a retry, on wgpu's no-op backend.
fn probed() -> flui_engine::device::GpuDevice {
    flui_engine::testing::noop_probe(std::sync::Arc::new(flui_engine::testing::FakeDisplay)).device
}

/// Give a slot's rebuild up after it kept failing at the backoff's ceiling.
fn give_up(rig: &mut Rig) {
    rig.backend.lose_device();
    for _ in 0..64 {
        rig.backend
            .script_rebuild(ScriptedAnswer::Fail(Error::NoSupportedGpu {
                tried: Vec::new(),
            }));
    }
    let mut turns = 0;
    while !matches!(rig.sender.device().health, DeviceHealth::GivenUp { .. }) {
        assert!(turns < 64, "the rebuild is given up");
        let _ = rig.executor.step();
        rig.clock.advance(Duration::from_secs(1));
        turns += 1;
    }
}

/// A rebuild that keeps failing at the backoff's ceiling is given up: frames
/// settle `DeviceLost` and no rebuild runs, however long, until the owner
/// sends `RetryDevice` with the device its probe answered in a fresh
/// instance. The executor adopts that device instead of rebuilding on the
/// backend whose rebuilds were given up, and the slot renders on it once
/// restamped (ADR-0305 §8, ADR-0267).
#[test]
fn a_given_up_rebuild_holds_until_the_owner_sends_a_probed_device() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    give_up(&mut rig);
    let given_up = rebuilds(&rig.backend);
    assert_eq!(
        rig.sender.device().health,
        DeviceHealth::GivenUp {
            attempts: u32::try_from(given_up).expect("a short streak")
        }
    );
    assert_eq!(rig.sender.device().retry_at, None, "nothing to wake for");
    rig.clock.advance(Duration::from_secs(3600));
    let _ = rig.sender.send(frame(at, 1)).expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(rebuilds(&rig.backend), given_up, "no rebuild of its own");
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(1, FrameStatus::DeviceLost)]
    );

    let _ = rig
        .sender
        .send(RasterCommand::RetryDevice { device: probed() })
        .expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(
        rebuilds(&rig.backend),
        given_up,
        "adopted, not rebuilt in place"
    );
    assert!(
        rig.backend.calls().contains(&SlotCall::AdoptDevice),
        "the backend adopts the probed device"
    );
    assert_eq!(rig.sender.device().health, DeviceHealth::Healthy);
    let record = rig
        .sender
        .slot_status(at.slot)
        .expect("the owner holds the slot");
    assert_ne!(
        record.required_generation, at.generation,
        "a frame stamped for the lost device is refused"
    );
    let adopted = Attached {
        generation: record.required_generation,
        ..at
    };
    let _ = rig.sender.send(frame(adopted, 2)).expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(2, FrameStatus::Presented)]
    );
}

/// A probed device is adopted whatever health it meets: the owner makes its
/// windows' surfaces with the factory of the last device it sent, so a second
/// probe sent before the first was served (two windows' frames each read the
/// device given up) is adopted too, and the context ends on that device's
/// instance. A device that renders, or a rebuild still paced, is replaced as
/// a given-up one is.
///
/// Red-check: adopt only while the rebuild is given up, and a device that renders is not replaced.
/// ```diff
/// src/executor.rs
/// + if !matches!(self.rebuilds, DeviceRebuilds::GivenUp { .. }) {
/// +     return true;
/// + }
///   let adopted = first.contain(|| self.backend.adopt_device(device));
/// ```
#[test]
fn every_probed_device_sent_is_adopted_in_order() {
    for lost in [false, true] {
        let mut rig = rig();
        let at = attached(&mut rig, 1);
        if lost {
            rig.backend.lose_device();
            rig.backend
                .script_rebuild(ScriptedAnswer::Fail(Error::NoSupportedGpu {
                    tried: Vec::new(),
                }));
            let _ = rig.executor.step();
            assert_eq!(
                rig.sender.device().health,
                DeviceHealth::Rebuilding { attempts: 1 }
            );
        }
        let _ = rig
            .sender
            .send(RasterCommand::RetryDevice { device: probed() })
            .expect("accepted");
        let _ = rig.executor.step();
        let adoptions = || {
            rig.backend
                .calls()
                .iter()
                .filter(|call| **call == SlotCall::AdoptDevice)
                .count()
        };
        assert_eq!(adoptions(), 1, "lost: {lost}");
        assert_eq!(rig.sender.device().health, DeviceHealth::Healthy);
        let record = rig
            .sender
            .slot_status(at.slot)
            .expect("the owner holds the slot");
        assert_ne!(
            record.required_generation, at.generation,
            "an adoption restamps the slot, lost: {lost}"
        );
    }

    let mut rig = rig();
    let _at = attached(&mut rig, 1);
    give_up(&mut rig);
    for _ in 0..2 {
        let _ = rig
            .sender
            .send(RasterCommand::RetryDevice { device: probed() })
            .expect("accepted");
    }
    let _ = rig.executor.step();
    let adoptions = rig
        .backend
        .calls()
        .iter()
        .filter(|call| **call == SlotCall::AdoptDevice)
        .count();
    assert_eq!(
        adoptions, 2,
        "the second probe is the one the owner's factory serves"
    );
    assert_eq!(rig.sender.device().health, DeviceHealth::Healthy);
}

/// A rebuild that panics once its new device is in place leaves the backend
/// rendering: the slots are restamped before the turn serves them, so a frame
/// stamped before the loss is refused, and the panic is resumed once the turn
/// committed. Without the restamp the frame renders on the half-rebuilt
/// device.
#[test]
fn a_rebuild_that_panics_with_its_device_in_place_restamps_every_slot() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    rig.backend.lose_device();
    rig.backend.script_rebuild(ScriptedAnswer::Panic);
    let _ = rig.sender.send(frame(at, 1)).expect("accepted");
    let mut caught = FirstPanic::new();
    let turn = caught.contain(|| rig.executor.step());
    assert!(
        turn.is_none() && caught.into_payload().is_some(),
        "the rebuild's panic is resumed"
    );
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(1, FrameStatus::SurfaceStale)],
        "a frame stamped before the loss is refused"
    );
    assert_eq!(rig.sender.device().health, DeviceHealth::Healthy);
    let _ = rig
        .sender
        .send(frame(restamped(&rig, at), 2))
        .expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(2, FrameStatus::Presented)]
    );
}

/// A loss the turn's own frame meets is published at once, with its rebuild
/// due now, so the owner runs the next turn without waiting for a later one
/// to see it.
#[test]
fn a_loss_met_by_a_frame_is_published_with_its_rebuild_due_now() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    rig.backend.lose_device_in_next_render();
    let _ = rig.sender.send(frame(at, 1)).expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(1, FrameStatus::DeviceLost)]
    );
    assert_eq!(
        rig.sender.device().health,
        DeviceHealth::Rebuilding { attempts: 0 }
    );
    assert_eq!(
        rig.sender.device().retry_at,
        Some(MonotonicClock::now(&rig.clock)),
        "the first rebuild is due now"
    );
    assert_eq!(rebuilds(&rig.backend), 0, "the next turn rebuilds");
    let _ = rig.executor.step();
    assert_eq!(rebuilds(&rig.backend), 1);
    assert_eq!(rig.sender.device().health, DeviceHealth::Healthy);
}

/// A clock over a manual timeline that panics on every read once armed: the
/// owner's code failing where the executor reads the time.
#[derive(Debug)]
struct ArmedClock {
    clock: ManualClock,
    armed: std::rc::Rc<std::cell::Cell<bool>>,
}

impl MonotonicClock for ArmedClock {
    fn now(&self) -> std::time::Instant {
        assert!(!self.armed.get(), "injected clock panic");
        MonotonicClock::now(&self.clock)
    }
}

/// A clock that panics while a frame loses the device does not stall
/// recovery: the loss is still published with a rebuild due, the owner is
/// woken, and the clock's panic is resumed after the turn.
#[test]
fn a_panicking_clock_still_publishes_a_loss_and_wakes_the_owner() {
    let clock = ManualClock::new();
    let armed = std::rc::Rc::new(std::cell::Cell::new(false));
    let mut rig = rig_on(
        std::rc::Rc::new(ArmedClock {
            clock: clock.clone(),
            armed: std::rc::Rc::clone(&armed),
        }),
        clock,
    );
    let at = attached(&mut rig, 1);
    let woken = rig.wakes.load(Ordering::SeqCst);
    rig.backend.lose_device_in_next_render();
    let _ = rig.sender.send(frame(at, 1)).expect("accepted");
    armed.set(true);
    let mut caught = FirstPanic::new();
    let turn = caught.contain(|| rig.executor.step());
    armed.set(false);
    assert!(
        turn.is_none() && caught.into_payload().is_some(),
        "the clock's panic is resumed"
    );
    assert_eq!(
        rig.sender.device().health,
        DeviceHealth::Rebuilding { attempts: 0 }
    );
    assert!(rig.sender.device().retry_at.is_some(), "a rebuild is due");
    assert!(
        rig.wakes.load(Ordering::SeqCst) > woken,
        "the owner is woken"
    );
}

/// A backend that cannot rebuild where the executor runs (the web) is given
/// up at the first due attempt instead of walking the backoff.
#[test]
fn a_backend_that_cannot_request_devices_gives_up_at_once() {
    let mut rig = rig();
    let _at = attached(&mut rig, 1);
    rig.backend.disallow_device_requests();
    rig.backend.lose_device();
    let _ = rig.executor.step();
    assert_eq!(
        rig.sender.device().health,
        DeviceHealth::GivenUp { attempts: 0 }
    );
    assert_eq!(rebuilds(&rig.backend), 0, "no attempt is made");
    assert_eq!(rig.sender.device().retry_at, None);
    assert!(matches!(
        rig.sender.take_device_failure(),
        Some(Error::DeviceRequestRefused {
            cause: DeviceRequestRefusal::NotOnThisBackend
        })
    ));
}

/// An offscreen slot whose target the rebuilt device cannot make holds why in
/// its record and asks for no surface, which only a window can be given; the
/// other slots render.
#[test]
fn an_offscreen_slot_the_rebuilt_device_refuses_holds_why_and_asks_no_surface() {
    let mut rig = rig();
    let refused = attached(&mut rig, 1);
    let kept = attached(&mut rig, 2);
    rig.backend.lose_device();
    rig.backend.refuse_on_rebuild(
        refused.slot,
        Error::InvalidTargetSize {
            width: 8,
            height: 8,
        },
    );
    let _ = rig.executor.step();
    assert_eq!(
        rig.sender
            .slot_status(refused.slot)
            .expect("held")
            .surface
            .state,
        SurfaceState::Attached,
        "an offscreen slot takes no restore"
    );
    assert!(matches!(
        rig.sender.take_failure(refused.slot),
        Some(SlotFailure::Refused(Error::InvalidTargetSize { .. }))
    ));
    assert_eq!(
        rig.sender
            .slot_status(kept.slot)
            .expect("held")
            .surface
            .state,
        SurfaceState::Attached
    );
    let _ = rig
        .sender
        .send(frame(restamped(&rig, kept), 1))
        .expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, kept.slot),
        [(1, FrameStatus::Presented)]
    );
}

/// A settlement counts as announced only once the wake that followed it has
/// returned: read from inside that wake it is not counted yet, and a wake that
/// panics announces nothing, so the owner keeps the in-flight floor that
/// guards a lost wake (ADR-0305 §5).
#[test]
fn a_settlement_is_announced_only_by_a_wake_that_returned() {
    let owner: std::rc::Rc<std::cell::OnceCell<(RasterSender, SlotId)>> = std::rc::Rc::default();
    let seen_inside: std::rc::Rc<Cell<Option<usize>>> = std::rc::Rc::default();
    let panics: std::rc::Rc<Cell<bool>> = std::rc::Rc::default();
    let clock = ManualClock::new();
    let backend = ScriptedSlots::new();
    let (executor, sender) = RasterExecutor::new(
        backend.clone(),
        std::rc::Rc::new(clock.clone()),
        {
            let owner = std::rc::Rc::clone(&owner);
            let seen_inside = std::rc::Rc::clone(&seen_inside);
            let panics = std::rc::Rc::clone(&panics);
            move || {
                if let Some((sender, slot)) = owner.get() {
                    seen_inside.set(Some(sender.announced_outcomes(*slot)));
                }
                assert!(!panics.get(), "a window's redraw requester panics");
            }
        },
        || {},
    );
    let mut rig = Rig {
        executor,
        sender: sender.clone(),
        backend,
        wakes: Arc::default(),
        clock,
    };
    let at = attached(&mut rig, 1);
    assert!(owner.set((sender, at.slot)).is_ok());

    let _ = rig.sender.send(frame(at, 1)).expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(
        seen_inside.get(),
        Some(0),
        "inside its wake the settlement is not announced yet"
    );
    assert_eq!(
        rig.sender.announced_outcomes(at.slot),
        1,
        "the wake returned"
    );
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(1, FrameStatus::Presented)]
    );
    assert_eq!(rig.sender.announced_outcomes(at.slot), 0, "drained");

    panics.set(true);
    let _ = rig.sender.send(frame(at, 2)).expect("accepted");
    let mut caught = FirstPanic::new();
    let turn = caught.contain(|| rig.executor.step());
    assert!(
        turn.is_none() && caught.into_payload().is_some(),
        "the wake's panic is resumed"
    );
    assert_eq!(
        rig.sender
            .slot_status(at.slot)
            .map(|record| record.undrained),
        Some(1),
        "the settlement waits"
    );
    assert_eq!(
        rig.sender.announced_outcomes(at.slot),
        0,
        "a wake that panicked announces nothing"
    );

    panics.set(false);
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(2, FrameStatus::Presented)]
    );
    let _ = rig.sender.send(frame(at, 3)).expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(
        rig.sender.announced_outcomes(at.slot),
        1,
        "the next wake that returns announces its settlement"
    );
}

/// A lost device's replacement is asked for off the turn: the turn that
/// starts the request settles its frames lost and owes only the request's
/// deadline, and the answer wakes the owner, whose next turn installs the
/// device.
///
/// Red-check: owe no deadline while a request is under way (`None` from
/// `DeviceRebuilds::next_attempt_at`) and the owner of a request whose driver never answers is
/// never woken.
/// ```diff
/// src/executor/device_health.rs
/// - Pending::Requested { started, .. } => started
/// -     .checked_add(DEVICE_REQUEST_DEADLINE)
/// -     .unwrap_or(started),
/// + Pending::Requested { .. } => return None,
/// ```
#[test]
fn a_device_request_answered_after_its_turn_is_installed_by_the_next() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    rig.backend.hold_device_requests();
    rig.backend.lose_device();
    let _ = rig.sender.send(frame(at, 1)).expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(1, FrameStatus::DeviceLost)]
    );
    assert_eq!(rig.backend.held_device_requests(), 1);
    assert_eq!(rebuilds(&rig.backend), 0, "nothing is installed yet");
    assert_eq!(
        rig.sender.device().health,
        DeviceHealth::Rebuilding { attempts: 0 }
    );
    // The request's deadline: `DEVICE_REQUEST_DEADLINE`, five seconds.
    let requested = MonotonicClock::now(&rig.clock);
    assert_eq!(
        rig.sender.device().retry_at,
        Some(requested + Duration::from_secs(5)),
        "a request under way owes only its deadline"
    );
    let _ = rig.executor.step();
    assert_eq!(rig.backend.held_device_requests(), 1, "no second request");

    let woken = rig.wakes.load(Ordering::SeqCst);
    assert!(rig.backend.answer_device_request());
    assert_eq!(
        rig.wakes.load(Ordering::SeqCst),
        woken + 1,
        "the answer wakes the owner"
    );
    let _ = rig
        .sender
        .send(frame(restamped(&rig, at), 2))
        .expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(rebuilds(&rig.backend), 1);
    assert_eq!(rig.sender.device().health, DeviceHealth::Healthy);
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(2, FrameStatus::SurfaceStale)],
        "frames stamped before the install are refused"
    );
    let _ = rig
        .sender
        .send(frame(restamped(&rig, at), 3))
        .expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(3, FrameStatus::Presented)]
    );
}

/// An answer the executor no longer waits for installs nothing: the device
/// came back by itself while its replacement was asked for, so the late
/// answer is dropped, and the next loss asks again under a new ticket.
///
/// Red-check: keep the ticket when the streak ends (`DeviceRebuilds::recovered`) and the device
/// stays `Rebuilding`, waiting for an answer it should drop.
/// ```diff
/// src/executor/device_health.rs
/// - *self = Self::Healthy;
/// + if self.requested().is_none() {
/// +     *self = Self::Healthy;
/// + }
/// ```
#[test]
fn an_answer_nobody_waits_for_installs_nothing() {
    let mut rig = rig();
    let _at = attached(&mut rig, 1);
    rig.backend.hold_device_requests();
    rig.backend.lose_device();
    let _ = rig.executor.step();
    rig.backend.recover_device();
    let _ = rig.executor.step();
    assert_eq!(rig.sender.device().health, DeviceHealth::Healthy);

    assert!(rig.backend.answer_device_request(), "the late answer");
    let _ = rig.executor.step();
    assert_eq!(
        rebuilds(&rig.backend),
        0,
        "the late answer installs nothing"
    );

    rig.backend.lose_device();
    let _ = rig.executor.step();
    assert_eq!(rig.backend.held_device_requests(), 1, "a new request");
    assert!(rig.backend.answer_device_request());
    let _ = rig.executor.step();
    assert_eq!(rebuilds(&rig.backend), 1);
    assert_eq!(rig.sender.device().health, DeviceHealth::Healthy);
}

/// A request that answers no device fails its attempt when the answer is
/// taken: the backoff counts from then, however long the driver took.
///
/// Red-check: keep the ticket after a failed answer (`DeviceRebuilds::record_failure`) and no
/// backoff is armed.
/// ```diff
/// src/executor/device_health.rs
/// - streak.wait = now.checked_add(wait).map_or(Pending::Now, Pending::Until);
/// + if !matches!(streak.wait, Pending::Requested { .. }) {
/// +     streak.wait = now.checked_add(wait).map_or(Pending::Now, Pending::Until);
/// + }
/// ```
#[test]
fn a_failed_device_request_waits_its_backoff_from_its_answer() {
    let mut rig = rig();
    let _at = attached(&mut rig, 1);
    rig.backend.hold_device_requests();
    rig.backend
        .script_rebuild(ScriptedAnswer::Fail(Error::NoSupportedGpu {
            tried: Vec::new(),
        }));
    rig.backend.lose_device();
    let _ = rig.executor.step();
    rig.clock.advance(Duration::from_millis(500));
    assert!(rig.backend.answer_device_request());
    let answered = MonotonicClock::now(&rig.clock);
    let _ = rig.executor.step();
    assert_eq!(
        rig.sender.device().health,
        DeviceHealth::Rebuilding { attempts: 1 }
    );
    assert!(matches!(
        rig.sender.take_device_failure(),
        Some(Error::NoSupportedGpu { .. })
    ));
    let retry_at = rig
        .sender
        .device()
        .retry_at
        .expect("a failed request arms the next");
    assert_eq!(
        retry_at.duration_since(answered),
        Duration::from_millis(16),
        "the backoff counts from the answer"
    );
}

/// A request whose driver never answers fails its attempt at its deadline,
/// so a hung driver walks the backoff toward the give-up instead of holding
/// the device lost with no attempt counted; the next attempt asks again.
///
/// Red-check: wait for the answer with no deadline (no overdue arm in `recover_device`) and the
/// device stays `Rebuilding { attempts: 0 }`.
/// ```diff
/// src/executor.rs
/// - Some(None) if self.rebuilds.is_request_overdue(now) => {
/// + Some(None) if false => {
/// ```
#[test]
fn a_device_request_unanswered_past_its_deadline_fails_its_attempt() {
    let mut rig = rig();
    let _at = attached(&mut rig, 1);
    rig.backend.hold_device_requests();
    rig.backend.lose_device();
    let _ = rig.executor.step();
    let deadline = rig
        .sender
        .device()
        .retry_at
        .expect("a request under way owes its deadline");
    rig.clock
        .advance(deadline.duration_since(MonotonicClock::now(&rig.clock)));
    let _ = rig.executor.step();
    assert_eq!(
        rig.sender.device().health,
        DeviceHealth::Rebuilding { attempts: 1 }
    );
    assert!(matches!(
        rig.sender.take_device_failure(),
        Some(Error::DeviceRequestRefused {
            cause: DeviceRequestRefusal::Overdue
        })
    ));
    let retry_at = rig
        .sender
        .device()
        .retry_at
        .expect("the failed attempt arms the next");
    rig.clock
        .advance(retry_at.duration_since(MonotonicClock::now(&rig.clock)));
    let _ = rig.executor.step();
    assert_eq!(
        rig.backend.held_device_requests(),
        1,
        "the next attempt asks again, in place of the hung request"
    );
    assert!(rig.backend.answer_device_request());
    let _ = rig.executor.step();
    assert_eq!(rig.sender.device().health, DeviceHealth::Healthy);
}

/// The GPU times a backend read back reach the owner through the slot's
/// record after the frame whose render read them, oldest first, under the
/// epochs they name; a slot whose owner never drains holds the last eight
/// and drops the older ones (ADR-0388).
///
/// Red-check: take no time from the backend after a render and nothing drains.
/// ```diff
/// src/executor/turn.rs
/// - let gpu_times = turn.take_gpu_times();
/// + let gpu_times = [None; UNDRAINED_GPU_TIMES];
/// ```
/// Red-check: keep the first eight a turn takes instead of the newest and the drain holds epochs
/// 1 to 8.
/// ```diff
/// src/executor/turn.rs
/// - times.rotate_left(1);
/// - times[UNDRAINED_GPU_TIMES - 1] = Some(time);
/// + if let Some(free) = times.iter_mut().find(|held| held.is_none()) {
/// +     *free = Some(time);
/// + }
/// ```
/// Red-check: let the record hold past its bound and the second drain holds ten.
/// ```diff
/// src/executor/inbox.rs
/// - if self.gpu_times.len() >= UNDRAINED_GPU_TIMES {
/// + if self.gpu_times.len() >= 2 * UNDRAINED_GPU_TIMES {
/// ```
#[test]
fn a_backends_gpu_times_reach_the_owner_after_the_frame_that_read_them() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let mut times = Vec::new();
    assert_eq!(rig.sender.drain_gpu_times(at.slot, &mut times), 0);

    for epoch in 1..=10 {
        rig.backend.push_gpu_time(
            at.slot,
            FrameEpoch::from_raw(epoch),
            Duration::from_micros(epoch * 100),
        );
    }
    assert_eq!(
        rig.sender.drain_gpu_times(at.slot, &mut times),
        0,
        "a time reaches the record with a frame of its slot"
    );
    let _ = rig.sender.send(frame(at, 11)).expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(11, FrameStatus::Presented)]
    );
    assert_eq!(rig.sender.drain_gpu_times(at.slot, &mut times), 8);
    assert_eq!(
        times
            .iter()
            .map(|time: &flui_foundation::GpuFrameTime| (time.epoch.get(), time.gpu))
            .collect::<Vec<_>>(),
        (3..=10)
            .map(|epoch| (epoch, Duration::from_micros(epoch * 100)))
            .collect::<Vec<_>>(),
        "the eight newest, oldest first"
    );
    assert_eq!(
        rig.sender.drain_gpu_times(at.slot, &mut times),
        0,
        "drained once"
    );

    // Across turns the record keeps the eight newest too.
    for (frame_epoch, timed) in [(12, 21..=25), (13, 26..=30)] {
        for epoch in timed {
            rig.backend.push_gpu_time(
                at.slot,
                FrameEpoch::from_raw(epoch),
                Duration::from_micros(epoch),
            );
        }
        let _ = rig.sender.send(frame(at, frame_epoch)).expect("accepted");
        let _ = rig.executor.step();
        let _ = verdicts(&rig.sender, at.slot);
    }
    times.clear();
    assert_eq!(rig.sender.drain_gpu_times(at.slot, &mut times), 8);
    assert_eq!(
        times
            .iter()
            .map(|time| time.epoch.get())
            .collect::<Vec<_>>(),
        (23..=30).collect::<Vec<_>>(),
        "a record nobody drained drops its oldest"
    );
}

/// A backend that panics while the executor takes its GPU times has its
/// panic held in the slot's record; the frame whose render read the times
/// still settles, and the slot's next frame renders and hands its times on
/// (ADR-0388).
///
/// Red-check: take the times outside a containment and the panic unwinds out of the turn with the
/// frame unsettled.
/// ```diff
/// src/executor/turn.rs
/// - let Some(time) = self.ask(B::take_gpu_time).flatten() else {
/// + let Some(time) = self.backend.take_gpu_time(self.slot.id) else {
/// ```
#[test]
fn a_backend_that_panics_handing_out_a_gpu_time_leaves_its_frame_settled() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    rig.backend
        .push_gpu_time(at.slot, FrameEpoch::from_raw(1), Duration::from_micros(5));
    rig.backend.panic_taking_gpu_time(at.slot);
    let _ = rig.sender.send(frame(at, 2)).expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(2, FrameStatus::Presented)]
    );
    assert!(
        matches!(
            rig.sender.take_failure(at.slot),
            Some(SlotFailure::Panicked(_))
        ),
        "the panic is held in the slot's record"
    );
    let mut times = Vec::new();
    assert_eq!(
        rig.sender.drain_gpu_times(at.slot, &mut times),
        1,
        "the time taken before the panic is kept"
    );

    rig.backend
        .push_gpu_time(at.slot, FrameEpoch::from_raw(2), Duration::from_micros(6));
    let _ = rig.sender.send(frame(at, 3)).expect("accepted");
    let _ = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(3, FrameStatus::Presented)]
    );
    times.clear();
    assert_eq!(rig.sender.drain_gpu_times(at.slot, &mut times), 1);
    assert_eq!(times[0].epoch.get(), 2);
}

/// How many transient reclaims the backend was asked for.
fn transient_reclaims(backend: &ScriptedSlots) -> usize {
    backend
        .calls()
        .iter()
        .filter(|call| matches!(call, SlotCall::ReclaimTransient))
        .count()
}

/// Send `at`'s frame `epoch` and turn: answers the turn's idle release, after
/// checking the frame was drawn.
fn draw(rig: &mut Rig, at: Attached, epoch: u64) -> Option<web_time::Instant> {
    let _ = rig.sender.send(frame(at, epoch)).expect("accepted");
    let turn = rig.executor.step();
    assert_eq!(
        verdicts(&rig.sender, at.slot),
        [(epoch, FrameStatus::Presented)]
    );
    turn.idle_release_at
}

/// An executor whose slot drew gives its transient pools back once, after no
/// slot has drawn for the idle time: the turns before the deadline report it
/// and release nothing, the turn at the deadline releases and reports none,
/// later turns release nothing more, and the next frame owes the release
/// again from its own time. The release is the transient one, never a
/// pressure reclaim, which would make the next frame re-record.
///
/// Red-check: without `follow_idle` in `RasterExecutor::step` nothing is released and no deadline
/// is reported.
/// ```diff
/// src/executor.rs
/// - self.follow_idle(drew, &mut first);
/// + let _ = drew;
/// ```
/// Red-check: without `take_due` marking the release taken it is still owed after it ran.
/// ```diff
/// src/executor/idle.rs
/// - if due {
/// -     *self = Self::Released;
/// - }
/// ```
/// Red-check: with a frame's draw left out of the turn's count, no release is owed.
/// ```diff
/// src/executor.rs
/// - drew |= serviced.rendered || ticked.rendered;
/// + drew |= ticked.rendered;
/// ```
#[test]
fn a_slot_that_draws_nothing_for_the_idle_time_gives_the_transient_pools_back_once() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let drew = rig.clock.now();
    let deadline = draw(&mut rig, at, 1).expect("a frame drawn owes the idle release");
    let idle = deadline.saturating_duration_since(drew);
    assert!(idle > Duration::ZERO, "the release waits after the draw");

    rig.clock.advance(
        idle.checked_sub(Duration::from_nanos(1))
            .expect("an idle time"),
    );
    let before = rig.executor.step();
    assert_eq!(before.idle_release_at, Some(deadline));
    assert_eq!(transient_reclaims(&rig.backend), 0, "not due yet");

    rig.clock.advance(Duration::from_nanos(1));
    let due = rig.executor.step();
    assert_eq!(due.idle_release_at, None, "a release taken owes no wake");
    assert_eq!(transient_reclaims(&rig.backend), 1);
    assert!(
        !rig.backend
            .calls()
            .iter()
            .any(|call| matches!(call, SlotCall::Reclaim(_))),
        "the idle release is no pressure reclaim"
    );

    for _ in 0..2 {
        rig.clock.advance(idle * 2);
        let later = rig.executor.step();
        assert_eq!(later.idle_release_at, None);
    }
    assert_eq!(transient_reclaims(&rig.backend), 1, "released once");

    let drew_again = rig.clock.now();
    assert_eq!(
        draw(&mut rig, at, 2),
        Some(drew_again + idle),
        "the next frame owes the release from its own time"
    );
}

/// A frame drawn before the deadline moves it to the frame's time; a frame
/// the slot does not draw, being hidden, does not.
///
/// Red-check: with the deadline kept from the first draw the release comes while the slot still
/// draws.
/// ```diff
/// src/executor/idle.rs
/// - *self = Self::Since(now);
/// + if matches!(self, Self::Released) {
/// +     *self = Self::Since(now);
/// + }
/// ```
/// Red-check: with a hidden frame counted as a draw the deadline moves for a frame nothing drew.
/// ```diff
/// src/executor/turn.rs
/// - return Ending::undrawn(FrameStatus::NotShown, frame.stamp);
/// + return Ending { painted: true, ..Ending::undrawn(FrameStatus::NotShown, frame.stamp) };
/// ```
#[test]
fn a_frame_drawn_before_the_idle_deadline_moves_it_and_a_frame_not_drawn_does_not() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let first = draw(&mut rig, at, 1).expect("a deadline");
    let idle = first.saturating_duration_since(rig.clock.now());
    rig.clock.advance(idle / 2);
    let moved = draw(&mut rig, at, 2).expect("a deadline");
    assert_eq!(moved, rig.clock.now() + idle);
    rig.clock
        .advance(first.saturating_duration_since(rig.clock.now()));
    assert_eq!(rig.executor.step().idle_release_at, Some(moved));
    assert_eq!(transient_reclaims(&rig.backend), 0, "the slot drew since");

    let _ = rig
        .sender
        .send(RasterCommand::Configure {
            slot: at.slot,
            change: SlotChange::Visibility(SlotVisibility::Hidden),
        })
        .expect("accepted");
    let _ = rig.sender.send(frame(at, 3)).expect("accepted");
    let hidden = rig.executor.step();
    assert_eq!(verdicts(&rig.sender, at.slot), [(3, FrameStatus::NotShown)]);
    assert_eq!(
        hidden.idle_release_at,
        Some(moved),
        "a frame not drawn holds no release off"
    );
}

/// A draw that reached the painter counts whatever came of it: a frame that
/// failed at its present filled the pools all the same, and a scene lent to
/// `render_immediate` is drawn like a frame.
///
/// Red-check: with only a presented draw counted, a released executor whose next frame fails stays
/// released and keeps the pools that frame filled.
/// ```diff
/// src/executor/draw.rs
/// - Self::Shown { .. } | Self::Panicked { .. } => true,
/// - Self::Refused { loss, .. } => *loss == SurfaceLoss::Kept,
/// - Self::NotShown => false,
/// + Self::Shown { outcome, .. } => *outcome == PresentOutcome::Presented,
/// + _ => false,
/// ```
/// Red-check: with a lent scene not counted, the release stays at the failed frame's time.
/// ```diff
/// src/executor.rs
/// - idle.drew(read_clock(&**clock, read_at, &mut first));
/// ```
#[test]
fn a_failed_frame_and_a_lent_scene_count_as_draws() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    assert_eq!(rig.executor.step().idle_release_at, None, "nothing drew");

    rig.backend
        .script_render(ScriptedAnswer::Fail(Error::Timeout));
    let _ = rig.sender.send(frame(at, 1)).expect("accepted");
    let failed = rig.executor.step();
    assert_eq!(verdicts(&rig.sender, at.slot), [(1, FrameStatus::Retry)]);
    let after_failure = failed
        .idle_release_at
        .expect("the failed frame's render owes the release");

    rig.clock.advance(Duration::from_secs(1));
    let lent = rig
        .executor
        .render_immediate(at.slot, &scene(), flui_engine::executor::FontReset::Keep)
        .expect("the scripted backend draws");
    assert_eq!(lent, PresentOutcome::Presented);
    assert_eq!(
        rig.executor.idle_release_at(),
        Some(after_failure + Duration::from_secs(1)),
        "the lent scene's draw moved the release to its own time"
    );
}

/// A draw counts toward the idle release only when it reached the painter: a
/// frame the backend refused with its surface kept filled the pools like one
/// that drew, while a frame the surface turned away (an occluded window's "not
/// shown", a lost or dropped surface) and a frame of a hidden slot painted
/// nothing, so a window that animates behind another still gives its pools
/// back.
///
/// Red-check: with every frame the backend was asked for counted, the surface rows arm the release.
/// ```diff
/// src/executor/draw.rs
/// - Self::Shown { .. } | Self::Panicked { .. } => true,
/// - Self::Refused { loss, .. } => *loss == SurfaceLoss::Kept,
/// - Self::NotShown => false,
/// + _ => true,
/// ```
/// Red-check: with no refused frame counted, the timeout row leaves the executor released.
/// ```diff
/// src/executor/draw.rs
/// - Self::Refused { loss, .. } => *loss == SurfaceLoss::Kept,
/// + Self::Refused { .. } => false,
/// ```
#[test]
fn a_draw_counts_toward_the_idle_release_only_when_it_reached_the_painter() {
    let rows = [
        (ScriptedAnswer::Fail(Error::Timeout), true),
        (ScriptedAnswer::Answer(PresentOutcome::NoDamage), true),
        (ScriptedAnswer::Answer(PresentOutcome::NotShown), false),
        (ScriptedAnswer::Fail(Error::SurfaceLost), false),
        (ScriptedAnswer::Fail(Error::SurfaceReplacementNeeded), false),
    ];
    for (row, (answer, painted)) in rows.into_iter().enumerate() {
        let mut rig = rig();
        let at = attached(&mut rig, 1);
        rig.backend.script_render(answer);
        let _ = rig.sender.send(frame(at, 1)).expect("accepted");
        assert_eq!(
            rig.executor.step().idle_release_at.is_some(),
            painted,
            "row {row}"
        );
    }

    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let _ = rig
        .sender
        .send(RasterCommand::Configure {
            slot: at.slot,
            change: SlotChange::Visibility(SlotVisibility::Hidden),
        })
        .expect("accepted");
    let _ = rig.sender.send(frame(at, 1)).expect("accepted");
    let turn = rig.executor.step();
    assert_eq!(verdicts(&rig.sender, at.slot), [(1, FrameStatus::NotShown)]);
    assert_eq!(
        turn.idle_release_at, None,
        "the backend was asked for nothing"
    );
}

/// An executor whose slots never drew owes no release and asks for none,
/// however long it stands.
///
/// Red-check: with the executor starting `Idle::Since` its first turns report a deadline and
/// release pools no frame filled.
/// ```diff
/// src/executor.rs
/// - idle: idle::Idle::Released,
/// + idle: idle::Idle::Since(read_at),
/// ```
#[test]
fn an_executor_that_never_drew_owes_no_idle_release() {
    let mut rig = rig();
    let _at = attached(&mut rig, 1);
    assert_eq!(rig.executor.step().idle_release_at, None);
    rig.clock.advance(Duration::from_secs(3600));
    assert_eq!(rig.executor.step().idle_release_at, None);
    assert_eq!(transient_reclaims(&rig.backend), 0);
}

/// A release that panics resumes from the turn that asked for it and is not
/// asked again: the release counts as taken, so no later turn retries it.
///
/// Red-check: with the release marked taken only after it returned, the next turn panics again.
/// ```diff
/// src/executor.rs
/// - if self.idle.take_due(now) {
/// -     first.contain(|| self.backend.reclaim_transient());
/// - }
/// + if self.idle.due_at().is_some_and(|due| now >= due)
/// +     && first.contain(|| self.backend.reclaim_transient()).is_some()
/// + {
/// +     self.idle = idle::Idle::Released;
/// + }
/// ```
#[test]
fn an_idle_release_that_panics_resumes_from_its_turn_and_is_not_retried() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let deadline = draw(&mut rig, at, 1).expect("a deadline");
    rig.backend.script_reclaim(ScriptedAnswer::Panic);
    rig.clock
        .advance(deadline.saturating_duration_since(rig.clock.now()));
    let mut caught = FirstPanic::new();
    let turn = caught.contain(|| rig.executor.step());
    assert!(
        turn.is_none() && caught.into_payload().is_some(),
        "the release's panic is resumed from the turn"
    );
    assert_eq!(transient_reclaims(&rig.backend), 1);

    rig.clock.advance(Duration::from_secs(3600));
    let after = rig.executor.step();
    assert_eq!(after.idle_release_at, None);
    assert_eq!(transient_reclaims(&rig.backend), 1, "not retried");
}

/// A slot whose presented draw left out glyphs there is room for now asks its owner for a frame
/// (ADR-0511 §2). One scene asks once however many of its draws leave glyphs out, so two windows
/// that take each other's tiles draw no frame for it in turn; it asks again after a draw that left
/// none out. Such a draw takes back what the owner has not taken, and a frame with nothing to
/// present leaves it.
///
/// Red-check: ask after every draw that left glyphs out, and `the same scene again` asks.
/// ```diff
/// src/executor/redraw.rs
/// - if self.for_glyphs_of.replace(scene) != Some(scene) {
/// -     *asked = true;
/// - }
/// + *asked = true;
/// ```
/// Red-check: keep the scene asked for past a whole draw, and `after a whole draw` does not ask.
/// ```diff
/// src/executor/redraw.rs
/// - self.for_glyphs_of = None;
/// ```
/// Red-check: leave the word in the record after a whole draw, and `a whole draw first` asks for a
/// frame that brings nothing.
/// ```diff
/// src/executor/redraw.rs
///   self.for_glyphs_of = None;
/// - *asked = false;
/// ```
#[test]
fn a_scene_that_left_glyphs_out_asks_for_one_frame_until_a_draw_leaves_none_out() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let still = attached(&mut rig, 2);
    let shown = scene();
    let mut epoch = 0;
    let mut draw = |rig: &mut Rig, scene: &Scene, out: bool| {
        rig.backend.leave_glyphs_out([out]);
        epoch += 1;
        let scene = Scene::from_version(scene.version().clone());
        let snapshot = snapshot(at, epoch, DamageRegion::Unchanged, scene);
        let slot = at.slot;
        let _receipt = (rig.sender)
            .send(RasterCommand::Frame { slot, snapshot })
            .expect("the frame is accepted");
        let _ = rig.executor.step();
        assert_eq!(drain(&rig.sender, slot).len(), 1);
    };
    let asked = |rig: &Rig| rig.sender.take_redraw_owed(at.slot);

    draw(&mut rig, &shown, true);
    assert!(asked(&rig), "the first draw that left glyphs out");
    assert!(!asked(&rig), "taken once");
    draw(&mut rig, &shown, true);
    assert!(!asked(&rig), "the same scene again");
    draw(&mut rig, &shown, false);
    assert!(!asked(&rig), "a whole draw");
    draw(&mut rig, &shown, true);
    assert!(asked(&rig), "after a whole draw");
    draw(&mut rig, &scene(), true);
    assert!(asked(&rig), "another scene");

    draw(&mut rig, &scene(), true);
    draw(&mut rig, &scene(), false);
    assert!(!asked(&rig), "a whole draw first");

    draw(&mut rig, &scene(), true);
    rig.backend
        .script_render(ScriptedAnswer::Answer(PresentOutcome::NoDamage));
    draw(&mut rig, &shown, false);
    assert!(asked(&rig), "nothing was presented since");
    assert!(!rig.sender.take_redraw_owed(still.slot), "no other slot's");
}

/// A rebuilt device starts with empty glyph pages: what a draw on the old one left out asks for
/// nothing, and the scene that asked before asks again.
///
/// Red-check: keep the slot's record over `RasterExecutor::after_rebuild`, and the word of the old
/// device is taken after it.
/// ```diff
/// src/executor.rs
/// - slot.asked_to_redraw.device_rebuilt(&mut state.redraw_owed);
/// ```
#[test]
fn a_rebuilt_device_forgets_the_glyphs_the_old_one_left_out() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let slot = at.slot;
    let shown = scene();
    let draw = |rig: &mut Rig, at: Attached, epoch: u64| {
        let scene = Scene::from_version(shown.version().clone());
        let snapshot = snapshot(at, epoch, DamageRegion::Unchanged, scene);
        let _receipt = (rig.sender)
            .send(RasterCommand::Frame { slot, snapshot })
            .expect("the frame is accepted");
        let _ = rig.executor.step();
        assert_eq!(drain(&rig.sender, slot).len(), 1);
    };
    rig.backend.leave_glyphs_out([true, true]);
    draw(&mut rig, at, 1);
    rig.backend.lose_device();
    draw(&mut rig, at, 2);
    assert_eq!(rebuilds(&rig.backend), 1);
    assert!(
        !rig.sender.take_redraw_owed(slot),
        "the old device's word is gone"
    );
    let at = restamped(&rig, at);
    draw(&mut rig, at, 3);
    assert!(
        rig.sender.take_redraw_owed(slot),
        "the scene asks on the new device"
    );
}

/// A backend whose read of the glyphs left out panics keeps the frame it presented: the frame
/// settles, the slot holds the panic for its owner, and no frame is asked for.
///
/// Red-check: read `owes_redraw` outside the containment of `draw::draw`, and the panic leaves
/// the frame unsettled.
/// ```diff
/// src/executor/draw.rs
/// - shared
/// -     .ask_backend(&mut after, || backend.owes_redraw(id))
/// -     .flatten()
/// + backend.owes_redraw(id)
/// ```
#[test]
fn a_panicking_read_of_the_glyphs_left_out_leaves_the_presented_frame_settled() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let slot = at.slot;
    rig.backend.panic_in_next_owes_redraw();
    let snapshot = snapshot(at, 1, DamageRegion::Unchanged, scene());
    let _receipt = (rig.sender)
        .send(RasterCommand::Frame { slot, snapshot })
        .expect("the frame is accepted");
    let _ = rig.executor.step();
    let settled = drain(&rig.sender, slot);
    assert_eq!(settled.len(), 1);
    assert_eq!(settled[0].status, FrameStatus::Presented);
    assert!(matches!(
        rig.sender.take_failure(slot),
        Some(SlotFailure::Panicked(_))
    ));
    assert!(!rig.sender.take_redraw_owed(slot));
}

/// A draw that left waiting entries out asks for a frame each time, the same scene's too, since
/// each draw of it tries one at least (ADR-0540 §2).
///
/// Red-check: ask for entries once a scene, as for glyphs, and the second draw asks for none.
/// ```diff
/// src/executor/redraw.rs
/// - Some(RedrawOwed::Entries) => *asked = true,
/// + Some(RedrawOwed::Entries) => {
/// +     if self.for_glyphs_of.replace(scene) != Some(scene) {
/// +         *asked = true;
/// +     }
/// + }
/// ```
#[test]
fn a_scene_with_entries_that_wait_asks_after_every_draw() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let shown = scene();
    rig.backend.leave_entries_waiting(2);
    let asked = [1, 2, 3].map(|epoch| {
        let scene = Scene::from_version(shown.version().clone());
        let snapshot = snapshot(at, epoch, DamageRegion::Unchanged, scene);
        let slot = at.slot;
        let _receipt = (rig.sender)
            .send(RasterCommand::Frame { slot, snapshot })
            .expect("the frame is accepted");
        let _ = rig.executor.step();
        assert_eq!(drain(&rig.sender, slot).len(), 1);
        rig.sender.take_redraw_owed(slot)
    });
    assert_eq!(asked, [true, true, false]);
}

/// The panic that a frame was drawn without is held beside whatever became of the frame, as no
/// failure of its slot, and no owner is told of a painter that went. The first one waits for its
/// owner and a later one is dropped.
///
/// Red-check: hold it as the slot's failure and `take_failure` answers it.
/// ```diff
/// src/executor/draw.rs
/// - let extra = slot.inbox.lock().left_out.hold(caught);
/// + let extra = slot.inbox.lock().hold_failure(SlotFailure::Panicked(caught));
/// ```
/// Red-check: count the painter in `draw::draw` and the epoch moves.
/// ```diff
/// src/executor/draw.rs
/// + shared.note_painter_reset();
///   let extra = slot.inbox.lock().left_out.hold(caught);
/// ```
#[test]
fn a_contained_panic_is_held_beside_the_frames_status() {
    let mut rig = rig();
    let at = attached(&mut rig, 1);
    let slot = at.slot;
    let painters = rig.sender.device().painter_epoch;
    let mut epoch = 0;
    let mut draw = |rig: &mut Rig, answer: PresentOutcome, message: &'static str| {
        rig.backend.leave_an_entry_out(message);
        rig.backend.script_render(ScriptedAnswer::Answer(answer));
        epoch += 1;
        let snapshot = snapshot(at, epoch, DamageRegion::Unchanged, scene());
        let _receipt = (rig.sender)
            .send(RasterCommand::Frame { slot, snapshot })
            .expect("the frame is accepted");
        let _ = rig.executor.step();
        let settled = drain(&rig.sender, slot);
        assert_eq!(settled.len(), 1);
        assert!(!settled[0].panicked, "the frame is no failure");
        settled[0].status
    };
    let told = |rig: &Rig| {
        assert!(rig.sender.take_failure(slot).is_none());
        let caught = rig.sender.take_left_out_panic(slot)?;
        caught.text().map(str::to_owned)
    };

    for (answer, status) in [
        (PresentOutcome::Presented, FrameStatus::Presented),
        (PresentOutcome::NotShown, FrameStatus::NotShown),
    ] {
        assert_eq!(draw(&mut rig, answer, "a list panicked"), status);
        assert_eq!(told(&rig).as_deref(), Some("a list panicked"), "{status:?}");
        assert_eq!(told(&rig), None, "{status:?}: taken once");
    }
    let _first = draw(&mut rig, PresentOutcome::Presented, "the first");
    let _second = draw(&mut rig, PresentOutcome::Presented, "the second");
    assert_eq!(told(&rig).as_deref(), Some("the first"));
    assert_eq!(told(&rig), None);
    assert_eq!(rig.sender.device().painter_epoch, painters);
}
