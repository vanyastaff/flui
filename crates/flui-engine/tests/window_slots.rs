//! A window slot's commands on the testing backend (ADR-0305 §2, §3, §6):
//! surfaces from wgpu's no-op backend, so no GPU and no window.

use std::sync::Arc;

use flui_engine::{
    Error, FrameLatency, PendingSurface, RasterExecutor, RasterSender, SurfaceFactory, SwapMode,
    device::DeviceHealth,
    executor::{
        FrameStatus, RasterCommand, SendOutcome, SlotChange, SlotConfig, SlotFailure, SlotId,
        SlotPhase, SlotSize, SlotTarget,
    },
    surface::SurfaceState,
    testing::{
        AttachedTarget, FakeDisplay, FakeWindow, ScriptedAnswer, ScriptedSlots, SlotCall,
        noop_probe, noop_surface_factory,
    },
};
use flui_foundation::{
    FrameEpoch, FrameStamp, PresentationAddress, PresentationId, SurfaceGeneration, UiRuntimeId,
    geometry::DeviceSize,
};
use flui_layer::{DamageRegion, FullReason, Scene, SceneSnapshot};
use flui_platform::{ColorGamut, DisplayColor, DisplayConnection};

struct Rig {
    executor: RasterExecutor<ScriptedSlots>,
    sender: RasterSender,
    backend: ScriptedSlots,
    factory: SurfaceFactory,
}

fn rig() -> Rig {
    rig_on(std::rc::Rc::new(flui_foundation::SystemClock))
}

fn rig_on(clock: std::rc::Rc<dyn flui_foundation::MonotonicClock>) -> Rig {
    let backend = ScriptedSlots::new();
    let (executor, sender) = RasterExecutor::new(backend.clone(), clock, || {}, || {});
    let display: Arc<dyn DisplayConnection> = Arc::new(FakeDisplay);
    Rig {
        executor,
        sender,
        backend,
        factory: noop_surface_factory(display),
    }
}

impl Rig {
    fn surface(&self) -> PendingSurface {
        self.factory
            .create(Arc::new(FakeWindow::new(7)))
            .expect("the no-op backend makes a surface for any window")
    }

    fn send(&self, command: RasterCommand) -> SendOutcome {
        self.sender.send(command).expect("accepted")
    }

    fn frame(&self, slot: SlotId, generation: SurfaceGeneration, epoch: u64) -> SendOutcome {
        let mut frame_epoch = FrameEpoch::ZERO;
        for _ in 0..epoch {
            frame_epoch = frame_epoch.next();
        }
        self.send(RasterCommand::Frame {
            slot,
            snapshot: SceneSnapshot::new(
                FrameStamp::new(address(), frame_epoch, generation),
                DamageRegion::Unchanged,
                Scene::default(),
            ),
        })
    }

    fn verdicts(&self, slot: SlotId) -> Vec<(u64, FrameStatus)> {
        let mut settled = Vec::new();
        self.sender.drain_outcomes(slot, &mut settled);
        settled
            .into_iter()
            .map(|settlement| (settlement.epoch.get(), settlement.status))
            .collect()
    }

    /// A window slot attached and sized: its id and the generation its
    /// frames are stamped with.
    fn sized_window(&mut self) -> (SlotId, SurfaceGeneration) {
        let slot = self.sender.mint_slot().expect("a slot id is left");
        let attached = self.send(RasterCommand::Attach {
            slot,
            address: address(),
            target: SlotTarget::Window(self.surface()),
            config: SlotConfig::new(),
        });
        assert_eq!(
            attached,
            SendOutcome::Unconfigured,
            "a window attaches without a size"
        );
        let SendOutcome::Configured(generation) = self.send(RasterCommand::Configure {
            slot,
            change: SlotChange::Size(DeviceSize::new(32, 16)),
        }) else {
            panic!("a positive size configures the window");
        };
        let _ = self.executor.step();
        assert_eq!(
            self.sender.slot_status(slot).expect("held").phase,
            SlotPhase::Attached
        );
        (slot, generation)
    }
}

fn address() -> PresentationAddress {
    PresentationAddress {
        ui_runtime_id: UiRuntimeId::new(1),
        presentation_id: PresentationId::new(1),
    }
}

/// A window slot attaches unconfigured: a frame stamped before its first size
/// is refused on its generation, and the size the owner sends in the same turn
/// as the attach configures it, so the frame stamped with that size presents
/// in full.
#[test]
fn a_window_slot_attaches_unconfigured_and_its_first_size_configures_it() {
    let mut rig = rig();
    let (slot, generation) = rig.sized_window();
    assert_eq!(
        rig.frame(slot, SurfaceGeneration::ZERO, 1),
        SendOutcome::Accepted
    );
    let _ = rig.executor.step();
    assert_eq!(rig.verdicts(slot), [(1, FrameStatus::SurfaceStale)]);
    let _ = rig.frame(slot, generation, 2);
    let _ = rig.executor.step();
    assert_eq!(rig.verdicts(slot), [(2, FrameStatus::Presented)]);
    let calls = rig.backend.calls();
    assert_eq!(
        calls[..2],
        [
            SlotCall::Attach(slot, AttachedTarget::Window),
            SlotCall::Resize(slot, DeviceSize::new(32, 16)),
        ],
        "the attach applies before the size the same turn carries"
    );
    assert!(
        calls.contains(&SlotCall::Render(
            slot,
            DamageRegion::Full(FullReason::FirstFrame)
        )),
        "the first frame repaints in full: {calls:?}"
    );
}

/// A released window keeps its slot and generation; a restore mints the next
/// generation at send, so a frame stamped before it is refused and the one
/// stamped after it presents in full. A restore the backend refuses is held
/// in the record and its generation still guards older frames.
///
/// Red-check: let a restore keep the generation and the frame stamped before
/// it renders against the new surface.
#[test]
fn a_frame_stamped_before_a_restore_is_refused_on_its_generation() {
    let mut rig = rig();
    let (slot, before) = rig.sized_window();
    // The first frame pays the first frame's full repaint.
    let _ = rig.frame(slot, before, 0);
    let _ = rig.executor.step();
    assert_eq!(rig.verdicts(slot), [(0, FrameStatus::Presented)]);
    assert_eq!(
        rig.send(RasterCommand::Release { slot }),
        SendOutcome::Accepted
    );
    let SendOutcome::Configured(after) = rig.send(RasterCommand::Restore {
        slot,
        surface: rig.surface(),
    }) else {
        panic!("a restore of a sized window mints a generation");
    };
    assert_ne!(after, before);
    assert_eq!(
        rig.sender
            .slot_status(slot)
            .expect("held")
            .required_generation,
        after
    );
    let _ = rig.frame(slot, before, 1);
    let _ = rig.executor.step();
    assert_eq!(rig.verdicts(slot), [(1, FrameStatus::SurfaceStale)]);
    let _ = rig.frame(slot, after, 2);
    let _ = rig.executor.step();
    assert_eq!(rig.verdicts(slot), [(2, FrameStatus::Presented)]);
    let calls = rig.backend.calls();
    let release = calls
        .iter()
        .position(|call| *call == SlotCall::Release(slot))
        .expect("the release reached the backend");
    let restore = calls
        .iter()
        .position(|call| *call == SlotCall::Restore(slot))
        .expect("the restore reached the backend");
    assert!(release < restore, "in the order sent: {calls:?}");
    assert_eq!(
        calls[restore + 1..],
        [
            // The frame stamped before the restore settles stale, unshown.
            SlotCall::NotPresented(slot),
            SlotCall::Render(
                slot,
                DamageRegion::Full(FullReason::Resync(flui_layer::ResyncReason::RasterReset))
            )
        ],
        "the restored surface repaints in full what the release lost"
    );

    rig.backend
        .script_restore(ScriptedAnswer::Fail(Error::IncompatibleSurface));
    let SendOutcome::Configured(refused) = rig.send(RasterCommand::Restore {
        slot,
        surface: rig.surface(),
    }) else {
        panic!("a restore mints a generation");
    };
    let _ = rig.frame(slot, after, 3);
    let _ = rig.executor.step();
    assert_eq!(rig.verdicts(slot), [(3, FrameStatus::SurfaceStale)]);
    assert!(matches!(
        rig.sender.take_failure(slot),
        Some(SlotFailure::Refused(Error::IncompatibleSurface))
    ));
    assert_ne!(refused, after);
    let _ = rig.frame(slot, refused, 4);
    let _ = rig.executor.step();
    assert_eq!(
        rig.verdicts(slot),
        [(4, FrameStatus::Presented)],
        "a frame stamped after the refused restore reaches the backend, which answers for the released slot"
    );
}

