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

#[cfg(feature = "testing")]
mod native_views;
#[cfg(not(target_arch = "wasm32"))]
mod pipelines;
#[cfg(feature = "testing")]
mod reclaim;
mod reports;
#[cfg(feature = "testing")]
mod swap_chains;
#[cfg(feature = "testing")]
mod window_frames;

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
        .apply(flui_layer::SurfaceKey::new(
            (32, 32),
            SurfaceGeneration::ZERO,
        ))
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
/// Red-check: build a painter for every frame instead of sharing the context's and the
/// glyph atlas count grows.
///
/// ```diff
/// src/gpu_context/warmup.rs
/// +        self.painter = None;
///          if self.painter.is_none() {
/// ```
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
/// Red-check: drop the pipelines with the painter in `GpuContext::drop_torn_painter` and
/// the next painter builds them again.
///
/// ```diff
/// src/gpu_context/warmup.rs
///          self.painter_reports.gather(&mut painter);
/// +        self.domain.pipeline_table().forget();
/// ```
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
///
/// ```diff
/// src/executor/draw.rs
///              Some(payload) => {
/// -                shared.note_painter_reset();
/// ```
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
/// Red-check: keep the old painter across the rebuild and the frames on the new device
/// still settle `DeviceLost` through the old device's painter.
///
/// ```diff
/// src/gpu_context/rebuild.rs
/// -        self.painter = None;
/// ```
///
/// Red-check: skip the new generation in the executor's rebuild and the frames stamped before it
/// render.
///
/// ```diff
/// src/executor.rs
///              // A window slot that never had a size has no frame to refuse.
///              if state.generation != SurfaceGeneration::ZERO {
/// -                state.generation = state.generation.next();
/// ```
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
/// Red-check: skip lending the slot's textures to the shared painter in `lend_textures`
/// and no frame can draw its texture.
///
/// ```diff
/// src/gpu_context/textures.rs
/// +        return None;
///          let mut lent = self.slots.textures_mut(slot)?.lend(&self.domain);
/// ```
///
/// Red-check: skip the re-upload in `KeptTextures::prepare` and the frames after the
/// rebuild fail.
///
/// ```diff
/// src/resources/external_textures.rs
///              refused_logged.clear();
/// +            drawn.clear();
/// ```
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
/// one, also while the frame that brings them waits for its place in the turn, and on a rebuilt
/// device. Its detach leaves them where they are, and the other's
/// takes them.
///
/// Red-check: leave `apply_lent_textures` out of a turn and the first draw finds no image.
///
/// ```diff
/// src/executor/turn.rs
/// -            turn.apply_lent_textures(lender, &inbox);
/// ```
///
/// Red-check: keep `SlotTable::texture_owner` out of `lend_textures` and no draw finds one.
///
/// ```diff
/// src/gpu_context/textures.rs
/// -        let mut lent = self.slots.textures_mut(slot)?.lend(&self.domain);
/// +        let mut lent = self.slots.get_mut(slot)?.textures.as_mut()?.lend(&self.domain);
/// ```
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
/// Red-check: lend by swapping the slot's registry with the painter's, leaving the
/// painter's empty one in the slot, and the next frame cannot find the texture.
///
/// ```diff
/// src/gpu_context/textures.rs
/// -        let mut lent = self.slots.textures_mut(slot)?.lend(&self.domain);
/// -        painter.swap_external_textures(&mut lent);
/// -        Some(lent)
/// +        let kept = self.slots.textures_mut(slot)?;
/// +        let mut lent = kept.lend(&self.domain);
/// +        painter.swap_external_textures(&mut lent);
/// +        kept.take_back(lent);
/// +        Some(ExternalTextureRegistry::new(&self.domain))
/// @@
/// -        if let Some(mut registry) = own {
/// -            painter.swap_external_textures(&mut registry);
/// -            if let Some(kept) = self.slots.textures_mut(slot) {
/// +        if own.is_some() {
/// +            if let Some(kept) = self.slots.textures_mut(slot) {
/// +                let mut registry = kept.lend(&self.domain);
/// +                painter.swap_external_textures(&mut registry);
/// ```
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
/// Red-check: upload each frame as it is applied and the hidden slot's frames reach the
/// queue: nothing is left to upload while it is hidden.
///
/// ```diff
/// src/gpu_context/textures.rs
/// -        record
/// -            .textures
/// -            .get_or_insert_default()
/// -            .apply(&self.domain, updates)
/// +        let kept = record.textures.get_or_insert_default();
/// +        let applied = kept.apply(&self.domain, updates);
/// +        let _ = kept.prepare(&self.domain);
/// +        applied
/// ```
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
/// Red-check: drop the flush from the unwound exit of `GpuContext::draw_slot` and no flush
/// is counted.
///
/// ```diff
/// src/gpu_context/draw.rs
/// -                clean &= caught.contain(|| self.flush_texture_writes()).is_some();
/// ```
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
/// Red-check: drop the torn painter outside `caught` in `GpuContext::drop_torn_painter`
/// and the cleanup's panic unwinds out of the frame, discarding the frame's: the record
/// holds the cleanup's.
///
/// ```diff
/// src/gpu_context/warmup.rs
/// -        let dropped = caught.contain(|| {
/// -            drop(painter);
/// -            #[cfg(test)]
/// -            assert!(!cleanup_panics, "injected panic dropping a torn painter");
/// -        });
/// -        dropped.is_some()
/// +        drop(painter);
/// +        #[cfg(test)]
/// +        assert!(!cleanup_panics, "injected panic dropping a torn painter");
/// +        true
/// ```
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
        surface::{configuration::SurfaceOffer, slot::WindowSlot},
    };

    let under_test = noop_context_with_a_window(|surface| {
        let mut window = WindowSlot::configured_without_capabilities(surface, size, answers);
        let format = wgpu::TextureFormat::Bgra8Unorm;
        window.doubles.offered = Some(Arc::new(SurfaceOffer {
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

/// A window closed while its device is asked for is not served by the
/// new device: the install configures the slots left, and the one
/// detached meanwhile has no target on it.
///
/// Red-check: skip `GpuContext::detach` in the backend's `detach`, so the closed slot
/// stays in the context's table, and the install serves it.
///
/// ```diff
/// src/gpu_context.rs
/// -        Self::detach(self, slot);
/// ```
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
