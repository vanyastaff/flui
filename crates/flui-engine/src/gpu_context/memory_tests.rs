//! The context's side of the memory ledger (ADR-0461): the draw clock, the
//! pass of a frame that ends before its content, the application's budget
//! across every painter the context builds, and what memory pressure takes
//! of the windows' retained images.

use flui_foundation::memory::MemoryPressureLevel;
use flui_foundation::{EngineMemory, FrameStamp, MemoryHolderKind};
use flui_layer::DamageRegion;

use super::GpuContext;
use super::tests::{
    drawn_frame, frame_after, noop_context, noop_context_with_a_scripted_window, square_and_glyph,
    window_frame,
};
use crate::executor::{PresentOutcome, RasterBackend, SlotId, SlotMint, SlotVisibility};
use crate::resources::texture_pool::IDLE_EVICTION_DRAWS;
use crate::testing::ScriptedAcquire;

const FULL: DamageRegion = DamageRegion::Full(flui_layer::FullReason::FirstFrame);

/// Puts an idle 16 × 16 texture in the layer pool of `context`'s painter, at
/// the painter's current draw.
fn park_an_idle_layer_texture(context: &mut GpuContext) {
    let pool = context
        .painter
        .as_mut()
        .expect("a frame built the painter")
        .resources_mut()
        .layer_texture_pool_mut();
    let texture = pool.acquire(16, 16, wgpu::TextureFormat::Rgba8Unorm);
    pool.release(texture);
    assert!(pool.idle_bytes() > 0, "the texture waits in the pool");
}

/// The layer pool's bytes once `context`'s submissions completed: an evicted
/// texture stays counted until the work that may read it is done.
fn completed_layer_textures(context: &mut GpuContext) -> u64 {
    context
        .domain
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("the submissions complete");
    context.memory().holder(MemoryHolderKind::LayerTextures)
}

/// The tick of the painter's draw clock.
fn draw_tick(context: &mut GpuContext) -> u64 {
    context
        .painter
        .as_mut()
        .expect("a frame built the painter")
        .memory_mut()
        .tick()
        .count()
}

/// A window frame that owes nothing ends before its content and never reaches
/// `finish_frame`; it is still a draw, and its memory pass runs, so an idle
/// layer texture ages out over frames that each answer `NoDamage`.
///
/// Red-check: drop the memory pass `GpuContext::draw_window` runs for a frame
/// that did not present, and the texture stays in the pool.
#[test]
fn a_window_whose_frames_end_with_no_damage_still_ages_its_entries() {
    let (mut context, slot, _window, _refused) =
        noop_context_with_a_scripted_window(ScriptedAcquire::Success);
    let scene = square_and_glyph();
    let mut frame = drawn_frame();
    let (answered, _) = window_frame(&mut context, slot, frame, &scene, FULL);
    assert!(
        matches!(answered, Ok(PresentOutcome::Presented)),
        "{answered:?}"
    );
    park_an_idle_layer_texture(&mut context);

    for _ in 0..=IDLE_EVICTION_DRAWS {
        frame = frame_after(frame);
        let (answered, _) =
            window_frame(&mut context, slot, frame, &scene, DamageRegion::Unchanged);
        assert!(
            matches!(answered, Ok(PresentOutcome::NoDamage)),
            "{answered:?}"
        );
    }

    assert_eq!(
        completed_layer_textures(&mut context),
        0,
        "the idle texture aged out over frames with no damage"
    );
}

/// The frames of one executor turn are one draw, however many slots it
/// draws, so two windows age an entry as fast as one; a context no executor
/// drives counts each frame.
///
/// Red-check: advance the clock on every frame in `GpuContext::begin_draw`
/// and the turn of two frames moves it twice.
#[test]
fn the_slots_one_turn_draws_share_one_draw_tick() {
    let (mut context, _factory) = noop_context();
    let mut mint = SlotMint::default();
    let slots = [
        mint.mint().expect("a slot id"),
        mint.mint().expect("a slot id"),
    ];
    for slot in slots {
        context
            .attach_offscreen(slot, (16, 16), wgpu::TextureFormat::Rgba8Unorm)
            .expect("the slot attaches");
    }
    let scene = square_and_glyph();
    let draw = |context: &mut GpuContext, slot| {
        context
            .render(
                slot,
                drawn_frame(),
                &scene,
                FULL,
                flui_layer::TrackTime::REST,
            )
            .expect("the slot draws");
    };
    draw(&mut context, slots[0]);
    draw(&mut context, slots[1]);
    let before = draw_tick(&mut context);
    assert_eq!(before, 2, "without an executor each frame is a draw");

    RasterBackend::begin_turn(&mut context);
    draw(&mut context, slots[0]);
    draw(&mut context, slots[1]);
    assert_eq!(draw_tick(&mut context), before + 1, "one turn, one draw");

    RasterBackend::begin_turn(&mut context);
    assert_eq!(
        draw_tick(&mut context),
        before + 1,
        "a turn that draws nothing moves no clock"
    );
    draw(&mut context, slots[1]);
    assert_eq!(draw_tick(&mut context), before + 2);
}