/// The display colour, the latency and the swap mode coalesce in the slot's
/// inbox: the backend sees each kind's latest value once, before the frame of
/// the same turn, and a colour change repaints the frame in full.
///
/// Red-check: drop the swap mode from the executor's turn and the backend is
/// never asked for `Newest`.
#[test]
fn a_windows_colour_and_latency_reach_the_backend_once_a_turn() {
    let mut rig = rig();
    let (slot, generation) = rig.sized_window();
    let _ = rig.frame(slot, generation, 0);
    let _ = rig.executor.step();
    assert_eq!(rig.verdicts(slot), [(0, FrameStatus::Presented)]);
    let first = DisplayColor::Standard(ColorGamut::Srgb);
    let latest = DisplayColor::Standard(ColorGamut::DisplayP3);
    for change in [
        SlotChange::DisplayColor(first),
        SlotChange::FrameLatency(FrameLatency::Low),
        SlotChange::SwapMode(SwapMode::Tearing),
        SlotChange::DisplayColor(latest),
        SlotChange::FrameLatency(FrameLatency::Balanced),
        SlotChange::SwapMode(SwapMode::Newest),
    ] {
        assert_eq!(
            rig.send(RasterCommand::Configure { slot, change }),
            SendOutcome::Accepted
        );
    }
    let _ = rig.frame(slot, generation, 1);
    let before = rig.backend.calls().len();
    let _ = rig.executor.step();
    assert_eq!(rig.verdicts(slot), [(1, FrameStatus::Presented)]);
    assert_eq!(
        rig.backend.calls()[before..],
        [
            SlotCall::FrameLatency(slot, FrameLatency::Balanced),
            SlotCall::SwapMode(slot, SwapMode::Newest),
            SlotCall::DisplayColor(slot, latest),
            SlotCall::Render(slot, DamageRegion::Full(FullReason::SurfaceChanged)),
        ]
    );
}

/// A settlement carries the backend's grant only for a frame that presented
/// (ADR-0462 §3): a frame that showed nothing asks the backend for none and
/// carries none, and a grant read that panics is held as the slot's failure
/// while the frame still settles presented, with no grant.
///
/// Red-check: read the grant for every verdict, and the frame that showed
/// nothing trips the armed panic; leave the read uncontained, and the turn
/// unwinds with the frame unsettled.
#[test]
fn a_settlement_carries_the_grant_of_a_presented_frame_alone() {
    use flui_engine::{PresentGrant, PresentedMode, executor::PresentOutcome};

    let grants = |rig: &Rig, slot| {
        let mut settled = Vec::new();
        rig.sender.drain_outcomes(slot, &mut settled);
        settled
            .into_iter()
            .map(|settlement| (settlement.status, settlement.grant))
            .collect::<Vec<(FrameStatus, Option<PresentGrant>)>>()
    };
    let mut rig = rig();
    let (slot, generation) = rig.sized_window();
    let grant = PresentGrant::new(SwapMode::Tearing, PresentedMode::Mailbox, false);
    rig.backend.answer_present_grant(Some(grant));

    let _ = rig.frame(slot, generation, 0);
    let _ = rig.executor.step();
    assert_eq!(grants(&rig, slot), [(FrameStatus::Presented, Some(grant))]);

    rig.backend.panic_in_next_present_grant();
    rig.backend
        .script_render(ScriptedAnswer::Answer(PresentOutcome::NotShown));
    let _ = rig.frame(slot, generation, 1);
    let _ = rig.executor.step();
    let unshown = grants(&rig, slot);
    assert_eq!(unshown.len(), 1);
    assert_ne!(unshown[0].0, FrameStatus::Presented);
    assert_eq!(
        unshown[0].1, None,
        "a frame that showed nothing has no grant"
    );
    assert!(
        rig.sender.take_failure(slot).is_none(),
        "the grant of a frame that showed nothing is never read"
    );

    let _ = rig.frame(slot, generation, 2);
    let _ = rig.executor.step();
    assert_eq!(
        grants(&rig, slot),
        [(FrameStatus::Presented, None)],
        "a grant read that panicked leaves the presented frame settled"
    );
    assert!(matches!(
        rig.sender.take_failure(slot),
        Some(SlotFailure::Panicked(_))
    ));
}

/// A window slot that dropped a surface lost for good asks its owner for a
/// new one in its record: the frame settles not shown, the next generation is
/// minted so frames stamped before the loss are refused, and the restore the
/// owner sends clears the ask.
///
/// Red-check: classify `SurfaceReplacementNeeded` as any other failure and the
/// record never asks for a surface.
#[test]
fn a_dropped_surface_is_asked_of_the_owner_and_a_restore_answers_it() {
    let mut rig = rig();
    let (slot, before) = rig.sized_window();
    rig.backend
        .script_render(ScriptedAnswer::Fail(Error::SurfaceReplacementNeeded));
    let _ = rig.frame(slot, before, 0);
    let _ = rig.executor.step();
    assert_eq!(rig.verdicts(slot), [(0, FrameStatus::NotShown)]);
    let record = rig.sender.slot_status(slot).expect("held");
    assert_eq!(
        record.surface.state,
        SurfaceState::NeedsRestore,
        "the record asks the owner for a surface"
    );
    assert_ne!(record.required_generation, before);
    let _ = rig.frame(slot, before, 1);
    let _ = rig.executor.step();
    assert_eq!(rig.verdicts(slot), [(1, FrameStatus::SurfaceStale)]);

    let SendOutcome::Configured(restored) = rig.send(RasterCommand::Restore {
        slot,
        surface: rig.surface(),
    }) else {
        panic!("a restore of a sized window mints a generation");
    };
    let _ = rig.frame(slot, restored, 2);
    let _ = rig.executor.step();
    assert_eq!(rig.verdicts(slot), [(2, FrameStatus::Presented)]);
    assert_eq!(
        rig.sender.slot_status(slot).expect("held").surface.state,
        SurfaceState::Attached
    );
}

