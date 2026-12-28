use flui_foundation::TextDirection;
use flui_foundation::{
    FrameEpoch, FrameStamp, PresentationAddress, PresentationId, SurfaceGeneration, UiRuntimeId,
    geometry::{DeviceSize, Offset, Rect},
};
use flui_layer::{DamageRegion, Scene, SceneBuilder, SceneSnapshot};
use flui_painting::{
    Canvas, TextPainter,
    paint::Paint,
    styling::Color,
    typography::{TextSpan, TextStyle},
};

use super::{GpuContext, INSTANCES_CREATED};
use crate::error::Error;
#[cfg(feature = "testing")]
use crate::executor::RasterBackend;
use crate::executor::{
    FrameStatus, RasterCommand, RasterExecutor, SendOutcome, SlotConfig, SlotId, SlotTarget,
};

/// A window an interrupted attempt released answers `Ok` to the next
/// attempt: its refusal survives to the rebuild that finishes, while a
/// slot the next attempt serves, or one detached meanwhile, drops its own.
#[test]
fn a_refusal_outlives_the_attempt_that_found_it() {
    let [released, retried, detached] = [0, 1, 2]
        .map(|index| SlotId::new_gen(index, flui_foundation::generation::Generation::FIRST));
    let mut refusals = super::RebuildRefusals::default();
    // The first attempt unwinds after these.
    refusals.refuse(released, Error::IncompatibleSurface);
    refusals.refuse(retried, Error::DeviceLost);
    refusals.refuse(detached, Error::IncompatibleSurface);
    // The next finishes: the released window is still without a surface.
    refusals.served(released, false);
    refusals.served(retried, true);
    let refused = refusals.take(|slot| slot != detached);
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0].0, released);
    assert!(matches!(refused[0].1, Error::IncompatibleSurface));
    assert!(refusals.take(|_| true).is_empty(), "taken once");
}

/// A scene that draws `texture` over `side`×`side` logical pixels at the
/// origin, the way `RenderTexture` paints one.
pub(super) fn texture_scene(texture: flui_painting::paint::TextureId, side: f64) -> Scene {
    let mut canvas = Canvas::new();
    canvas.draw_texture(
        texture,
        Rect::from_xywh(0.0, 0.0, side, side),
        None,
        flui_painting::paint::FilterQuality::Low,
        1.0,
    );
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// A red square beside a black glyph, so a frame samples both the shape
/// pipelines and the glyph atlas.
pub(super) fn square_and_glyph() -> Scene {
    let mut painter = TextPainter::new()
        .with_text(
            TextSpan::new("I").with_style(
                TextStyle::new()
                    .with_font_size(14.0)
                    .with_color(Color::rgb(0, 0, 0)),
            ),
        )
        .with_text_direction(TextDirection::Ltr);
    painter
        .layout(
            &mut flui_painting::TextContext::new(&flui_painting::FontCollection::new()),
            0.0,
            64.0,
        )
        .expect("the fixture's layout inputs are valid");
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 8.0, 8.0),
        &Paint::fill(Color::rgb(255, 0, 0)).with_anti_alias(false),
    );
    painter.paint(&mut canvas, Offset::new(10.0, 0.0));
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

pub(super) fn context_or_skip() -> Option<GpuContext> {
    match pollster::block_on(GpuContext::offscreen(wgpu::Features::DUAL_SOURCE_BLENDING)) {
        Ok(context) => Some(context),
        Err(error) => {
            crate::tests::support::resolve_unavailable_gpu(
                &error.to_string(),
                crate::tests::support::is_gpu_required(),
            );
            None
        }
    }
}

/// The stamp of a frame a test draws straight into a window slot.
#[cfg(feature = "testing")]
pub(super) fn drawn_frame() -> FrameStamp {
    FrameStamp::new(
        PresentationAddress {
            ui_runtime_id: UiRuntimeId::new(1),
            presentation_id: PresentationId::new(1),
        },
        FrameEpoch::ZERO.next(),
        SurfaceGeneration::ZERO.next(),
    )
}

/// A 32×32 version of one chunk, a red square.
#[cfg(feature = "testing")]
pub(super) fn one_chunk_scene() -> Scene {
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(4.0, 4.0, 8.0, 8.0),
        &Paint::fill(Color::RED),
    );
    chunk_scene(canvas)
}

/// A 32×32 version of one chunk, what `canvas` drew.
#[cfg(feature = "testing")]
fn chunk_scene(canvas: Canvas) -> Scene {
    use std::sync::Arc;

    use flui_foundation::RenderId;
    use flui_layer::{BoundaryContent, Chunk, SceneOp, SceneOwner};

    let mut owner = SceneOwner::new();
    {
        let mut writer = owner.writer();
        let mut content = BoundaryContent::builder();
        content.chunk(Arc::new(Chunk::new(
            RenderId::new(2),
            0,
            writer.next_content_version().expect("a content version"),
            canvas.finish(),
        )));
        writer.push(SceneOp::Publish {
            node: writer.current().root(),
            content: Arc::new(content.finish()),
        });
    }
    owner
        .apply(flui_layer::SurfaceKey {
            size: (32, 32),
            generation: SurfaceGeneration::ZERO,
        })
        .expect("the scene applies");
    Scene::from_version(owner.current().clone())
}

/// An offscreen slot reads the recording cache as a window does: a
/// frame of damage `Full(DamageOff)` records every chunk, and the next
/// one replays them again.
#[cfg(feature = "testing")]
#[test]
fn an_offscreen_frame_with_damage_off_records_every_chunk() {
    use flui_layer::FullReason;

    use crate::executor::{RasterBackend, SlotMint};

    let Some(mut context) = context_or_skip() else {
        return;
    };
    let slot = SlotMint::default().mint().expect("a slot id");
    context
        .attach_offscreen(slot, (32, 32), wgpu::TextureFormat::Rgba8Unorm)
        .expect("the slot attaches");
    let scene = one_chunk_scene();
    let mut draw = |reason: FullReason| {
        context
            .render(
                slot,
                drawn_frame(),
                &scene,
                DamageRegion::Full(reason),
                flui_layer::TrackTime::REST,
            )
            .expect("the slot draws");
        let counters = context.slot_counters(slot);
        (counters.chunks_recorded, counters.recording_cache_hits)
    };
    for _ in 0..crate::record::cache::admission::DRAWS_TO_ADMIT {
        assert_eq!(
            draw(FullReason::FirstFrame),
            (1, 0),
            "the frames that admit the chunk record it"
        );
    }
    assert_eq!(draw(FullReason::FirstFrame), (0, 1), "the next replays");
    assert_eq!(draw(FullReason::DamageOff), (1, 0), "damage off records");
    assert_eq!(draw(FullReason::FirstFrame), (0, 1), "and the next replays");
    let gpu = context.slot_counters(slot).gpu;
    assert_eq!(
        (gpu.render_passes, gpu.texture_copies),
        (1, 0),
        "a slot's frame folds its clear into its content pass, and copies nothing: {gpu:?}"
    );
    assert!(gpu.draws > 0 && gpu.pipeline_binds > 0, "{gpu:?}");
}

/// No kept recording reads the target format, so a slot of another
/// format replays what one of the first format recorded, and draws what
/// a fresh context draws.
#[cfg(feature = "testing")]
#[test]
fn a_slot_of_another_format_replays_the_recordings_of_the_first() {
    use crate::executor::{RasterBackend, SlotMint};

    let Some(mut context) = context_or_skip() else {
        return;
    };
    let Some(mut fresh) = context_or_skip() else {
        return;
    };
    let scene = one_chunk_scene();
    let mut mint = SlotMint::default();
    let rgba = mint.mint().expect("a slot id");
    let bgra = mint.mint().expect("a slot id");
    let full = || DamageRegion::Full(flui_layer::FullReason::FirstFrame);
    let attach = |context: &mut GpuContext, slot, format| {
        context
            .attach_offscreen(slot, (32, 32), format)
            .expect("the slot attaches");
    };
    attach(&mut context, rgba, wgpu::TextureFormat::Rgba8Unorm);
    attach(&mut context, bgra, wgpu::TextureFormat::Bgra8Unorm);
    attach(&mut fresh, bgra, wgpu::TextureFormat::Bgra8Unorm);
    // On the frames that admit its chunk.
    for _ in 0..crate::record::cache::admission::DRAWS_TO_ADMIT {
        context
            .render(
                rgba,
                drawn_frame(),
                &scene,
                full(),
                flui_layer::TrackTime::REST,
            )
            .expect("the first slot draws");
    }
    context
        .render(
            bgra,
            drawn_frame(),
            &scene,
            full(),
            flui_layer::TrackTime::REST,
        )
        .expect("the second slot draws");
    let counters = context.slot_counters(bgra);
    assert_eq!(
        (counters.chunks_recorded, counters.recording_cache_hits),
        (0, 1),
        "the second format replays the first one's recording"
    );
    fresh
        .render(
            bgra,
            drawn_frame(),
            &scene,
            full(),
            flui_layer::TrackTime::REST,
        )
        .expect("the fresh slot draws");
    assert_eq!(
        context.read_slot(bgra).expect("readback"),
        fresh.read_slot(bgra).expect("readback"),
        "the replay draws what a fresh context draws"
    );
}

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

/// A frame of `scene` for the slot at `address`, stamped with `generation`.
fn frame(
    slot: SlotId,
    address: PresentationAddress,
    generation: SurfaceGeneration,
    scene: Scene,
) -> RasterCommand {
    RasterCommand::Frame {
        slot,
        snapshot: SceneSnapshot::new(
            FrameStamp::new(address, FrameEpoch::ZERO, generation),
            DamageRegion::Full(flui_layer::FullReason::FirstFrame),
            scene,
        ),
    }
}

/// Gate G5: slots of two formats and two sizes, driven through the raster
/// executor, share one instance, one device, one glyph atlas and one
/// pipeline set per format, and drawing every slot again builds nothing.
/// Before the context, each headless capture and each window built all of
/// them for itself.
///
/// Red-check: build a painter per slot instead of sharing the context's
/// (or rebuild it when the format changes) and the counts grow.
#[test]
fn every_slot_shares_one_device_one_glyph_atlas_and_one_pipeline_per_format() {
    let instances = || INSTANCES_CREATED.with(std::cell::Cell::get);
    let before = instances();
    let Some(context) = context_or_skip() else {
        return;
    };
    let (mut executor, sender) = RasterExecutor::new(
        context,
        std::rc::Rc::new(flui_foundation::SystemClock),
        || {},
        || {},
    );
    let targets = [
        ((32, 16), wgpu::TextureFormat::Rgba8Unorm),
        ((48, 16), wgpu::TextureFormat::Rgba8Unorm),
        ((32, 16), wgpu::TextureFormat::Bgra8Unorm),
    ];
    let slots = targets.map(|((width, height), format)| {
        let slot = sender.mint_slot().expect("a slot id is left");
        let address = PresentationAddress {
            ui_runtime_id: UiRuntimeId::new(1),
            presentation_id: PresentationId::new(slot.index() as usize + 1),
        };
        let receipt = sender
            .send(RasterCommand::Attach {
                slot,
                address,
                target: SlotTarget::Offscreen {
                    size: DeviceSize::new(width, height),
                    format,
                },
                config: SlotConfig::new(),
            })
            .expect("the attach is accepted");
        let SendOutcome::Configured(generation) = receipt else {
            panic!("an attach of a positive size configures the slot: {receipt:?}");
        };
        (slot, address, generation)
    });
    let draw_all = |executor: &mut RasterExecutor<GpuContext>| {
        for (slot, address, generation) in slots {
            sender
                .send(frame(slot, address, generation, square_and_glyph()))
                .expect("the frame is accepted");
        }
        let _ = executor.step();
        let mut settled = Vec::new();
        for (slot, ..) in slots {
            sender.drain_outcomes(slot, &mut settled);
        }
        assert!(
            settled
                .iter()
                .all(|settlement| settlement.status == FrameStatus::Presented),
            "every slot presents: {settled:?}"
        );
        assert_eq!(settled.len(), slots.len());
    };
    draw_all(&mut executor);
    let first = executor.backend().builds();
    assert_eq!(instances() - before, 1, "one instance serves every slot");
    assert_eq!(first.devices, 1, "one device serves every slot");
    assert_eq!(first.glyph_atlases, 1, "one glyph atlas serves every slot");

    draw_all(&mut executor);
    draw_all(&mut executor);
    assert_eq!(
        executor.backend().builds(),
        first,
        "drawing every slot again builds no device, atlas or pipeline"
    );

    // The shared painter draws the same pixels into either format, and
    // a slot's size is its own.
    let [(rgba, ..), (wider, ..), (bgra, ..)] = slots;
    let context = executor.backend();
    let rgba_pixels = context.read_slot(rgba).expect("the RGBA slot reads back");
    let bgra_pixels = context.read_slot(bgra).expect("the BGRA slot reads back");
    let swizzled: Vec<u8> = bgra_pixels
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|[b, g, r, a]| [*r, *g, *b, *a])
        .collect();
    assert_eq!(swizzled, rgba_pixels, "both formats draw the same frame");
    assert_eq!(&rgba_pixels[..4], &[255, 0, 0, 255], "the square is red");
    assert!(
        rgba_pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|[r, g, b, _]| r == g && g == b && *r < 128),
        "the glyph inks"
    );
    assert_eq!(
        context
            .read_slot(wider)
            .expect("the wider slot reads back")
            .len(),
        48 * 16 * 4
    );
    assert!(matches!(
        context.read_slot(sender.mint_slot().expect("a slot id is left")),
        Err(Error::InvalidRenderTarget { .. })
    ));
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

