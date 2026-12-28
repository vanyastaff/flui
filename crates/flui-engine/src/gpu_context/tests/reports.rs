//! What a frame's report says: its times, its phases and its counters, each slot's its own.

use super::*;

#[cfg(feature = "testing")]
#[test]
fn unread_counters_are_keyed_per_slot_rather_than_shared() {
    use crate::executor::{RasterBackend, SlotMint};

    let Some(mut context) = context_or_skip() else {
        return;
    };
    let scene = one_chunk_scene();
    let mut mint = SlotMint::default();
    let slot_a = mint.mint().expect("slot a");
    let slot_b = mint.mint().expect("slot b");
    context
        .attach_offscreen(slot_a, (32, 32), wgpu::TextureFormat::Rgba8Unorm)
        .expect("slot a attaches");
    context
        .attach_offscreen(slot_b, (32, 32), wgpu::TextureFormat::Rgba8Unorm)
        .expect("slot b attaches");

    context
        .render(
            slot_a,
            drawn_frame(),
            &scene,
            DamageRegion::Full(flui_layer::FullReason::FirstFrame),
            flui_layer::TrackTime::REST,
        )
        .expect("slot a renders");

    assert!(
        context.take_last_counters(slot_b).is_none(),
        "slot b has not rendered and must not steal slot a's unread tally"
    );
    let tally_a = context
        .take_last_counters(slot_a)
        .expect("slot a still holds its unread tally");
    assert_eq!(tally_a.chunks_recorded, 1);
    assert!(context.take_last_counters(slot_a).is_none());
}

/// A slot's frames are timed on the GPU where the device writes
/// timestamps: a later frame of the slot reads an earlier one's
/// timestamps back, and the owner drains a time that names that frame's
/// epoch. A device without timestamp queries times no frame, and that is
/// no error (ADR-0388).
///
/// Red-check: skip `GpuTimestamps::collect` in the offscreen frame arm of
/// `GpuContext::draw_slot` and no time
/// arrives; publish the time under the frame being drawn instead of the
/// entry's epoch and the epochs are off by one.
#[test]
fn a_slot_frame_is_timed_on_the_gpu_under_its_epoch() {
    let Some(context) = context_or_skip() else {
        return;
    };
    let timed = context
        .domain
        .device()
        .features()
        .contains(wgpu::Features::TIMESTAMP_QUERY);
    let (mut executor, sender) = RasterExecutor::new(
        context,
        std::rc::Rc::new(flui_foundation::SystemClock),
        || {},
        || {},
    );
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
                size: DeviceSize::new(32, 16),
                format: wgpu::TextureFormat::Rgba8Unorm,
            },
            config: SlotConfig::new(),
        })
        .expect("the attach is accepted");
    let SendOutcome::Configured(generation) = receipt else {
        panic!("an attach of a positive size configures the slot: {receipt:?}");
    };
    let mut times = Vec::new();
    for epoch in 1..=4 {
        sender
            .send(RasterCommand::Frame {
                slot,
                snapshot: SceneSnapshot::new(
                    FrameStamp::new(address, FrameEpoch::from_raw(epoch), generation),
                    DamageRegion::Full(flui_layer::FullReason::FirstFrame),
                    square_and_glyph(),
                ),
            })
            .expect("the frame is accepted");
        let _ = executor.step();
        let mut settled = Vec::new();
        sender.drain_outcomes(slot, &mut settled);
        assert_eq!(
            settled.iter().map(|s| s.status).collect::<Vec<_>>(),
            [FrameStatus::Presented]
        );
        // The frame finishes on the GPU before the next one reads it.
        executor
            .backend()
            .domain
            .device()
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the frame completes");
        sender.drain_gpu_times(slot, &mut times);
    }
    if timed {
        assert_eq!(
            times
                .iter()
                .map(|time| time.epoch.get())
                .collect::<Vec<_>>(),
            [1, 2, 3],
            "each frame is read back by the next, under its own epoch"
        );
        assert!(
            times
                .iter()
                .all(|time| time.gpu > std::time::Duration::ZERO),
            "a frame that drew takes GPU time: {times:?}"
        );
    } else {
        assert!(
            times.is_empty(),
            "a device without timestamps times nothing"
        );
    }
}

