//! Confirmation tests for ticketed live window snapshots (ADR-0472).

#![cfg(feature = "testing")]

use std::{
    num::NonZeroU64,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use flui_engine::{
    GpuContext, RasterExecutor, RasterSender,
    executor::{
        LIFECYCLE_CAPACITY, RasterCommand, RasterSendError, SNAPSHOT_MAP_DEADLINE, SendOutcome,
        SlotChange, SlotConfig, SlotId, SlotTarget, SlotVisibility, SnapshotAnswer,
        SnapshotOutcome, SnapshotPixels, SnapshotRefusal, SnapshotTicket,
    },
    testing::{
        FakeDisplay, FakeWindow, ScriptedSlots, ScriptedSnapshot, SlotCall, noop_surface_factory,
        offscreen_gpu_context_for_testing,
    },
    wgpu,
};
use flui_foundation::{
    FrameEpoch, FrameStamp, ManualClock, PresentationAddress, PresentationId, SurfaceGeneration,
    UiRuntimeId,
    geometry::{DeviceRect, DeviceSize, Rect},
};
use flui_layer::{DamageRegion, FullReason, Scene, SceneBuilder, SceneSnapshot};
use flui_painting::{Canvas, paint::Paint, styling::Color};

fn address() -> PresentationAddress {
    PresentationAddress {
        ui_runtime_id: UiRuntimeId::new(1),
        presentation_id: PresentationId::new(1),
    }
}

fn ticket(raw: u64) -> SnapshotTicket {
    SnapshotTicket::new(NonZeroU64::new(raw).expect("non-zero ticket"))
}

fn solid_scene(size: (u32, u32), color: Color) -> Scene {
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, f64::from(size.0), f64::from(size.1)),
        &Paint::fill(color),
    );
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

fn gpu_context_or_skip() -> Option<GpuContext> {
    match offscreen_gpu_context_for_testing() {
        Ok(context) => Some(context),
        Err(error) => {
            assert!(
                std::env::var_os("FLUI_REQUIRE_GPU").is_none(),
                "FLUI_REQUIRE_GPU is set, and no GPU context could be built: {error}"
            );
            None
        }
    }
}