/// A frame that panics costs the caches every slot shares, not the
/// pipelines: two slots whose frames both panic in one turn, after their
/// recording and before their submission, each settle `Retry` and each
/// keep their own payload, and the next turn draws every slot over a
/// fresh glyph atlas with no pipeline built again (ADR-0305 §7).
///
/// The clear an offscreen frame starts with is recorded in that frame's
/// encoder, so a frame that panics before its submission leaves the
/// slot's committed image in place; its `Retry` makes the owner draw it
/// again.
///
/// Red-check: drop the pipelines with the painter in
/// `GpuContext::drop_torn_painter` (`PipelineTable::forget`) and the next
/// painter builds them again; submit the clear on its own before the frame records and
/// the panicking frame leaves its target cleared.
#[test]
fn a_panic_in_one_slot_rebuilds_the_shared_caches_and_keeps_the_pipelines() {
    use crate::executor::SlotFailure;

    let Some(context) = context_or_skip() else {
        return;
    };
    let (mut executor, sender) = RasterExecutor::new(
        context,
        std::rc::Rc::new(flui_foundation::SystemClock),
        || {},
        || {},
    );
    let slots = [(); 2].map(|()| {
        let slot = sender.mint_slot().expect("a slot id is left");
        let address = PresentationAddress {
            ui_runtime_id: UiRuntimeId::new(1),
            presentation_id: PresentationId::new(slot.index() as usize + 1),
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
        (slot, address, generation)
    });
    let draw = |executor: &mut RasterExecutor<GpuContext>, scene: fn() -> Scene| {
        for (slot, address, generation) in slots {
            sender
                .send(frame(slot, address, generation, scene()))
                .expect("the frame is accepted");
        }
        let _ = executor.step();
        slots.map(|(slot, ..)| {
            let mut settled = Vec::new();
            sender.drain_outcomes(slot, &mut settled);
            assert_eq!(settled.len(), 1, "each frame settles once");
            settled[0].status
        })
    };
    let [(first_slot, ..), (second_slot, ..)] = slots;

    assert_eq!(
        draw(&mut executor, square_and_glyph),
        [FrameStatus::Presented; 2]
    );
    let built = executor.backend().builds();
    let committed = executor
        .backend()
        .read_slot(second_slot)
        .expect("the slot reads back");

    executor.backend_mut().panic_in_next_frames(2);
    assert_eq!(
        draw(&mut executor, square_and_glyph),
        [FrameStatus::Retry; 2],
        "both panicking frames settle Retry"
    );
    for slot in [first_slot, second_slot] {
        assert!(
            matches!(sender.take_failure(slot), Some(SlotFailure::Panicked(_))),
            "each slot's record holds its own panic"
        );
    }
    assert_eq!(
        executor
            .backend()
            .read_slot(second_slot)
            .expect("the slot reads back"),
        committed,
        "the panicking frame left the slot's committed image"
    );

    assert_eq!(
        draw(&mut executor, square_and_glyph),
        [FrameStatus::Presented; 2],
        "the turn after the panics draws every slot"
    );
    let after = executor.backend().builds();
    assert_eq!(
        after.pipelines, built.pipelines,
        "no pipeline is built again"
    );
    assert!(
        after.glyph_atlases > built.glyph_atlases,
        "the shared caches are rebuilt"
    );
    for slot in [first_slot, second_slot] {
        assert_eq!(
            executor
                .backend()
                .read_slot(slot)
                .expect("the slot reads back"),
            committed,
            "the rebuilt caches draw the same frame"
        );
    }
}

/// A slot whose frame was withheld, and whose sibling's frame then panicked and dropped the
/// painter both slots share, is retried in full over the new painter: the executor counts
/// the reset, which the host reads before the retry's frame and answers with a full repaint
/// instead of republishing the withheld version (ADR-0304 §7, ADR-0305 §7), and the retry
/// draws what a fresh renderer draws.
///
/// Red-check: drop the count of the panicked render from the executor's `draw` and the
/// reset goes unseen.
#[test]
fn a_withheld_slot_is_retried_in_full_after_its_siblings_panic() {
    use crate::executor::{SlotChange, SlotVisibility};

    let Some(context) = context_or_skip() else {
        return;
    };
    let (mut executor, sender) = RasterExecutor::new(
        context,
        std::rc::Rc::new(flui_foundation::SystemClock),
        || {},
        || {},
    );
    let slots = [(); 2].map(|()| {
        let slot = sender.mint_slot().expect("a slot id is left");
        let address = PresentationAddress {
            ui_runtime_id: UiRuntimeId::new(1),
            presentation_id: PresentationId::new(slot.index() as usize + 1),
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
        (slot, address, generation)
    });
    let draw = |executor: &mut RasterExecutor<GpuContext>, (slot, address, generation)| {
        sender
            .send(frame(slot, address, generation, square_and_glyph()))
            .expect("the frame is accepted");
        let _ = executor.step();
        let mut settled = Vec::new();
        sender.drain_outcomes(slot, &mut settled);
        assert_eq!(settled.len(), 1, "the frame settles once");
        settled[0].status
    };
    let show = |executor: &mut RasterExecutor<GpuContext>, slot, visibility| {
        let _receipt = sender
            .send(RasterCommand::Configure {
                slot,
                change: SlotChange::Visibility(visibility),
            })
            .expect("the change is accepted");
        let _ = executor.step();
    };
    let [withheld, sibling] = slots;
    for slot in slots {
        assert_eq!(draw(&mut executor, slot), FrameStatus::Presented);
    }

    show(&mut executor, withheld.0, SlotVisibility::Hidden);
    assert_eq!(draw(&mut executor, withheld), FrameStatus::NotShown);
    let before = sender.device().painter_epoch;
    executor.backend_mut().panic_in_next_frame();
    assert_eq!(draw(&mut executor, sibling), FrameStatus::Retry);
    drop(sender.take_failure(sibling.0));
    assert_ne!(
        sender.device().painter_epoch,
        before,
        "the sibling's panic is counted, so the host repaints the withheld window"
    );

    show(&mut executor, withheld.0, SlotVisibility::Shown);
    assert_eq!(draw(&mut executor, withheld), FrameStatus::Presented);
    let retried = executor
        .backend()
        .read_slot(withheld.0)
        .expect("the slot reads back");

    // The same frame on an executor over a context of its own.
    let (mut fresh, fresh_sender) = RasterExecutor::new(
        context_or_skip().expect("a second context on the same adapter"),
        std::rc::Rc::new(flui_foundation::SystemClock),
        || {},
        || {},
    );
    let slot = fresh_sender.mint_slot().expect("a slot id is left");
    let receipt = fresh_sender
        .send(RasterCommand::Attach {
            slot,
            address: withheld.1,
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
    fresh_sender
        .send(frame(slot, withheld.1, generation, square_and_glyph()))
        .expect("the frame is accepted");
    let _ = fresh.step();
    let oracle = fresh
        .backend()
        .read_slot(slot)
        .expect("the slot reads back");
    assert!(
        oracle
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| *pixel != [0, 0, 0, 0]),
        "the frame draws something to compare"
    );
    assert_eq!(
        retried, oracle,
        "the retry draws what a fresh renderer draws"
    );
}

/// A lost device is rebuilt on the context's own instance: no instance is
/// made, every slot keeps its target at its size, a frame stamped before
/// the rebuild is refused on its generation, and the next frame draws
/// every slot in full on the new device, with its pipelines and glyph
/// atlas built again (ADR-0305 §8). The first rebuild fails, so the
/// second runs only once the backoff on the executor's clock allows it.
///
/// Red-check: keep the old painter across the rebuild and the frames on
/// the new device still settle `DeviceLost` through the old device's
/// painter; skip the restamp in the executor's rebuild and the frames
/// stamped before it render.
#[test]
fn a_device_rebuild_keeps_the_surfaces_and_redraws_every_slot_in_full() {
    use flui_foundation::{ManualClock, MonotonicClock};

    use crate::device::DeviceHealth;

    let instances = || INSTANCES_CREATED.with(std::cell::Cell::get);
    let before = instances();
    let Some(context) = context_or_skip() else {
        return;
    };
    let clock = ManualClock::new();
    let (mut executor, sender) =
        RasterExecutor::new(context, std::rc::Rc::new(clock.clone()), || {}, || {});
    let slots = [(32, 16), (48, 16)].map(|(width, height)| {
        let slot = sender.mint_slot().expect("a slot id is left");
        let address = PresentationAddress {
            ui_runtime_id: UiRuntimeId::new(1),
            presentation_id: PresentationId::new(slot.index() as usize + 1),
        };
        let _receipt = sender
            .send(RasterCommand::Attach {
                slot,
                address,
                target: SlotTarget::Offscreen {
                    size: DeviceSize::new(width, height),
                    format: wgpu::TextureFormat::Rgba8Unorm,
                },
                config: SlotConfig::new(),
            })
            .expect("the attach is accepted");
        (slot, address)
    });
    let required = |slot: SlotId| {
        sender
            .slot_status(slot)
            .expect("the owner holds the slot")
            .required_generation
    };
    let draw = |executor: &mut RasterExecutor<GpuContext>, stamped: [SurfaceGeneration; 2]| {
        for ((slot, address), generation) in slots.into_iter().zip(stamped) {
            sender
                .send(frame(slot, address, generation, square_and_glyph()))
                .expect("the frame is accepted");
        }
        let _ = executor.step();
        slots.map(|(slot, _)| {
            let mut settled = Vec::new();
            sender.drain_outcomes(slot, &mut settled);
            assert_eq!(settled.len(), 1, "each frame settles once");
            settled[0].status
        })
    };
    let current = || slots.map(|(slot, _)| required(slot));

    assert_eq!(draw(&mut executor, current()), [FrameStatus::Presented; 2]);
    let built = executor.backend().builds();
    let committed = slots.map(|(slot, _)| {
        executor
            .backend()
            .read_slot(slot)
            .expect("the slot reads back")
    });

    executor.backend().lose_device();
    executor.backend_mut().fail_next_rebuilds(1);
    let stale = current();
    assert_eq!(draw(&mut executor, stale), [FrameStatus::DeviceLost; 2]);
    assert_eq!(
        sender.device().health,
        DeviceHealth::Rebuilding { attempts: 1 }
    );
    assert!(matches!(
        sender.take_device_failure(),
        Some(Error::NoSupportedGpu { .. })
    ));
    let retry_at = sender.device().retry_at.expect("the next rebuild is paced");
    clock.advance(retry_at.duration_since(MonotonicClock::now(&clock)));

    // The turn that starts the rebuild's request does not wait for it:
    // the turn after its answer installs the device.
    let _ = executor.step();
    executor.backend_mut().await_device_request();
    assert_eq!(
        draw(&mut executor, stale),
        [FrameStatus::SurfaceStale; 2],
        "the frames stamped before the rebuild are refused"
    );
    assert_eq!(sender.device().health, DeviceHealth::Healthy);
    let rebuilt = executor.backend().builds();
    assert_eq!(rebuilt.devices, 2, "one device more");
    assert_eq!(instances() - before, 1, "the instance is the context's");

    assert_eq!(draw(&mut executor, current()), [FrameStatus::Presented; 2]);
    let drawn = executor.backend().builds();
    assert_eq!(
        drawn.pipelines, built.pipelines,
        "the new device builds each pipeline once, as the lost one did"
    );
    assert_eq!(drawn.glyph_atlases, built.glyph_atlases + 1);
    for ((slot, _), committed) in slots.into_iter().zip(committed) {
        assert_eq!(
            executor
                .backend()
                .read_slot(slot)
                .expect("the slot reads back"),
            committed,
            "the slot keeps its size and draws the same frame"
        );
    }
}

/// Two presentations each mint texture id 1 and draw it through slots
/// that share the context's painter: each slot draws its own image, after
/// a device rebuild too, and a detach drops a slot's textures.
///
/// Red-check: skip lending the slot's textures to the shared painter in
/// `lend_textures` and no frame can draw its texture; skip the
/// re-upload in `KeptTextures::prepare` and the frames after the rebuild fail.
#[test]
fn each_slot_draws_its_own_textures_under_the_same_id_across_a_rebuild() {
    use flui_foundation::ManualClock;
    use flui_layer::TextureRegistry;
    use flui_painting::paint::Image;

    const SIDE: u32 = 8;
    let Some(context) = context_or_skip() else {
        return;
    };
    let clock = ManualClock::new();
    let (mut executor, sender) =
        RasterExecutor::new(context, std::rc::Rc::new(clock), || {}, || {});
    let colors = [[255, 0, 0, 255], [0, 0, 255, 255]];
    let presentations = colors.map(|rgba| {
        let slot = sender.mint_slot().expect("a slot id is left");
        let address = PresentationAddress {
            ui_runtime_id: UiRuntimeId::new(1),
            presentation_id: PresentationId::new(slot.index() as usize + 1),
        };
        let _receipt = sender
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
        let registry = TextureRegistry::new(std::sync::Arc::new(|| {}));
        let texture = registry.register().expect("an id is left");
        texture.submit_frame(Image::from_rgba8(2, 2, rgba.repeat(4)));
        (slot, address, registry, texture)
    });
    assert_eq!(
        presentations[0].3.id(),
        presentations[1].3.id(),
        "each presentation mints its own ids"
    );
    let draw = |executor: &mut RasterExecutor<GpuContext>| {
        for (slot, address, registry, texture) in &presentations {
            let generation = sender
                .slot_status(*slot)
                .expect("the owner holds the slot")
                .required_generation;
            let scene = texture_scene(texture.id(), f64::from(SIDE));
            let RasterCommand::Frame { slot, snapshot } = frame(*slot, *address, generation, scene)
            else {
                unreachable!("BUG: `frame` makes a frame command");
            };
            sender
                .send(RasterCommand::Frame {
                    slot,
                    snapshot: snapshot.textures(registry.take_updates()),
                })
                .expect("the frame is accepted");
        }
        let _ = executor.step();
        presentations.each_ref().map(|(slot, ..)| {
            let mut settled = Vec::new();
            sender.drain_outcomes(*slot, &mut settled);
            assert_eq!(settled.len(), 1, "each frame settles once");
            let pixels = executor
                .backend()
                .read_slot(*slot)
                .expect("the slot reads back");
            (
                settled[0].status,
                [pixels[0], pixels[1], pixels[2], pixels[3]],
            )
        })
    };

    let expected = colors.map(|rgba| (FrameStatus::Presented, rgba));
    assert_eq!(
        draw(&mut executor),
        expected,
        "each slot draws its own image"
    );

    executor.backend().lose_device();
    let _ = executor.step();
    // That turn started the rebuild's request; the turn after its answer
    // installs the device, so frames stamped before it are stale.
    executor.backend_mut().await_device_request();
    let _ = draw(&mut executor);
    assert_eq!(
        executor.backend().builds().devices,
        2,
        "the device was rebuilt"
    );
    assert_eq!(
        draw(&mut executor),
        expected,
        "the new device has each slot's image back"
    );
    // What an owner that replaces the context gives each slot's next one.
    for (slot, _, _, texture) in &presentations {
        let kept = crate::executor::RasterBackend::kept_textures(executor.backend(), *slot);
        let ids: Vec<flui_painting::paint::TextureId> =
            kept.frames.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, vec![texture.id()], "the slot keeps its drawn image");
    }

    let detached = presentations[0].0;
    let _receipt = sender
        .send(RasterCommand::Detach { slot: detached })
        .expect("the detach is accepted");
    let _ = executor.step();
    assert!(
        crate::executor::RasterBackend::kept_textures(executor.backend(), detached)
            .frames
            .is_empty(),
        "a detach drops the slot's textures"
    );
}

/// A slot attached to draw the textures of another, as a popup's is, draws the images sent to that
/// one: in the turn that brings them, though its index is the lower, and on a rebuilt
/// device. Its detach leaves them where they are, and the other's
/// takes them.
///
/// Red-check: serve the slots in the order of their indices and the first draw finds no image; keep
/// `SlotTable::texture_owner` out of `lend_textures` and no draw does.
#[test]
fn a_slot_draws_the_textures_of_another() {
    use flui_foundation::ManualClock;
    use flui_layer::TextureRegistry;
    use flui_painting::paint::Image;

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    let Some(context) = context_or_skip() else {
        return;
    };
    let (mut executor, sender) =
        RasterExecutor::new(context, std::rc::Rc::new(ManualClock::new()), || {}, || {});
    let address = PresentationAddress {
        ui_runtime_id: UiRuntimeId::new(1),
        presentation_id: PresentationId::new(1),
    };
    let [popup, window] = [(); 2].map(|()| sender.mint_slot().expect("a slot id is left"));
    assert!(popup.index() < window.index());
    for (slot, config) in [
        (window, SlotConfig::new()),
        (popup, SlotConfig::new().textures_of(window)),
    ] {
        let _receipt = sender
            .send(RasterCommand::Attach {
                slot,
                address,
                target: SlotTarget::Offscreen {
                    size: DeviceSize::new(8, 8),
                    format: wgpu::TextureFormat::Rgba8Unorm,
                },
                config,
            })
            .expect("the attach is accepted");
    }
    let registry = TextureRegistry::new(std::sync::Arc::new(|| {}));
    let texture = registry.register().expect("an id is left");
    let send = |slot, updates| {
        let generation = sender
            .slot_status(slot)
            .expect("the owner holds the slot")
            .required_generation;
        let scene = texture_scene(texture.id(), 8.0);
        let RasterCommand::Frame { slot, snapshot } = frame(slot, address, generation, scene)
        else {
            unreachable!("BUG: `frame` makes a frame command");
        };
        sender
            .send(RasterCommand::Frame {
                slot,
                snapshot: snapshot.textures(updates),
            })
            .expect("the frame is accepted");
    };
    let first_pixel = |executor: &RasterExecutor<GpuContext>, slot| {
        let pixels = (executor.backend().read_slot(slot)).expect("the slot reads back");
        [pixels[0], pixels[1], pixels[2], pixels[3]]
    };
    let draw = |executor: &mut RasterExecutor<GpuContext>, slots: &[SlotId]| {
        send(slots[0], registry.take_updates());
        for slot in &slots[1..] {
            send(*slot, flui_layer::TextureUpdates::default());
        }
        let _ = executor.step();
        (slots.iter())
            .map(|slot| {
                let mut settled = Vec::new();
                sender.drain_outcomes(*slot, &mut settled);
                let last = settled.last().expect("the frame settles");
                (last.status, first_pixel(executor, *slot))
            })
            .collect::<Vec<_>>()
    };

    let shown = |color| (FrameStatus::Presented, color);
    for color in [RED, BLUE] {
        texture.submit_frame(Image::from_rgba8(2, 2, color.repeat(4)));
        assert_eq!(
            draw(&mut executor, &[window, popup]),
            [shown(color), shown(color)]
        );
    }

    executor.backend().lose_device();
    let _ = executor.step();
    executor.backend_mut().await_device_request();
    let _ = draw(&mut executor, &[window, popup]);
    assert_eq!(executor.backend().builds().devices, 2);
    assert_eq!(
        draw(&mut executor, &[popup]),
        [shown(BLUE)],
        "the new device"
    );

    let detach = |executor: &mut RasterExecutor<GpuContext>, slot| {
        let _receipt = sender
            .send(RasterCommand::Detach { slot })
            .expect("the detach is accepted");
        let _ = executor.step();
        let kept = crate::executor::RasterBackend::kept_textures(executor.backend(), window);
        kept.frames.len()
    };
    assert_eq!(
        detach(&mut executor, popup),
        1,
        "the window keeps its image"
    );
    assert_eq!(draw(&mut executor, &[window]), [shown(BLUE)]);
    assert_eq!(detach(&mut executor, window), 0);
}

/// A frame that unwinds while it holds a slot's lent textures, outside
/// the contained draw (building the window blit, say), drops them with
/// the painter: the slot's next frame uploads its kept images again
/// instead of drawing from the painter's empty registry.
///
/// Red-check: lend by swapping the slot's registry with the painter's,
/// leaving the painter's empty one in the slot, and the next frame
/// cannot find the texture.
#[test]
fn a_frame_unwound_with_lent_textures_leaves_the_slot_its_images() {
    use flui_foundation::ManualClock;
    use flui_layer::TextureRegistry;
    use flui_painting::paint::Image;

    const RED: [u8; 4] = [255, 0, 0, 255];
    let Some(context) = context_or_skip() else {
        return;
    };
    let clock = ManualClock::new();
    let (mut executor, sender) =
        RasterExecutor::new(context, std::rc::Rc::new(clock), || {}, || {});
    let slot = sender.mint_slot().expect("a slot id is left");
    let address = PresentationAddress {
        ui_runtime_id: UiRuntimeId::new(1),
        presentation_id: PresentationId::new(1),
    };
    let _receipt = sender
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
    let registry = TextureRegistry::new(std::sync::Arc::new(|| {}));
    let texture = registry.register().expect("an id is left");
    texture.submit_frame(Image::from_rgba8(2, 2, RED.repeat(4)));
    let draw = |executor: &mut RasterExecutor<GpuContext>| {
        let generation = sender
            .slot_status(slot)
            .expect("the owner holds the slot")
            .required_generation;
        let scene = texture_scene(texture.id(), 8.0);
        let RasterCommand::Frame { slot, snapshot } = frame(slot, address, generation, scene)
        else {
            unreachable!("BUG: `frame` makes a frame command");
        };
        sender
            .send(RasterCommand::Frame {
                slot,
                snapshot: snapshot.textures(registry.take_updates()),
            })
            .expect("the frame is accepted");
        let _ = executor.step();
        let mut settled = Vec::new();
        sender.drain_outcomes(slot, &mut settled);
        let pixels = executor
            .backend()
            .read_slot(slot)
            .expect("the slot reads back");
        (
            settled[0].status,
            [pixels[0], pixels[1], pixels[2], pixels[3]],
        )
    };
    assert_eq!(draw(&mut executor), (FrameStatus::Presented, RED));

    // What an unwind between the lend and the take-back leaves.
    let context = executor.backend_mut();
    context.prepare_textures(slot, (32, 32));
    let mut painter = context.take_painter(wgpu::TextureFormat::Rgba8Unorm, (8, 8));
    let own = context.lend_textures(slot, &mut painter);
    assert!(own.is_some(), "the slot has textures to lend");
    drop(painter);
    drop(own);

    assert_eq!(
        draw(&mut executor),
        (FrameStatus::Presented, RED),
        "the slot draws its kept image after the unwound frame"
    );
}

/// A hidden slot whose producer keeps sending frames writes none of them
/// to the queue, which holds staging memory until a submission and gets
/// none from a hidden slot: it keeps the newest image of each texture,
/// and shown again, it uploads and draws that one.
///
/// Red-check: upload each frame as it is applied and the hidden slot's
/// frames reach the queue: nothing is left to upload while it is hidden.
#[test]
fn a_hidden_slot_keeps_its_newest_images_off_the_queue() {
    use crate::executor::{SlotChange, SlotVisibility};
    use flui_foundation::ManualClock;
    use flui_layer::TextureRegistry;
    use flui_painting::paint::Image;

    let Some(context) = context_or_skip() else {
        return;
    };
    let clock = ManualClock::new();
    let (mut executor, sender) =
        RasterExecutor::new(context, std::rc::Rc::new(clock), || {}, || {});
    let slot = sender.mint_slot().expect("a slot id is left");
    let address = PresentationAddress {
        ui_runtime_id: UiRuntimeId::new(1),
        presentation_id: PresentationId::new(1),
    };
    let _receipt = sender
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
    let registry = TextureRegistry::new(std::sync::Arc::new(|| {}));
    let texture = registry.register().expect("an id is left");
    let draw = |executor: &mut RasterExecutor<GpuContext>, shade: u8| {
        texture.submit_frame(Image::from_rgba8(2, 2, [shade, 0, 0, 255].repeat(4)));
        let generation = sender
            .slot_status(slot)
            .expect("the owner holds the slot")
            .required_generation;
        let scene = texture_scene(texture.id(), 8.0);
        let RasterCommand::Frame { slot, snapshot } = frame(slot, address, generation, scene)
        else {
            unreachable!("BUG: `frame` makes a frame command");
        };
        sender
            .send(RasterCommand::Frame {
                slot,
                snapshot: snapshot.textures(registry.take_updates()),
            })
            .expect("the frame is accepted");
        let _ = executor.step();
        let mut settled = Vec::new();
        sender.drain_outcomes(slot, &mut settled);
        settled[0].status
    };
    let show = |executor: &mut RasterExecutor<GpuContext>, visibility| {
        let _receipt = sender
            .send(RasterCommand::Configure {
                slot,
                change: SlotChange::Visibility(visibility),
            })
            .expect("the change is accepted");
        let _ = executor.step();
    };
    let pending = |context: &GpuContext| {
        context
            .slots
            .get(slot)
            .and_then(|record| record.textures.as_ref())
            .expect("the slot keeps its textures")
            .pending_count()
    };

    assert_eq!(draw(&mut executor, 10), FrameStatus::Presented);
    show(&mut executor, SlotVisibility::Hidden);
    for shade in 20..=23 {
        assert_eq!(draw(&mut executor, shade), FrameStatus::NotShown);
        assert_eq!(
            pending(executor.backend()),
            1,
            "the hidden slot keeps one image per texture off the queue"
        );
    }
    show(&mut executor, SlotVisibility::Shown);
    assert_eq!(draw(&mut executor, 30), FrameStatus::Presented);
    assert_eq!(pending(executor.backend()), 0);
    let pixels = executor
        .backend()
        .read_slot(slot)
        .expect("the slot reads back");
    assert_eq!(
        [pixels[0], pixels[1], pixels[2], pixels[3]],
        [30, 0, 0, 255],
        "shown again, the slot draws its newest image"
    );
}

/// A frame that uploads a texture image and then ends without its own
/// submission (here it panics; on a window, no damage and a surface not
/// acquired end the same way) flushes the writes, since `write_texture`
/// holds staging memory until a submission; a frame that submits flushes
/// nothing more, and the next frame draws the newest image. The injected
/// panic stands in place of the frame's one submission, so nothing
/// submitted the writes before it and the count pins the flush on the
/// unwound exit; `every_exit_of_a_slot_frame_leaves_the_same_state_on_each_path`
/// holds the same flush on a window slot.
///
/// Red-check: drop the flush from the unwound exit of
/// `GpuContext::draw_slot` and no flush is counted.
#[test]
fn a_frame_that_submits_nothing_flushes_its_texture_writes() {
    use flui_foundation::ManualClock;
    use flui_layer::TextureRegistry;
    use flui_painting::paint::Image;

    let Some(context) = context_or_skip() else {
        return;
    };
    let clock = ManualClock::new();
    let (mut executor, sender) =
        RasterExecutor::new(context, std::rc::Rc::new(clock), || {}, || {});
    let slot = sender.mint_slot().expect("a slot id is left");
    let address = PresentationAddress {
        ui_runtime_id: UiRuntimeId::new(1),
        presentation_id: PresentationId::new(1),
    };
    let _receipt = sender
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
    let registry = TextureRegistry::new(std::sync::Arc::new(|| {}));
    let texture = registry.register().expect("an id is left");
    let draw = |executor: &mut RasterExecutor<GpuContext>, shade: Option<u8>| {
        if let Some(shade) = shade {
            texture.submit_frame(Image::from_rgba8(2, 2, [shade, 0, 0, 255].repeat(4)));
        }
        let generation = sender
            .slot_status(slot)
            .expect("the owner holds the slot")
            .required_generation;
        let scene = texture_scene(texture.id(), 8.0);
        let RasterCommand::Frame { slot, snapshot } = frame(slot, address, generation, scene)
        else {
            unreachable!("BUG: `frame` makes a frame command");
        };
        sender
            .send(RasterCommand::Frame {
                slot,
                snapshot: snapshot.textures(registry.take_updates()),
            })
            .expect("the frame is accepted");
        let _ = executor.step();
        let mut settled = Vec::new();
        sender.drain_outcomes(slot, &mut settled);
        settled[0].status
    };
    let flushes = |executor: &RasterExecutor<GpuContext>| executor.backend().texture_flushes();

    assert_eq!(draw(&mut executor, Some(10)), FrameStatus::Presented);
    assert_eq!(
        flushes(&executor),
        0,
        "a submitted frame carries its writes"
    );

    executor.backend_mut().panic_in_next_frame();
    let _ = draw(&mut executor, Some(20));
    let _ = sender.take_failure(slot);
    assert_eq!(
        flushes(&executor),
        1,
        "the unwound frame flushed its writes"
    );

    assert_eq!(draw(&mut executor, None), FrameStatus::Presented);
    let pixels = executor
        .backend()
        .read_slot(slot)
        .expect("the slot reads back");
    assert_eq!(pixels[0], 20, "the next frame draws the newest image");
    assert_eq!(flushes(&executor), 1);

    // A panic after the uploads but before the draw (retargeting the
    // painter) flushes too, and keeps the painter and its pipelines.
    let builds = executor.backend().builds();
    executor.backend_mut().panic_in_next_setup();
    let _ = draw(&mut executor, Some(30));
    let _ = sender.take_failure(slot);
    assert_eq!(
        flushes(&executor),
        2,
        "a frame unwound in its painter setup flushed its writes"
    );
    assert_eq!(draw(&mut executor, None), FrameStatus::Presented);
    let pixels = executor
        .backend()
        .read_slot(slot)
        .expect("the slot reads back");
    assert_eq!(
        pixels[0], 30,
        "the next frame draws the image the unwound one uploaded"
    );
    let after = executor.backend().builds();
    assert_eq!(
        (after.glyph_atlases, after.pipelines),
        (builds.glyph_atlases, builds.pipelines),
        "the unwound setup left the painter and its pipelines for the next frame"
    );
}

/// Dropping the painter a frame unwound with runs destructors that are not
/// ours (a cached value's), so it runs contained: when one panics too, the
/// slot's record still holds the frame's panic, not the cleanup's, and the
/// next turn draws the slot (ADR-0305 §7, ADR-0281).
///
/// Red-check: drop the torn painter outside `caught` in
/// `GpuContext::drop_torn_painter` and the cleanup's panic unwinds out of
/// the frame, discarding the frame's: the record holds the cleanup's.
#[test]
fn a_torn_painter_whose_drop_panics_keeps_the_frames_panic() {
    use crate::executor::SlotFailure;

    let Some(context) = context_or_skip() else {
        return;
    };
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
    let draw = |executor: &mut RasterExecutor<GpuContext>| {
        sender
            .send(frame(slot, address, generation, square_and_glyph()))
            .expect("the frame is accepted");
        let _ = executor.step();
        let mut settled = Vec::new();
        sender.drain_outcomes(slot, &mut settled);
        assert_eq!(settled.len(), 1, "the frame settles once");
        settled[0].status
    };
    assert_eq!(draw(&mut executor), FrameStatus::Presented);

    executor.backend_mut().panic_in_next_frame();
    executor.backend_mut().panic_in_next_cleanup();
    assert_eq!(draw(&mut executor), FrameStatus::Retry);
    let Some(SlotFailure::Panicked(payload)) = sender.take_failure(slot) else {
        panic!("the slot's record holds a panic");
    };
    assert_eq!(
        payload.payload().downcast_ref::<&str>().copied(),
        Some("injected panic between a slot's encoding and its submission"),
        "the record holds the frame's panic, not the cleanup's"
    );
    drop(payload);

    assert_eq!(
        draw(&mut executor),
        FrameStatus::Presented,
        "the turn after the panic draws the slot"
    );
}

/// A window whose surface the context's adapter cannot present to is
/// refused at attach with `IncompatibleSurface`, before any configure: the
/// no-op adapter reports no surface capabilities, as an adapter of another
/// GPU than the window's would.
///
/// Red-check: let `WindowSlot::attach` skip the support check and the
/// attach answers `Ok`.
#[cfg(feature = "testing")]
#[test]
fn a_window_its_adapter_cannot_present_to_is_refused_at_attach() {
    use std::sync::Arc;

    use crate::executor::RasterBackend;
    use crate::testing::{FakeDisplay, FakeWindow};

    let display: Arc<dyn flui_platform::DisplayConnection> = Arc::new(FakeDisplay);
    let instance = crate::testing::noop_instance(&display);
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .expect("the no-op backend has an adapter");
    let mut context = pollster::block_on(GpuContext::on_adapter(
        instance.clone(),
        adapter,
        wgpu::Features::empty(),
    ))
    .expect("the no-op adapter gives a device");
    let factory = crate::SurfaceFactory::new(instance, display);
    let surface = factory
        .create(Arc::new(FakeWindow::new(7)))
        .expect("the no-op backend makes a surface for any window");
    let (_executor, sender) = RasterExecutor::new(
        crate::testing::ScriptedSlots::new(),
        std::rc::Rc::new(flui_foundation::SystemClock),
        || {},
        || {},
    );
    let slot = sender.mint_slot().expect("a slot id is left");
    assert!(matches!(
        context.attach(slot, SlotTarget::Window(surface), SlotConfig::new()),
        Err(Error::IncompatibleSurface)
    ));
    assert!(!context.detach(slot), "a refused window holds no slot");
}

/// A context and its factory on wgpu's no-op backend: no GPU, and
/// surfaces for any window, which no adapter presents to.
#[cfg(feature = "testing")]
pub(super) fn noop_context() -> (GpuContext, crate::SurfaceFactory) {
    noop_context_with(wgpu::Features::empty())
}

/// [`noop_context`] whose device has `features`, which the no-op adapter offers all of.
#[cfg(feature = "testing")]
pub(super) fn noop_context_with(features: wgpu::Features) -> (GpuContext, crate::SurfaceFactory) {
    use std::sync::Arc;

    let display: Arc<dyn flui_platform::DisplayConnection> = Arc::new(crate::testing::FakeDisplay);
    let instance = crate::testing::noop_instance(&display);
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .expect("the no-op backend has an adapter");
    let context = pollster::block_on(GpuContext::on_adapter(instance.clone(), adapter, features))
        .expect("the no-op adapter gives a device");
    (context, crate::SurfaceFactory::new(instance, display))
}

/// A probed context reports its device, none while that device is lost, and
/// the adopted device once the install is committed: a subscriber that
/// panics on the install's log leaves a context that renders on it.
#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
#[test]
fn the_device_report_is_withdrawn_while_the_device_is_lost() {
    use crate::{
        device::{GpuBackend, backend::Family},
        executor::RasterBackend,
        gpu_context::DeviceRecipe,
        tests::support::PanickingSubscriber,
    };

    let (mut context, _factory) = noop_context();
    assert_eq!(
        context.device_report(),
        None,
        "no backend attempt chose an offscreen context's device"
    );
    let [vulkan, _] = Family::Vulkan.order() else {
        panic!("Linux tries Vulkan, then GL");
    };
    context.recipe = DeviceRecipe::Probed(*vulkan);
    let report = context.device_report().expect("a probed device reports");
    assert_eq!(report.backend, GpuBackend::Vulkan);
    assert_eq!(report.adapter, context.adapter.get_info().name);

    context.lose_device();
    assert_eq!(context.device_report(), None, "no device draws while lost");

    let display: std::sync::Arc<dyn flui_platform::DisplayConnection> =
        std::sync::Arc::new(crate::testing::FakeDisplay);
    let mut probe = crate::testing::noop_probe(display);
    probe.device.recipe = DeviceRecipe::Probed(*vulkan);
    let adopted = tracing::subscriber::with_default(PanickingSubscriber, || {
        flui_foundation::panic::catch(|| context.adopt(probe.device))
    });
    assert!(adopted.is_err(), "the subscriber heard of the install");
    assert!(
        !RasterBackend::is_device_lost(&context),
        "the install was committed before its log"
    );
    assert_eq!(context.device_report(), Some(report));
}

/// A no-op context holding one scripted window of `size`, whose surface
/// offers BGRA8 in sRGB and Display P3 with `usages` and is asked for a wide gamut, and a
/// Display P3 display's colour: on that display the window's frames draw in
/// a working format its swapchain's is converted from. Its acquisitions
/// answer `answers`.
#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
fn noop_context_with_a_scripted_wide_gamut_window(
    size: (u32, u32),
    usages: wgpu::TextureUsages,
    answers: impl Into<crate::testing::AcquireScript>,
) -> (WindowUnderTest, flui_platform::DisplayColor) {
    use std::sync::Arc;

    use crate::{
        SurfaceColor,
        surface::slot::{SurfaceOffer, WindowSlot},
    };

    let under_test = noop_context_with_a_window(|surface| {
        let mut window = WindowSlot::configured_without_capabilities(surface, size, answers);
        let format = wgpu::TextureFormat::Bgra8Unorm;
        window.offered = Some(Arc::new(SurfaceOffer {
            capabilities: wgpu::SurfaceCapabilities {
                formats: vec![format],
                format_capabilities: vec![wgpu::SurfaceFormatCapabilities {
                    format,
                    color_spaces: wgpu::SurfaceColorSpaces::SRGB
                        .union(wgpu::SurfaceColorSpaces::DISPLAY_P3),
                }],
                present_modes: vec![wgpu::PresentMode::Fifo],
                alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
                usages,
            },
            hdr: wgpu::DisplayHdrInfo::default(),
            working_renderable: true,
        }));
        window.set_surface_color(SurfaceColor::WideGamut);
        window
    });
    let wide = flui_platform::DisplayColor::Standard(flui_platform::ColorGamut::DisplayP3);
    (under_test, wide)
}

/// [`noop_context_with_a_scripted_wide_gamut_window`] with a surface that
/// hands out no texture in time.
#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
fn noop_context_with_a_wide_gamut_window(
    size: (u32, u32),
) -> (GpuContext, SlotId, flui_platform::DisplayColor) {
    let ((context, slot, _shown, _refused), wide) = noop_context_with_a_scripted_wide_gamut_window(
        size,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
        crate::testing::ScriptedAcquire::Timeout,
    );
    (context, slot, wide)
}

/// An answer asked for under a ticket no request carries is refused by name, on a context that
/// asked for nothing.
#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
#[test]
fn an_answer_nobody_asked_for_is_refused_by_name() {
    use std::num::NonZeroU64;

    use crate::{device::DeviceRequestId, error::DeviceRequestRefusal};

    let (mut context, _factory) = noop_context();
    let ticket = DeviceRequestId::new(NonZeroU64::MIN);
    assert!(matches!(
        context.install_requested_device(ticket),
        Some(Err(Error::DeviceRequestRefused {
            cause: DeviceRequestRefusal::NoRequestWaiting
        }))
    ));
}

/// A window that changes the formats it draws in is ordered what its frames draw with in its
/// working format, and what puts them on a surface of its swapchain's.
///
/// Red-check: drop the `warm_slot` call from `GpuContext::set_display_color` and nothing is
/// ordered; swap `working` and `presented` in `GpuContext::order_formats` and each is ordered
/// for the other format.
#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
#[test]
fn a_window_is_ordered_its_working_formats_key_space_and_its_presentation_pipelines() {
    use crate::executor::RasterBackend;
    use crate::gpu_context::pipeline_warmup::Order;

    let (mut context, slot, wide) = noop_context_with_a_wide_gamut_window((32, 16));
    RasterBackend::set_display_color(&mut context, slot, wide)
        .expect("the surface offers Display P3");
    let formats = context
        .window_slot(slot)
        .and_then(|(window, gpu)| window.expected_formats(&gpu))
        .expect("the window holds a surface");
    assert_ne!(
        formats.working, formats.presented,
        "a wide-gamut window draws in a working format"
    );

    let warmup = context.warmup.as_ref().expect("the warm-up started");
    assert!(warmup.has_ordered(Order::Frames(formats.working)));
    assert!(warmup.has_ordered(Order::Presentation(formats.presented)));
    assert!(
        !warmup.has_ordered(Order::Frames(formats.presented)),
        "no frame draws in the swapchain's format"
    );
    assert!(!warmup.has_ordered(Order::Presentation(formats.working)));
    assert!(!warmup.has_ordered(Order::Overlays(formats.presented)));

    RasterBackend::set_debug_overlays(&mut context, slot, flui_foundation::DebugOverlays::ALL)
        .expect("the slot is attached");
    let warmup = context.warmup.as_ref().expect("the warm-up goes on");
    assert!(warmup.has_ordered(Order::Overlays(formats.presented)));
}

/// A window is ordered the glyph pipelines of stripes once it is given an order of them, not
/// before, and draws none where its frames are brought to the display's primaries by a blit,
/// which makes each channel from all three (ADR-0528 §3, §4). Its next frame after a change is
/// drawn whole; an order given twice changes nothing.
#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
#[test]
fn a_window_is_ordered_the_pipelines_of_its_displays_stripes() {
    use crate::executor::RasterBackend;
    use crate::gpu_context::pipeline_warmup::Order;
    use flui_platform::SubpixelOrder::Rgb;

    let is_ordered = |context: &mut GpuContext, slot| {
        let (window, gpu) = context.window_slot(slot).expect("a window");
        let formats = window.expected_formats(&gpu).expect("it holds a surface");
        let warmup = context.warmup.as_ref();
        warmup.is_some_and(|warmup| warmup.has_ordered(Order::Stripes(formats.working)))
    };
    let (mut context, slot, _) = noop_context_with_a_wide_gamut_window((32, 16));
    let (window, _) = context.window_slot(slot).expect("a window");
    window.settle_presented();
    for (order, repaints) in [(None, false), (Some(Rgb), true), (Some(Rgb), false)] {
        RasterBackend::set_subpixels(&mut context, slot, order);
        assert_eq!(is_ordered(&mut context, slot), order.is_some());
        let (window, _) = context.window_slot(slot).expect("a window");
        assert_eq!(window.stripes(), order);
        assert_eq!(window.needs_frame(), repaints, "{order:?}");
        window.settle_presented();
    }

    let (mut context, slot, wide) = noop_context_with_a_wide_gamut_window((32, 16));
    RasterBackend::set_display_color(&mut context, slot, wide)
        .expect("the surface offers Display P3");
    RasterBackend::set_subpixels(&mut context, slot, Some(Rgb));
    let (window, _) = context.window_slot(slot).expect("a window");
    assert_eq!(window.stripes(), None);
    assert!(!is_ordered(&mut context, slot), "nothing for a wide gamut");
}

/// A panic while a slot's pipelines are ordered is no failure of the
/// operation that ordered them: the colour change answers what its configure
/// answered, and the next order is given as if nothing happened.
///
/// A configure refused for the window's size still leaves the window
/// holding its surface and its new colour, so its pipelines are ordered.
///
/// Red-check: call `order_formats` outside `warm_contained` in
/// `GpuContext::warm_slot` and the colour change unwinds; order only after a
/// configure that succeeded in `GpuContext::set_display_color` and the
/// refused window is ordered nothing.
#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
#[test]
fn warming_a_window_decides_no_operations_outcome() {
    use crate::executor::RasterBackend;
    use crate::gpu_context::pipeline_warmup::Order;

    let is_ordered = |context: &mut GpuContext, slot| {
        let formats = context
            .window_slot(slot)
            .and_then(|(window, gpu)| window.expected_formats(&gpu))
            .expect("the window holds a surface");
        context
            .warmup
            .as_ref()
            .is_some_and(|warmup| warmup.has_ordered(Order::Frames(formats.working)))
    };
    let (mut context, slot, wide) = noop_context_with_a_wide_gamut_window((32, 16));
    context.panic_in_next_slot_warmup();
    RasterBackend::set_display_color(&mut context, slot, wide)
        .expect("the colour change answers its configure, which succeeded");
    assert!(
        context.warmup.is_none(),
        "the warm-up that panicked gave no order"
    );
    context.warm_slot(slot);
    assert!(is_ordered(&mut context, slot), "the next one does");

    let over_the_limit = (u32::MAX, 16);
    let (mut context, slot, wide) = noop_context_with_a_wide_gamut_window(over_the_limit);
    assert!(
        RasterBackend::set_display_color(&mut context, slot, wide).is_err(),
        "the device makes no surface of that size"
    );
    assert!(
        is_ordered(&mut context, slot),
        "the window holds its surface and its colour, so it is ordered"
    );
}

/// A panic while the slots of a rebuilt device are warmed does not unwind
/// the installation: what the new device refused still reaches the slots'
/// owners, and the device is in use.
///
/// Red-check: call `order_formats` outside `warm_contained` in
/// `GpuContext::install` and the installation unwinds with the refusals
/// untaken.
#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
#[test]
fn a_panic_warming_a_rebuilt_devices_slots_loses_no_refusal() {
    use crate::executor::RasterBackend;

    let (mut context, slot, _wide) = noop_context_with_a_wide_gamut_window((32, 16));
    // A second device of the adapter the window's surface was made for.
    let adapter = context.adapter.clone();
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
            .expect("the no-op adapter gives a second device");
    context.panic_in_next_slot_warmup();
    let refused = context.install(adapter, device, queue);
    assert!(
        matches!(refused.as_slice(), [(refused, Error::IncompatibleSurface)] if *refused == slot),
        "the no-op adapter presents to no surface, and the owner is told: {refused:?}"
    );
    assert!(!RasterBackend::is_device_lost(&context));
}

/// A window frame that fails before it records (the no-op surface never
/// hands out a texture) puts the shared painter back: the next frame, of
/// this window or any other slot, builds no glyph atlas and no pipelines.
///
/// Red-check: keep the painter only after a frame that succeeded, and the
/// second frame builds a second atlas.
#[cfg(feature = "testing")]
#[test]
fn a_failed_window_frame_keeps_the_shared_caches() {
    use std::sync::Arc;

    use crate::{surface::slot::WindowSlot, testing::ScriptedAcquire};

    let (mut context, factory) = noop_context();
    let surface = factory
        .create(Arc::new(crate::testing::FakeWindow::new(7)))
        .expect("the no-op backend makes a surface for any window");
    let window =
        WindowSlot::configured_without_capabilities(surface, (32, 16), ScriptedAcquire::Timeout);
    let (_executor, sender) = RasterExecutor::new(
        crate::testing::ScriptedSlots::new(),
        std::rc::Rc::new(flui_foundation::SystemClock),
        || {},
        || {},
    );
    let slot = sender.mint_slot().expect("a slot id is left");
    context
        .insert(slot, super::ContextSlot::Window(Box::new(window)))
        .expect("the slot's index is free");
    let scene = square_and_glyph();
    for _ in 0..2 {
        assert!(
            context
                .render(
                    slot,
                    drawn_frame(),
                    &scene,
                    DamageRegion::Full(flui_layer::FullReason::FirstFrame),
                    flui_layer::TrackTime::REST,
                )
                .is_err(),
            "the no-op surface hands out no texture"
        );
    }
    assert_eq!(
        context.builds().glyph_atlases,
        1,
        "the failed frame left the painter for the next one"
    );
}

/// A frame the submission ledger refuses writes no texture image, on a
/// window slot as on an offscreen one: a flush of those writes would be
/// refused by the same ledger, so each refused frame of a streaming
/// texture would hold one more batch of staging memory.
///
/// Red-check: drop the `admits_frame` check from
/// `GpuContext::draw_slot` and both rows count a write and a refused
/// flush on every frame.
#[cfg(feature = "testing")]
#[test]
fn a_frame_the_ledger_refuses_writes_no_texture_image() {
    use std::sync::Arc;

    use flui_layer::TextureRegistry;
    use flui_painting::paint::Image;

    use crate::executor::RasterBackend;
    use crate::{surface::slot::WindowSlot, testing::ScriptedAcquire};

    for window in [true, false] {
        let (mut context, factory) = noop_context();
        context.limit_submissions(0);
        let (_executor, sender) = RasterExecutor::new(
            crate::testing::ScriptedSlots::new(),
            std::rc::Rc::new(flui_foundation::SystemClock),
            || {},
            || {},
        );
        let slot = sender.mint_slot().expect("a slot id is left");
        if window {
            let surface = factory
                .create(Arc::new(crate::testing::FakeWindow::new(7)))
                .expect("the no-op backend makes a surface for any window");
            let window = WindowSlot::configured_without_capabilities(
                surface,
                (8, 8),
                ScriptedAcquire::Timeout,
            );
            context
                .insert(slot, super::ContextSlot::Window(Box::new(window)))
                .expect("the slot's index is free");
        } else {
            context
                .attach(
                    slot,
                    SlotTarget::Offscreen {
                        size: DeviceSize::new(8, 8),
                        format: wgpu::TextureFormat::Rgba8Unorm,
                    },
                    SlotConfig::new(),
                )
                .expect("an offscreen slot attaches");
        }
        let registry = TextureRegistry::new(Arc::new(|| {}));
        let texture = registry.register().expect("an id is left");
        let scene = texture_scene(texture.id(), 8.0);
        for shade in [10, 20, 30] {
            texture.submit_frame(Image::from_rgba8(2, 2, [shade, 0, 0, 255].repeat(4)));
            context
                .apply_slot_textures(slot, registry.take_updates())
                .expect("the update applies");
            let refused = if window {
                context
                    .render(
                        slot,
                        drawn_frame(),
                        &scene,
                        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
                        flui_layer::TrackTime::REST,
                    )
                    .map(|_| ())
            } else {
                context.render_slot(slot, &scene)
            };
            assert_eq!(
                (context.texture_writes(), context.texture_flushes()),
                (0, 0),
                "window {window}: a refused frame writes nothing to flush"
            );
            assert!(
                refused.is_err(),
                "window {window}: the ledger refuses the frame"
            );
        }
    }
}

/// A window frame with no image to upload keeps the verdict its frame
/// protocol gives while the ledger refuses frames: an idle window is not
/// turned into a failed frame that owes a full redraw.
///
/// Red-check: ask `admits_frame` for every window frame in
/// `GpuContext::draw_slot` and the frame answers the ledger's refusal
/// instead of `NotShown`.
#[cfg(feature = "testing")]
#[test]
fn a_window_frame_with_nothing_to_upload_keeps_its_verdict_under_a_refusing_ledger() {
    use std::sync::Arc;

    use crate::{surface::slot::WindowSlot, testing::ScriptedAcquire};

    let verdict = |refusing: bool| {
        let (mut context, factory) = noop_context();
        if refusing {
            context.limit_submissions(0);
        }
        let surface = factory
            .create(Arc::new(crate::testing::FakeWindow::new(7)))
            .expect("the no-op backend makes a surface for any window");
        let window =
            WindowSlot::configured_without_capabilities(surface, (8, 8), ScriptedAcquire::Timeout);
        let (_executor, sender) = RasterExecutor::new(
            crate::testing::ScriptedSlots::new(),
            std::rc::Rc::new(flui_foundation::SystemClock),
            || {},
            || {},
        );
        let slot = sender.mint_slot().expect("a slot id is left");
        context
            .insert(slot, super::ContextSlot::Window(Box::new(window)))
            .expect("the slot's index is free");
        let scene = square_and_glyph();
        format!(
            "{:?}",
            context.render(
                slot,
                drawn_frame(),
                &scene,
                DamageRegion::Full(flui_layer::FullReason::FirstFrame),
                flui_layer::TrackTime::REST,
            )
        )
    };
    assert_eq!(
        verdict(true),
        verdict(false),
        "the refusing ledger leaves the frame's own answer (the acquire's timeout)"
    );
}

/// What a window frame answers when its acquisition hands out no texture,
/// and what becomes of the slot's surface. The answer is the acquire seam's.
/// The slot drops only a surface still lost after its reconfigure, and makes
/// none: the executor may not be on the thread the window system serves, so
/// the owner makes the replacement with its factory and the slot's next frame
/// finds it released (ADR-0305 §2, §8). Every other surface is kept and asked
/// again. An occluded window's frame owed the screen its damage, so it is
/// `NotShown`, never `NoDamage`, and the caller keeps the frame owed
/// (ADR-0068 §1).
///
/// Red-check: drop the surface for every error in `WindowSlot::present` and
/// the timeout, outdated and validation rows find their slot released; keep
/// it for every error and the lost row's second frame asks the lost surface
/// again; forget the configuration in `WindowSlot::release` and keep the
/// lease, and the lost row's slot still holds its surface; answer
/// `Acquired::Occluded` as `Ok(NoDamage)` and the occluded row's frame
/// reports nothing owed; skip `frames_settled_notify` in
/// `GpuContext::frame_not_presented` and no row's notice reaches its window.
#[cfg(feature = "testing")]
#[test]
fn a_window_frame_without_a_texture_answers_its_acquisition() {
    use std::sync::Arc;

    use crate::{executor::PresentOutcome, surface::slot::WindowSlot, testing::ScriptedAcquire};

    /// What a frame answered, with each error named, since `Error` does not
    /// compare.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Answer {
        NotShown,
        Timeout,
        SurfaceLost,
        SurfaceValidation,
        SurfaceReplacementNeeded,
    }

    for (acquire, answer, keeps_surface) in [
        (ScriptedAcquire::Timeout, Answer::Timeout, true),
        (ScriptedAcquire::Occluded, Answer::NotShown, true),
        (ScriptedAcquire::Outdated, Answer::SurfaceLost, true),
        (ScriptedAcquire::Validation, Answer::SurfaceValidation, true),
        (
            ScriptedAcquire::Lost,
            Answer::SurfaceReplacementNeeded,
            false,
        ),
    ] {
        let (mut context, factory) = noop_context();
        let target = Arc::new(crate::testing::FakeWindow::new(7));
        let surface = factory
            .create(Arc::clone(&target) as _)
            .expect("the no-op backend makes a surface for any window");
        let window = WindowSlot::configured_without_capabilities(surface, (32, 16), acquire);
        let slot = crate::executor::SlotMint::default()
            .mint()
            .expect("a slot id");
        context
            .insert(slot, super::ContextSlot::Window(Box::new(window)))
            .expect("the slot's index is free");
        let scene = square_and_glyph();
        let mut frame = || {
            let rendered = context.render(
                slot,
                drawn_frame(),
                &scene,
                DamageRegion::Full(flui_layer::FullReason::FirstFrame),
                flui_layer::TrackTime::REST,
            );
            let answered = match rendered {
                Ok(PresentOutcome::NotShown) => Answer::NotShown,
                Err(Error::Timeout) => Answer::Timeout,
                Err(Error::SurfaceLost) => Answer::SurfaceLost,
                Err(Error::SurfaceValidation) => Answer::SurfaceValidation,
                Err(Error::SurfaceReplacementNeeded) => Answer::SurfaceReplacementNeeded,
                other => panic!("{acquire:?}: a frame without a texture answered {other:?}"),
            };
            let holds_surface = match context.slots.get(slot).map(|record| &record.target) {
                Some(super::ContextSlot::Window(window)) => window.surface().is_some(),
                Some(super::ContextSlot::Offscreen(_)) | None => {
                    panic!("{acquire:?}: the frame left no window in its slot")
                }
            };
            (answered, holds_surface)
        };
        assert_eq!(
            frame(),
            (answer, keeps_surface),
            "{acquire:?}: the first frame's answer, and whether the slot still holds its surface"
        );
        // A kept surface is asked again and answers the same; a slot without
        // one shows nothing until its owner restores a surface.
        let next = if keeps_surface {
            answer
        } else {
            Answer::NotShown
        };
        assert_eq!(
            frame(),
            (next, keeps_surface),
            "{acquire:?}: the second frame"
        );
        assert_eq!(
            target.frames_settled(),
            [],
            "{acquire:?}: a render tells nothing"
        );
        crate::executor::RasterBackend::frame_not_presented(
            &mut context,
            slot,
            flui_platform::SettledFrames::Undrawn(drawn_frame()),
        );
        assert_eq!(
            target.frames_settled(),
            [flui_platform::SettledFrames::Undrawn(drawn_frame())],
            "{acquire:?}: the executor's notice reaches the window's target"
        );
        let interval = std::time::Duration::from_millis(16);
        for room in [true, false] {
            target.answer_ticks(room);
            assert_eq!(
                crate::executor::RasterBackend::tick_has_room(&mut context, slot, interval),
                room,
                "{acquire:?}: and so does its question before a tick"
            );
        }
        crate::executor::RasterBackend::tick_not_presented(&mut context, slot);
        assert_eq!(target.ticks_settled(), 1, "{acquire:?}: and its end");
    }
}

/// What a test of a window frame holds: a no-op context, its one window
/// slot, the window the slot's surface was made for, which keeps the
/// presents announced to it, and the calls wgpu refuses on the context's
/// device.
#[cfg(feature = "testing")]
pub(super) type WindowUnderTest = (
    GpuContext,
    SlotId,
    std::sync::Arc<crate::testing::FakeWindow>,
    crate::testing::RefusedCalls,
);

/// A no-op context holding the window slot `configured` makes of a surface.
#[cfg(feature = "testing")]
pub(super) fn noop_context_with_a_window(
    configured: impl FnOnce(crate::PendingSurface) -> crate::surface::slot::WindowSlot,
) -> WindowUnderTest {
    use std::sync::Arc;

    use crate::testing::{FakeWindow, RefusedCalls};

    let (mut context, factory) = noop_context();
    let refused = RefusedCalls::of(&context.domain);
    let shown = Arc::new(FakeWindow::new(7));
    let surface = factory
        .create(Arc::<FakeWindow>::clone(&shown))
        .expect("the no-op backend makes a surface for any window");
    let slot = crate::executor::SlotMint::default()
        .mint()
        .expect("a slot id");
    context
        .insert(
            slot,
            super::ContextSlot::Window(Box::new(configured(surface))),
        )
        .expect("the slot's index is free");
    (context, slot, shown, refused)
}

/// A no-op context holding one window of 32 by 16 pixels whose acquisitions
/// answer `answers`. Its surface offers no `COPY_SRC`, so its frames draw
/// into the slot's retained target and reach the surface's texture through
/// the presentation blit.
#[cfg(feature = "testing")]
pub(super) fn noop_context_with_a_scripted_window(
    answers: impl Into<crate::testing::AcquireScript>,
) -> WindowUnderTest {
    noop_context_with_a_window(|surface| {
        crate::surface::slot::WindowSlot::configured_without_capabilities(
            surface,
            (32, 16),
            answers,
        )
    })
}

/// How many surface configures the slot made since the last call. wgpu's
/// no-op adapter presents to no surface, so it refuses each configure, and
/// the refusals count them (a refused configure is reported to the device's
/// error handler and the slot goes on, as on any backend).
///
/// # Panics
/// When wgpu refused any other call: a pass, a pipeline or a binding of a
/// frame that does not fit the textures it was given.
#[cfg(feature = "testing")]
pub(super) fn configures_refused(refused: &crate::testing::RefusedCalls) -> usize {
    let (configures, other): (Vec<String>, Vec<String>) = refused
        .take()
        .into_iter()
        .partition(|refusal| refusal.contains("In Surface::configure"));
    assert_eq!(
        other,
        Vec::<String>::new(),
        "wgpu refused a call of a frame"
    );
    configures.len()
}

/// The frame after `frame` of the same presentation.
#[cfg(feature = "testing")]
pub(super) fn frame_after(mut frame: FrameStamp) -> FrameStamp {
    frame.epoch = frame.epoch.next();
    frame
}

/// The frame `frame` of `scene` on the window `slot`, owing `damage`: what
/// it answered, and what its passes that committed did, summed (`None` when
/// the frame delivers no counters).
#[cfg(feature = "testing")]
pub(super) fn window_frame(
    context: &mut GpuContext,
    slot: SlotId,
    frame: FrameStamp,
    scene: &Scene,
    damage: DamageRegion,
) -> (
    crate::error::Result<crate::executor::PresentOutcome>,
    Option<crate::frame::protocol::RasterCounters>,
) {
    let answered = context.render(slot, frame, scene, damage, flui_layer::TrackTime::REST);
    let counters = crate::executor::RasterBackend::take_last_counters(context, slot);
    (answered, counters)
}

/// The names of the steps `phases` reports as run, in frame order.
#[cfg(feature = "testing")]
pub(super) fn ran_phases(phases: flui_foundation::RasterPhases) -> Vec<&'static str> {
    const NAMES: [&str; 8] = [
        "plan", "record", "lower", "replay", "blit", "overlay", "submit", "present",
    ];
    NAMES
        .into_iter()
        .zip(phases.steps())
        .filter(|(_, step)| step.micros().is_some())
        .map(|(name, _)| name)
        .collect()
}