/// Two slots armed at once each read their own frame's passes: a slot whose
/// frame blurs reads its blur passes, and a slot drawn after it whose frame
/// opens no timed pass reads none, from the same painter. A device without
/// timestamps arms nothing and reads nothing.
///
/// Red-check: publish the pass times of both rings into one list shared by the
/// context instead of each ring's own (`GpuTimestamps::publish_stamps`)
/// and the plain slot reads the blurred slot's passes.
#[cfg(feature = "testing")]
#[test]
fn two_armed_slots_each_read_only_their_own_passes() {
    use flui_painting::{
        Canvas,
        paint::{FilterLength, ImageFilter, Paint},
        styling::Color,
    };

    let Some(context) = context_or_skip() else {
        return;
    };
    let timed = context
        .domain
        .device()
        .features()
        .contains(wgpu::Features::TIMESTAMP_QUERY);
    let (mut executor, sender) = RasterExecutor::new(
        context,
        std::rc::Rc::new(flui_foundation::SystemClock),
        || {},
        || {},
    );
    executor.backend_mut().arm_pass_scopes(true);
    let blurred_slot = attach_rgba(&sender);
    let plain_slot = attach_rgba(&sender);
    let blurred = || {
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            flui_foundation::geometry::Rect::from_xywh(4.0, 4.0, 12.0, 8.0),
            &Paint::fill(Color::rgb(255, 0, 0)),
        );
        let mut builder = flui_layer::SceneBuilder::new();
        builder.push_image_filter(ImageFilter::blur(FilterLength::new(2.0)));
        builder.add_picture(canvas.finish());
        builder.pop();
        builder.build()
    };
    for (slot, scene) in [(blurred_slot, blurred()), (plain_slot, square_and_glyph())] {
        let settled = draw_settled(&mut executor, &sender, slot, scene);
        assert_eq!(settled.status, FrameStatus::Presented);
    }
    executor
        .backend()
        .domain
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("both frames complete");
    let (_, blurred_passes) = executor.backend_mut().take_pass_times(blurred_slot.0);
    let (_, plain_passes) = executor.backend_mut().take_pass_times(plain_slot.0);
    assert!(
        plain_passes.is_empty(),
        "the plain slot opened no timed pass: {plain_passes:?}"
    );
    if timed {
        assert!(
            !blurred_passes.is_empty()
                && blurred_passes
                    .iter()
                    .all(|pass| pass.label.starts_with("Blur")),
            "the blurred slot reads its blur passes: {blurred_passes:?}"
        );
    } else {
        assert!(
            blurred_passes.is_empty(),
            "a device without timestamps times nothing"
        );
    }
}

