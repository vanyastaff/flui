//! The pipelines a context orders ahead of its frames, and the ones it keeps between runs.

use super::*;

/// A window that changes the formats it draws in is ordered what its frames draw with in its
/// working format, and what puts them on a surface of its swapchain's.
///
/// Red-check: drop the `warm_slot` call from `GpuContext::set_display_color` and nothing is
/// ordered.
///
/// ```diff
/// src/gpu_context.rs
///                  let headroom_changed = before.is_some_and(|prev| window.headroom() != Some(prev));
/// -                self.warm_slot(slot);
/// ```
///
/// Red-check: swap `working` and `presented` in `GpuContext::order_formats` and each is
/// ordered for the other format.
///
/// ```diff
/// src/gpu_context/warmup.rs
/// -        let presentation = Order::Presentation(formats.presented);
/// -        let frames = Order::Frames(formats.working);
/// +        let presentation = Order::Presentation(formats.working);
/// +        let frames = Order::Frames(formats.presented);
/// ```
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
/// Red-check: let an ordering's panic out of `GpuContext::warm_contained` and the colour
/// change unwinds.
///
/// ```diff
/// src/gpu_context/warmup.rs
/// -        caught.contain(|| order(self));
/// +        order(self);
/// ```
///
/// Red-check: order only after a configure that succeeded in `GpuContext::set_display_color`
/// and the refused window is ordered nothing.
///
/// ```diff
/// src/gpu_context.rs
///                  let headroom_changed = before.is_some_and(|prev| window.headroom() != Some(prev));
/// -                self.warm_slot(slot);
/// +                if configured.is_ok() {
/// +                    self.warm_slot(slot);
/// +                }
/// ```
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
/// Red-check: let an ordering's panic out of `GpuContext::warm_contained` and the
/// installation unwinds with the refusals untaken.
///
/// ```diff
/// src/gpu_context/warmup.rs
/// -        caught.contain(|| order(self));
/// +        order(self);
/// ```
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

/// A painter that a panic tore takes no pipeline with it: they are the device's, and the
/// painter of the next frame finds them.
///
/// Red-check: give each painter's sets a table of their own and the frame after the panic
/// reports the pipelines it built again.
///
/// ```diff
/// src/gpu_context/warmup.rs
/// -        PipelineSource::new(kept, self.domain.pipeline_table())
/// +        PipelineSource::new(kept, &crate::device::pipeline_table::PipelineTable::default())
/// ```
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
/// device.
///
/// ```diff
/// src/gpu_context/rebuild.rs
///          // under `InstanceFlags::DEBUG`).
/// -        self.warmup = None;
/// ```
///
/// Red-check: order nothing in `GpuContext::install` and the program's pipelines are not
/// built.
///
/// ```diff
/// src/gpu_context/rebuild.rs
/// -        self.warm_every_slot();
/// ```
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
    // Held, since a device answered within the step is installed by it, with a warm-up of its own.
    let answer = executor.backend_mut().hold_next_device_request();
    executor.backend().lose_device();
    let _ = executor.step();
    assert!(
        executor.backend().warmup.is_none(),
        "the warm-up is joined before the new device is asked for"
    );
    drop(answer);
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
        2,
        "the rebuild ordered the pipelines of the program, under a clip and under none"
    );
}

/// A stored value that is not this adapter's cache (a real envelope with
/// a payload byte flipped, which wgpu itself would take, since it checks
/// only its own header) is never handed to wgpu: the context starts
/// cold, the value is emptied at once so no later launch reads it, and
/// the context renders.
///
/// Red-check: skip the envelope's digest check in `decode` and the cache is created from the
/// flipped bytes (seeded).
///
/// ```diff
/// src/pipelines/store.rs
/// -        return Err(Refusal::Corrupt);
/// ```
///
/// Red-check: empty no refused value in what `PipelineStore::load` reads and the corrupt one
/// stays.
///
/// ```diff
/// src/pipelines/store.rs
///                  "the stored pipeline cache is refused; starting cold"
///              );
/// -            empty(storage);
/// ```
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
/// Red-check: answer `Next::End` in place of `Next::Save` in the warm-up's `Queue::next` and
/// nothing is stored.
///
/// ```diff
/// src/gpu_context/pipeline_warmup.rs
/// -            return Next::Save;
/// +            return Next::End;
/// ```
#[test]
#[cfg(not(target_arch = "wasm32"))]
fn a_finished_warm_up_saves_the_pipeline_cache_for_this_adapter() {
    use crate::gpu_context::pipeline_warmup::Order;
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
/// Red-check: create the cache in `PipelineStore::load` without the decoded payload and the
/// next context starts cold.
///
/// ```diff
/// src/pipelines/store.rs
/// -        Some(Self::with(device, kept_as, payload, storage).await)
/// +        Some(Self::with(device, kept_as, None, storage).await)
/// ```
#[test]
#[cfg(not(target_arch = "wasm32"))]
fn a_saved_pipeline_cache_seeds_the_next_context() {
    use crate::gpu_context::pipeline_warmup::Order;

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
/// Red-check: start `PipelineStore::restart` cold and `is_pipeline_cache_seeded` is
/// `Some(false)`.
///
/// ```diff
/// src/pipelines/store.rs
/// -            retained,
/// +            None,
///              self.storage,
/// ```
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