/// A window frame reports each step it ran, and only those: a frame drawn
/// into the retained target and blitted to the surface plans, records,
/// lowers, replays, blits, submits and presents, draws no overlay, and its
/// steps add up to no more than the render call.
///
/// Red-check: drop the `Phase::Blit` time in `encode_frame` and the frame
/// reports no blit.
#[cfg(feature = "testing")]
#[test]
fn a_window_frame_reports_the_phases_it_ran() {
    use crate::testing::ScriptedAcquire;

    let (mut context, slot, _shown, _refused) =
        noop_context_with_a_scripted_window(ScriptedAcquire::Success);
    let started = std::time::Instant::now();
    let (answered, counters) = window_frame(
        &mut context,
        slot,
        drawn_frame(),
        &square_and_glyph(),
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    );
    let wall = started.elapsed();
    answered.expect("the frame presents");
    let phases = counters.expect("a presented frame reports").phases;
    assert_eq!(
        ran_phases(phases),
        [
            "plan", "record", "lower", "replay", "blit", "submit", "present"
        ],
        "{phases:?}"
    );
    assert!(
        u128::from(phases.total_micros()) <= wall.as_micros(),
        "the steps ran inside the render call: {phases:?} against {wall:?}"
    );
}

/// A frame the owner lent leaves nothing in the next frame's record: the
/// window's frame after a lent one far heavier than it, which records again
/// since a lent frame owes it a full repaint, reports steps that fit inside
/// its own render call, shorter than the lent one.
///
/// Red-check: keep one `PhaseClock` across draws in `GpuContext::draw_slot`
/// and the frame after the lent one reports the lent frame's steps too.
#[cfg(feature = "testing")]
#[test]
fn a_lent_frames_phases_do_not_reach_the_next_report() {
    use crate::{executor::RasterBackend, testing::ScriptedAcquire};

    let (mut context, slot, _shown, _refused) =
        noop_context_with_a_scripted_window(ScriptedAcquire::Success);
    let scene = square_and_glyph();
    let first = drawn_frame();
    let (answered, _) = window_frame(
        &mut context,
        slot,
        first,
        &scene,
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    );
    answered.expect("the first frame presents");
    let heavy = {
        let mut canvas = flui_painting::Canvas::new();
        for i in 0..20_000_u32 {
            canvas.draw_rect(
                flui_foundation::geometry::Rect::from_xywh(f64::from(i % 32), 0.0, 1.0, 1.0),
                &flui_painting::paint::Paint::fill(flui_painting::styling::Color::rgb(
                    0,
                    u8::try_from(i % 255).expect("below 255"),
                    0,
                )),
            );
        }
        let mut builder = flui_layer::SceneBuilder::new();
        builder.add_picture(canvas.finish());
        builder.build()
    };
    let mut stamp = first;
    for _ in 0..5 {
        let lent_started = std::time::Instant::now();
        context
            .render_immediate(slot, &heavy, crate::executor::FontReset::Keep)
            .expect("the lent frame draws");
        let lent_wall = lent_started.elapsed();
        stamp = frame_after(stamp);
        let started = std::time::Instant::now();
        let (answered, counters) =
            window_frame(&mut context, slot, stamp, &scene, DamageRegion::Unchanged);
        let wall = started.elapsed();
        answered.expect("the frame after the lent one answers");
        let phases = counters.expect("the frame reports").phases;
        assert!(
            u128::from(phases.total_micros()) <= wall.as_micros(),
            "the lent frame's steps are not this frame's: {phases:?} against {wall:?}"
        );
        if wall < lent_wall {
            return;
        }
    }
    panic!("no attempt of 5 ran the window's frame faster than the 20 000-rect lent frame");
}