/// The application's budget is the context's, so every painter it builds
/// takes it: the first, the one after a panicked frame, the one after a
/// rebuilt device and the one after an adopted device.
///
/// Red-check: drop `set_explicit_budget` from `GpuContext::take_painter` and
/// the painter built on the rebuilt device reports the derived budget.
#[test]
fn a_device_rebuild_keeps_the_applications_memory_budget() {
    const BUDGET: u64 = 48 * 1024 * 1024;
    let (mut context, _factory) = noop_context();
    let slot = SlotMint::default().mint().expect("a slot id");
    let scene = square_and_glyph();
    let draw = |context: &mut GpuContext| {
        context
            .attach_offscreen(slot, (16, 16), wgpu::TextureFormat::Rgba8Unorm)
            .ok();
        let _drawn = context.render(
            slot,
            drawn_frame(),
            &scene,
            FULL,
            flui_layer::TrackTime::REST,
        );
        context.memory().budget
    };
    context.set_memory_budget(Some(BUDGET));
    assert_eq!(context.memory().budget, BUDGET, "before any painter");
    assert_eq!(draw(&mut context), BUDGET, "the first painter");

    context.panic_in_next_frame();
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| draw(&mut context)));
    assert!(unwound.is_err(), "the injected panic unwinds the frame");
    assert_eq!(context.memory().budget, BUDGET, "the kept ledger");
    assert_eq!(draw(&mut context), BUDGET, "the painter after the panic");

    let adapter = context.adapter.clone();
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
            .expect("the no-op adapter gives a second device");
    let _refused = context.install(adapter, device, queue);
    assert_eq!(draw(&mut context), BUDGET, "a rebuilt device's painter");

    let probe = crate::testing::noop_probe(std::sync::Arc::new(crate::testing::FakeDisplay));
    let _refused = context.adopt(probe.device);
    assert_eq!(draw(&mut context), BUDGET, "an adopted device's painter");

    context.set_memory_budget(None);
    assert_eq!(
        context.memory().budget,
        crate::resources::memory::MIN_BUDGET_BYTES,
        "no budget of the application's derives it again"
    );
}

/// Bytes of the windows' retained images.
fn retained(memory: &EngineMemory) -> u64 {
    memory.holder(MemoryHolderKind::RetainedImages)
}

/// Draws `count` frames of `scene` into the window at `slot`, each presented,
/// and returns the retained images' bytes once the device is polled.
fn draw_frames(context: &mut GpuContext, slot: SlotId, frame: &mut FrameStamp, count: u64) -> u64 {
    let scene = square_and_glyph();
    for _ in 0..count {
        let (answered, _) = window_frame(context, slot, *frame, &scene, FULL);
        assert!(
            matches!(answered, Ok(PresentOutcome::Presented)),
            "{answered:?}"
        );
        *frame = frame_after(*frame);
    }
    let _ = context.domain.poll();
    retained(&context.memory())
}

/// The bytes of one 32 × 16 retained image of four bytes a pixel.
const IMAGE: u64 = 32 * 16 * 4;

