//! What a context gives back once no slot of it is shown, or one leaves.

use flui_foundation::{
    TextDirection,
    geometry::{Offset, Rect},
};
use flui_layer::{DamageRegion, Scene, SceneBuilder};
use flui_painting::{
    Canvas, TextPainter,
    paint::Paint,
    styling::Color,
    typography::{TextSpan, TextStyle},
};

use super::{GpuContext, context_or_skip, drawn_frame, noop_context, one_chunk_scene};
use crate::executor::{SlotConfig, SlotId};

/// An opacity group over a rect and a glyph: its frame leaves an offscreen
/// texture in the pool, buffers in the buffer pool and glyphs in the atlas.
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
/// Red-check: leave the return out of the drop of `PooledTexture` and the pool
/// holds no texture after the frame; drop the reclaim from `set_visibility` and
/// hiding both slots keeps them.
/// ```diff
/// src/resources/texture_pool.rs
/// -            let displaced = self.shelf.lock().take_back(texture);
/// -            drop(displaced);
/// +            drop(texture);
/// ```
/// ```diff
/// src/gpu_context.rs
/// -            self.reclaim_if_all_windows_hidden();
/// ```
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
/// `Critical` in its place and the atlas and the recordings go with them.
/// ```diff
/// src/gpu_context.rs
///      fn reclaim_transient(&mut self) {
///          if let Some(painter) = self.painter.as_mut() {
/// -            painter.release_transient();
/// ```
/// ```diff
/// src/gpu_context.rs
///      fn reclaim_transient(&mut self) {
///          if let Some(painter) = self.painter.as_mut() {
/// -            painter.release_transient();
/// +            painter.reclaim(MemoryPressureLevel::Critical);
/// ```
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
/// ```diff
/// src/gpu_context.rs
/// -        first.contain(|| self.reclaim_if_all_windows_hidden());
/// ```
/// ```diff
/// src/gpu_context.rs
///                  self.attach_offscreen(slot, device_extent(size)?, format)?;
///                  if let Some(record) = self.slots.get_mut(slot) {
/// -                    record.target.set_shown(config.visibility.is_shown());
/// +                    record.target.set_shown(true);
/// ```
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
/// Red-check: let the injected panic of `GpuContext::detach` unwind before the
/// slot's record leaves the table, and the surface still holds the window.
/// ```diff
/// src/gpu_context.rs
/// +        #[cfg(test)]
/// +        assert!(!self.faults.take_detach_panic(), "injected panic in a detach");
///          let Some(record) = self.slots.remove(slot) else {
/// ```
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
            super::super::ContextSlot::Window(Box::new(
                WindowSlot::configured_without_capabilities(
                    surface,
                    (32, 16),
                    ScriptedAcquire::Timeout,
                ),
            )),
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

/// A reclaim hands the filter transients and clip masks a frame left held
/// back to the layer texture pool before it trims the pool, so the pool ends
/// empty: on a critical reclaim and on the one when every slot is hidden.
///
/// Red-check: run the ledger's eviction in `FramePainter::reclaim` or
/// `release_transient` before `return_frame_textures` and the critical or
/// transient case keeps idle textures.
/// ```diff
/// src/painter/memory.rs
/// -        self.return_frame_textures();
///          if level == MemoryPressureLevel::Moderate {
/// @@
///              self.overlay_marks.shrink();
///          }
/// +        self.return_frame_textures();
///          self.follow_eviction();
/// ```
/// ```diff
/// src/painter/memory.rs
/// -        self.return_frame_textures();
///          self.with_holders(|ledger, holders| {
///              let _ = evict_class(ledger, holders, MemoryClass::Transient);
///          });
/// +        self.return_frame_textures();
///          self.state.clear_clip_pool();
/// ```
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