/// A window frame whose acquisition hands out a texture walks and draws the
/// scene in one full pass, tells its window once that a present follows,
/// naming the frame, and pays the damage it covered: the next frame, owing
/// nothing, asks its surface for nothing. wgpu refuses no call of either.
///
/// Red-check: drop the `pre_present_notify` call from `WindowSlot::present`
/// and no present is announced; pass it `None` and the present names no
/// frame; drop `owed.paid()` and the frame owing nothing presents again.
#[cfg(feature = "testing")]
#[test]
fn a_window_frame_with_a_texture_presents_once_and_pays_its_damage() {
    use crate::{executor::PresentOutcome, testing::ScriptedAcquire};

    let (mut context, slot, shown, refused) =
        noop_context_with_a_scripted_window(ScriptedAcquire::Success);
    let scene = square_and_glyph();
    let first = drawn_frame();
    let (answered, counters) = window_frame(
        &mut context,
        slot,
        first,
        &scene,
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    );
    assert!(
        matches!(answered, Ok(PresentOutcome::Presented)),
        "{answered:?}"
    );
    assert_eq!(
        shown.announced_presents(),
        [Some(first)],
        "one pass, one present, of this frame"
    );
    let counters = counters.expect("a presented frame committed a pass");
    assert!(
        counters.nodes_entered > 0 && counters.gpu.draws > 0,
        "the pass walked the scene and drew it: {counters:?}"
    );
    assert_eq!(
        counters.region_passes, 0,
        "the first frame paints in full: {counters:?}"
    );

    let (answered, counters) = window_frame(
        &mut context,
        slot,
        frame_after(first),
        &scene,
        DamageRegion::Unchanged,
    );
    assert!(
        matches!(answered, Ok(PresentOutcome::NoDamage)),
        "{answered:?}"
    );
    assert_eq!(
        shown.announced_presents(),
        [Some(first)],
        "a frame owing nothing presents nothing"
    );
    let counters = counters.expect("a frame with no damage still reports");
    assert_ne!(
        counters.memory,
        flui_foundation::EngineMemory::default(),
        "it carries what the ledger holds"
    );
    assert_eq!(
        ran_phases(counters.phases),
        ["plan"],
        "it planned and ran no other step: {:?}",
        counters.phases
    );
    let mut drew = counters;
    drew.memory = flui_foundation::EngineMemory::default();
    drew.phases = flui_foundation::RasterPhases::default();
    assert_eq!(
        drew,
        crate::frame::protocol::RasterCounters::default(),
        "and reports that it drew nothing"
    );
    assert_eq!(
        configures_refused(&refused),
        0,
        "no configure, and no other refusal"
    );
}