/// A critical notice drops a shown window's spare once and keeps the image
/// it shows; a hidden window keeps neither. While the pressure holds, an
/// idle release drops the spare again, until a moderate notice or until the
/// ledger's aging horizon passes with no new critical one. Each charge
/// leaves the ledger once the submissions that read its image complete.
///
/// Red-check: release every window's target in `GpuContext::release_spares`
/// and the shown window's image goes; drop the `critical_holds` release from
/// `reclaim_transient` and an idle release keeps the spare under pressure;
/// leave `critical_since` set at a moderate notice, or compare the horizon
/// with `<=`, and the spare goes after the pressure ended.
#[test]
fn critical_drops_a_shown_windows_spare_until_a_moderate_notice_or_a_quiet_horizon() {
    let (mut context, slot, _window, _refused) =
        noop_context_with_a_scripted_window(ScriptedAcquire::Success);
    let mut frame = drawn_frame();
    assert_eq!(
        draw_frames(&mut context, slot, &mut frame, 2),
        2 * IMAGE,
        "the shown image and the spare"
    );

    RasterBackend::reclaim(&mut context, MemoryPressureLevel::Critical);
    let memory = context.memory();
    assert_eq!(retained(&memory), IMAGE, "the shown image stays");
    assert_eq!((memory.cache, memory.transient), (0, 0));
    let idle_release = |context: &mut GpuContext| {
        RasterBackend::reclaim_transient(context);
        retained(&context.memory())
    };

    assert_eq!(
        draw_frames(&mut context, slot, &mut frame, 2),
        2 * IMAGE,
        "a drawing window keeps its candidate as the spare"
    );
    assert_eq!(
        idle_release(&mut context),
        IMAGE,
        "an idle release drops the spare while the pressure holds"
    );
    RasterBackend::reclaim(&mut context, MemoryPressureLevel::Moderate);
    draw_frames(&mut context, slot, &mut frame, 2);
    assert_eq!(
        idle_release(&mut context),
        2 * IMAGE,
        "after a moderate notice an idle release keeps the spare"
    );

    RasterBackend::reclaim(&mut context, MemoryPressureLevel::Critical);
    draw_frames(&mut context, slot, &mut frame, IDLE_EVICTION_DRAWS - 1);
    assert_eq!(
        idle_release(&mut context),
        IMAGE,
        "the pressure holds one draw short of the horizon"
    );
    draw_frames(&mut context, slot, &mut frame, 1);
    assert_eq!(
        idle_release(&mut context),
        2 * IMAGE,
        "a horizon with no new critical notice ends it"
    );

    context.set_visibility(slot, SlotVisibility::Hidden);
    RasterBackend::reclaim(&mut context, MemoryPressureLevel::Critical);
    assert_eq!(retained(&context.memory()), 0, "a hidden window keeps none");
}

/// Under a critical notice that holds, a window that draws two hundred
/// frames makes one candidate after the notice and reuses it: its frames
/// alternate between two images, not one new image a frame.
///
/// Red-check: drop the replaced image in `RetainedTarget::commit` instead of
/// keeping it as the spare, and each frame commits a new image.
#[test]
fn a_window_drawing_under_critical_pressure_makes_one_candidate_not_one_a_frame() {
    let (mut context, slot, _window, _refused) =
        noop_context_with_a_scripted_window(ScriptedAcquire::Success);
    let mut frame = drawn_frame();
    draw_frames(&mut context, slot, &mut frame, 2);
    RasterBackend::reclaim(&mut context, MemoryPressureLevel::Critical);

    // Each committed image is held here, so a dropped one's id is not reused.
    let mut committed = Vec::<wgpu::Texture>::new();
    for _ in 0..200 {
        draw_frames(&mut context, slot, &mut frame, 1);
        let image = context
            .slots
            .get_mut(slot)
            .and_then(|record| record.target.window_mut())
            .and_then(|window| window.retained_texture())
            .expect("a presented frame committed an image")
            .clone();
        if !committed.contains(&image) {
            committed.push(image);
        }
    }
    assert_eq!(
        committed.len(),
        2,
        "the image shown at the notice and the one candidate made after it"
    );
    assert_eq!(retained(&context.memory()), 2 * IMAGE);
}

/// A detached window's retained images leave the ledger with it.
///
/// Red-check: drop `release_images` from `GpuContext::detach` and the
/// detached window's bytes stay counted.
#[test]
fn a_detached_window_takes_its_retained_images_out_of_the_ledger() {
    let (mut context, slot, _window, _refused) =
        noop_context_with_a_scripted_window(ScriptedAcquire::Success);
    let (answered, _) = window_frame(&mut context, slot, drawn_frame(), &square_and_glyph(), FULL);
    assert!(
        matches!(answered, Ok(PresentOutcome::Presented)),
        "{answered:?}"
    );
    assert!(retained(&context.memory()) > 0);
    assert!(context.detach(slot));
    assert_eq!(retained(&context.memory()), 0);
}