/// A restore keeps the barrier of a size the backend refused: the restored
/// surface is configured at the size the slot has, so a frame stamped after
/// the restore, laid out for the refused size, is refused on its generation
/// until a size the backend accepts arrives.
///
/// Red-check: let the restore authorise its generation whatever size is
/// pending or refused, and the frame renders into the old configuration.
#[test]
fn a_restore_keeps_the_barrier_of_a_refused_size() {
    let mut rig = rig();
    let (slot, _) = rig.sized_window();
    rig.backend
        .script_resize(ScriptedAnswer::Fail(Error::InvalidTargetSize {
            width: 1 << 20,
            height: 16,
        }));
    let SendOutcome::Configured(refused) = rig.send(RasterCommand::Configure {
        slot,
        change: SlotChange::Size(DeviceSize::new(1 << 20, 16)),
    }) else {
        panic!("a positive size mints a generation");
    };
    let _ = rig.executor.step();
    let _refusal = rig.sender.take_failure(slot);
    let SendOutcome::Configured(restored) = rig.send(RasterCommand::Restore {
        slot,
        surface: rig.surface(),
    }) else {
        panic!("a restore mints a generation");
    };
    assert_ne!(restored, refused);
    let _ = rig.frame(slot, restored, 1);
    let _ = rig.executor.step();
    assert_eq!(rig.verdicts(slot), [(1, FrameStatus::SurfaceStale)]);

    let SendOutcome::Configured(accepted) = rig.send(RasterCommand::Configure {
        slot,
        change: SlotChange::Size(DeviceSize::new(64, 32)),
    }) else {
        panic!("a positive size mints a generation");
    };
    let _ = rig.frame(slot, accepted, 2);
    let _ = rig.executor.step();
    assert_eq!(rig.verdicts(slot), [(2, FrameStatus::Presented)]);
}

/// A [`ScriptedSlots`] whose next render sends a restore through the owner's
/// sender before it answers, and whose next resize sends sizes, as an owner
/// woken inside the frame or the resize would.
struct ReentersOwner {
    inner: ScriptedSlots,
    restore: std::rc::Rc<std::cell::RefCell<Option<(RasterSender, PendingSurface)>>>,
    /// Sizes the next resize sends through the owner's sender before it
    /// answers.
    resizes: std::rc::Rc<std::cell::RefCell<Vec<(RasterSender, SlotChange)>>>,
}

impl flui_engine::executor::RasterBackend for ReentersOwner {
    fn attach(
        &mut self,
        slot: SlotId,
        target: SlotTarget,
        config: SlotConfig,
    ) -> flui_engine::Result<()> {
        self.inner.attach(slot, target, config)
    }

    fn resize(&mut self, slot: SlotId, size: DeviceSize) -> flui_engine::Result<()> {
        let queued = std::mem::take(&mut *self.resizes.borrow_mut());
        for (sender, change) in queued {
            let _receipt = sender
                .send(RasterCommand::Configure { slot, change })
                .expect("accepted");
        }
        self.inner.resize(slot, size)
    }

    fn release(&mut self, slot: SlotId) {
        self.inner.release(slot);
    }

    fn restore(&mut self, slot: SlotId, surface: PendingSurface) -> flui_engine::Result<()> {
        self.inner.restore(slot, surface)
    }

    fn set_display_color(&mut self, slot: SlotId, color: DisplayColor) -> flui_engine::Result<()> {
        self.inner.set_display_color(slot, color)
    }

    fn set_frame_latency(&mut self, slot: SlotId, latency: FrameLatency) {
        self.inner.set_frame_latency(slot, latency);
    }

    fn set_swap_mode(&mut self, slot: SlotId, mode: flui_engine::SwapMode) {
        self.inner.set_swap_mode(slot, mode);
    }

    fn present_grant(&self, slot: SlotId) -> Option<flui_engine::PresentGrant> {
        self.inner.present_grant(slot)
    }

    fn apply_textures(
        &mut self,
        slot: SlotId,
        updates: flui_layer::TextureUpdates,
    ) -> flui_engine::Result<()> {
        self.inner.apply_textures(slot, updates)
    }

    fn render(
        &mut self,
        slot: SlotId,
        frame: flui_foundation::FrameStamp,
        scene: &Scene,
        damage: DamageRegion,
        at: flui_layer::TrackTime,
    ) -> flui_engine::Result<flui_engine::executor::PresentOutcome> {
        let queued = self.restore.borrow_mut().take();
        if let Some((sender, surface)) = queued {
            let _receipt = sender
                .send(RasterCommand::Restore { slot, surface })
                .expect("accepted");
        }
        self.inner.render(slot, frame, scene, damage, at)
    }

    fn render_immediate(
        &mut self,
        slot: SlotId,
        scene: &Scene,
        font_reset: flui_engine::executor::FontReset,
    ) -> flui_engine::Result<flui_engine::executor::PresentOutcome> {
        self.inner.render_immediate(slot, scene, font_reset)
    }

    fn detach(&mut self, slot: SlotId) {
        self.inner.detach(slot);
    }

    fn kept_textures(&self, slot: SlotId) -> flui_layer::TextureUpdates {
        self.inner.kept_textures(slot)
    }

    fn reclaim(&mut self, level: flui_foundation::memory::MemoryPressureLevel) {
        self.inner.reclaim(level);
    }

    fn reclaim_transient(&mut self) {
        self.inner.reclaim_transient();
    }

    fn is_device_lost(&self) -> bool {
        self.inner.is_device_lost()
    }

    fn lose_device(&mut self) {
        self.inner.lose_device();
    }

    fn take_unwound_fault(&mut self) -> Option<flui_foundation::GpuFault> {
        self.inner.take_unwound_fault()
    }

    fn request_device(
        &mut self,
        ticket: flui_engine::device::DeviceRequestId,
        answered: flui_engine::device::DeviceWaker,
    ) -> flui_engine::Result<()> {
        self.inner.request_device(ticket, answered)
    }

    fn install_requested_device(
        &mut self,
        ticket: flui_engine::device::DeviceRequestId,
    ) -> Option<flui_engine::Result<Vec<(flui_engine::executor::SlotId, flui_engine::Error)>>> {
        self.inner.install_requested_device(ticket)
    }

    fn adopt_device(
        &mut self,
        device: flui_engine::device::GpuDevice,
    ) -> Vec<(flui_engine::executor::SlotId, flui_engine::Error)> {
        self.inner.adopt_device(device)
    }

    fn can_request_devices(&self) -> bool {
        self.inner.can_request_devices()
    }

    fn frame_not_presented(&mut self, slot: flui_engine::executor::SlotId) {
        self.inner.frame_not_presented(slot);
    }