/// A window whose surface offers `COPY_SRC` and shows what the painter
/// draws unconverted has no intermediate target: a frame painted in full
/// draws straight into the surface's texture, in one render pass fewer than
/// the same frame of a window that reaches its texture through the
/// presentation blit. The direct frame warms no retained target, so the
/// first frame owing a region paints in full into one, and the one after
/// draws its region alone. wgpu refuses no call of either window.
///
/// Red-check: answer `true` from `Configured::needs_intermediate` and the
/// two first frames count the same render passes; answer `false` and the
/// window without `COPY_SRC` paints its first corner in full; drop the blit
/// from `FrameProtocol::run` and the two first frames count the same.
#[cfg(feature = "testing")]
#[test]
fn a_window_that_offers_copy_src_draws_a_full_frame_straight_into_its_texture() {
    use crate::{executor::PresentOutcome, surface::slot::WindowSlot, testing::ScriptedAcquire};

    let scene = square_and_glyph();
    let corner = || {
        DamageRegion::Region(flui_layer::Region::new(
            flui_layer::DamageRect::try_enclosing(Rect::from_ltrb(0.0, 0.0, 4.0, 4.0), (32, 16))
                .expect("a finite rect")
                .expect("a rect on the surface"),
        ))
    };
    // The render passes of the first, full frame, then the region passes of
    // the two frames after it, each owing one corner.
    let frames = |(mut context, slot, shown, refused): WindowUnderTest| {
        let mut frame = drawn_frame();
        let mut counters = |damage| {
            let (answered, counters) = window_frame(&mut context, slot, frame, &scene, damage);
            assert!(
                matches!(answered, Ok(PresentOutcome::Presented)),
                "{answered:?}"
            );
            frame = frame_after(frame);
            counters.expect("a presented frame committed a pass")
        };
        let full = counters(DamageRegion::Full(flui_layer::FullReason::FirstFrame));
        let read = (
            full.gpu.render_passes,
            [
                counters(corner()).region_passes,
                counters(corner()).region_passes,
            ],
        );
        assert_eq!(shown.announced_presents().len(), 3, "one present each");
        assert_eq!(
            configures_refused(&refused),
            0,
            "no configure, and no other refusal"
        );
        read
    };

    let (through_the_blit, regions) = frames(noop_context_with_a_scripted_window(
        ScriptedAcquire::Success,
    ));
    assert_eq!(
        regions,
        [1, 1],
        "the full frame warmed the retained target, so each corner is drawn alone"
    );
    let (direct, regions) = frames(noop_context_with_a_window(|surface| {
        WindowSlot::configured_without_capabilities(surface, (32, 16), ScriptedAcquire::Success)
            .offering_copy_src()
    }));
    assert_eq!(
        direct + 1,
        through_the_blit,
        "the direct frame has no presentation blit"
    );
    assert_eq!(
        regions,
        [0, 1],
        "the direct frame warmed no retained target, so the first corner paints in full"
    );
}

/// A wide-gamut window draws in a working format its swapchain's is
/// converted from, so its frame reaches the surface's texture through the
/// conversion blit, whether or not its surface offers `COPY_SRC`: one render
/// pass more than the same frame drawn straight
/// into a texture, and wgpu refuses no call of that frame, whose blit
/// pipeline and passes are made for two formats.
///
/// Red-check: make the conversion blit's pipeline for the working format in
/// place of the swapchain's and wgpu refuses the pass that draws with it;
/// drop the blit from `FrameProtocol::run` and the frame counts the direct
/// window's passes; answer for the surface's `COPY_SRC` alone in
/// `Configured::needs_intermediate` and the row that offers it draws straight
/// into its texture, one pass short.
#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
#[test]
fn a_wide_gamut_window_frame_reaches_its_texture_through_the_conversion_blit() {
    use crate::{
        executor::{PresentOutcome, RasterBackend},
        surface::slot::WindowSlot,
        testing::ScriptedAcquire,
    };

    // The passes the same frame takes in a window that draws straight into
    // its texture, with no blit of either kind.
    let direct_passes = {
        let (mut context, slot, _shown, refused) = noop_context_with_a_window(|surface| {
            WindowSlot::configured_without_capabilities(surface, (32, 16), ScriptedAcquire::Success)
                .offering_copy_src()
        });
        let counters = window_frame(
            &mut context,
            slot,
            drawn_frame(),
            &square_and_glyph(),
            DamageRegion::Full(flui_layer::FullReason::FirstFrame),
        )
        .1
        .expect("a presented frame committed a pass");
        assert_eq!(configures_refused(&refused), 0, "wgpu refused no call");
        counters.gpu.render_passes
    };

    // Offering `COPY_SRC` changes nothing: a frame its swapchain's format is
    // converted from never draws straight into the texture.
    for usages in [
        wgpu::TextureUsages::RENDER_ATTACHMENT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    ] {
        let ((mut context, slot, shown, refused), wide) =
            noop_context_with_a_scripted_wide_gamut_window(
                (32, 16),
                usages,
                ScriptedAcquire::Success,
            );
        RasterBackend::set_display_color(&mut context, slot, wide)
            .expect("the surface offers the display's gamut");
        assert_eq!(
            configures_refused(&refused),
            1,
            "{usages:?}: the colour change configured the surface"
        );
        let formats = context
            .window_slot(slot)
            .and_then(|(window, gpu)| window.expected_formats(&gpu))
            .expect("the window holds a surface");
        assert_ne!(
            formats.working, formats.presented,
            "{usages:?}: the frame draws in one format and presents in another"
        );

        let first = drawn_frame();
        let (answered, counters) = window_frame(
            &mut context,
            slot,
            first,
            &square_and_glyph(),
            DamageRegion::Full(flui_layer::FullReason::FirstFrame),
        );
        assert!(
            matches!(answered, Ok(PresentOutcome::Presented)),
            "{usages:?}: {answered:?}"
        );
        assert_eq!(shown.announced_presents(), [Some(first)], "{usages:?}");
        let counters = counters.expect("a presented frame committed a pass");
        assert!(
            counters.gpu.draws > 0,
            "{usages:?}: the frame drew: {counters:?}"
        );
        assert_eq!(
            counters.gpu.render_passes,
            direct_passes + 1,
            "{usages:?}: the frame's own passes, then the conversion blit's"
        );
        assert_eq!(
            configures_refused(&refused),
            0,
            "{usages:?}: no configure, and no other refusal"
        );
    }
}

/// A window frame the submission ledger refuses after its acquisition handed
/// out a texture answers the refusal: the texture is dropped unpresented, no
/// present is announced and no counters are delivered.
///
/// Red-check: unwrap what `FrameProtocol::run` answers in
/// `WindowSlot::present` and the frame panics where it answered the refusal.
#[cfg(feature = "testing")]
#[test]
fn a_window_frame_refused_after_its_acquisition_announces_no_present() {
    use crate::testing::ScriptedAcquire;

    let (mut context, slot, shown, refused) =
        noop_context_with_a_scripted_window(ScriptedAcquire::Success);
    context.limit_submissions(0);
    let (answered, counters) = window_frame(
        &mut context,
        slot,
        drawn_frame(),
        &square_and_glyph(),
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    );
    assert!(
        matches!(answered, Err(crate::error::Error::GpuBackpressure)),
        "{answered:?}"
    );
    assert_eq!(shown.announced_presents(), []);
    assert_eq!(counters, None);
    assert_eq!(configures_refused(&refused), 0, "wgpu refused no call");
}

/// Each swap chain's presents are counted from none: a frame hands its window
/// the presents its chain made before it, and a surface configured again, for
/// a suboptimal texture or a resize, is a new chain. A window system that
/// names a shown present by its place in its chain (X11's Present extension)
/// is matched by that count. DX12 reads DXGI's own in its place.
///
/// Red-check: keep the count in `Acquire::reconfigure` and the second present
/// of the first frame counts one; keep it in `WindowSlot::commit` and so
/// does the frame after the resize; count no present and every frame says 0.
#[cfg(all(feature = "testing", not(windows)))]
#[test]
fn each_swap_chain_counts_its_presents_from_none() {
    use flui_platform::SwapChainStatistics::Presents;

    use crate::testing::ScriptedAcquire;

    let scene = square_and_glyph();
    let full = || DamageRegion::Full(flui_layer::FullReason::FirstFrame);
    let (mut context, slot, shown, _refused) =
        noop_context_with_a_scripted_window(ScriptedAcquire::Suboptimal);
    let mut frame = drawn_frame();
    for _ in 0..3 {
        window_frame(&mut context, slot, frame, &scene, full())
            .0
            .expect("the frame presents");
        frame = frame_after(frame);
    }
    assert_eq!(
        shown.announced_statistics(),
        [Presents(0), Presents(0), Presents(1), Presents(2)],
        "the suboptimal texture's chain, then the one configured after it"
    );

    context
        .resize_slot(slot, (64, 32))
        .expect("the size configures the surface");
    window_frame(&mut context, slot, frame, &scene, full())
        .0
        .expect("the frame presents");
    assert_eq!(
        shown.announced_statistics().last(),
        Some(&Presents(0)),
        "the resized surface is a new chain"
    );
}

/// The window hears of each swap chain right before its first present, once,
/// with the frames it holds: the one a suboptimal texture is replaced with, and
/// those a resize and a change of the frame latency make. It hears of each change
/// of the latency as it is made too, whether or not a present follows, and that it
/// has no chain once the surface is released. A host counts its room from there
/// (ADR-0495).
///
/// Red-check: tell it at every present and three chains become five; tell it
/// after `pre_present_notify` and each chain is counted one present late; tell it
/// of the latency with the next present alone, and it never hears of the change
/// taken back.
#[cfg(feature = "testing")]
#[test]
fn each_swap_chain_is_told_of_before_its_first_present() {
    use crate::executor::RasterBackend as _;
    use crate::testing::{AnnouncedSwapChain, ScriptedAcquire};
    use flui_foundation::FrameLatency::{Balanced, Low};

    let scene = square_and_glyph();
    let (mut context, slot, shown, _refused) =
        noop_context_with_a_scripted_window(ScriptedAcquire::Suboptimal);
    let mut frame = drawn_frame();
    let mut present = |context: &mut GpuContext| {
        window_frame(
            context,
            slot,
            frame,
            &scene,
            DamageRegion::Full(flui_layer::FullReason::FirstFrame),
        )
        .0
        .expect("the frame presents");
        frame = frame_after(frame);
    };
    present(&mut context);
    present(&mut context);
    context
        .resize_slot(slot, (64, 32))
        .expect("the size configures the surface");
    present(&mut context);
    context.set_frame_latency(slot, Low);
    context.set_frame_latency(slot, Balanced);
    context.set_frame_latency(slot, Low);
    present(&mut context);
    context.release(slot);

    let told: Vec<_> = shown
        .announced_swap_chains()
        .iter()
        .map(
            |&AnnouncedSwapChain {
                 presents_before,
                 latency,
                 ..
             }| (presents_before, latency),
        )
        .collect();
    assert_eq!(
        told,
        [
            (0, Some(Balanced)),
            (1, Some(Balanced)),
            (3, Some(Balanced)),
            (4, Some(Low)),
            (4, Some(Balanced)),
            (4, Some(Low)),
            (4, Some(Low)),
            (5, None)
        ],
        "(presents before the chain, the frames it holds)"
    );
}

/// A suboptimal texture is presented, then its surface is configured again
/// and the same scene presented once more in full: two passes of one frame,
/// which name it to the window twice and whose counters add. A surface that
/// stays suboptimal is configured once, so the frames after it present once
/// (ADR-0068 §1). wgpu refuses no call of them.
///
/// Red-check: drop `self.frame.surface_changed()` from `Acquire::reconfigure`
/// and the second pass finds nothing owed, so the frame answers `NoDamage`
/// after one present; answer `Presented` in place of the second
/// `self.present` and the frame presents once; give each frame a new
/// `OwedConfigures` and the second frame presents twice.
#[cfg(feature = "testing")]
#[test]
fn a_suboptimal_window_frame_presents_configures_and_presents_once_more() {
    use crate::{executor::PresentOutcome, testing::ScriptedAcquire};

    let scene = square_and_glyph();
    let full = || DamageRegion::Full(flui_layer::FullReason::FirstFrame);
    let first = drawn_frame();
    let second = frame_after(first);
    let one_pass = {
        let (mut context, slot, _shown, refused) =
            noop_context_with_a_scripted_window(ScriptedAcquire::Success);
        let counters = window_frame(&mut context, slot, first, &scene, full())
            .1
            .expect("a presented frame committed a pass");
        assert_eq!(configures_refused(&refused), 0, "wgpu refused no call");
        counters
    };

    let (mut context, slot, shown, refused) =
        noop_context_with_a_scripted_window(ScriptedAcquire::Suboptimal);
    let (answered, counters) = window_frame(&mut context, slot, first, &scene, full());
    assert!(
        matches!(answered, Ok(PresentOutcome::Presented)),
        "{answered:?}"
    );
    assert_eq!(
        shown.announced_presents(),
        [Some(first); 2],
        "the suboptimal texture, then the one after the configure, both of this frame"
    );
    assert_eq!(
        configures_refused(&refused),
        1,
        "one configure, after the suboptimal present"
    );
    let counters = counters.expect("a presented frame committed its passes");
    // Both passes repaint the whole scene under the frame's one cache policy,
    // so the second walks what the first did.
    assert_eq!(
        counters.nodes_entered,
        2 * one_pass.nodes_entered,
        "the second pass walks the scene again, and its counters add"
    );
    assert_eq!(
        counters.region_passes, 0,
        "both passes paint in full: {counters:?}"
    );

    let (answered, counters) = window_frame(&mut context, slot, second, &scene, full());
    assert!(
        matches!(answered, Ok(PresentOutcome::Presented)),
        "{answered:?}"
    );
    assert_eq!(
        shown.announced_presents(),
        [Some(first), Some(first), Some(second)],
        "a surface that stays suboptimal is configured once"
    );
    assert_eq!(
        counters.map(|counters| counters.nodes_entered),
        Some(one_pass.nodes_entered),
        "one pass"
    );
    assert_eq!(
        configures_refused(&refused),
        0,
        "the answered episode configures no more"
    );
}

/// The second pass of a frame whose surface was configured after a present
/// answers for the frame: without a texture the frame is not shown, or ends
/// in that acquisition's error, although its first pass presented. The
/// repaint the configure owed stays owed, so the next frame presents in full
/// though nothing else changed.
///
/// Red-check: answer `Presented` once `settle` configured, without the
/// second `self.present`, and both rows' first frames answer `Presented`;
/// drop `self.frame.surface_changed()` from `Acquire::reconfigure` and the
/// second pass owes nothing, so the first frame answers `NoDamage` and the
/// one after it presents nothing.
#[cfg(feature = "testing")]
#[test]
fn a_second_pass_without_a_texture_answers_for_its_frame() {
    use crate::{
        executor::PresentOutcome,
        testing::{AcquireScript, ScriptedAcquire},
    };

    /// What the frame answered, with the error named, since `Error` does not
    /// compare.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Answer {
        Presented,
        NotShown,
        Timeout,
    }

    let scene = square_and_glyph();
    let first = drawn_frame();
    let second = frame_after(first);
    for (second_pass, answer) in [
        (ScriptedAcquire::Occluded, Answer::NotShown),
        (ScriptedAcquire::Timeout, Answer::Timeout),
    ] {
        let (mut context, slot, shown, refused) =
            noop_context_with_a_scripted_window(AcquireScript::new(
                [ScriptedAcquire::Suboptimal, second_pass],
                ScriptedAcquire::Success,
            ));
        let mut frame = |frame, damage| {
            let (answered, counters) = window_frame(&mut context, slot, frame, &scene, damage);
            let answered = match answered {
                Ok(PresentOutcome::Presented) => Answer::Presented,
                Ok(PresentOutcome::NotShown) => Answer::NotShown,
                Err(Error::Timeout) => Answer::Timeout,
                other => panic!("{second_pass:?}: the frame answered {other:?}"),
            };
            (answered, shown.announced_presents(), counters)
        };
        let (answered, presents, _counters) = frame(
            first,
            DamageRegion::Full(flui_layer::FullReason::FirstFrame),
        );
        assert_eq!(
            (answered, presents),
            (answer, vec![Some(first)]),
            "{second_pass:?}: the frame's answer after its one present"
        );
        assert_eq!(
            configures_refused(&refused),
            1,
            "{second_pass:?}: the configure the suboptimal texture was owed"
        );
        let (answered, presents, counters) = frame(second, DamageRegion::Unchanged);
        assert_eq!(
            (answered, presents),
            (Answer::Presented, vec![Some(first), Some(second)]),
            "{second_pass:?}: the repaint the configure owed"
        );
        assert_eq!(
            counters.map(|counters| (counters.nodes_entered > 0, counters.region_passes)),
            Some((true, 0)),
            "{second_pass:?}: a full pass over the scene"
        );
        assert_eq!(
            configures_refused(&refused),
            0,
            "{second_pass:?}: no further configure"
        );
    }
}

/// A frame whose acquisition configured its surface again paints in full,
/// whatever region it owed: a configured surface is owed every pixel. The
/// same frame on a surface that hands out its texture at once draws the
/// region alone.
///
/// Red-check: drop `self.frame.surface_changed()` from `Acquire::reconfigure`
/// and the frame after the outdated answer draws its region alone.
#[cfg(feature = "testing")]
#[test]
fn a_window_frame_whose_acquisition_configured_its_surface_paints_in_full() {
    use crate::{
        executor::PresentOutcome,
        testing::{AcquireScript, ScriptedAcquire},
    };

    let scene = square_and_glyph();
    let first = drawn_frame();
    let second = frame_after(first);
    let corner = || {
        DamageRegion::Region(flui_layer::Region::new(
            flui_layer::DamageRect::try_enclosing(Rect::from_ltrb(0.0, 0.0, 4.0, 4.0), (32, 16))
                .expect("a finite rect")
                .expect("a rect on the surface"),
        ))
    };
    for (answers, configures, region_passes) in [
        (AcquireScript::from(ScriptedAcquire::Success), 0, 1),
        (
            AcquireScript::new(
                [ScriptedAcquire::Success, ScriptedAcquire::Outdated],
                ScriptedAcquire::Success,
            ),
            1,
            0,
        ),
    ] {
        let script = format!("{answers:?}");
        let (mut context, slot, shown, refused) = noop_context_with_a_scripted_window(answers);
        let (answered, _counters) = window_frame(
            &mut context,
            slot,
            first,
            &scene,
            DamageRegion::Full(flui_layer::FullReason::FirstFrame),
        );
        assert!(
            matches!(answered, Ok(PresentOutcome::Presented)),
            "{script}: the first frame answered {answered:?}"
        );

        let (answered, counters) = window_frame(&mut context, slot, second, &scene, corner());
        assert!(
            matches!(answered, Ok(PresentOutcome::Presented)),
            "{script}: the frame owing a region answered {answered:?}"
        );
        assert_eq!(
            shown.announced_presents(),
            [Some(first), Some(second)],
            "{script}: one present each"
        );
        assert_eq!(
            counters.map(|counters| counters.region_passes),
            Some(region_passes),
            "{script}: the passes the frame owing a region drew"
        );
        assert_eq!(
            configures_refused(&refused),
            configures,
            "{script}: the configures made"
        );
    }
}