/// The share of the budget the windows derive follows a window hidden, shown
/// again, resized and detached, not only the next frame.
///
/// Red-check: drop `refresh_slot_memory` from `set_visibility`,
/// `resize_slot` or `detach`, and the share stays at its last value.
#[test]
fn the_window_budget_follows_a_hide_a_resize_and_a_detach() {
    let (mut context, slot, _window, _refused) =
        noop_context_with_a_scripted_window(ScriptedAcquire::Success);
    let (answered, _) = window_frame(&mut context, slot, drawn_frame(), &square_and_glyph(), FULL);
    assert!(
        matches!(answered, Ok(PresentOutcome::Presented)),
        "{answered:?}"
    );
    // Twelve images of four bytes a pixel per shown window.
    let share = |width: u64, height: u64| width * height * 4 * 12;
    let window_budget = |context: &mut GpuContext| {
        context
            .painter
            .as_mut()
            .expect("a frame built the painter")
            .memory_mut()
            .window_budget()
    };
    assert_eq!(window_budget(&mut context), share(32, 16), "drawn");
    context.set_visibility(slot, SlotVisibility::Hidden);
    assert_eq!(window_budget(&mut context), 0, "hidden");
    context.set_visibility(slot, SlotVisibility::Shown);
    assert_eq!(window_budget(&mut context), share(32, 16), "shown");
    context
        .resize_slot(slot, (64, 16))
        .expect("the window resizes");
    assert_eq!(window_budget(&mut context), share(64, 16), "resized");
    assert!(context.detach(slot));
    assert_eq!(window_budget(&mut context), 0, "detached");
}

/// An offscreen slot's target is retained memory: charged from its first
/// frame, the outgrown target retiring on a resize, and none left once the
/// slot detaches.
///
/// Red-check: drop `hold_offscreen_targets` from `refresh_slot_memory` and
/// the resized target is still counted at its first size.
#[test]
fn an_offscreen_slots_target_is_charged_until_it_detaches() {
    let (mut context, _factory) = noop_context();
    let slot = SlotMint::default().mint().expect("a slot id");
    context
        .attach_offscreen(slot, (16, 16), wgpu::TextureFormat::Rgba8Unorm)
        .expect("the slot attaches");
    let draw = |context: &mut GpuContext| {
        context
            .render(
                slot,
                drawn_frame(),
                &square_and_glyph(),
                FULL,
                flui_layer::TrackTime::REST,
            )
            .expect("the slot draws");
    };
    let targets = |context: &mut GpuContext| {
        let _ = context.domain.poll();
        context.memory().holder(MemoryHolderKind::OffscreenTargets)
    };
    draw(&mut context);
    assert_eq!(targets(&mut context), 16 * 16 * 4, "the first target");
    context
        .resize_slot(slot, (32, 16))
        .expect("the slot resizes");
    assert_eq!(targets(&mut context), 32 * 16 * 4, "the resized target");
    assert!(context.detach(slot));
    assert_eq!(targets(&mut context), 0, "no target is left");
}