    fn take_gpu_time(
        &mut self,
        slot: flui_engine::executor::SlotId,
    ) -> Option<flui_foundation::GpuFrameTime> {
        self.inner.take_gpu_time(slot)
    }
}

/// A restore sent from inside a frame that then loses its surface carries the
/// generation minted at its send, older than the one the loss mints after it:
/// applying it must not rewind the slot to that older generation, or every
/// frame stamped with the record's required generation settles stale for good.
///
/// Red-check: let the restore authorise its send-time generation whatever was
/// minted since, and the frame stamped with the required generation settles
/// `SurfaceStale`.
#[test]
fn a_restore_queued_before_a_surface_loss_does_not_rewind_the_generation() {
    let inner = ScriptedSlots::new();
    let restore = std::rc::Rc::new(std::cell::RefCell::new(None));
    let backend = ReentersOwner {
        inner: inner.clone(),
        restore: std::rc::Rc::clone(&restore),
        resizes: std::rc::Rc::default(),
    };
    let (executor, sender) = RasterExecutor::new(
        backend,
        std::rc::Rc::new(flui_foundation::SystemClock),
        || {},
        || {},
    );
    let display: Arc<dyn DisplayConnection> = Arc::new(FakeDisplay);
    let factory = noop_surface_factory(display);
    let surface = || {
        factory
            .create(Arc::new(FakeWindow::new(7)))
            .expect("the no-op backend makes a surface for any window")
    };
    let mut executor = executor;
    let slot = sender.mint_slot().expect("a slot id is left");
    let _ = sender
        .send(RasterCommand::Attach {
            slot,
            address: address(),
            target: SlotTarget::Window(surface()),
            config: SlotConfig::new(),
        })
        .expect("accepted");
    let SendOutcome::Configured(sized) = sender
        .send(RasterCommand::Configure {
            slot,
            change: SlotChange::Size(DeviceSize::new(32, 16)),
        })
        .expect("accepted")
    else {
        panic!("a positive size configures the window");
    };
    let _ = executor.step();

    *restore.borrow_mut() = Some((sender.clone(), surface()));
    inner.script_render(ScriptedAnswer::Fail(Error::SurfaceLost));
    let frame = |generation, epoch| {
        let mut frame_epoch = FrameEpoch::ZERO;
        for _ in 0..epoch {
            frame_epoch = frame_epoch.next();
        }
        RasterCommand::Frame {
            slot,
            snapshot: SceneSnapshot::new(
                FrameStamp::new(address(), frame_epoch, generation),
                DamageRegion::Unchanged,
                Scene::default(),
            ),
        }
    };
    let drain = || {
        let mut settled = Vec::new();
        sender.drain_outcomes(slot, &mut settled);
        settled
            .into_iter()
            .map(|settlement| (settlement.epoch.get(), settlement.status))
            .collect::<Vec<_>>()
    };
    let _ = sender.send(frame(sized, 0)).expect("accepted");
    let _ = executor.step();
    assert_eq!(drain(), [(0, FrameStatus::SurfaceStale)]);

    // The restore is applied this turn; the frame is stamped as the record
    // says, after the loss.
    let required = sender.slot_status(slot).expect("held").required_generation;
    let _ = sender.send(frame(required, 1)).expect("accepted");
    let _ = executor.step();
    assert_eq!(drain(), [(1, FrameStatus::Presented)]);
}

/// A window the rebuilt device cannot present to drops its surface: its
/// record asks the owner for another, with why, and a restore answers it.
#[test]
fn a_window_the_rebuilt_device_cannot_present_to_asks_for_a_new_surface() {
    let mut rig = rig();
    let (slot, _) = rig.sized_window();
    rig.backend.lose_device();
    rig.backend
        .refuse_on_rebuild(slot, Error::IncompatibleSurface);
    let _ = rig.executor.step();
    assert_eq!(
        rig.sender.slot_status(slot).expect("held").surface.state,
        SurfaceState::NeedsRestore,
        "the owner makes a new surface"
    );
    assert!(matches!(
        rig.sender.take_failure(slot),
        Some(SlotFailure::Refused(Error::IncompatibleSurface))
    ));
    let SendOutcome::Configured(restored) = rig.send(RasterCommand::Restore {
        slot,
        surface: rig.surface(),
    }) else {
        panic!("a restore of a sized window mints a generation");
    };
    let _ = rig.frame(slot, restored, 1);
    let _ = rig.executor.step();
    assert_eq!(rig.verdicts(slot), [(1, FrameStatus::Presented)]);
    assert_eq!(
        rig.sender.slot_status(slot).expect("held").surface.state,
        SurfaceState::Attached
    );
}

/// A device the owner probed for a retry is on an instance of its own, so
/// adopting it drops every window surface, made on the instance it
/// replaces: the record asks the owner for another, with no failure to
/// report, and a restore made with the probe's factory presents. A restore
/// the owner sends right behind the retry, in the same turn, is the one the
/// window keeps (ADR-0305 §8).
///
/// Red-check: keep the window surfaces through the adoption, and the record
/// says `Held` while the backend presents to a surface of the old instance.
#[test]
fn a_probed_device_drops_every_window_surface_for_the_owner_to_replace() {
    for restore_behind_retry in [false, true] {
        let clock = flui_foundation::ManualClock::new();
        let mut rig = rig_on(std::rc::Rc::new(clock.clone()));
        let (slot, _) = rig.sized_window();
        rig.backend.lose_device();
        for _ in 0..64 {
            rig.backend
                .script_rebuild(ScriptedAnswer::Fail(Error::GpuUnavailable));
        }
        while !matches!(rig.sender.device().health, DeviceHealth::GivenUp { .. }) {
            let _ = rig.executor.step();
            clock.advance(std::time::Duration::from_secs(1));
        }
        let _given_up = rig.sender.take_device_failure();

        let probe = noop_probe(Arc::new(FakeDisplay));
        rig.factory = probe.factory;
        let _ = rig.send(RasterCommand::RetryDevice {
            device: probe.device,
        });
        let behind = restore_behind_retry.then(|| {
            rig.send(RasterCommand::Restore {
                slot,
                surface: rig.surface(),
            })
        });
        let _ = rig.executor.step();
        assert_eq!(rig.sender.device().health, DeviceHealth::Healthy);
        assert_eq!(rig.sender.device().retries.served, 1, "the retry is served");
        assert!(
            rig.sender.take_failure(slot).is_none(),
            "a surface the retry dropped is no failure"
        );
        let restored = match behind {
            Some(SendOutcome::Configured(_)) => {
                let record = rig.sender.slot_status(slot).expect("held");
                assert_eq!(
                    record.surface.state,
                    SurfaceState::Attached,
                    "the restore behind the retry is kept"
                );
                // The adoption restamps the slot after the restore minted
                // its generation, as a rebuild does: the owner stamps with
                // what the record requires.
                record.required_generation
            }
            Some(other) => panic!("a restore of a sized window mints a generation: {other:?}"),
            None => {
                assert_eq!(
                    rig.sender.slot_status(slot).expect("held").surface.state,
                    SurfaceState::NeedsRestore,
                    "the owner makes a surface on the new instance"
                );
                let SendOutcome::Configured(restored) = rig.send(RasterCommand::Restore {
                    slot,
                    surface: rig.surface(),
                }) else {
                    panic!("a restore of a sized window mints a generation");
                };
                restored
            }
        };
        let _ = rig.frame(slot, restored, 1);
        let _ = rig.executor.step();
        assert_eq!(
            rig.verdicts(slot),
            [(1, FrameStatus::Presented)],
            "restore behind the retry: {restore_behind_retry}"
        );
    }
}