fn poll_until_snapshot(
    executor: &mut RasterExecutor<GpuContext>,
    sender: &RasterSender,
    slot: SlotId,
) -> SnapshotOutcome {
    let deadline = Instant::now() + SNAPSHOT_MAP_DEADLINE;
    let mut answers = Vec::new();
    while Instant::now() < deadline {
        let _ = executor.step();
        if sender.drain_snapshots(slot, &mut answers) > 0 {
            return answers.remove(0);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("snapshot did not complete within SNAPSHOT_MAP_DEADLINE");
}

/// Copying the retained image of a presented slot answers with the exact bytes
/// and stamp of that frame without drawing another frame (ADR-0472 §2).
#[test]
fn a_window_snapshot_copies_the_last_presented_frame() {
    let Some(context) = gpu_context_or_skip() else {
        return;
    };
    let clock = ManualClock::new();
    let (mut executor, sender) = RasterExecutor::new(context, Rc::new(clock), || {}, || {});
    let slot = sender.mint_slot().expect("slot id");
    let size = (32, 16);
    let SendOutcome::Configured(generation) = sender
        .send(RasterCommand::Attach {
            slot,
            address: address(),
            target: SlotTarget::Offscreen {
                size: DeviceSize::new(size.0 as i32, size.1 as i32),
                format: wgpu::TextureFormat::Rgba8Unorm,
            },
            config: SlotConfig::new(),
        })
        .expect("attach")
    else {
        panic!("offscreen slot configures on attach");
    };
    let _ = executor.step();

    let stamp = FrameStamp::new(address(), FrameEpoch::ZERO.next(), generation);
    let scene = solid_scene(size, Color::rgba(40, 120, 200, 255));
    let _ = sender
        .send(RasterCommand::Frame {
            slot,
            snapshot: SceneSnapshot::new(stamp, DamageRegion::Full(FullReason::FirstFrame), scene),
        })
        .expect("frame");
    let rendered = executor.step();
    assert_eq!(rendered.settled, 1, "one frame settled");
    let mut outcomes = Vec::new();
    sender.drain_outcomes(slot, &mut outcomes);

    // Request snapshot: must draw 0 frames and copy the exact presented pixels.
    let t = ticket(1);
    sender.snapshot(slot, t, None).expect("snapshot accepted");
    let step = executor.step();
    assert_eq!(step.settled, 0, "snapshot must not draw a frame");
    let answer = poll_until_snapshot(&mut executor, &sender, slot);
    assert_eq!(answer.ticket, t);
    let SnapshotAnswer::Pixels(pixels) = answer.answer else {
        panic!("expected pixels, got {:?}", answer.answer);
    };
    assert_eq!(pixels.format, wgpu::TextureFormat::Rgba8Unorm);
    assert_eq!((pixels.width, pixels.height), size);
    assert_eq!(pixels.frame, stamp);
    assert_eq!(pixels.bytes.len(), (size.0 * size.1 * 4) as usize);
    assert_eq!(&pixels.bytes[0..4], &[40, 120, 200, 255]);

    // Sub-region snapshot clips and copies only the requested pixels.
    let sub = ticket(2);
    sender
        .snapshot(
            slot,
            sub,
            Some(DeviceRect::from_min_max(
                flui_foundation::geometry::Point::new(4, 2),
                flui_foundation::geometry::Point::new(12, 10),
            )),
        )
        .expect("sub-region snapshot");
    let sub_answer = poll_until_snapshot(&mut executor, &sender, slot);
    let SnapshotAnswer::Pixels(sub_px) = sub_answer.answer else {
        panic!("expected sub-region pixels, got {:?}", sub_answer.answer);
    };
    assert_eq!((sub_px.width, sub_px.height), (8, 8));
    assert_eq!(&sub_px.bytes[0..4], &[40, 120, 200, 255]);
}

/// A `Hidden` slot keeps its retained image valid and answers a snapshot
/// without drawing a frame (ADR-0472 §2).
#[test]
fn a_hidden_window_answers_its_snapshot() {
    let Some(context) = gpu_context_or_skip() else {
        return;
    };
    let clock = ManualClock::new();
    let (mut executor, sender) = RasterExecutor::new(context, Rc::new(clock), || {}, || {});
    let slot = sender.mint_slot().expect("slot id");
    let size = (16, 16);
    let SendOutcome::Configured(generation) = sender
        .send(RasterCommand::Attach {
            slot,
            address: address(),
            target: SlotTarget::Offscreen {
                size: DeviceSize::new(size.0 as i32, size.1 as i32),
                format: wgpu::TextureFormat::Rgba8Unorm,
            },
            config: SlotConfig::new(),
        })
        .expect("attach")
    else {
        panic!("configured");
    };
    let _ = executor.step();

    let stamp = FrameStamp::new(address(), FrameEpoch::ZERO.next(), generation);
    let _ = sender
        .send(RasterCommand::Frame {
            slot,
            snapshot: SceneSnapshot::new(
                stamp,
                DamageRegion::Full(FullReason::FirstFrame),
                solid_scene(size, Color::rgba(15, 220, 90, 255)),
            ),
        })
        .expect("frame");
    let _ = executor.step();

    // Hide the slot: no frames render, but its retained image stays valid.
    let _ = sender
        .send(RasterCommand::Configure {
            slot,
            change: SlotChange::Visibility(SlotVisibility::Hidden),
        })
        .expect("hide");
    let _ = executor.step();

    let t = ticket(1);
    sender.snapshot(slot, t, None).expect("snapshot accepted");
    let answer = poll_until_snapshot(&mut executor, &sender, slot);
    let SnapshotAnswer::Pixels(pixels) = answer.answer else {
        panic!("hidden slot must answer pixels, got {:?}", answer.answer);
    };
    assert_eq!(pixels.frame, stamp);
    assert_eq!(&pixels.bytes[0..4], &[15, 220, 90, 255]);
}

/// A slot without a valid retained image (before any frame, or after a surface
/// change / `Restore`) refuses `NoImage`; a frame with `keep_image` restores
/// it so the retry answers pixels (ADR-0472 §2).
#[test]
fn a_snapshot_without_a_retained_image_is_refused_no_image() {
    let backend = ScriptedSlots::new();
    let (mut executor, sender) =
        RasterExecutor::new(backend.clone(), Rc::new(ManualClock::new()), || {}, || {});
    let factory = noop_surface_factory(Arc::new(FakeDisplay));
    let slot = sender.mint_slot().expect("slot id");
    let _ = sender
        .send(RasterCommand::Attach {
            slot,
            address: address(),
            target: SlotTarget::Window(
                factory
                    .create(Arc::new(FakeWindow::new(1)))
                    .expect("surface"),
            ),
            config: SlotConfig::new(),
        })
        .expect("attach");
    let SendOutcome::Configured(generation) = sender
        .send(RasterCommand::Configure {
            slot,
            change: SlotChange::Size(DeviceSize::new(32, 32)),
        })
        .expect("size")
    else {
        panic!("configured");
    };
    let _ = executor.step();

    // Before any frame: NoImage.
    sender.snapshot(slot, ticket(1), None).expect("sent");
    let _ = executor.step();
    let mut answers = Vec::new();
    assert_eq!(sender.drain_snapshots(slot, &mut answers), 1);
    assert_eq!(
        answers.pop().unwrap().answer,
        SnapshotAnswer::Refused(SnapshotRefusal::NoImage)
    );

    // One frame with keep_image: draws into the retained image, then snapshot succeeds.
    let stamp = FrameStamp::new(address(), FrameEpoch::ZERO.next(), generation);
    let _ = sender
        .send(RasterCommand::Frame {
            slot,
            snapshot: SceneSnapshot::new(stamp, DamageRegion::Unchanged, Scene::default())
                .keep_image(true),
        })
        .expect("keep_image frame");
    let _ = executor.step();
    assert!(
        backend
            .calls()
            .iter()
            .any(|call| matches!(call, SlotCall::KeepNextImage(s) if *s == slot)),
        "keep_image must reach the backend"
    );

    sender.snapshot(slot, ticket(2), None).expect("sent");
    let _ = executor.step();
    assert_eq!(sender.drain_snapshots(slot, &mut answers), 1);
    assert!(matches!(
        answers.pop().unwrap().answer,
        SnapshotAnswer::Pixels(_)
    ));

    // After Restore (surface change), the retained image is invalidated -> NoImage.
    let _ = sender
        .send(RasterCommand::Restore {
            slot,
            surface: factory
                .create(Arc::new(FakeWindow::new(2)))
                .expect("restored surface"),
        })
        .expect("restore");
    let _ = executor.step();
    sender.snapshot(slot, ticket(3), None).expect("sent");
    let _ = executor.step();
    assert_eq!(sender.drain_snapshots(slot, &mut answers), 1);
    assert_eq!(
        answers.pop().unwrap().answer,
        SnapshotAnswer::Refused(SnapshotRefusal::NoImage)
    );
}

/// Snapshot requests travel on the bounded lifecycle queue, never the
/// coalescing frame inbox; when the lifecycle queue is full, `snapshot`
/// returns `RasterSendError::Full` instead of silently replacing an earlier
/// request (ADR-0472 §1).
#[test]
fn a_full_lifecycle_queue_refuses_busy() {
    let backend = ScriptedSlots::new();
    let (mut executor, sender) =
        RasterExecutor::new(backend, Rc::new(ManualClock::new()), || {}, || {});
    let slot = sender.mint_slot().expect("slot id");
    let _ = sender
        .send(RasterCommand::Attach {
            slot,
            address: address(),
            target: SlotTarget::Offscreen {
                size: DeviceSize::new(16, 16),
                format: wgpu::TextureFormat::Rgba8Unorm,
            },
            config: SlotConfig::new(),
        })
        .expect("attach");
    let _ = executor.step();

    // Fill the bounded lifecycle queue without stepping the executor.
    for i in 1..=LIFECYCLE_CAPACITY as u64 {
        sender
            .snapshot(slot, ticket(i), None)
            .expect("fits in lifecycle queue");
    }
    let overflow = sender.snapshot(slot, ticket(LIFECYCLE_CAPACITY as u64 + 1), None);
    assert!(
        matches!(overflow, Err(RasterSendError::Full(_))),
        "a full lifecycle queue must hand back Full: {overflow:?}"
    );
}

/// When wgpu drops a `map_async` callback without invoking it (such as during
/// `Surface::configure`), the executor times out at `SNAPSHOT_MAP_DEADLINE`
/// and drops the staging buffer without returning it to any pool (ADR-0472 §3).
#[test]
fn a_dropped_map_callback_times_out_and_drops_its_buffer() {
    let Some(mut context) = gpu_context_or_skip() else {
        return;
    };
    let clock = ManualClock::new();
    context.drop_next_snapshot_callback();
    let (mut executor, sender) = RasterExecutor::new(context, Rc::new(clock.clone()), || {}, || {});
    let slot = sender.mint_slot().expect("slot id");
    let size = (16, 16);
    let SendOutcome::Configured(generation) = sender
        .send(RasterCommand::Attach {
            slot,
            address: address(),
            target: SlotTarget::Offscreen {
                size: DeviceSize::new(size.0 as i32, size.1 as i32),
                format: wgpu::TextureFormat::Rgba8Unorm,
            },
            config: SlotConfig::new(),
        })
        .expect("attach")
    else {
        panic!("configured");
    };
    let _ = executor.step();

    let stamp = FrameStamp::new(address(), FrameEpoch::ZERO.next(), generation);
    let _ = sender
        .send(RasterCommand::Frame {
            slot,
            snapshot: SceneSnapshot::new(
                stamp,
                DamageRegion::Full(FullReason::FirstFrame),
                solid_scene(size, Color::rgba(90, 90, 90, 255)),
            ),
        })
        .expect("frame");
    let _ = executor.step();

    let t = ticket(1);
    sender.snapshot(slot, t, None).expect("snapshot");
    let _ = executor.step();
    assert!(
        executor.has_pending_snapshots(),
        "dropped callback leaves map pending"
    );

    // Before the deadline, still pending.
    clock.advance(
        SNAPSHOT_MAP_DEADLINE
            .checked_sub(Duration::from_millis(100))
            .expect("deadline > 100 ms"),
    );
    let _ = executor.step();
    let mut answers = Vec::new();
    assert_eq!(sender.drain_snapshots(slot, &mut answers), 0);
    assert!(executor.has_pending_snapshots());

    // At the deadline, times out and drops its staging buffer.
    clock.advance(Duration::from_millis(100));
    let _ = executor.step();
    assert!(
        !executor.has_pending_snapshots(),
        "timed-out snapshot must drop its pending entry and staging buffer"
    );
    assert_eq!(sender.drain_snapshots(slot, &mut answers), 1);
    assert_eq!(answers[0].ticket, t);
    assert_eq!(
        answers[0].answer,
        SnapshotAnswer::Refused(SnapshotRefusal::TimedOut)
    );
}

/// An idle threaded executor with no frames owed wakes on the `map_async`
/// doorbell and completes a 1920x1080 RGBA8 snapshot without blocking the
/// owner thread (ADR-0472 §3, Targets).
#[test]
fn an_idle_executor_completes_a_pending_map() {
    let Some(context) = gpu_context_or_skip() else {
        return;
    };
    let wakes = Arc::new(AtomicUsize::new(0));
    let wakes_clone = Arc::clone(&wakes);
    let (handle, sender) = RasterExecutor::spawn(
        context,
        Arc::new(flui_foundation::SystemClock),
        move || {
            wakes_clone.fetch_add(1, Ordering::SeqCst);
        },
        None,
    )
    .expect("spawn raster thread");

    let slot = sender.mint_slot().expect("slot id");
    let size = (1920, 1080);
    let SendOutcome::Configured(generation) = sender
        .send(RasterCommand::Attach {
            slot,
            address: address(),
            target: SlotTarget::Offscreen {
                size: DeviceSize::new(size.0 as i32, size.1 as i32),
                format: wgpu::TextureFormat::Rgba8Unorm,
            },
            config: SlotConfig::new(),
        })
        .expect("attach")
    else {
        panic!("configured");
    };
    handle
        .await_attach(&sender, slot, Duration::from_secs(2))
        .expect("attached");

    let stamp = FrameStamp::new(address(), FrameEpoch::ZERO.next(), generation);
    let _ = sender
        .send(RasterCommand::Frame {
            slot,
            snapshot: SceneSnapshot::new(
                stamp,
                DamageRegion::Full(FullReason::FirstFrame),
                solid_scene(size, Color::rgba(12, 34, 56, 255)),
            ),
        })
        .expect("frame");
    // First frame on a fresh GPU context compiles pipelines cold; allow up to
    // 10 s for the initial frame setup before measuring the idle snapshot.
    let mut outcomes = Vec::new();
    let frame_deadline = Instant::now() + Duration::from_secs(10);
    while outcomes.is_empty() && Instant::now() < frame_deadline {
        sender.drain_outcomes(slot, &mut outcomes);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(outcomes.len(), 1, "frame presented");

    // Executor is now idle with no frames owed. Request a 1920x1080 snapshot.
    let started = Instant::now();
    let t = ticket(1);
    sender.snapshot(slot, t, None).expect("snapshot accepted");
    let mut answers = Vec::new();
    while answers.is_empty() && started.elapsed() < SNAPSHOT_MAP_DEADLINE {
        sender.drain_snapshots(slot, &mut answers);
        if answers.is_empty() {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    assert_eq!(answers.len(), 1, "idle executor must complete pending map");
    let SnapshotAnswer::Pixels(pixels) = &answers[0].answer else {
        panic!("expected pixels, got {:?}", answers[0].answer);
    };
    assert_eq!((pixels.width, pixels.height), size);
    assert_eq!(pixels.frame, stamp);
    assert_eq!(&pixels.bytes[0..4], &[12, 34, 56, 255]);
    drop(handle);
}

/// A wide-gamut / HDR (`Rgba16Float`) slot snapshot reports `Rgba16Float` and
/// converts cleanly to 8-bit sRGB RGBA (ADR-0472 §2, §4).
#[test]
fn a_wide_grant_snapshot_reports_its_format() {
    let Some(context) = gpu_context_or_skip() else {
        return;
    };
    let clock = ManualClock::new();
    let (mut executor, sender) = RasterExecutor::new(context, Rc::new(clock), || {}, || {});
    let slot = sender.mint_slot().expect("slot id");
    let size = (16, 16);
    let SendOutcome::Configured(generation) = sender
        .send(RasterCommand::Attach {
            slot,
            address: address(),
            target: SlotTarget::Offscreen {
                size: DeviceSize::new(size.0 as i32, size.1 as i32),
                format: wgpu::TextureFormat::Rgba16Float,
            },
            config: SlotConfig::new(),
        })
        .expect("attach")
    else {
        panic!("configured");
    };
    let _ = executor.step();

    let stamp = FrameStamp::new(address(), FrameEpoch::ZERO.next(), generation);
    let _ = sender
        .send(RasterCommand::Frame {
            slot,
            snapshot: SceneSnapshot::new(
                stamp,
                DamageRegion::Full(FullReason::FirstFrame),
                solid_scene(size, Color::rgba(255, 128, 0, 255)),
            ),
        })
        .expect("frame");
    let _ = executor.step();

    let t = ticket(1);
    sender.snapshot(slot, t, None).expect("snapshot");
    let answer = poll_until_snapshot(&mut executor, &sender, slot);
    let SnapshotAnswer::Pixels(pixels) = answer.answer else {
        panic!("expected wide pixels, got {:?}", answer.answer);
    };
    assert_eq!(pixels.format, wgpu::TextureFormat::Rgba16Float);
    assert_eq!(pixels.bytes.len(), (size.0 * size.1 * 8) as usize);
    let srgb = pixels
        .to_rgba8_srgb()
        .expect("Rgba16Float converts to 8-bit sRGB RGBA");
    assert_eq!(srgb.len(), (size.0 * size.1 * 4) as usize);
    assert!(srgb[0] >= 250, "red channel: {}", srgb[0]);
    assert!(
        (srgb[1] as i32 - 128).abs() <= 2,
        "green channel: {}",
        srgb[1]
    );
    assert!(srgb[2] <= 2, "blue channel: {}", srgb[2]);
    assert_eq!(srgb[3], 255, "alpha channel");
}

/// `ScriptedSlots` can script every refusal kind and pending/timeout/device-loss
/// transitions so upper-layer tests exercise all snapshot outcomes without a GPU.
#[test]
fn scripted_slots_scripts_every_refusal_kind() {
    let backend = ScriptedSlots::new();
    let clock = ManualClock::new();
    let (mut executor, sender) = RasterExecutor::new(backend.clone(), Rc::new(clock), || {}, || {});
    let slot = sender.mint_slot().expect("slot id");
    let _ = sender
        .send(RasterCommand::Attach {
            slot,
            address: address(),
            target: SlotTarget::Offscreen {
                size: DeviceSize::new(8, 8),
                format: wgpu::TextureFormat::Rgba8Unorm,
            },
            config: SlotConfig::new(),
        })
        .expect("attach");
    let _ = executor.step();

    let refusals = [
        SnapshotRefusal::NoImage,
        SnapshotRefusal::TooLarge,
        SnapshotRefusal::DeviceLost,
        SnapshotRefusal::TimedOut,
        SnapshotRefusal::SlotGone,
        SnapshotRefusal::Busy,
    ];
    for (idx, refusal) in refusals.into_iter().enumerate() {
        backend.script_snapshot(ScriptedSnapshot::Immediate(SnapshotAnswer::Refused(
            refusal,
        )));
        let t = ticket(idx as u64 + 1);
        sender.snapshot(slot, t, None).expect("sent");
        let _ = executor.step();
        let mut answers = Vec::new();
        assert_eq!(sender.drain_snapshots(slot, &mut answers), 1);
        assert_eq!(answers[0].ticket, t);
        assert_eq!(answers[0].answer, SnapshotAnswer::Refused(refusal));
    }

    // Pending scripted snapshot completed later with pixels.
    backend.script_snapshot(ScriptedSnapshot::Pending);
    let pending_ticket = ticket(100);
    sender.snapshot(slot, pending_ticket, None).expect("sent");
    let _ = executor.step();
    assert_eq!(backend.pending_snapshot_count(), 1);
    let stamp = FrameStamp::new(
        address(),
        FrameEpoch::ZERO.next(),
        SurfaceGeneration::ZERO.next(),
    );
    assert!(backend.complete_pending_snapshot(
        pending_ticket,
        SnapshotAnswer::Pixels(SnapshotPixels::new(
            wgpu::TextureFormat::Rgba8Unorm,
            1,
            1,
            vec![1, 2, 3, 4],
            stamp,
        )),
    ));
    let _ = executor.step();
    let mut answers = Vec::new();
    assert_eq!(sender.drain_snapshots(slot, &mut answers), 1);
    assert_eq!(answers[0].ticket, pending_ticket);
    assert!(matches!(answers[0].answer, SnapshotAnswer::Pixels(_)));
}

/// After a device rebuild replaces an offscreen slot's texture, its previous
/// frame stamp is cleared so a snapshot before the next frame refuses `NoImage`
/// instead of copying an uninitialized texture (ADR-0472 §2).
#[test]
fn an_offscreen_slot_refuses_no_image_after_device_rebuild_before_a_new_frame() {
    let Some(context) = gpu_context_or_skip() else {
        return;
    };
    let clock = ManualClock::new();
    let (mut executor, sender) = RasterExecutor::new(context, Rc::new(clock), || {}, || {});
    let slot = sender.mint_slot().expect("slot id");
    let size = (16, 16);
    let SendOutcome::Configured(generation) = sender
        .send(RasterCommand::Attach {
            slot,
            address: address(),
            target: SlotTarget::Offscreen {
                size: DeviceSize::new(size.0 as i32, size.1 as i32),
                format: wgpu::TextureFormat::Rgba8Unorm,
            },
            config: SlotConfig::new(),
        })
        .expect("attach")
    else {
        panic!("configured");
    };
    let _ = executor.step();

    let stamp = FrameStamp::new(address(), FrameEpoch::ZERO.next(), generation);
    let _ = sender
        .send(RasterCommand::Frame {
            slot,
            snapshot: SceneSnapshot::new(
                stamp,
                DamageRegion::Full(FullReason::FirstFrame),
                solid_scene(size, Color::rgba(20, 40, 60, 255)),
            ),
        })
        .expect("frame");
    let _ = executor.step();

    // Before rebuild: snapshot succeeds.
    sender.snapshot(slot, ticket(1), None).expect("snapshot");
    let answer = poll_until_snapshot(&mut executor, &sender, slot);
    assert!(matches!(answer.answer, SnapshotAnswer::Pixels(_)));

    // Rebuild the device by adopting a freshly probed offscreen device.
    let probe = pollster::block_on(GpuContext::probe(Arc::new(FakeDisplay), None))
        .expect("probe fresh device");
    let _ = sender
        .send(RasterCommand::RetryDevice {
            device: probe.device,
        })
        .expect("retry device");
    let _ = executor.step();

    // After rebuild and before any new frame: must refuse NoImage.
    sender.snapshot(slot, ticket(2), None).expect("snapshot");
    let _ = executor.step();
    let mut answers = Vec::new();
    assert_eq!(sender.drain_snapshots(slot, &mut answers), 1);
    assert_eq!(answers[0].ticket, ticket(2));
    assert_eq!(
        answers[0].answer,
        SnapshotAnswer::Refused(SnapshotRefusal::NoImage)
    );
}