#[cfg(feature = "testing")]
#[test]
fn executor_frames_carry_queue_wait_raster_time_and_their_phases() {
    use std::rc::Rc;

    use flui_foundation::geometry::{DeviceSize, Matrix4, Rect};
    use flui_layer::{DamageRegion, FullReason, SceneBuilder, SceneSnapshot};
    use flui_painting::{
        Canvas,
        scene3d::{
            Camera3d, DirectionalLight3d, Mesh3d, MeshInstance3d, PbrMaterial, Projection3d,
            Scene3d,
        },
        styling::Color,
    };

    use crate::executor::{
        FrameOutcome, FrameStatus, RasterCommand, RasterExecutor, SlotConfig, SlotTarget,
    };

    let Some(context) = context_or_skip() else {
        return;
    };
    let (mut executor, sender) =
        RasterExecutor::new(context, Rc::new(flui_foundation::SystemClock), || {}, || {});
    let slot = sender.mint_slot().expect("mint slot");
    let address = drawn_frame().address;
    sender
        .send(RasterCommand::Attach {
            slot,
            address,
            target: SlotTarget::Offscreen {
                size: DeviceSize::new(64, 64),
                format: wgpu::TextureFormat::Rgba8Unorm,
            },
            config: SlotConfig::default(),
        })
        .expect("attach offscreen slot");
    let _ = executor.step();

    let cam = Camera3d {
        eye: [0.0, 0.0, 2.5],
        target: [0.0, 0.0, 0.0],
        up: [0.0, 1.0, 0.0],
        projection: Projection3d::Orthographic {
            half_height: 1.0,
            z_near: 0.1,
            z_far: 10.0,
        },
    };
    let sun = DirectionalLight3d::new([0.0, -0.5, -1.0], [1.0, 1.0, 1.0], 2.5);
    let scene3d = Scene3d::new(cam)
        .with_lights(vec![sun])
        .with_instance(MeshInstance3d::new(
            Mesh3d::quad(1.5, 1.5),
            PbrMaterial::from_color(Color::RED, 0.4),
            Matrix4::IDENTITY,
        ));
    let make_scene = || {
        let mut canvas = Canvas::new();
        canvas.draw_scene3d(Rect::from_xywh(4.0, 4.0, 56.0, 56.0), scene3d.clone());
        let mut builder = SceneBuilder::new();
        builder.add_picture(canvas.finish());
        builder.build()
    };

    let required = sender
        .slot_status(slot)
        .expect("slot attached")
        .required_generation;
    let stamp1 = flui_foundation::FrameStamp::new(
        address,
        flui_foundation::FrameEpoch::from_raw(1),
        required,
    );
    sender
        .send(RasterCommand::Frame {
            slot,
            snapshot: SceneSnapshot::new(
                stamp1,
                DamageRegion::Full(FullReason::FirstFrame),
                make_scene(),
            ),
        })
        .expect("send frame 1");
    std::thread::sleep(std::time::Duration::from_micros(50));
    let _ = executor.step();

    let mut outcomes: Vec<FrameOutcome> = Vec::new();
    assert_eq!(sender.drain_outcomes(slot, &mut outcomes), 1);
    assert_eq!(outcomes[0].status, FrameStatus::Presented);
    let counters = outcomes[0].counters.expect("GPU context reports counters");
    assert!(counters.gpu.draws > 0);
    assert!(counters.gpu.render_passes > 0);
    assert!(counters.inbox_wait_us > 0, "{counters:?}");
    assert!(counters.raster_cpu_us > 0, "{counters:?}");

    // An offscreen frame records, lowers, replays and submits; it plans,
    // blits and presents nothing, and draws no overlay (ADR-0459 §2).
    let phases = counters.phases;
    for (name, step) in [
        ("record", phases.record),
        ("lower", phases.lower),
        ("replay", phases.replay),
        ("submit", phases.submit),
    ] {
        assert!(step.micros().is_some(), "{name} ran: {phases:?}");
    }
    for (name, step) in [
        ("plan", phases.plan),
        ("blit", phases.blit),
        ("overlay", phases.overlay),
        ("present", phases.present),
    ] {
        assert_eq!(
            step,
            flui_foundation::PhaseTime::NotRun,
            "{name} did not run: {phases:?}"
        );
    }
    assert!(
        phases.total_micros() <= counters.raster_cpu_us,
        "the steps ran inside the render call: {phases:?} against {}",
        counters.raster_cpu_us
    );
}