/// The record tells a new surface the backend refused from a surface dropped
/// after a restore it took: the owner gives up on a frame only in the first
/// case, since in the second the next restore can draw it.
#[test]
fn a_refused_restore_is_told_apart_from_a_surface_dropped_after_one() {
    let mut rig = rig();
    let (slot, before) = rig.sized_window();
    rig.backend
        .script_render(ScriptedAnswer::Fail(Error::SurfaceReplacementNeeded));
    let _ = rig.frame(slot, before, 0);
    let _ = rig.executor.step();
    assert_eq!(rig.verdicts(slot), [(0, FrameStatus::NotShown)]);
    let record = rig.sender.slot_status(slot).expect("held");
    assert_eq!(record.surface.state, SurfaceState::NeedsRestore);

    rig.backend
        .script_restore(ScriptedAnswer::Fail(Error::IncompatibleSurface));
    let _ = rig.send(RasterCommand::Restore {
        slot,
        surface: rig.surface(),
    });
    let _ = rig.executor.step();
    let record = rig.sender.slot_status(slot).expect("held");
    assert_eq!(
        record.surface.state,
        SurfaceState::Rejected,
        "the refused restore is named"
    );
    assert!(matches!(
        rig.sender.take_failure(slot),
        Some(SlotFailure::Refused(Error::IncompatibleSurface))
    ));

    // The next restore is taken, and the frame of the same turn drops the
    // new surface again.
    let SendOutcome::Configured(restored) = rig.send(RasterCommand::Restore {
        slot,
        surface: rig.surface(),
    }) else {
        panic!("a restore of a sized window mints a generation");
    };
    rig.backend
        .script_render(ScriptedAnswer::Fail(Error::SurfaceReplacementNeeded));
    let _ = rig.frame(slot, restored, 1);
    let _ = rig.executor.step();
    let record = rig.sender.slot_status(slot).expect("held");
    assert_eq!(
        record.surface.state,
        SurfaceState::NeedsRestore,
        "a surface dropped after a taken restore is not a refusal"
    );
    let _ = rig.verdicts(slot);

    // A refused restore, then one that panics: the newest was not refused.
    rig.backend
        .script_restore(ScriptedAnswer::Fail(Error::IncompatibleSurface));
    let _ = rig.send(RasterCommand::Restore {
        slot,
        surface: rig.surface(),
    });
    let _ = rig.executor.step();
    assert_eq!(
        rig.sender.slot_status(slot).expect("held").surface.state,
        SurfaceState::Rejected
    );
    let _ = rig.sender.take_failure(slot);
    rig.backend.script_restore(ScriptedAnswer::Panic);
    let _ = rig.send(RasterCommand::Restore {
        slot,
        surface: rig.surface(),
    });
    let _ = rig.executor.step();
    let record = rig.sender.slot_status(slot).expect("held");
    assert_eq!(
        record.surface.state,
        SurfaceState::NeedsRestore,
        "a panicked restore is not a refusal"
    );
    assert!(matches!(
        rig.sender.take_failure(slot),
        Some(SlotFailure::Panicked(_))
    ));
}

/// A restore over the device's size limit keeps its surface, as a rebuild
/// does: the slot waits for a size that fits, not for another surface, and
/// that size draws.
#[test]
fn a_restore_over_the_size_limit_keeps_its_surface() {
    let mut rig = rig();
    let (slot, before) = rig.sized_window();
    rig.backend
        .script_render(ScriptedAnswer::Fail(Error::SurfaceReplacementNeeded));
    let _ = rig.frame(slot, before, 0);
    let _ = rig.executor.step();
    let _ = rig.verdicts(slot);
    rig.backend
        .script_restore(ScriptedAnswer::Fail(Error::InvalidTargetSize {
            width: 32,
            height: 16,
        }));
    let _ = rig.send(RasterCommand::Restore {
        slot,
        surface: rig.surface(),
    });
    let _ = rig.executor.step();
    let record = rig.sender.slot_status(slot).expect("held");
    assert_eq!(
        record.surface.state,
        SurfaceState::Attached,
        "the surface is kept"
    );
    assert!(matches!(
        rig.sender.take_failure(slot),
        Some(SlotFailure::Refused(Error::InvalidTargetSize { .. }))
    ));
    // A frame stamped with the newest generation is laid out for the refused
    // size: it settles stale, not drawn on an unconfigured surface.
    let required = rig
        .sender
        .slot_status(slot)
        .expect("held")
        .required_generation;
    let _ = rig.frame(slot, required, 9);
    let _ = rig.executor.step();
    assert_eq!(rig.verdicts(slot), [(9, FrameStatus::SurfaceStale)]);
    let SendOutcome::Configured(resized) = rig.send(RasterCommand::Configure {
        slot,
        change: SlotChange::Size(DeviceSize::new(16, 8)),
    }) else {
        panic!("a positive size mints a generation");
    };
    let _ = rig.frame(slot, resized, 1);
    let _ = rig.executor.step();
    assert_eq!(rig.verdicts(slot), [(1, FrameStatus::Presented)]);
}

/// A window over the rebuilt device's size limit keeps its surface: its
/// record holds why and asks for no new surface, and a size that fits
/// renders again.
#[test]
fn a_window_over_the_rebuilt_device_limit_waits_for_a_size_that_fits() {
    let mut rig = rig();
    let (slot, _) = rig.sized_window();
    rig.backend.lose_device();
    rig.backend.refuse_on_rebuild(
        slot,
        Error::InvalidTargetSize {
            width: 32,
            height: 16,
        },
    );
    let _ = rig.executor.step();
    assert_eq!(
        rig.sender.slot_status(slot).expect("held").surface.state,
        SurfaceState::Attached,
        "the surface is kept"
    );
    assert!(matches!(
        rig.sender.take_failure(slot),
        Some(SlotFailure::Refused(Error::InvalidTargetSize { .. }))
    ));
    // A frame stamped with the newest generation is laid out for the refused
    // size: it settles stale, not drawn on an unconfigured surface.
    let required = rig
        .sender
        .slot_status(slot)
        .expect("held")
        .required_generation;
    let _ = rig.frame(slot, required, 9);
    let _ = rig.executor.step();
    assert_eq!(rig.verdicts(slot), [(9, FrameStatus::SurfaceStale)]);
    let SendOutcome::Configured(resized) = rig.send(RasterCommand::Configure {
        slot,
        change: SlotChange::Size(DeviceSize::new(16, 8)),
    }) else {
        panic!("a positive size mints a generation");
    };
    let _ = rig.frame(slot, resized, 1);
    let _ = rig.executor.step();
    assert_eq!(rig.verdicts(slot), [(1, FrameStatus::Presented)]);
}