/// Each present of a window frame hands its surface the damage the frame's
/// plan redrew: a partial frame its region's rects in device pixels, clamped
/// to the surface, or their bounding box where the frame redrew that; a full
/// frame, the first after a resize and one whose
/// acquisition configured the surface again (an outdated or lost answer), no
/// rect, which wgpu reads as the whole image; and so does a partial frame
/// none of whose rects falls on the surface.
///
/// Red-check: hand every present `PresentDamage::FULL` and every partial row
/// presents no rect; answer the plan's rects unclamped and the rows past the
/// edge present them whole; drop `self.frame.surface_changed()` from
/// `WindowSlot::resize` or `Acquire::reconfigure` and those rows present the
/// corner alone.
#[cfg(feature = "testing")]
#[test]
fn a_window_frame_presents_the_damage_its_plan_redrew() {
    use crate::{
        executor::{PresentOutcome, RasterBackend},
        testing::{AcquireScript, ScriptedAcquire},
    };

    /// One step of a row: a frame owing the damage, or a resize.
    enum Step {
        Frame(DamageRegion),
        Resize(i32, i32),
    }

    /// The region of `rects`, each the whole pixels its rect touches on a
    /// surface of `surface`.
    fn region(surface: (u32, u32), rects: &[(f64, f64, f64, f64)]) -> DamageRegion {
        let mut rects = rects.iter().map(|&(l, t, r, b)| {
            flui_layer::DamageRect::try_enclosing(Rect::from_ltrb(l, t, r, b), surface)
                .expect("a finite rect")
                .expect("a rect on its surface")
        });
        let mut region = flui_layer::Region::new(rects.next().expect("a region has a rect"));
        for rect in rects {
            region.insert(rect);
        }
        DamageRegion::Region(region)
    }

    /// The rect wgpu takes for `x, y, w, h`.
    fn rect(x: u32, y: u32, w: u32, h: u32) -> wgpu::Rect<u32> {
        wgpu::Rect { x, y, w, h }
    }

    const SURFACE: (u32, u32) = (32, 16);
    let first = || Step::Frame(DamageRegion::Full(flui_layer::FullReason::FirstFrame));
    let corner = || Step::Frame(region(SURFACE, &[(0.0, 0.0, 4.0, 4.0)]));
    // A producer's damage under a device pixel ratio of 1.5: a logical rect
    // from (3, 2) to (9, 7) covers (4.5, 3) to (13.5, 10.5) device pixels,
    // which grow by the anti-aliasing margin to whole pixels from (3, 2) to
    // (15, 12).
    let scaled = || {
        let ratio = 1.5;
        let logical = Rect::from_ltrb(3.0, 2.0, 9.0, 7.0);
        Step::Frame(DamageRegion::Region(flui_layer::Region::new(
            flui_layer::DamageRect::try_covering(
                Rect::from_ltrb(
                    logical.left() * ratio,
                    logical.top() * ratio,
                    logical.right() * ratio,
                    logical.bottom() * ratio,
                ),
                SURFACE,
            )
            .expect("a finite rect")
            .expect("a rect on the surface"),
        )))
    };
    let full = Vec::<wgpu::Rect<u32>>::new;
    let success = || AcquireScript::from(ScriptedAcquire::Success);
    let second_answers =
        |answer| AcquireScript::new([ScriptedAcquire::Success, answer], ScriptedAcquire::Success);

    // A surface wide enough that two rects in opposite corners redraw
    // cheaper than their bounding box (`region_cost::shape`).
    const WIDE: (u32, u32) = (1024, 1024);

    // (row, surface, acquisitions, steps, the damage of each present)
    type Row = (
        &'static str,
        (u32, u32),
        AcquireScript,
        Vec<Step>,
        Vec<Vec<wgpu::Rect<u32>>>,
    );
    let rows: [Row; 10] = [
        (
            "a partial frame",
            SURFACE,
            success(),
            vec![first(), corner()],
            vec![full(), vec![rect(0, 0, 4, 4)]],
        ),
        (
            "a partial frame under a ratio of 1.5",
            SURFACE,
            success(),
            vec![first(), scaled()],
            vec![full(), vec![rect(3, 2, 12, 10)]],
        ),
        (
            "two distant rects",
            WIDE,
            success(),
            vec![
                first(),
                Step::Frame(region(
                    WIDE,
                    &[(0.0, 0.0, 4.0, 4.0), (1020.0, 1020.0, 1024.0, 1024.0)],
                )),
            ],
            vec![full(), vec![rect(0, 0, 4, 4), rect(1020, 1020, 4, 4)]],
        ),
        (
            "two rects redrawn under their bounding box",
            SURFACE,
            success(),
            vec![
                first(),
                Step::Frame(region(
                    SURFACE,
                    &[(0.0, 0.0, 4.0, 4.0), (28.0, 12.0, 32.0, 16.0)],
                )),
            ],
            vec![full(), vec![rect(0, 0, 32, 16)]],
        ),
        (
            "a rect past the surface's edge",
            SURFACE,
            success(),
            vec![
                first(),
                Step::Frame(region((64, 64), &[(24.0, 8.0, 40.0, 24.0)])),
            ],
            vec![full(), vec![rect(24, 8, 8, 8)]],
        ),
        (
            "a rect off the surface",
            SURFACE,
            success(),
            vec![
                first(),
                Step::Frame(region((64, 64), &[(40.0, 20.0, 48.0, 28.0)])),
            ],
            vec![full(), full()],
        ),
        (
            "a full frame",
            SURFACE,
            success(),
            vec![
                first(),
                Step::Frame(DamageRegion::Full(flui_layer::FullReason::AboveThreshold)),
            ],
            vec![full(), full()],
        ),
        (
            "the frames after a resize",
            SURFACE,
            success(),
            vec![first(), Step::Resize(24, 12), corner(), corner()],
            vec![full(), full(), vec![rect(0, 0, 4, 4)]],
        ),
        (
            "an outdated acquisition",
            SURFACE,
            second_answers(ScriptedAcquire::Outdated),
            vec![first(), corner(), corner()],
            vec![full(), full(), vec![rect(0, 0, 4, 4)]],
        ),
        (
            "a lost acquisition",
            SURFACE,
            second_answers(ScriptedAcquire::Lost),
            vec![first(), corner(), corner()],
            vec![full(), full(), vec![rect(0, 0, 4, 4)]],
        ),
    ];
    let scene = square_and_glyph();
    for (row, size, answers, steps, expected) in rows {
        let (mut context, slot, _shown, refused) = noop_context_with_a_window(|surface| {
            crate::surface::slot::WindowSlot::configured_without_capabilities(
                surface, size, answers,
            )
        });
        let mut frame = drawn_frame();
        for step in steps {
            match step {
                Step::Frame(damage) => {
                    let (answered, _counters) =
                        window_frame(&mut context, slot, frame, &scene, damage);
                    assert!(
                        matches!(answered, Ok(PresentOutcome::Presented)),
                        "{row}: a frame answered {answered:?}"
                    );
                    frame = frame_after(frame);
                }
                Step::Resize(width, height) => {
                    RasterBackend::resize(&mut context, slot, DeviceSize::new(width, height))
                        .expect("the size fits the device");
                }
            }
        }
        let presented = match context.slots.get_mut(slot).map(|record| &mut record.target) {
            Some(super::ContextSlot::Window(window)) => window.take_presented_damage(),
            Some(super::ContextSlot::Offscreen(_)) | None => panic!("{row}: no window in its slot"),
        };
        assert_eq!(
            presented
                .iter()
                .map(|damage| damage.rects().to_vec())
                .collect::<Vec<Vec<wgpu::Rect<u32>>>>(),
            expected,
            "{row}: the damage each present was handed"
        );
        // Only the configures each row asks for: no pass or binding of a
        // frame is refused.
        let _configures = configures_refused(&refused);
    }
}

/// A device the owner probed for a retry is on another instance than
/// every window surface, so the context drops each window's surface when
/// it adopts the device, refusing none: the window's next frame finds it
/// released and draws nothing until its owner restores one made with the
/// probe's factory (ADR-0305 §8).
///
/// Red-check: keep the window surfaces in `GpuContext::adopt` and the
/// frame acquires from the old instance's surface (here, a timeout).
#[cfg(feature = "testing")]
#[test]
fn adopting_a_probed_device_drops_every_window_surface() {
    use std::sync::Arc;

    use crate::{surface::slot::WindowSlot, testing::ScriptedAcquire};

    let (mut context, factory) = noop_context();
    let surface = factory
        .create(Arc::new(crate::testing::FakeWindow::new(7)))
        .expect("the no-op backend makes a surface for any window");
    let window =
        WindowSlot::configured_without_capabilities(surface, (32, 16), ScriptedAcquire::Timeout);
    let (_executor, sender) = RasterExecutor::new(
        crate::testing::ScriptedSlots::new(),
        std::rc::Rc::new(flui_foundation::SystemClock),
        || {},
        || {},
    );
    let slot = sender.mint_slot().expect("a slot id is left");
    context
        .insert(slot, super::ContextSlot::Window(Box::new(window)))
        .expect("the slot's index is free");
    let scene = square_and_glyph();
    let full = DamageRegion::Full(flui_layer::FullReason::FirstFrame);
    assert!(
        context
            .render(
                slot,
                drawn_frame(),
                &scene,
                full,
                flui_layer::TrackTime::REST
            )
            .is_err(),
        "the held surface hands out no texture"
    );

    let probe = crate::testing::noop_probe(Arc::new(crate::testing::FakeDisplay));
    let refused = context.adopt(probe.device);
    assert!(refused.is_empty(), "a dropped surface is no refusal");
    assert!(
        !crate::executor::RasterBackend::is_device_lost(&context),
        "the adopted device renders"
    );
    assert!(
        matches!(
            context.render(
                slot,
                drawn_frame(),
                &scene,
                full,
                flui_layer::TrackTime::REST
            ),
            Ok(crate::executor::PresentOutcome::NotShown)
        ),
        "the slot holds no surface until its owner restores one"
    );
}

/// A resize whose surface configure unwinds leaves the window at the size
/// its surface last took, so the executor's retry of that size configures
/// again instead of finding it already applied.
///
/// Red-check: write the new size into the slot before the configure, and
/// the slot reports the size the surface never took.
#[cfg(feature = "testing")]
#[test]
fn a_resize_whose_configure_panics_leaves_the_old_size() {
    use std::sync::Arc;

    use flui_foundation::panic::FirstPanic;

    use crate::{surface::slot::WindowSlot, testing::ScriptedAcquire};

    let (context, factory) = noop_context();
    let surface = factory
        .create(Arc::new(crate::testing::FakeWindow::new(7)))
        .expect("the no-op backend makes a surface for any window");
    let mut window =
        WindowSlot::configured_without_capabilities(surface, (32, 16), ScriptedAcquire::Timeout);
    window.panic_in_next_configure = true;
    let gpu = context.gpu();
    let mut caught = FirstPanic::new();
    assert!(
        caught.contain(|| window.resize(&gpu, (64, 32))).is_none(),
        "the injected configure panicked"
    );
    if let Some(payload) = caught.into_payload() {
        flui_foundation::panic::discard_payload(payload);
    }
    let size = |window: &WindowSlot| window.target_format().map(|(_, size)| size);
    assert_eq!(
        size(&window),
        Some((32, 16)),
        "the surface never took 64×32"
    );
    window
        .resize(&gpu, (64, 32))
        .expect("the retry configures the surface");
    assert_eq!(size(&window), Some((64, 32)));
}

/// A latency change reconfigures the swapchain, which may hold none of
/// the pixels shown, so the next frame of an unchanged scene repaints in
/// full instead of skipping.
///
/// Red-check: drop the `surface_changed` from `WindowSlot::set_frame_latency`
/// and the unchanged frame is skipped.
#[cfg(feature = "testing")]
#[test]
fn a_latency_change_repaints_the_next_frame() {
    use std::sync::Arc;

    use crate::{surface::slot::WindowSlot, testing::ScriptedAcquire};

    let (context, factory) = noop_context();
    let surface = factory
        .create(Arc::new(crate::testing::FakeWindow::new(7)))
        .expect("the no-op backend makes a surface for any window");
    let mut window =
        WindowSlot::configured_without_capabilities(surface, (32, 16), ScriptedAcquire::Timeout);
    window.settle_presented();
    assert!(!window.needs_frame(), "a presented slot owes nothing");
    window.set_frame_latency(&context.gpu(), crate::FrameLatency::Low);
    assert!(
        window.needs_frame(),
        "the reconfigured swapchain is repainted"
    );
}

/// A window set up on an HDR display and moved to an SDR one resolves the
/// SDR display's colour at its next configuration, so its `Hdr` request
/// falls back; the same report again configures nothing; a released slot
/// takes the report without a surface to configure, and its restore
/// configures for the display reported by then.
///
/// Red-check: let `WindowSlot::set_display_color` store the display
/// without configuring, and the slot keeps granting `Hdr`.
#[cfg(feature = "testing")]
#[test]
fn a_slot_moved_to_an_sdr_display_reconfigures_for_its_range() {
    use std::sync::Arc;

    use flui_platform::{ColorGamut, DisplayColor, Headroom};

    use crate::{
        SurfaceColor,
        surface::slot::{SurfaceOffer, WindowSlot},
        testing::ScriptedAcquire,
    };

    let sdr_pair = (
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::SurfaceColorSpaces::SRGB,
    );
    let hdr_pair = (
        wgpu::TextureFormat::Rgba16Float,
        wgpu::SurfaceColorSpaces::EXTENDED_SRGB_LINEAR,
    );
    let offered = wgpu::SurfaceCapabilities {
        formats: vec![sdr_pair.0, hdr_pair.0],
        format_capabilities: [sdr_pair, hdr_pair]
            .map(|(format, color_spaces)| wgpu::SurfaceFormatCapabilities {
                format,
                color_spaces,
            })
            .to_vec(),
        present_modes: vec![wgpu::PresentMode::Fifo],
        alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
        usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
    };
    let hdr_display = DisplayColor::High(
        ColorGamut::Rec2020,
        Ok(Headroom::from_luminance(1000.0, 200.0).expect("a positive headroom")),
    );
    let sdr_display = DisplayColor::Standard(ColorGamut::Srgb);

    let (context, factory) = noop_context();
    let new_surface = |id| {
        factory
            .create(Arc::new(crate::testing::FakeWindow::new(id)))
            .expect("the no-op backend makes a surface for any window")
    };
    let mut window = WindowSlot::configured_without_capabilities(
        new_surface(7),
        (32, 16),
        ScriptedAcquire::Timeout,
    );
    window.offered = Some(Arc::new(SurfaceOffer {
        capabilities: offered,
        hdr: wgpu::DisplayHdrInfo::default(),
        working_renderable: true,
    }));
    window.set_surface_color(SurfaceColor::Hdr);
    let gpu = context.gpu();

    window
        .set_display_color(&gpu, hdr_display)
        .expect("the surface offers an HDR pair");
    assert_eq!(window.granted_color(), Some(SurfaceColor::Hdr));

    window.settle_presented();
    window
        .set_display_color(&gpu, sdr_display)
        .expect("the surface offers an SDR pair");
    assert_ne!(
        window.granted_color(),
        Some(SurfaceColor::Hdr),
        "the SDR display's range is resolved at the next configuration"
    );
    assert!(window.granted_color().is_some(), "the slot is configured");
    assert!(window.needs_frame(), "the surface was configured again");

    window.settle_presented();
    window
        .set_display_color(&gpu, sdr_display)
        .expect("the same report configures nothing");
    assert!(
        !window.needs_frame(),
        "a report that changes nothing leaves the surface as it was"
    );

    window.release();
    window
        .set_display_color(&gpu, hdr_display)
        .expect("a released slot takes the report");
    assert_eq!(
        window.granted_color(),
        None,
        "a released slot configures nothing"
    );
    window
        .restore_unchecked(&gpu, new_surface(8))
        .expect("the restored surface is configured");
    assert_eq!(
        window.granted_color(),
        Some(SurfaceColor::Hdr),
        "the restore configures for the display reported while released"
    );
}

/// A window's frames sample their images for the headroom its blit maps to,
/// one value of the slot's configuration (ADR-0477 §2): a recording of a
/// gain-mapped image drawn at headroom 2 is replayed, not recorded again, at
/// headroom 4, and the reconfigure that changed the headroom owes a full frame,
/// so the retained image drawn at 2 is redrawn. wgpu refuses no call of a frame
/// binding the image's map and range.
///
/// Red-check: drop the `sample_images_for` call from `SwapchainFrame::content`
/// and both frames sample for headroom 1; drop `self.frame.surface_changed()`
/// from the colour configure in `surface/slot.rs` and the frame owing nothing
/// is skipped.
#[cfg(feature = "testing")]
#[test]
fn a_change_of_headroom_drops_the_slots_copies() {
    use std::sync::Arc;

    use flui_painting::paint::{
        GainMap, GainMapChannels, GainMapMetadata, GainMapPixels, Image, ImageRange,
    };
    use flui_platform::{ColorGamut, DisplayColor, Headroom};

    use crate::{
        SurfaceColor,
        executor::{PresentOutcome, RasterBackend},
        surface::slot::{SurfaceOffer, WindowSlot},
        testing::ScriptedAcquire,
    };

    let pairs = [
        (
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::SurfaceColorSpaces::SRGB,
        ),
        (
            wgpu::TextureFormat::Rgba16Float,
            wgpu::SurfaceColorSpaces::EXTENDED_SRGB_LINEAR,
        ),
    ];
    let offered = wgpu::SurfaceCapabilities {
        formats: pairs.map(|(format, _)| format).to_vec(),
        format_capabilities: pairs
            .map(|(format, color_spaces)| wgpu::SurfaceFormatCapabilities {
                format,
                color_spaces,
            })
            .to_vec(),
        present_modes: vec![wgpu::PresentMode::Fifo],
        alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
        usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
    };
    let (mut context, slot, _shown, refused) = noop_context_with_a_window(|surface| {
        let mut window = WindowSlot::configured_without_capabilities(
            surface,
            (32, 32),
            ScriptedAcquire::Success,
        );
        window.offered = Some(Arc::new(SurfaceOffer {
            capabilities: offered,
            hdr: wgpu::DisplayHdrInfo::default(),
            working_renderable: true,
        }));
        window.set_surface_color(SurfaceColor::Hdr);
        window
    });
    let display = |headroom: f32| {
        DisplayColor::High(
            ColorGamut::Rec2020,
            Ok(Headroom::from_luminance(200.0 * headroom, 200.0).expect("a positive headroom")),
        )
    };

    let map = GainMapPixels::try_new(8, 8, GainMapChannels::One, vec![200; 64]).expect("a map");
    let image = Image::solid_color(16, 16, Color::rgb(100, 150, 200))
        .try_with_range(ImageRange::GainMapped(
            GainMap::try_new(map, GainMapMetadata::new(0.0, 2.0)).expect("metadata in range"),
        ))
        .expect("the map fits its base");
    let mut canvas = Canvas::new();
    canvas.draw_image(image, Rect::from_xywh(0.0, 0.0, 16.0, 16.0), None);
    let scene = chunk_scene(canvas);

    RasterBackend::set_display_color(&mut context, slot, display(2.0))
        .expect("the surface offers an HDR pair");
    let mut frame = drawn_frame();
    let mut draw = |context: &mut GpuContext, damage| {
        let (answered, counters) = window_frame(context, slot, frame, &scene, damage);
        frame = frame_after(frame);
        assert!(
            matches!(answered, Ok(PresentOutcome::Presented)),
            "{answered:?}"
        );
        counters.expect("a presented frame committed a pass")
    };
    for _ in 0..crate::record::cache::admission::DRAWS_TO_ADMIT {
        let _admitted = draw(
            &mut context,
            DamageRegion::Full(flui_layer::FullReason::FirstFrame),
        );
    }
    let at_two = draw(
        &mut context,
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    );
    assert_eq!(
        (at_two.chunks_recorded, at_two.recording_cache_hits),
        (0, 1),
        "the chunk replays its recording"
    );
    assert_eq!(context.sampled_image_headroom(), Some(2.0));

    RasterBackend::set_display_color(&mut context, slot, display(4.0))
        .expect("the surface offers an HDR pair");
    let at_four = draw(&mut context, DamageRegion::Unchanged);
    assert_eq!(
        (
            at_four.chunks_recorded,
            at_four.recording_cache_hits,
            at_four.region_passes
        ),
        (0, 1, 0),
        "one recording, replayed in a full frame the reconfigure owed"
    );
    assert_eq!(
        context.sampled_image_headroom(),
        Some(4.0),
        "the frame samples for the headroom its blit maps to"
    );
    assert_eq!(
        configures_refused(&refused),
        2,
        "two configures, and no other refusal"
    );

    // The next frame that takes the painter outside a window (an offscreen slot,
    // a headless frame) samples for no headroom, not the window's 4.
    let painter = context.take_painter(wgpu::TextureFormat::Rgba8Unorm, (16, 16));
    assert_eq!(painter.sampled_image_headroom(), 1.0);
}