/// A quad drawn with a fragment program no frame drew before, whose
/// pipeline the frame that first draws it compiles.
#[cfg(not(target_arch = "wasm32"))]
fn fragment_scene() -> Scene {
    use flui_painting::paint::{FragmentProgram, Shader};

    let program = FragmentProgram::try_new(
        "compiled_on_the_frame_path",
        "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(0.0, 1.0, 0.0, 1.0);
        }",
        0,
    )
    .expect("a constant colour is a valid fragment program");
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
        &Paint::fill(Color::WHITE).with_shader(Shader::fragment(program.shader())),
    );
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// The pipelines a frame compiled before it failed or unwound are reported
/// by the next committed report of the context, here another slot's that
/// shares the painter, once: on the panic's path and on the error's. The
/// failed frame settles as a retry and reports nothing.
///
/// Red-check: drop the painter's pipeline count when a frame fails (on the
/// `Err` arm of `GpuContext::draw_slot`, or before `drop_torn_painter` on its
/// unwound path) and the other slot's report counts no build.
#[test]
#[cfg(not(target_arch = "wasm32"))]
fn a_failed_frames_pipeline_builds_reach_the_next_report_of_another_slot() {
    #[derive(Clone, Copy, Debug)]
    enum Fault {
        Panic,
        Error,
    }

    for fault in [Fault::Panic, Fault::Error] {
        let Some(context) = context_or_skip() else {
            return;
        };
        let (mut executor, sender) = RasterExecutor::new(
            context,
            std::rc::Rc::new(flui_foundation::SystemClock),
            || {},
            || {},
        );
        let failing = attach_rgba(&sender);
        let reporting = attach_rgba(&sender);
        for _ in 0..2 {
            let warm = draw_settled(&mut executor, &sender, reporting, square_and_glyph());
            assert_eq!(warm.status, FrameStatus::Presented, "{fault:?}");
        }
        let warm = draw_settled(&mut executor, &sender, reporting, square_and_glyph());
        assert_eq!(
            warm.counters.map(|counters| counters.pipeline_builds),
            Some(0),
            "{fault:?}: a frame of a scene drawn before compiles nothing"
        );

        match fault {
            Fault::Panic => executor.backend_mut().panic_in_next_frame(),
            Fault::Error => executor.backend_mut().fail_next_frame(),
        }
        let failed = draw_settled(&mut executor, &sender, failing, fragment_scene());
        assert_eq!(failed.status, FrameStatus::Retry, "{fault:?}");
        assert!(
            failed.counters.is_none(),
            "{fault:?}: a failed frame reports no counters"
        );
        if let Some(crate::executor::SlotFailure::Panicked(payload)) =
            sender.take_failure(failing.0)
        {
            drop(payload);
        }

        let next = draw_settled(&mut executor, &sender, reporting, square_and_glyph());
        assert_eq!(next.status, FrameStatus::Presented, "{fault:?}");
        let builds = next
            .counters
            .expect("a presented offscreen frame reports counters")
            .pipeline_builds;
        assert!(
            builds >= 1,
            "{fault:?}: the next report carries the failed frame's build"
        );
        let again = draw_settled(&mut executor, &sender, reporting, square_and_glyph());
        assert_eq!(
            again.counters.map(|counters| counters.pipeline_builds),
            Some(0),
            "{fault:?}: a build is reported once"
        );
    }
}

/// The recordings a painter's cache evicted are reported when a frame that
/// unwinds tears that painter down with its cache: a failed frame of a slot
/// that drew another owner evicted the recordings of the first, and the
/// next report, after another slot's frame panicked, carries them.
///
/// Red-check: drop the `gather` in `GpuContext::drop_torn_painter` and the
/// eviction goes with the torn cache.
#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
#[test]
fn a_torn_painters_evictions_reach_the_next_report() {
    let Some(context) = context_or_skip() else {
        return;
    };
    let (mut executor, sender) = RasterExecutor::new(
        context,
        std::rc::Rc::new(flui_foundation::SystemClock),
        || {},
        || {},
    );
    let reporting = attach_rgba(&sender);
    let panicking = attach_rgba(&sender);
    let kept = one_chunk_scene();
    for _ in 0..2 {
        let drawn = draw_settled(
            &mut executor,
            &sender,
            reporting,
            flui_layer::Scene::from_version(kept.version().clone()),
        );
        assert_eq!(drawn.status, FrameStatus::Presented);
    }
    assert_eq!(
        executor.backend_mut().kept_recordings(),
        Some(1),
        "the chunk's recording is kept"
    );

    // A frame of another owner drops the first owner's recording, then fails.
    executor.backend_mut().fail_next_frame();
    let failed = draw_settled(&mut executor, &sender, reporting, square_and_glyph());
    assert_eq!(failed.status, FrameStatus::Retry);
    assert_eq!(executor.backend_mut().kept_recordings(), Some(0));

    // Another slot's frame unwinds, and the painter is torn down.
    executor.backend_mut().panic_in_next_frame();
    let unwound = draw_settled(&mut executor, &sender, panicking, square_and_glyph());
    assert_eq!(unwound.status, FrameStatus::Retry);
    if let Some(crate::executor::SlotFailure::Panicked(payload)) = sender.take_failure(panicking.0)
    {
        drop(payload);
    }

    let next = draw_settled(&mut executor, &sender, reporting, square_and_glyph());
    assert_eq!(next.status, FrameStatus::Presented);
    assert_eq!(
        next.counters
            .map(|counters| counters.recording_cache_evictions),
        Some(1),
        "the eviction the torn cache counted is reported"
    );
}