/// A clock that panics once its timeline passes `after`: the owner's code
/// failing on a read the executor makes.
#[derive(Debug)]
struct PanicsPast {
    clock: flui_foundation::ManualClock,
    after: std::time::Duration,
}

impl flui_foundation::MonotonicClock for PanicsPast {
    fn now(&self) -> std::time::Instant {
        assert!(self.clock.elapsed() <= self.after, "injected clock panic");
        flui_foundation::MonotonicClock::now(&self.clock)
    }
}

/// A rebuild that succeeds is committed before the executor reads the
/// owner's clock again: a clock that panics once the slow attempt has ended
/// cannot drop the refusal the attempt answered, so the window still asks for
/// a new surface.
#[test]
fn a_rebuild_refusal_is_committed_before_the_clock_is_read_again() {
    let clock = flui_foundation::ManualClock::new();
    let mut rig = rig_on(std::rc::Rc::new(PanicsPast {
        clock: clock.clone(),
        after: std::time::Duration::from_secs(1),
    }));
    let (slot, _) = rig.sized_window();
    rig.backend.lose_device();
    rig.backend
        .set_rebuild_duration(&clock, std::time::Duration::from_secs(2));
    rig.backend
        .refuse_on_rebuild(slot, Error::IncompatibleSurface);
    let mut caught = flui_foundation::panic::FirstPanic::new();
    let _ = caught.contain(|| rig.executor.step());
    if let Some(payload) = caught.into_payload() {
        flui_foundation::panic::discard_payload(payload);
    }
    assert_eq!(
        rig.sender.slot_status(slot).expect("held").surface.state,
        SurfaceState::NeedsRestore,
        "the owner makes a new surface"
    );
    assert!(matches!(
        rig.sender.take_failure(slot),
        Some(SlotFailure::Refused(Error::IncompatibleSurface))
    ));
}

/// A size the lost device refused is the rebuilt device's to answer: the
/// record shows it pending again, the rebuilt device takes it, and the frame
/// laid out for it presents.
#[test]
fn a_size_the_lost_device_refused_is_tried_on_the_rebuilt_one() {
    let mut rig = rig();
    let (slot, _) = rig.sized_window();
    let wide = DeviceSize::new(64, 32);
    let _ = rig.send(RasterCommand::Configure {
        slot,
        change: SlotChange::Size(wide),
    });
    rig.backend
        .script_resize(ScriptedAnswer::Fail(Error::InvalidTargetSize {
            width: 64,
            height: 32,
        }));
    let _ = rig.executor.step();
    assert_eq!(
        rig.sender.slot_status(slot).expect("held").surface.size,
        SlotSize::Refused(wide)
    );
    rig.backend.lose_device();
    let _ = rig.executor.step();
    assert_eq!(
        rig.sender.slot_status(slot).expect("held").surface.size,
        SlotSize::Applied(wide),
        "the rebuilt device took the size"
    );
    let required = rig
        .sender
        .slot_status(slot)
        .expect("held")
        .required_generation;
    let _ = rig.frame(slot, required, 1);
    let _ = rig.executor.step();
    assert_eq!(rig.verdicts(slot), [(1, FrameStatus::Presented)]);
}

/// Whether the device came back from a rebuild that configured every slot
/// or from one that panicked with its device in place, a size the device
/// before it refused is asked of the new one: the record never holds the
/// new device to an older device's refusal.
#[test]
fn a_rebuilt_device_answers_the_size_the_one_before_it_refused() {
    for panics in [false, true] {
        let mut rig = rig();
        let (slot, _) = rig.sized_window();
        let size = DeviceSize::new(32, 16);
        rig.backend.lose_device();
        rig.backend.refuse_on_rebuild(
            slot,
            Error::InvalidTargetSize {
                width: 32,
                height: 16,
            },
        );
        let _ = rig.executor.step();
        let record = rig.sender.slot_status(slot).expect("held");
        assert_eq!(
            (record.surface.state, record.surface.size),
            (SurfaceState::Attached, SlotSize::Refused(size)),
            "the surface is kept, unconfigured at its size"
        );
        rig.backend.lose_device();
        if panics {
            rig.backend.script_rebuild(ScriptedAnswer::Panic);
        }
        let mut caught = flui_foundation::panic::FirstPanic::new();
        let turn = caught.contain(|| rig.executor.step());
        assert_eq!(
            turn.is_none() && caught.into_payload().is_some(),
            panics,
            "a rebuild's panic is resumed"
        );
        assert_eq!(
            rig.sender.slot_status(slot).expect("held").surface.size,
            SlotSize::Applied(size),
            "the second device took the size (panicked rebuild: {panics})"
        );
    }
}

/// An adoption that panics part way still drops every window surface: the
/// surfaces were made on the old instance, so the records ask the owner for
/// new ones, the retry counts as served, and the panic is resumed.
///
/// Red-check: mark `SurfaceDropped` only after an adoption that returned,
/// and the record says `Held` over a surface of the old instance.
#[test]
fn a_panicked_adoption_still_asks_every_window_for_a_surface() {
    let mut rig = rig();
    let (slot, _) = rig.sized_window();
    // Where the executor cannot rebuild, it gives the device up at once.
    rig.backend.disallow_device_requests();
    rig.backend.lose_device();
    let _ = rig.executor.step();
    assert!(matches!(
        rig.sender.device().health,
        DeviceHealth::GivenUp { .. }
    ));
    rig.backend.allow_device_requests();
    let _given_up = rig.sender.take_device_failure();

    rig.backend.script_rebuild(ScriptedAnswer::Panic);
    let probe = noop_probe(Arc::new(FakeDisplay));
    rig.factory = probe.factory;
    let _ = rig.send(RasterCommand::RetryDevice {
        device: probe.device,
    });
    let mut caught = flui_foundation::panic::FirstPanic::new();
    let turn = caught.contain(|| rig.executor.step());
    assert!(
        turn.is_none() && caught.into_payload().is_some(),
        "the adoption's panic is resumed"
    );
    let retries = rig.sender.device().retries;
    assert_eq!((retries.served, retries.unadopted), (1, 1));
    assert_eq!(
        rig.sender.slot_status(slot).expect("held").surface.state,
        SurfaceState::NeedsRestore,
        "the owner makes a surface on the new instance"
    );
}
/// One step of a row of [`each_surface_event_reaches_the_record`].
enum Step {
    /// The owner sends this size.
    Size(DeviceSize),
    /// The next resize answers this way.
    Resize(ScriptedAnswer),
    /// A frame whose render needs a new surface, which the turn drops.
    DropSurface,
    /// The owner releases the surface, and the executor has not turned since.
    SendRelease,
    /// The owner sends a surface, and the executor has not turned since.
    SendRestore,
    /// The owner restores a surface, which the backend answers this way.
    Restore(ScriptedAnswer),
    /// The device is lost; its rebuild refuses the slot with this error, if
    /// one is given.
    LoseDevice(Option<Error>),
    /// The executor turns.
    Turn,
}