/// Attach one RGBA offscreen slot of 32×16 to `sender`'s executor.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn attach_rgba(
    sender: &crate::executor::RasterSender,
) -> (SlotId, PresentationAddress, SurfaceGeneration) {
    let slot = sender.mint_slot().expect("a slot id is left");
    let address = PresentationAddress {
        ui_runtime_id: UiRuntimeId::new(1),
        presentation_id: PresentationId::new(slot.index() as usize + 1),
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
    (slot, address, generation)
}

/// Send `slot` one frame, turn the executor and answer its verdict.
#[cfg(not(target_arch = "wasm32"))]
fn draw_once(
    executor: &mut RasterExecutor<GpuContext>,
    sender: &crate::executor::RasterSender,
    (slot, address, generation): (SlotId, PresentationAddress, SurfaceGeneration),
) -> FrameStatus {
    sender
        .send(frame(slot, address, generation, square_and_glyph()))
        .expect("the frame is accepted");
    let _ = executor.step();
    let mut settled = Vec::new();
    sender.drain_outcomes(slot, &mut settled);
    assert_eq!(settled.len(), 1, "the frame settles once");
    settled[0].status
}

/// A painter that a panic tore takes no pipeline with it: they are the device's, and the
/// painter of the next frame finds them.
///
/// Red-check: give each painter's sets a table of their own and the frame after the panic
/// reports the pipelines it built again.
#[test]
#[cfg(not(target_arch = "wasm32"))]
fn the_frame_after_a_torn_painter_builds_no_pipeline_again() {
    use crate::executor::SlotFailure;
    let Some(context) = context_or_skip() else {
        return;
    };
    let (mut executor, sender) = RasterExecutor::new(
        context,
        std::rc::Rc::new(flui_foundation::SystemClock),
        || {},
        || {},
    );
    let slot = attach_rgba(&sender);
    assert_eq!(
        draw_once(&mut executor, &sender, slot),
        FrameStatus::Presented
    );

    executor.backend_mut().panic_in_next_frame();
    executor.backend_mut().panic_in_next_cleanup();
    assert_eq!(draw_once(&mut executor, &sender, slot), FrameStatus::Retry);
    let Some(SlotFailure::Panicked(payload)) = sender.take_failure(slot.0) else {
        panic!("the slot's record holds the frame's panic");
    };
    drop(payload);

    let (id, address, generation) = slot;
    sender
        .send(frame(id, address, generation, square_and_glyph()))
        .expect("the frame is accepted");
    let _ = executor.step();
    let mut settled = Vec::new();
    sender.drain_outcomes(id, &mut settled);
    assert_eq!(settled.len(), 1, "the frame settles once");
    assert_eq!(settled[0].status, FrameStatus::Presented);
    assert_eq!(
        settled[0]
            .counters
            .expect("a GPU frame reports its counters")
            .pipeline_builds,
        0,
        "the torn painter's frame left every pipeline in the table"
    );
}

/// A device rebuild ends the warm-up of the lost device and orders on the new one what the
/// slots draw with, which their first frame there finds built.
///
/// Red-check: keep the warm-up across `GpuContext::request` and it still serves the lost
/// device; order nothing in `GpuContext::install` and the frame builds the program itself.
#[test]
#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
fn a_device_rebuild_ends_the_warm_up_and_orders_the_new_devices_pipelines() {
    let (mut context, _factory) = noop_context();
    let program = flui_painting::paint::FragmentProgram::try_new(
        "registered_before_the_loss",
        "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(0.0, 0.5, 0.0, 1.0);
        }",
        0,
    )
    .expect("a constant colour is a valid fragment program");
    context
        .register_fragment_program(crate::ProgramDraws::new(program))
        .expect("the program compiles");
    let (mut executor, sender) = RasterExecutor::new(
        context,
        std::rc::Rc::new(flui_foundation::SystemClock),
        || {},
        || {},
    );
    let _slot = attach_rgba(&sender);
    let _ = executor.step();
    assert!(executor.backend().warmup.is_some());
    executor.backend().lose_device();
    let _ = executor.step();
    assert!(
        executor.backend().warmup.is_none(),
        "the warm-up is joined before the new device is asked for"
    );
    executor.backend_mut().await_device_request();
    let _ = executor.step();
    let context = executor.backend_mut();
    assert_eq!(context.builds().devices, 2);
    context.finish_warmup();
    assert_eq!(
        context
            .programs
            .built(wgpu::TextureFormat::Rgba8Unorm)
            .len(),
        1,
        "the rebuild ordered the new device's pipelines"
    );
}

/// A context whose pipeline cache `storage` keeps, with its adapter's
/// cache key; `None` off Vulkan, where no device has a pipeline cache.
#[cfg(not(target_arch = "wasm32"))]
#[expect(unsafe_code, reason = "loads a stored pipeline cache, an `unsafe fn`")]
pub(super) fn cached_context_or_skip(
    storage: &flui_platform::testing::MemoryStorage,
) -> Option<(GpuContext, String)> {
    let mut context = context_or_skip()?;
    let Some(key) = wgpu::util::pipeline_cache_key(&context.adapter.get_info()) else {
        eprintln!("skipping: the adapter is not Vulkan's, which alone has a pipeline cache");
        return None;
    };
    if !context
        .adapter
        .features()
        .contains(wgpu::Features::PIPELINE_CACHE)
    {
        eprintln!("skipping: the Vulkan adapter offers no pipeline cache");
        return None;
    }
    // SAFETY: the tests put under the pipeline cache's name only what the
    // engine saved, an empty value, bytes that are not an envelope, or an
    // envelope whose digest no longer matches its payload; `decode` refuses
    // all but the first.
    pollster::block_on(unsafe {
        context.load_pipeline_cache(std::sync::Arc::new(storage.clone()))
    });
    assert!(
        context.is_pipeline_cache_seeded().is_some(),
        "a device on an adapter that offers PIPELINE_CACHE asks for it and keeps a cache"
    );
    Some((context, key))
}

/// A stored value that is not this adapter's cache (a real envelope with
/// a payload byte flipped, which wgpu itself would take, since it checks
/// only its own header) is never handed to wgpu: the context starts
/// cold, the value is emptied at once so no later launch reads it, and
/// the context renders.
///
/// Red-check: skip the envelope's digest check in `decode` and the cache
/// is created from the flipped bytes (seeded); drop `empty` from
/// `PipelineStore::load` and the corrupt value stays.
#[test]
#[cfg(not(target_arch = "wasm32"))]
fn a_corrupt_stored_pipeline_cache_is_emptied_and_the_context_starts_cold() {
    use crate::{
        device::pipeline_device::KeptCode,
        pipelines::store::{PIPELINE_CACHE, encode},
    };

    let storage = flui_platform::testing::MemoryStorage::new();
    // A payload wgpu's own header check accepts: data a cache returned.
    let Some((probe, key)) = cached_context_or_skip(&flui_platform::testing::MemoryStorage::new())
    else {
        return;
    };
    let Some(KeptCode::Driver(cache)) = probe
        .pipeline_store
        .as_ref()
        .map(crate::pipelines::store::PipelineStore::code)
    else {
        panic!("a Vulkan context keeps its driver's cache");
    };
    let payload = cache
        .get_data()
        .expect("a Vulkan pipeline cache hands out its data");
    drop(probe);
    let mut corrupt = encode(&key, &payload).expect("a cache's data fits an envelope");
    let last = corrupt.len() - 1;
    corrupt[last] ^= 0x01;
    storage.put(&PIPELINE_CACHE, corrupt);

    let Some((context, _)) = cached_context_or_skip(&storage) else {
        panic!("the context is on the probe's adapter");
    };
    assert_eq!(
        context.is_pipeline_cache_seeded(),
        Some(false),
        "it starts cold"
    );
    assert_eq!(
        storage.contents(&PIPELINE_CACHE),
        Some(Vec::new()),
        "the refused value is emptied before anything else is written"
    );
    let (mut executor, sender) = RasterExecutor::new(
        context,
        std::rc::Rc::new(flui_foundation::SystemClock),
        || {},
        || {},
    );
    let slot = attach_rgba(&sender);
    assert_eq!(
        draw_once(&mut executor, &sender, slot),
        FrameStatus::Presented
    );
}

/// The warm-up's threads save the pipeline cache once they have built what
/// was ordered, while the context still runs, as an envelope for this
/// adapter's key.
///
/// Red-check: answer `Next::End` in place of `Next::Save` in the warm-up's
/// `Queue::next` and nothing is stored.
#[test]
#[cfg(not(target_arch = "wasm32"))]
fn a_finished_warm_up_saves_the_pipeline_cache_for_this_adapter() {
    use super::pipeline_warmup::Order;
    use crate::pipelines::store::{PIPELINE_CACHE, decode};

    let storage = flui_platform::testing::MemoryStorage::new();
    let Some((mut context, key)) = cached_context_or_skip(&storage) else {
        return;
    };
    assert_eq!(
        storage.contents(&PIPELINE_CACHE),
        None,
        "nothing stored yet"
    );
    context.order([Order::Presentation(wgpu::TextureFormat::Rgba8Unorm)]);
    context.finish_warmup();
    let stored = storage
        .contents(&PIPELINE_CACHE)
        .expect("the warm-up saved the cache");
    let payload = decode(&key, &stored)
        .expect("the stored value is an envelope for this adapter")
        .expect("the envelope holds the cache's data");
    assert!(
        !payload.is_empty(),
        "wgpu's cache data has a header at least"
    );
}

/// The data one context saved seeds the next context's cache.
///
/// Red-check: create the cache in `PipelineStore::load` without the
/// decoded payload and the next context starts cold.
#[test]
#[cfg(not(target_arch = "wasm32"))]
fn a_saved_pipeline_cache_seeds_the_next_context() {
    use super::pipeline_warmup::Order;

    let storage = flui_platform::testing::MemoryStorage::new();
    let Some((mut first, _)) = cached_context_or_skip(&storage) else {
        return;
    };
    assert_eq!(
        first.is_pipeline_cache_seeded(),
        Some(false),
        "nothing stored yet"
    );
    first.order([Order::Presentation(wgpu::TextureFormat::Rgba8Unorm)]);
    first.finish_warmup();
    drop(first);

    let Some((next, _)) = cached_context_or_skip(&storage) else {
        panic!("the second context is on the same adapter as the first");
    };
    assert_eq!(next.is_pipeline_cache_seeded(), Some(true));
}

/// A device rebuild reseeds the new device's pipeline cache from the last
/// valid payload when the adapter's cache key matches, so the rebuilt
/// context keeps what earlier runs or warm-ups compiled instead of
/// overwriting the stored cache with a cold one.
///
/// Red-check: start `PipelineStore::restart` cold and
/// `is_pipeline_cache_seeded` is `Some(false)`.
#[test]
#[cfg(not(target_arch = "wasm32"))]
fn a_device_rebuild_reseeds_the_pipeline_cache_for_the_same_adapter() {
    let storage = flui_platform::testing::MemoryStorage::new();
    let Some((mut first, _)) = cached_context_or_skip(&storage) else {
        return;
    };
    // The first context's warm-up saves the cache the second is seeded from.
    first.order([crate::gpu_context::pipeline_warmup::Order::Presentation(
        wgpu::TextureFormat::Rgba8Unorm,
    )]);
    first.join_warmup();
    drop(first);
    let Some((context, _)) = cached_context_or_skip(&storage) else {
        panic!("the second context is on the same adapter as the first");
    };
    assert_eq!(context.is_pipeline_cache_seeded(), Some(true));
    let (mut executor, sender) = RasterExecutor::new(
        context,
        std::rc::Rc::new(flui_foundation::SystemClock),
        || {},
        || {},
    );
    let (slot, address, _generation) = attach_rgba(&sender);
    let _ = executor.step();
    executor.backend().lose_device();
    let _ = executor.step();
    executor.backend_mut().await_device_request();
    let _ = executor.step();
    assert_eq!(
        executor.backend().is_pipeline_cache_seeded(),
        Some(true),
        "the new device's cache is reseeded from the retained payload"
    );
    let generation = sender
        .slot_status(slot)
        .expect("the owner holds the slot")
        .required_generation;
    assert_eq!(
        draw_once(&mut executor, &sender, (slot, address, generation)),
        FrameStatus::Presented
    );
}

/// A window closed while its device is asked for is not served by the
/// new device: the install configures the slots left, and the one
/// detached meanwhile has no target on it.
///
/// Red-check: skip `GpuContext::detach` in the backend's `detach`, so the
/// closed slot stays in the context's table, and the install serves it.
#[test]
#[cfg(not(target_arch = "wasm32"))]
fn a_slot_detached_while_its_device_is_requested_is_not_served_by_the_new_device() {
    use crate::device::DeviceHealth;

    let Some(context) = context_or_skip() else {
        return;
    };
    let (mut executor, sender) = RasterExecutor::new(
        context,
        std::rc::Rc::new(flui_foundation::SystemClock),
        || {},
        || {},
    );
    let (closed, _, _) = attach_rgba(&sender);
    let (kept, address, _) = attach_rgba(&sender);
    let _ = executor.step();
    let release = executor.backend_mut().hold_next_device_request();
    executor.backend().lose_device();
    let _ = executor.step();
    let _ = sender
        .send(RasterCommand::Detach { slot: closed })
        .expect("the detach is accepted");
    let _ = executor.step();
    assert!(
        sender.device().health.is_lost(),
        "the window closed while the device was asked for"
    );
    release.send(()).expect("the worker waits for its release");
    executor.backend_mut().await_device_request();
    let _ = executor.step();
    assert_eq!(sender.device().health, DeviceHealth::Healthy);
    assert!(
        executor.backend().read_slot(closed).is_err(),
        "the closed slot has no target on the new device"
    );
    let generation = sender
        .slot_status(kept)
        .expect("the owner holds the slot")
        .required_generation;
    assert_eq!(
        draw_once(&mut executor, &sender, (kept, address, generation)),
        FrameStatus::Presented
    );
}

/// An opacity group over a rect and a glyph: its frame leaves an offscreen
/// texture in the pool, buffers in the buffer pool and glyphs in the atlas.
#[cfg(feature = "testing")]
fn opacity_over_text() -> Scene {
    let mut text = TextPainter::new()
        .with_text(
            TextSpan::new("Hi").with_style(
                TextStyle::new()
                    .with_font_size(16.0)
                    .with_color(Color::BLACK),
            ),
        )
        .with_text_direction(TextDirection::Ltr);
    text.layout(
        &mut flui_painting::TextContext::new(&flui_painting::FontCollection::new()),
        0.0,
        64.0,
    )
    .expect("valid text layout");
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(2.0, 2.0, 32.0, 32.0),
        &Paint::fill(Color::RED),
    );
    text.paint(&mut canvas, Offset::new(4.0, 4.0));
    let mut builder = SceneBuilder::new();
    builder.push_opacity(0.5);
    builder.add_picture(canvas.finish());
    builder.pop();
    builder.build()
}

#[cfg(feature = "testing")]
fn render_opacity_over_text(context: &mut GpuContext, slot: SlotId) {
    use crate::executor::RasterBackend;

    context
        .render(
            slot,
            drawn_frame(),
            &opacity_over_text(),
            DamageRegion::Full(flui_layer::FullReason::FirstFrame),
            flui_layer::TrackTime::REST,
        )
        .expect("the slot renders");
}

/// Hiding every slot gives the pooled offscreen textures and buffers back
/// while the glyph atlas stays, and a slot shown again warms the pool again.
///
/// Red-check: leave the return out of the drop of `PooledTexture` and the
/// pool holds no texture after the frame; drop the
/// reclaim from `set_visibility` and hiding both slots keeps them.
#[cfg(feature = "testing")]
#[test]
fn hiding_all_slots_reclaims_transient_scratch_while_preserving_glyph_atlas() {
    use crate::executor::{RasterBackend, SlotMint, SlotVisibility};

    let Some(mut context) = context_or_skip() else {
        return;
    };
    let mut mint = SlotMint::default();
    let first = mint.mint().expect("first slot");
    let second = mint.mint().expect("second slot");
    context
        .attach_offscreen(first, (64, 64), wgpu::TextureFormat::Rgba8Unorm)
        .expect("first attaches");
    context
        .attach_offscreen(second, (64, 64), wgpu::TextureFormat::Rgba8Unorm)
        .expect("second attaches");
    render_opacity_over_text(&mut context, first);

    let scratch_before = context.transient_scratch_bytes().expect("painter built");
    let (textures, buffers) = scratch_before;
    let glyph_before = context
        .glyph_atlas_occupancy_permille()
        .expect("painter built");
    assert!(
        textures > 0,
        "the opacity layer's texture went back to the pool"
    );
    assert!(buffers > 0, "the buffer pool holds the frame's buffers");
    assert!(glyph_before > 0, "glyph atlas holds shaped glyphs");

    // Hiding one slot while another remains shown keeps transient pools warm.
    context.set_visibility(first, SlotVisibility::Hidden);
    assert_eq!(context.transient_scratch_bytes(), Some(scratch_before));

    // Once all slots are hidden the pools are empty, while the glyph atlas
    // stays populated for instant restore.
    context.set_visibility(second, SlotVisibility::Hidden);
    assert_eq!(context.transient_scratch_bytes(), Some((0, 0)));
    assert_eq!(
        context.glyph_atlas_occupancy_permille(),
        Some(glyph_before),
        "glyph atlas preserved while windows are hidden"
    );

    // Shown again, the next frame refills the pool.
    context.set_visibility(first, SlotVisibility::Shown);
    render_opacity_over_text(&mut context, first);
    let (textures, _) = context.transient_scratch_bytes().expect("painter kept");
    assert!(textures > 0, "a shown slot's frame pools its texture again");
}

/// The transient reclaim an idle executor asks for gives the pooled offscreen
/// textures and buffers back while every slot stays shown, and keeps what a
/// frame would rebuild: the glyph atlas, and the recordings, which the next
/// frame replays to the same pixels.
///
/// Red-check: drop the painter's `release_transient` from
/// `GpuContext::reclaim_transient` and the pools stay full; reclaim at
/// `Critical` in its place and the next frame records its chunk again.
#[cfg(feature = "testing")]
#[test]
fn an_idle_reclaim_empties_the_transient_pools_and_the_next_frame_replays() {
    use crate::executor::{RasterBackend, SlotMint};

    let Some(mut context) = context_or_skip() else {
        return;
    };
    let mut mint = SlotMint::default();
    let layered = mint.mint().expect("a slot id");
    let recorded = mint.mint().expect("a slot id");
    for slot in [layered, recorded] {
        context
            .attach_offscreen(slot, (64, 64), wgpu::TextureFormat::Rgba8Unorm)
            .expect("the slot attaches");
    }
    let scene = one_chunk_scene();
    let draw_chunk = |context: &mut GpuContext| {
        context
            .render(
                recorded,
                drawn_frame(),
                &scene,
                DamageRegion::Full(flui_layer::FullReason::FirstFrame),
                flui_layer::TrackTime::REST,
            )
            .expect("the slot draws");
        let counters = context.slot_counters(recorded);
        (counters.chunks_recorded, counters.recording_cache_hits)
    };
    for _ in 0..crate::record::cache::admission::DRAWS_TO_ADMIT {
        let _admitted = draw_chunk(&mut context);
    }
    assert_eq!(draw_chunk(&mut context), (0, 1), "the chunk replays");
    let pixels = context.read_slot(recorded).expect("readback");
    render_opacity_over_text(&mut context, layered);
    let (textures, buffers) = context.transient_scratch_bytes().expect("painter built");
    assert!(
        textures > 0,
        "the opacity layer's texture went back to the pool"
    );
    assert!(buffers > 0, "the buffer pool holds the frame's buffers");
    let glyphs = context
        .glyph_atlas_occupancy_permille()
        .expect("painter built");
    assert!(glyphs > 0, "glyph atlas holds shaped glyphs");

    RasterBackend::reclaim_transient(&mut context);
    assert_eq!(context.transient_scratch_bytes(), Some((0, 0)));
    assert_eq!(
        context.glyph_atlas_occupancy_permille(),
        Some(glyphs),
        "the glyph atlas stays"
    );

    assert_eq!(
        draw_chunk(&mut context),
        (0, 1),
        "the frame after the reclaim replays what it recorded before"
    );
    assert_eq!(
        context.read_slot(recorded).expect("readback"),
        pixels,
        "and draws the same pixels"
    );
    render_opacity_over_text(&mut context, layered);
    let (textures, _) = context.transient_scratch_bytes().expect("painter kept");
    assert!(textures > 0, "the next frame refills the pool");
}