/// A frame that fails or unwinds leaves no charge behind: the painter a
/// panic tears down hands its ledger on, the bytes its holders held retiring
/// until the device completes the work that may read them, so once it has
/// only the slot's target is counted. That holds for a panic before the
/// frame, after the painter is checked out, and for a second panic while
/// the torn painter is dropped.
///
/// Red-check: let `MemoryLedger::survivor` charge the holders' bytes
/// without retiring them, and the torn painter's caches stay counted.
#[test]
fn a_failed_or_unwound_frame_leaves_only_what_is_still_held() {
    /// A row's name and the fault it arms before the frame.
    type Row = (&'static str, fn(&mut GpuContext));
    let target = 16 * 16 * 4;
    let rows: [Row; 4] = [
        ("a failed frame", GpuContext::fail_next_frame),
        ("a panic in the frame", GpuContext::panic_in_next_frame),
        (
            "a panic before the frame",
            GpuContext::panic_in_next_draw_setup,
        ),
        ("a panic in the frame and in its cleanup", |context| {
            context.panic_in_next_frame();
            context.panic_in_next_cleanup();
        }),
    ];
    for (row, fault) in rows {
        let (mut context, _factory) = noop_context();
        let slot = SlotMint::default().mint().expect("a slot id");
        context
            .attach_offscreen(slot, (16, 16), wgpu::TextureFormat::Rgba8Unorm)
            .expect("the slot attaches");
        let scene = square_and_glyph();
        let draw = |context: &mut GpuContext| {
            flui_foundation::panic::catch(|| {
                context.render(
                    slot,
                    drawn_frame(),
                    &scene,
                    FULL,
                    flui_layer::TrackTime::REST,
                )
            })
        };
        assert!(matches!(draw(&mut context), Ok(Ok(_))), "{row}");
        let drawn = context.memory();
        assert!(drawn.cache + drawn.pinned > 0, "{row}: {drawn:?}");

        fault(&mut context);
        let failed = draw(&mut context);
        let torn = match failed {
            Ok(Err(_)) => false,
            Err(caught) => {
                flui_foundation::panic::discard_payload(caught.into_payload());
                true
            }
            Ok(Ok(_)) => panic!("{row}: the fault let the frame present"),
        };
        assert_eq!(torn, row != "a failed frame", "{row}");
        let _ = context.domain.poll();
        let memory = context.memory();
        assert_eq!(memory.retained, target, "{row}: {memory:?}");
        if torn {
            assert_eq!(
                (memory.pinned, memory.cache, memory.transient),
                (0, 0, 0),
                "{row}: the torn painter's holders are gone: {memory:?}"
            );
        }
        assert!(
            matches!(draw(&mut context), Ok(Ok(_))),
            "{row}: the next frame draws"
        );
    }
}

/// The frames of one turn share one memory pass, run when the turn ends,
/// after every slot has drawn: an entry past its age stays through the
/// turn's first frame and goes at its end.
///
/// Red-check: run the memory pass at each frame's end inside a turn
/// (ignore `defer_memory_pass`) and the texture goes after the first frame.
#[test]
fn a_turns_memory_pass_runs_once_every_slot_has_drawn() {
    let (mut context, _factory) = noop_context();
    let mut mint = SlotMint::default();
    let slots = [
        mint.mint().expect("a slot id"),
        mint.mint().expect("a slot id"),
    ];
    for slot in slots {
        context
            .attach_offscreen(slot, (16, 16), wgpu::TextureFormat::Rgba8Unorm)
            .expect("the slot attaches");
    }
    let scene = square_and_glyph();
    let draw = |context: &mut GpuContext, slot| {
        context
            .render(
                slot,
                drawn_frame(),
                &scene,
                FULL,
                flui_layer::TrackTime::REST,
            )
            .expect("the slot draws");
    };
    draw(&mut context, slots[0]);
    let layer_textures = completed_layer_textures;
    // The textures each frame takes from the pool and returns, which every
    // turn uses again.
    let frames_own = layer_textures(&mut context);
    park_an_idle_layer_texture(&mut context);
    for _ in 0..IDLE_EVICTION_DRAWS {
        RasterBackend::begin_turn(&mut context);
        draw(&mut context, slots[0]);
        RasterBackend::end_turn(&mut context);
    }
    assert!(
        layer_textures(&mut context) > frames_own,
        "not yet past its age"
    );

    RasterBackend::begin_turn(&mut context);
    draw(&mut context, slots[0]);
    assert!(
        layer_textures(&mut context) > frames_own,
        "the pass waits for the turn's other slots"
    );
    draw(&mut context, slots[1]);
    RasterBackend::end_turn(&mut context);
    assert_eq!(
        layer_textures(&mut context),
        frames_own,
        "the turn's pass took it"
    );
}

/// The executor ends each turn by running the turn's memory pass, so an
/// idle entry ages out over the turns of an application's frames.
///
/// Red-check: drop the `end_turn` call from `RasterExecutor::step` and the
/// texture stays in the pool.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_executor_turn_runs_the_memory_pass() {
    use super::tests::{attach_rgba, draw_settled};
    use crate::executor::RasterExecutor;

    let (context, _factory) = noop_context();
    let (mut executor, sender) = RasterExecutor::new(
        context,
        std::rc::Rc::new(flui_foundation::SystemClock),
        || {},
        || {},
    );
    let slot = attach_rgba(&sender);
    let _ = draw_settled(&mut executor, &sender, slot, square_and_glyph());
    // The textures each frame takes from the pool and returns.
    let frames_own = completed_layer_textures(executor.backend_mut());
    park_an_idle_layer_texture(executor.backend_mut());
    for _ in 0..=IDLE_EVICTION_DRAWS {
        let _ = draw_settled(&mut executor, &sender, slot, square_and_glyph());
    }
    assert_eq!(
        completed_layer_textures(executor.backend_mut()),
        frames_own,
        "the idle texture aged out over the executor's turns"
    );
}
