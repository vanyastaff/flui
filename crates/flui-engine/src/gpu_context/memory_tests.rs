//! The context's side of the memory ledger (ADR-0461): the draw clock, the
//! pass of a frame that ends before its content, the application's budget
//! across every painter the context builds, and what memory pressure takes
//! of the windows' retained images.

use flui_foundation::memory::MemoryPressureLevel;
use flui_foundation::{EngineMemory, MemoryHolderKind};
use flui_layer::DamageRegion;

use super::GpuContext;
use super::tests::{
    drawn_frame, frame_after, noop_context, noop_context_with_a_scripted_window, square_and_glyph,
    window_frame,
};
use crate::executor::{PresentOutcome, RasterBackend, SlotMint, SlotVisibility};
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
        context.memory().holder(MemoryHolderKind::LayerTextures),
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

/// Under critical pressure a shown window keeps the image it shows and drops
/// its spare, and a hidden window keeps neither; each charge leaves the
/// ledger once the submissions that read its image complete.
///
/// Red-check: release every window's target in
/// `GpuContext::release_retained_images` and the shown window's image goes;
/// skip the window walk and the spare stays.
#[test]
fn critical_keeps_a_shown_windows_image_and_drops_its_spare() {
    let (mut context, slot, _window, _refused) =
        noop_context_with_a_scripted_window(ScriptedAcquire::Success);
    let scene = square_and_glyph();
    let mut frame = drawn_frame();
    for _ in 0..2 {
        let (answered, _) = window_frame(&mut context, slot, frame, &scene, FULL);
        assert!(
            matches!(answered, Ok(PresentOutcome::Presented)),
            "{answered:?}"
        );
        frame = frame_after(frame);
    }
    let image = 32 * 16 * 4;
    assert_eq!(
        retained(&context.memory()),
        2 * image,
        "the shown image and the spare"
    );

    RasterBackend::reclaim(&mut context, MemoryPressureLevel::Critical);
    let memory = context.memory();
    assert_eq!(retained(&memory), image, "the shown image stays");
    assert_eq!((memory.cache, memory.transient), (0, 0));

    context.set_visibility(slot, SlotVisibility::Hidden);
    RasterBackend::reclaim(&mut context, MemoryPressureLevel::Critical);
    assert_eq!(retained(&context.memory()), 0, "a hidden window keeps none");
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