/// The table of the slot surface model (ADR-0305 §6): each row drives a sized
/// window slot through the executor's commands and the backend's answers,
/// and reads the state its record publishes.
#[test]
fn each_surface_event_reaches_the_record() {
    use SlotSize::{Applied, Pending, Refused};
    use Step::{DropSurface, LoseDevice, Resize, Restore, SendRelease, SendRestore, Size, Turn};
    let sized = DeviceSize::new(32, 16);
    let wide = DeviceSize::new(64, 32);
    let over = |size: DeviceSize| Error::InvalidTargetSize {
        width: size.width.unsigned_abs(),
        height: size.height.unsigned_abs(),
    };
    let rows: Vec<(&str, Vec<Step>, SurfaceState, SlotSize)> = vec![
        (
            "a size sent",
            vec![Size(wide)],
            SurfaceState::Attached,
            Pending(wide),
        ),
        (
            "a size taken",
            vec![Size(wide), Turn],
            SurfaceState::Attached,
            Applied(wide),
        ),
        (
            "a size refused for good",
            vec![Resize(ScriptedAnswer::Fail(over(wide))), Size(wide), Turn],
            SurfaceState::Attached,
            Refused(wide),
        ),
        (
            "a size refused for now",
            vec![
                Resize(ScriptedAnswer::Fail(Error::SurfaceLost)),
                Size(wide),
                Turn,
            ],
            SurfaceState::Attached,
            Pending(wide),
        ),
        (
            "a resize that panics",
            vec![Resize(ScriptedAnswer::Panic), Size(wide), Turn],
            SurfaceState::Attached,
            Pending(wide),
        ),
        (
            "a refused size, then another",
            vec![
                Resize(ScriptedAnswer::Fail(over(wide))),
                Size(wide),
                Turn,
                Size(sized),
                Turn,
            ],
            SurfaceState::Attached,
            Applied(sized),
        ),
        (
            "a dropped surface",
            vec![DropSurface],
            SurfaceState::NeedsRestore,
            Applied(sized),
        ),
        (
            "a restore on its way",
            vec![DropSurface, SendRestore],
            SurfaceState::Restoring,
            Applied(sized),
        ),
        (
            "a restore on its way, taken",
            vec![DropSurface, SendRestore, Turn],
            SurfaceState::Attached,
            Applied(sized),
        ),
        (
            "a restore taken",
            vec![
                DropSurface,
                Restore(ScriptedAnswer::Answer(
                    flui_engine::executor::PresentOutcome::Presented,
                )),
            ],
            SurfaceState::Attached,
            Applied(sized),
        ),
        (
            "a restore refused",
            vec![
                DropSurface,
                Restore(ScriptedAnswer::Fail(Error::IncompatibleSurface)),
            ],
            SurfaceState::Rejected,
            Applied(sized),
        ),
        (
            "a restore that panics after one refused",
            vec![
                DropSurface,
                Restore(ScriptedAnswer::Fail(Error::IncompatibleSurface)),
                Restore(ScriptedAnswer::Panic),
            ],
            SurfaceState::NeedsRestore,
            Applied(sized),
        ),
        (
            "a refused restore's surface dropped again after a taken one",
            vec![
                DropSurface,
                Restore(ScriptedAnswer::Fail(Error::IncompatibleSurface)),
                Restore(ScriptedAnswer::Answer(
                    flui_engine::executor::PresentOutcome::Presented,
                )),
                DropSurface,
            ],
            SurfaceState::NeedsRestore,
            Applied(sized),
        ),
        (
            "a restore over the size limit",
            vec![DropSurface, Restore(ScriptedAnswer::Fail(over(sized)))],
            SurfaceState::Attached,
            Refused(sized),
        ),
        (
            "a restore over the limit at a size the owner has left",
            vec![
                DropSurface,
                Size(wide),
                Restore(ScriptedAnswer::Fail(over(sized))),
            ],
            SurfaceState::Attached,
            Applied(wide),
        ),
        (
            "a rebuilt device that cannot present to the window",
            vec![LoseDevice(Some(Error::IncompatibleSurface)), Turn],
            SurfaceState::NeedsRestore,
            Applied(sized),
        ),
        (
            "a rebuilt device under the window's size",
            vec![LoseDevice(Some(over(sized))), Turn],
            SurfaceState::Attached,
            Refused(sized),
        ),
        (
            "a rebuilt device under the window's size, behind a failure the owner has not taken",
            vec![
                Resize(ScriptedAnswer::Panic),
                Size(wide),
                Turn,
                Size(sized),
                Turn,
                LoseDevice(Some(over(sized))),
                Turn,
            ],
            SurfaceState::Attached,
            Refused(sized),
        ),
        (
            "a release",
            vec![SendRelease, Turn],
            SurfaceState::Released,
            Applied(sized),
        ),
        (
            "a release, then a restore",
            vec![SendRelease, Turn, SendRestore, Turn],
            SurfaceState::Attached,
            Applied(sized),
        ),
        (
            "a restore taken before a release sent after it",
            vec![DropSurface, SendRestore, SendRelease, Turn],
            SurfaceState::Released,
            Applied(sized),
        ),
        (
            "a released window the rebuilt device cannot present to",
            vec![
                SendRelease,
                Turn,
                LoseDevice(Some(Error::IncompatibleSurface)),
                Turn,
            ],
            SurfaceState::Released,
            Applied(sized),
        ),
        (
            "a refused size on a rebuilt device",
            vec![
                Resize(ScriptedAnswer::Fail(over(wide))),
                Size(wide),
                Turn,
                LoseDevice(None),
                Turn,
            ],
            SurfaceState::Attached,
            Applied(wide),
        ),
    ];
    for (row, steps, hold, size) in rows {
        let mut rig = rig();
        let (slot, _) = rig.sized_window();
        let mut epoch = 0;
        for step in steps {
            match step {
                Size(size) => {
                    let _ = rig.send(RasterCommand::Configure {
                        slot,
                        change: SlotChange::Size(size),
                    });
                }
                Resize(answer) => rig.backend.script_resize(answer),
                DropSurface => {
                    rig.backend
                        .script_render(ScriptedAnswer::Fail(Error::SurfaceReplacementNeeded));
                    let required = rig
                        .sender
                        .slot_status(slot)
                        .expect("held")
                        .required_generation;
                    epoch += 1;
                    let _ = rig.frame(slot, required, epoch);
                    turn_contained(&mut rig);
                    let _ = rig.verdicts(slot);
                }
                Restore(answer) => {
                    rig.backend.script_restore(answer);
                    let _ = rig.send(RasterCommand::Restore {
                        slot,
                        surface: rig.surface(),
                    });
                    turn_contained(&mut rig);
                }
                LoseDevice(refusal) => {
                    rig.backend.lose_device();
                    if let Some(error) = refusal {
                        rig.backend.refuse_on_rebuild(slot, error);
                    }
                }
                SendRelease => {
                    let _ = rig.send(RasterCommand::Release { slot });
                }
                SendRestore => {
                    let _ = rig.send(RasterCommand::Restore {
                        slot,
                        surface: rig.surface(),
                    });
                }
                Turn => turn_contained(&mut rig),
            }
        }
        let record = rig.sender.slot_status(slot).expect("held");
        assert_eq!(
            (record.surface.state, record.surface.size),
            (hold, size),
            "{row}"
        );
    }
}

