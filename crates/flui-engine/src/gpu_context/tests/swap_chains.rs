//! A window's swap chain: when it is made, configured again and dropped, and how its presents
//! are counted.

use flui_foundation::geometry::Rect;
use flui_layer::DamageRegion;
use flui_painting::{Canvas, styling::Color};

use super::{
    GpuContext, chunk_scene, configures_refused, drawn_frame, frame_after, noop_context,
    noop_context_with_a_scripted_window, noop_context_with_a_window, square_and_glyph,
    window_frame,
};
use crate::{
    error::Error,
    executor::{RasterBackend, RasterExecutor, SlotConfig, SlotTarget},
};

/// A window whose surface the context's adapter cannot present to is
/// refused at attach with `IncompatibleSurface`, before any configure: the
/// no-op adapter reports no surface capabilities, as an adapter of another
/// GPU than the window's would.
///
/// Red-check: let `WindowSlot::attach` skip the support check and the
/// attach answers `Ok`.
/// ```diff
/// src/surface/slot.rs
/// -        presentable(gpu, &surface.lease)?;
///          let layers = surface.layers(gpu.adapter);
/// ```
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

/// Each swap chain's presents are counted from none: a frame hands its window
/// the presents its chain made before it, and a surface configured again, for
/// a suboptimal texture or a resize, is a new chain. A window system that
/// names a shown present by its place in its chain (X11's Present extension)
/// is matched by that count. DX12 reads DXGI's own in its place.
///
/// Red-check: keep the count in `HeldChain::replaced_by` and the second present
/// of the first frame counts one, and so does the frame after the resize; count
/// no present and every frame says 0.
/// ```diff
/// src/surface/configuration.rs
/// -        self.presents = 0;
/// ```
/// ```diff
/// src/surface/slot/draw.rs
/// -        chain.presents = chain.presents.saturating_add(1);
/// ```
#[cfg(not(windows))]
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
/// ```diff
/// src/surface/slot/draw.rs
/// -        if chain.presents == 0 {
/// +        if true {
/// ```
/// ```diff
/// src/surface/slot/draw.rs
/// -        if chain.presents == 0 {
/// -            tell_host(
/// -                &*self.target,
/// -                surface,
/// -                self.latency,
/// -                chain.config.present_mode,
/// -                self.lease.host_waits(),
/// -            );
/// -        }
///          self.target
///              .pre_present_notify(frame, swap_chain_statistics(surface, chain.presents));
/// +        if chain.presents == 0 {
/// +            tell_host(
/// +                &*self.target,
/// +                surface,
/// +                self.latency,
/// +                chain.config.present_mode,
/// +                self.lease.host_waits(),
/// +            );
/// +        }
/// ```
/// ```diff
/// src/surface/slot.rs
/// -        if let Some(surface) = self.lease.surface().map(HeldSurface::surface) {
/// +        if let Some(surface) = None::<&wgpu::Surface<'static>> {
/// ```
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

/// A device the owner probed for a retry is on another instance than
/// every window surface, so the context drops each window's surface when
/// it adopts the device, refusing none: the window's next frame finds it
/// released and draws nothing until its owner restores one made with the
/// probe's factory (ADR-0305 §8).
///
/// Red-check: keep the window surfaces in `GpuContext::leave_instance` and the
/// frame acquires from the old instance's surface (here, a timeout).
/// ```diff
/// src/gpu_context/rebuild.rs
/// -                window.release();
/// +                let _ = window;
/// ```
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
        .insert(slot, super::super::ContextSlot::Window(Box::new(window)))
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
/// ```diff
/// src/surface/slot.rs
/// +        self.size = Some(size);
///          if let Some(chain) = chain {
///              let mut config = surface_settings.chain.config.clone();
/// ```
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
    window.doubles.panic_in_next_configure = true;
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
/// Red-check: drop the `surface_changed` from `WindowSlot::commit` and the
/// unchanged frame after a latency change is skipped.
/// ```diff
/// src/surface/slot.rs
///              surface_settings.owed_configures.configured();
///          }
/// -        self.frame.surface_changed();
/// ```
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
/// without configuring, and the slot never takes up the display's range.
/// ```diff
/// src/surface/slot.rs
///                  surface_settings.color.set_display(Some(display));
///                  return Ok(());
///              }
///          }
/// -        self.configure(gpu)
/// +        let _ = gpu;
/// +        Ok(())
/// ```
#[test]
fn a_slot_moved_to_an_sdr_display_reconfigures_for_its_range() {
    use std::sync::Arc;

    use flui_platform::{ColorGamut, DisplayColor, Headroom};

    use crate::{
        SurfaceColor,
        surface::{configuration::SurfaceOffer, slot::WindowSlot},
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
    window.doubles.offered = Some(Arc::new(SurfaceOffer {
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
/// ```diff
/// src/surface/present.rs
/// -        self.painter.sample_images_for(self.output.headroom());
/// ```
/// ```diff
/// src/surface/slot.rs
///              owed_configures: OwedConfigures::on(gpu.adapter.get_info().backend),
///          });
/// -        self.frame.surface_changed();
/// ```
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
        surface::{configuration::SurfaceOffer, slot::WindowSlot},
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
        window.doubles.offered = Some(Arc::new(SurfaceOffer {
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