/// The last shown slot detached leaves only hidden slots, which reclaims the
/// pools as hiding it would; a slot attached hidden counts as hidden.
///
/// Red-check: drop the reclaim from `GpuContext::detach` and the pools stay
/// full after the detach; attach every offscreen slot shown whatever its
/// configuration and hiding the last shown slot keeps them.
#[cfg(feature = "testing")]
#[test]
fn a_detach_or_a_hidden_attach_leaving_no_shown_slot_reclaims_transient_scratch() {
    use flui_foundation::geometry::DeviceSize;

    use crate::executor::{RasterBackend, SlotMint, SlotTarget, SlotVisibility};

    let Some(mut context) = context_or_skip() else {
        return;
    };
    let mut mint = SlotMint::default();
    let shown = mint.mint().expect("shown slot");
    let hidden = mint.mint().expect("hidden slot");
    context
        .attach_offscreen(shown, (64, 64), wgpu::TextureFormat::Rgba8Unorm)
        .expect("the shown slot attaches");
    context
        .attach_offscreen(hidden, (64, 64), wgpu::TextureFormat::Rgba8Unorm)
        .expect("the hidden slot attaches");
    context.set_visibility(hidden, SlotVisibility::Hidden);
    render_opacity_over_text(&mut context, shown);
    let (textures, _) = context.transient_scratch_bytes().expect("painter built");
    assert!(textures > 0, "the frame pooled its texture");

    assert!(context.detach(shown), "the shown slot detaches");
    assert_eq!(
        context.transient_scratch_bytes(),
        Some((0, 0)),
        "only a hidden slot is left"
    );

    // A slot shown again draws; a third attached hidden is not shown, so
    // hiding the drawn one leaves none.
    context.set_visibility(hidden, SlotVisibility::Shown);
    render_opacity_over_text(&mut context, hidden);
    let attached_hidden = mint.mint().expect("third slot");
    RasterBackend::attach(
        &mut context,
        attached_hidden,
        SlotTarget::Offscreen {
            size: DeviceSize::new(64, 64),
            format: wgpu::TextureFormat::Rgba8Unorm,
        },
        SlotConfig::new().visibility(SlotVisibility::Hidden),
    )
    .expect("the hidden slot attaches");
    let (textures, _) = context.transient_scratch_bytes().expect("painter kept");
    assert!(textures > 0, "attaching a hidden slot reclaims nothing");
    context.set_visibility(hidden, SlotVisibility::Hidden);
    assert_eq!(context.transient_scratch_bytes(), Some((0, 0)));
}

/// A detach that unwinds after the slot's target is released, where
/// dropping its kept textures or its recordings can panic, leaves the window's
/// surface dropped and the slot gone: the executor reports the slot detached
/// even when the backend's detach panics, and the host may then destroy the
/// window the surface presents to.
///
/// Red-check: take the slot's record out of the table after the injected
/// panic and the surface still holds the window, and the slot stays attached.
#[cfg(feature = "testing")]
#[test]
fn a_detach_that_unwinds_has_released_the_slots_surface() {
    use std::sync::Arc;

    use flui_foundation::panic::{FirstPanic, discard_payload};

    use crate::{
        executor::SlotMint,
        surface::slot::WindowSlot,
        testing::{FakeWindow, ScriptedAcquire},
    };

    let (mut context, factory) = noop_context();
    let window = Arc::new(FakeWindow::new(7));
    let surface = factory
        .create(Arc::clone(&window) as Arc<dyn flui_platform::SurfaceTarget>)
        .expect("the no-op backend makes a surface for any window");
    let slot = SlotMint::default().mint().expect("a slot id");
    context
        .insert(
            slot,
            super::ContextSlot::Window(Box::new(WindowSlot::configured_without_capabilities(
                surface,
                (32, 16),
                ScriptedAcquire::Timeout,
            ))),
        )
        .expect("the slot's index is free");
    assert!(
        Arc::strong_count(&window) > 1,
        "the slot's surface holds the window"
    );

    let scene = flui_layer::Scene::default();
    assert!(
        context
            .lineages
            .draws(slot, Some(scene.version()))
            .is_none(),
        "the slot draws its first lineage"
    );

    context.panic_in_next_detach();
    let mut caught = FirstPanic::new();
    assert!(
        caught.contain(|| context.detach(slot)).is_none(),
        "the injected panic unwound the detach"
    );
    if let Some(payload) = caught.into_payload() {
        discard_payload(payload);
    }
    assert_eq!(
        Arc::strong_count(&window),
        1,
        "no surface of the slot holds the window"
    );
    assert!(context.window_slot(slot).is_none(), "the slot is gone");
    assert!(
        context.lineages.draws(slot, None).is_none(),
        "the steps after the one that unwound ran: the slot draws no lineage"
    );
    assert!(!context.detach(slot), "a second detach finds nothing");
}

/// A record is reached only by the id it is held under: an id of the same
/// index from another generation reads, takes and replaces nothing.
#[test]
fn a_stale_slot_id_reaches_no_record() {
    use flui_foundation::generation::Generation;

    let offscreen = || {
        super::ContextSlot::Offscreen(Box::new(super::OffscreenSlot::new(
            None,
            wgpu::TextureFormat::Rgba8Unorm,
            (8, 8),
        )))
    };
    let held = SlotId::new_gen(3, Generation::FIRST);
    let stale = SlotId::new_gen(
        3,
        Generation::FIRST
            .next()
            .expect("the first generation has a next"),
    );
    let mut table = super::SlotTable::default();
    assert!(table.insert(held, offscreen()));
    table
        .get_mut(held)
        .expect("the held id reads its record")
        .unread_counters = Some(crate::frame::protocol::RasterCounters::default());

    assert!(table.get(stale).is_none());
    assert!(table.get_mut(stale).is_none());
    assert!(table.remove(stale).is_none());
    assert!(
        !table.insert(stale, offscreen()),
        "the index holds the other generation's slot"
    );
    let record = table.remove(held).expect("the held id takes its record");
    assert!(
        record.unread_counters.is_some(),
        "the record keeps what its slot was given"
    );
    assert!(table.get(held).is_none(), "taken once");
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

/// Send `slot` a frame of `scene`, turn the executor and answer what the
/// frame settled as.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn draw_settled(
    executor: &mut RasterExecutor<GpuContext>,
    sender: &crate::executor::RasterSender,
    (slot, address, generation): (SlotId, PresentationAddress, SurfaceGeneration),
    scene: Scene,
) -> crate::executor::FrameOutcome {
    sender
        .send(frame(slot, address, generation, scene))
        .expect("the frame is accepted");
    let _ = executor.step();
    let mut settled = Vec::new();
    sender.drain_outcomes(slot, &mut settled);
    assert_eq!(settled.len(), 1, "the frame settles once");
    settled.remove(0)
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

/// A reclaim hands the filter transients and clip masks a frame left held
/// back to the layer texture pool before it trims the pool, so the pool ends
/// empty: on a critical reclaim and on the one when every slot is hidden.
///
/// Red-check: run the ledger's eviction in `FramePainter::reclaim` or
/// `release_transient` before `return_frame_textures` and the critical or
/// transient case keeps idle textures.
#[cfg(feature = "testing")]
#[test]
fn a_reclaim_empties_the_layer_pool_of_the_textures_a_frame_left_held() {
    use flui_foundation::memory::MemoryPressureLevel;

    use crate::executor::{RasterBackend, SlotMint, SlotVisibility};

    let Some(mut context) = context_or_skip() else {
        return;
    };
    let mut mint = SlotMint::default();
    let slot = mint.mint().expect("a slot id");
    context
        .attach_offscreen(slot, (64, 64), wgpu::TextureFormat::Rgba8Unorm)
        .expect("the slot attaches");

    render_opacity_over_text(&mut context, slot);
    context
        .painter
        .as_mut()
        .expect("the frame built the painter")
        .hold_frame_textures();
    RasterBackend::reclaim(&mut context, MemoryPressureLevel::Critical);
    assert_eq!(
        context
            .transient_scratch_bytes()
            .map(|(textures, _)| textures),
        Some(0),
        "a critical reclaim leaves no idle texture"
    );

    render_opacity_over_text(&mut context, slot);
    context
        .painter
        .as_mut()
        .expect("the painter is kept")
        .hold_frame_textures();
    context.set_visibility(slot, SlotVisibility::Hidden);
    assert_eq!(
        context
            .transient_scratch_bytes()
            .map(|(textures, _)| textures),
        Some(0),
        "hiding every slot leaves no idle texture"
    );

    context.set_visibility(slot, SlotVisibility::Shown);
    render_opacity_over_text(&mut context, slot);
    context
        .painter
        .as_mut()
        .expect("the painter is kept")
        .hold_frame_textures();
    assert!(context.detach(slot), "detaching the last slot succeeds");
    assert_eq!(
        context
            .transient_scratch_bytes()
            .map(|(textures, _)| textures),
        Some(0),
        "detaching the last slot also reclaims transient pools"
    );
    assert!(
        std::mem::size_of::<GpuContext>() < 4096,
        "GpuContext stays compact on the stack with boxed FramePainter (got {} B)",
        std::mem::size_of::<GpuContext>()
    );
}

/// A layer that follows a track is drawn at the track's value at the time the backend is told
/// to sample (ADR-0439 §3): a card on a translation track stands where the track has it at the
/// start, mid-flight and at rest, and a card under an opacity track is drawn at the track's
/// alpha. The expected places come from `TransformLayer::sample`, the matrix the hit test of
/// `flui-rendering` reads, not from the painter.
#[cfg(feature = "testing")]
#[test]
fn a_tracked_layer_is_drawn_at_its_tracks_value_at_the_sampled_time() {
    use std::time::Duration;

    use flui_foundation::geometry::Matrix4;
    use flui_layer::{
        CubicBezier, CubicBezierTrack, MotionTrack, OpacityLayer, TrackTime, TransformLayer,
        TransformTrack,
    };

    use crate::executor::{RasterBackend, SlotMint};

    const SIDE: u32 = 64;
    const CARD: f64 = 8.0;
    let Some(mut context) = context_or_skip() else {
        return;
    };
    let slot = SlotMint::default().mint().expect("a slot id");
    context
        .attach_offscreen(slot, (SIDE, SIDE), wgpu::TextureFormat::Rgba8Unorm)
        .expect("the slot attaches");
    let start = TrackTime::from_nanos(5_000_000_000);
    let flight = Duration::from_millis(100);
    let linear = |from: f64, to: f64| {
        MotionTrack::from(
            CubicBezierTrack::try_new(CubicBezier::LINEAR, start, flight, from, to)
                .expect("a track"),
        )
    };
    let card = || {
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, CARD, CARD),
            &Paint::fill(Color::RED),
        );
        canvas.finish()
    };
    let pixel = |pixels: &[u8], x: f64, y: f64| -> [u8; 4] {
        let index = ((y as u32 * SIDE + x as u32) * 4) as usize;
        [
            pixels[index],
            pixels[index + 1],
            pixels[index + 2],
            pixels[index + 3],
        ]
    };
    let mut draw = |scene: &Scene, at: TrackTime| {
        context
            .render(
                slot,
                drawn_frame(),
                scene,
                DamageRegion::Full(flui_layer::FullReason::FirstFrame),
                at,
            )
            .expect("the slot draws");
        context.read_slot(slot).expect("readback")
    };
    let times = [
        start,
        start.saturating_add(flight / 2),
        start.saturating_add(flight),
        TrackTime::REST,
    ];

    // A translation from (0, 0) to (40, 24).
    let moving = TransformLayer::tracked(
        Matrix4::IDENTITY,
        TransformTrack::translation(linear(0.0, 40.0), linear(0.0, 24.0)),
    );
    let mut builder = SceneBuilder::new();
    builder.push_transform(moving.clone());
    builder.add_picture(card());
    let scene = builder.build();
    let background = pixel(&draw(&scene, start), 60.0, 60.0);
    let mut corners = Vec::new();
    for at in times {
        let pixels = draw(&scene, at);
        let (matrix, _motion) = moving.sample(at);
        let (left, top) = matrix.transform_point(0.0, 0.0);
        corners.push((left, top));
        let inside = pixel(&pixels, left + CARD / 2.0, top + CARD / 2.0);
        assert!(
            inside[0] > 200 && inside[1] < 64 && inside[2] < 64,
            "the card is drawn at ({left}, {top}): {inside:?}"
        );
        for (x, y) in [(left - 2.0, top + 4.0), (left + CARD + 2.0, top + 4.0)] {
            if x < 0.0 {
                continue;
            }
            assert_eq!(
                pixel(&pixels, x, y),
                background,
                "nothing is drawn beside the card at ({x}, {y})"
            );
        }
    }
    assert_eq!(
        corners,
        [(0.0, 0.0), (20.0, 12.0), (40.0, 24.0), (40.0, 24.0)],
        "the track's places at the start, mid-flight, at its end and at rest"
    );

    // An alpha from 1 to 0.
    let mut builder = SceneBuilder::new();
    builder.push(OpacityLayer::tracked(
        linear(1.0, 0.0),
        Offset::new(0.0, 0.0),
    ));
    builder.add_picture(card());
    let scene = builder.build();
    let [opaque, half, clear, rest] = times.map(|at| pixel(&draw(&scene, at), 4.0, 4.0));
    assert!(opaque[0] > 200 && opaque[1] < 64, "{opaque:?}");
    assert_eq!((clear, rest), (background, background));
    // Mid-flight the card is half there: every channel the fade moves stands well between its
    // ends, whatever the slot clears to.
    for channel in 0..4 {
        let (from, to, mid) = (
            i32::from(opaque[channel]),
            i32::from(clear[channel]),
            i32::from(half[channel]),
        );
        if (from - to).abs() > 100 {
            assert!(
                (mid - from).abs() > 30 && (mid - to).abs() > 30,
                "channel {channel}: {opaque:?} -> {half:?} -> {clear:?}"
            );
        }
    }
    assert_ne!(opaque, clear, "the fade is visible");
}

/// A window's frames clear to its scene's background as its surface can
/// show it (ADR-0469 §2, §3): a slot attached for a material asks its surface
/// for premultiplied alpha and clears a transparent background to alpha 0;
/// a slot that cannot show one clears to the fallback colour and logs
/// `background_downgraded` once per attached surface, again after a release.
///
/// Red-check: pass `false` for the material in `WindowSlot::configure`, or
/// the default background in `WindowSlot::present`, and the material window
/// clears to white; drop the reset of the warning in `WindowSlot::release`
/// and the surface attached again stays silent.
#[cfg(feature = "testing")]
#[test]
fn a_window_clears_its_frames_to_the_background_its_surface_can_show() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use flui_layer::{SceneBackground, SceneOwner, SurfaceKey};
    use flui_painting::styling::OpaqueColor;
    use wgpu::CompositeAlphaMode::{Opaque, PreMultiplied};

    use crate::surface::slot::{SurfaceOffer, WindowSlot};
    use crate::testing::{FakeWindow, ScriptedAcquire};

    let offer = |alpha_modes: Vec<wgpu::CompositeAlphaMode>| {
        let format = wgpu::TextureFormat::Bgra8Unorm;
        Some(Arc::new(SurfaceOffer {
            capabilities: wgpu::SurfaceCapabilities {
                formats: vec![format],
                format_capabilities: vec![wgpu::SurfaceFormatCapabilities {
                    format,
                    color_spaces: wgpu::SurfaceColorSpaces::SRGB,
                }],
                present_modes: vec![wgpu::PresentMode::Fifo],
                alpha_modes,
                usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
            },
            hdr: wgpu::DisplayHdrInfo::default(),
            working_renderable: true,
        }))
    };
    let transparent = {
        let mut owner = SceneOwner::new();
        owner
            .writer()
            .set_background(SceneBackground::for_window(OpaqueColor::BLACK, true));
        owner
            .apply(SurfaceKey {
                size: (32, 16),
                generation: SurfaceGeneration::ZERO,
            })
            .expect("a background is a patch");
        Scene::from_version(owner.current().clone())
    };

    // The page of a popup lies on nothing, whatever its window clears to.
    let page = flui_foundation::IdMint::new().next().expect("an id");
    let ratio = flui_foundation::geometry::DevicePixelRatio::ONE;
    let opaque = SceneOwner::new();
    let popup = Scene::of_popup(
        opaque.current().clone(),
        flui_layer::PopupView::new(page, ratio),
    );

    for (material, alpha_modes, chosen, cleared, warnings, scene) in [
        (
            true,
            vec![Opaque, PreMultiplied],
            PreMultiplied,
            [0.0; 4],
            0,
            &transparent,
        ),
        (
            false,
            vec![Opaque, PreMultiplied],
            Opaque,
            [0.0, 0.0, 0.0, 1.0],
            2,
            &transparent,
        ),
        (
            true,
            vec![Opaque, PreMultiplied],
            PreMultiplied,
            [0.0; 4],
            0,
            &popup,
        ),
    ] {
        let (mut context, factory) = noop_context();
        let shown = Arc::new(FakeWindow::new(7));
        let window = WindowSlot::configured_without_capabilities(
            factory
                .create(Arc::<FakeWindow>::clone(&shown))
                .expect("the no-op backend makes a surface for any window"),
            (32, 16),
            ScriptedAcquire::Success,
        );
        let mut window = if material {
            window.showing_material()
        } else {
            window
        };
        window.offered = offer(alpha_modes);
        let slot = crate::executor::SlotMint::default()
            .mint()
            .expect("a slot id");
        context
            .insert(slot, super::ContextSlot::Window(Box::new(window)))
            .expect("the slot's index is free");

        let count = Arc::new(AtomicUsize::new(0));
        let subscriber =
            crate::tests::support::EventCounter::new("background_downgraded", Arc::clone(&count));
        let mut frame = drawn_frame();
        let clears = tracing::subscriber::with_default(subscriber, || {
            let mut clears = Vec::new();
            for _surface in 0..2 {
                // Attaching a surface configures it for the slot.
                let surface = factory
                    .create(Arc::<FakeWindow>::clone(&shown))
                    .expect("a surface");
                let (window, gpu) = context.window_slot(slot).expect("the window slot");
                window
                    .restore_unchecked(&gpu, surface)
                    .expect("the surface configures");
                assert_eq!(
                    window.configured_alpha_mode(),
                    Some(chosen),
                    "material: {material}"
                );
                for _ in 0..2 {
                    let (answered, _) = window_frame(
                        &mut context,
                        slot,
                        frame,
                        scene,
                        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
                    );
                    assert!(answered.is_ok(), "{answered:?}");
                    frame = frame_after(frame);
                }
                let (window, _) = context.window_slot(slot).expect("the window slot");
                clears.extend(window.take_presented_clears());
            }
            clears
        });
        assert_eq!(
            clears
                .iter()
                .map(|clear| clear.rgba())
                .collect::<Vec<[f32; 4]>>(),
            vec![cleared; 4],
            "material: {material}"
        );
        assert_eq!(
            count.load(Ordering::Relaxed),
            warnings,
            "material: {material}: once per attached surface"
        );
    }
}