/// Turn the executor, discarding a panic the row scripted.
fn turn_contained(rig: &mut Rig) {
    let mut caught = flui_foundation::panic::FirstPanic::new();
    let _ = caught.contain(|| rig.executor.step());
    if let Some(payload) = caught.into_payload() {
        flui_foundation::panic::discard_payload(payload);
    }
}

/// The backend's answer to a resize is matched to the size sent by its
/// generation, not by its value: when the owner sends another size and then
/// the same one again while the resize runs, the answer is to the older send,
/// and the newest generation is applied by the next turn instead of being
/// left unauthorised behind a size the record calls applied.
///
/// Red-check: let any answer for the pending size apply it, and the frame
/// stamped with the required generation settles `SurfaceStale`.
#[test]
fn a_resize_answer_is_matched_to_its_send_by_generation() {
    let resizes = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let backend = ReentersOwner {
        inner: ScriptedSlots::new(),
        restore: std::rc::Rc::default(),
        resizes: std::rc::Rc::clone(&resizes),
    };
    let (mut executor, sender) = RasterExecutor::new(
        backend,
        std::rc::Rc::new(flui_foundation::SystemClock),
        || {},
        || {},
    );
    let display: Arc<dyn DisplayConnection> = Arc::new(FakeDisplay);
    let factory = noop_surface_factory(display);
    let slot = sender.mint_slot().expect("a slot id is left");
    let _ = sender
        .send(RasterCommand::Attach {
            slot,
            address: address(),
            target: SlotTarget::Window(
                factory
                    .create(Arc::new(FakeWindow::new(7)))
                    .expect("the no-op backend makes a surface for any window"),
            ),
            config: SlotConfig::new(),
        })
        .expect("accepted");
    let sized = DeviceSize::new(32, 16);
    let wide = DeviceSize::new(64, 32);
    let _ = sender
        .send(RasterCommand::Configure {
            slot,
            change: SlotChange::Size(sized),
        })
        .expect("accepted");
    let _ = executor.step();

    let _ = sender
        .send(RasterCommand::Configure {
            slot,
            change: SlotChange::Size(wide),
        })
        .expect("accepted");
    resizes.borrow_mut().extend([
        (sender.clone(), SlotChange::Size(sized)),
        (sender.clone(), SlotChange::Size(wide)),
    ]);
    let _ = executor.step();
    let record = sender.slot_status(slot).expect("held");
    assert_eq!(
        record.surface.size,
        SlotSize::Pending(wide),
        "the answer was to the older send"
    );
    let mut epoch = FrameEpoch::ZERO;
    epoch = epoch.next();
    let _ = sender
        .send(RasterCommand::Frame {
            slot,
            snapshot: SceneSnapshot::new(
                FrameStamp::new(address(), epoch, record.required_generation),
                DamageRegion::Unchanged,
                Scene::default(),
            ),
        })
        .expect("accepted");
    let _ = executor.step();
    let mut settled = Vec::new();
    sender.drain_outcomes(slot, &mut settled);
    assert_eq!(
        settled
            .iter()
            .map(|settlement| settlement.status)
            .collect::<Vec<FrameStatus>>(),
        [FrameStatus::Presented]
    );
    assert_eq!(
        sender.slot_status(slot).expect("held").surface.size,
        SlotSize::Applied(wide)
    );
}

/// A lent scene (the development reload plugin's) draws in full outside the
/// slot's frames, so the frame after it repaints in full: the screen shows a
/// scene the frames never described (ADR-0305 §10).
///
/// Red-check: drop the full repaint `render_immediate` owes and the frame after
/// it repaints only its own damage.
#[test]
fn a_lent_scene_draws_once_and_the_next_frame_draws_in_full() {
    let mut rig = rig();
    let (slot, generation) = rig.sized_window();
    for epoch in 0..2 {
        let _ = rig.frame(slot, generation, epoch);
        let _ = rig.executor.step();
        assert_eq!(rig.verdicts(slot), [(epoch, FrameStatus::Presented)]);
    }
    let lent = Scene::default();
    assert_eq!(
        rig.executor
            .render_immediate(slot, &lent, flui_engine::executor::FontReset::Reset)
            .ok(),
        Some(flui_engine::executor::PresentOutcome::Presented)
    );
    let _ = rig.frame(slot, generation, 2);
    let _ = rig.executor.step();
    assert_eq!(rig.verdicts(slot), [(2, FrameStatus::Presented)]);
    let renders = rig.backend.renders();
    assert_eq!(
        renders[1].1,
        DamageRegion::Unchanged,
        "the second frame repaints only its damage"
    );
    assert!(
        matches!(renders[2].1, DamageRegion::Full(_)),
        "the frame after a lent scene repaints in full, not {:?}",
        renders[2].1
    );
    assert!(
        rig.backend.calls().contains(&SlotCall::Immediate(
            slot,
            flui_engine::executor::FontReset::Reset
        )),
        "the lent render asked its fonts reset"
    );
}

/// A lent render is a frame's peer in what it does to the surface: one it
/// drops asks the owner for another and stamps the frames before it stale; a
/// panic is held as the slot's failure; a slot that is not shown is not
/// drawn.
///
/// Red-check: leave the render's surface loss uncommitted and the record
/// keeps `Held` with the old generation.
#[test]
fn a_lent_render_commits_what_it_did_to_the_surface() {
    let lent = Scene::default();

    let mut rig = self::rig();
    let (slot, before) = rig.sized_window();
    rig.backend
        .script_render(ScriptedAnswer::Fail(Error::SurfaceReplacementNeeded));
    assert!(matches!(
        rig.executor
            .render_immediate(slot, &lent, flui_engine::executor::FontReset::Keep),
        Err(Error::SurfaceReplacementNeeded)
    ));
    let record = rig.sender.slot_status(slot).expect("held");
    assert_eq!(record.surface.state, SurfaceState::NeedsRestore);
    assert_ne!(record.required_generation, before);

    let mut rig = self::rig();
    let (slot, _) = rig.sized_window();
    rig.backend.script_render(ScriptedAnswer::Panic);
    assert_eq!(
        rig.executor
            .render_immediate(slot, &lent, flui_engine::executor::FontReset::Keep)
            .ok(),
        Some(flui_engine::executor::PresentOutcome::NotShown)
    );
    assert!(matches!(
        rig.sender.take_failure(slot),
        Some(SlotFailure::Panicked(_))
    ));

    let mut rig = self::rig();
    let (slot, _) = rig.sized_window();
    let _ = rig.send(RasterCommand::Configure {
        slot,
        change: SlotChange::Visibility(flui_engine::executor::SlotVisibility::Hidden),
    });
    let _ = rig.executor.step();
    assert_eq!(
        rig.executor
            .render_immediate(slot, &lent, flui_engine::executor::FontReset::Keep)
            .ok(),
        Some(flui_engine::executor::PresentOutcome::NotShown)
    );
    assert!(
        !rig.backend
            .calls()
            .iter()
            .any(|call| matches!(call, SlotCall::Immediate(..))),
        "a hidden slot is not drawn"
    );
}