/// A device rebuild starts the painter's work from nothing: the new
/// device's first report counts what its own frame did and none of the lost
/// device's work, though a frame of the lost device compiled a pipeline no
/// report carried.
///
/// Red-check: keep `GpuContext::painter_reports` across `install` and the
/// first report on the new device carries the lost device's build.
#[test]
#[cfg(not(target_arch = "wasm32"))]
fn a_rebuilt_devices_first_report_counts_none_of_the_lost_devices_work() {
    let Some(context) = context_or_skip() else {
        return;
    };
    let (mut executor, sender) = RasterExecutor::new(
        context,
        std::rc::Rc::new(flui_foundation::SystemClock),
        || {},
        || {},
    );
    let reporting = attach_rgba(&sender);
    let panicking = attach_rgba(&sender);
    let first = draw_settled(&mut executor, &sender, reporting, square_and_glyph());
    assert_eq!(first.status, FrameStatus::Presented);
    let first_builds = first
        .counters
        .expect("a presented offscreen frame reports counters")
        .pipeline_builds;

    // A frame that compiles and unwinds: its build is gathered when its
    // painter is torn down, and no report carries it.
    executor.backend_mut().panic_in_next_frame();
    let unwound = draw_settled(&mut executor, &sender, panicking, fragment_scene());
    assert_eq!(unwound.status, FrameStatus::Retry);
    if let Some(crate::executor::SlotFailure::Panicked(payload)) = sender.take_failure(panicking.0)
    {
        drop(payload);
    }

    executor.backend().lose_device();
    let _ = executor.step();
    executor.backend_mut().await_device_request();
    let _ = executor.step();
    let generation = sender
        .slot_status(reporting.0)
        .expect("the owner holds the slot")
        .required_generation;
    let rebuilt = draw_settled(
        &mut executor,
        &sender,
        (reporting.0, reporting.1, generation),
        square_and_glyph(),
    );
    assert_eq!(rebuilt.status, FrameStatus::Presented);
    assert_eq!(
        rebuilt.counters.map(|counters| counters.pipeline_builds),
        Some(first_builds),
        "the new device's first frame reports what the first frame of a device compiles"
    );
}

/// The pipelines a set of another format compiled reach the next report,
/// whichever format it draws: a frame of the second format compiles a
/// program and fails, and the next frame of the first format, drawing with
/// the first format's set, reports the build.
///
/// Red-check: make `PipelineLibrary::take_pipeline_builds` take only the
/// current set's count and the first format's report counts no build.
#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
#[test]
fn a_report_carries_the_builds_of_every_formats_pipeline_set() {
    use crate::executor::{RasterBackend, SlotMint};

    let (mut context, _factory) = noop_context();
    let mut mint = SlotMint::default();
    let rgba = mint.mint().expect("a slot id");
    let bgra = mint.mint().expect("a slot id");
    let full = || DamageRegion::Full(flui_layer::FullReason::FirstFrame);
    context
        .attach_offscreen(rgba, (32, 16), wgpu::TextureFormat::Rgba8Unorm)
        .expect("the first slot attaches");
    context
        .attach_offscreen(bgra, (32, 16), wgpu::TextureFormat::Bgra8Unorm)
        .expect("the second slot attaches");
    for slot in [rgba, rgba, bgra, rgba] {
        context
            .render(
                slot,
                drawn_frame(),
                &square_and_glyph(),
                full(),
                flui_layer::TrackTime::REST,
            )
            .expect("the slot draws");
    }
    assert_eq!(
        context.slot_counters(rgba).pipeline_builds,
        0,
        "a frame of a scene drawn before compiles nothing"
    );

    context.fail_next_frame();
    assert!(
        context
            .render(
                bgra,
                drawn_frame(),
                &fragment_scene(),
                full(),
                flui_layer::TrackTime::REST
            )
            .is_err(),
        "the second format's frame fails after it compiled"
    );
    context
        .render(
            rgba,
            drawn_frame(),
            &square_and_glyph(),
            full(),
            flui_layer::TrackTime::REST,
        )
        .expect("the first slot draws");
    assert!(
        context.slot_counters(rgba).pipeline_builds >= 1,
        "the first format's report carries the second format's build"
    );
}
