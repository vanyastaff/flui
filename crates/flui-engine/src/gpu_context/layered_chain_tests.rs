//! A window composed of layers (ADR-0500): each swap chain of its slot is made
//! on a layer the window does not show, the window goes to it after its first
//! present, and what it showed before lives until then.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Weak, mpsc};

use flui_foundation::{FrameLatency, SwapMode, geometry::DeviceSize};
use flui_layer::{DamageRegion, FullReason, Scene};

use super::GpuContext;
use super::swap_mode_tests::{EVERY_MODE, offer};
use super::tests::{
    configures_refused, drawn_frame, noop_context, noop_context_with_a_window, square_and_glyph,
    window_frame,
};
use crate::error::Error;
use crate::executor::{PresentOutcome, RasterBackend, SlotId};
use crate::surface::layers::{HeldSurface, LayerSource, LayeredChains};
use crate::surface::slot::WindowSlot;
use crate::testing::{FakeWindow, RefusedCalls, ScriptedAcquire, ScriptedConfigure};

/// What a slot asked of its window's layers.
#[derive(Debug)]
enum LayerCall {
    /// A layer, with what lives as long as the surface made on it.
    Added(Weak<FakeWindow>),
    /// A layer, which the window system refused.
    Refused,
    /// The window shows this layer.
    Shown(Weak<FakeWindow>),
}

/// The layers of a test's window: each surface is made on a window of its own,
/// so a dropped surface is one whose window is gone.
struct FakeLayers {
    instance: wgpu::Instance,
    layer_call: mpsc::Sender<LayerCall>,
    /// The layers added, by the identity of their surfaces.
    added: Vec<(u64, Weak<FakeWindow>)>,
    refuses_to_add: bool,
    refuses_to_show: bool,
    /// The window of the layers, which hears that one is about to be shown first.
    host: Option<Arc<FakeWindow>>,
}

impl FakeLayers {
    fn new(instance: wgpu::Instance, layer_call: mpsc::Sender<LayerCall>) -> Self {
        Self {
            instance,
            layer_call,
            added: Vec::new(),
            refuses_to_add: false,
            refuses_to_show: false,
            host: None,
        }
    }
}

/// What tells `surface` from every other one alive: wgpu hashes one by its address.
fn identity(surface: &HeldSurface) -> u64 {
    let mut hasher = DefaultHasher::new();
    surface.surface().hash(&mut hasher);
    hasher.finish()
}

impl LayerSource for FakeLayers {
    fn add(&mut self) -> Option<HeldSurface> {
        if self.refuses_to_add {
            let _ = self.layer_call.send(LayerCall::Refused);
            return None;
        }
        let window = Arc::new(FakeWindow::new(100));
        let layer = Arc::downgrade(&window);
        let _ = self.layer_call.send(LayerCall::Added(Weak::clone(&layer)));
        let surface = self
            .instance
            .create_surface(window)
            .expect("the no-op backend makes a surface for any window");
        let surface = HeldSurface::on_layer(surface, None);
        self.added.push((identity(&surface), layer));
        Some(surface)
    }

    fn show(&mut self, surface: &HeldSurface) -> bool {
        let shown = identity(surface);
        let (_, layer) = self
            .added
            .iter()
            .find(|(added, layer)| *added == shown && layer.strong_count() > 0)
            .expect("the surface is one of these layers'");
        if let Some(host) = &self.host {
            assert_eq!(host.about_to_show().len(), 1, "the host hears of it first");
        }
        let _ = self.layer_call.send(LayerCall::Shown(Weak::clone(layer)));
        !self.refuses_to_show
    }
}

/// A window of 200 by 100 pixels composed of [`FakeLayers`], shown on its first
/// layer.
struct LayeredWindow {
    context: GpuContext,
    slot: SlotId,
    refused: RefusedCalls,
    host: Arc<FakeWindow>,
    layer_call: mpsc::Receiver<LayerCall>,
    scene: Scene,
}

impl LayeredWindow {
    fn new() -> Self {
        Self::with(|layers| layers, |slot| slot)
    }

    fn with(
        layers: impl FnOnce(FakeLayers) -> FakeLayers,
        slot: impl FnOnce(WindowSlot) -> WindowSlot,
    ) -> Self {
        let (asks, layer_call) = mpsc::channel();
        let (context, slot, host, refused) = noop_context_with_a_window(|surface| {
            let layers = layers(FakeLayers::new(surface.instance.clone(), asks));
            slot(WindowSlot::configured_without_capabilities(
                surface,
                (200, 100),
                ScriptedAcquire::Success,
            ))
            .on_layers(layers)
        });
        Self {
            context,
            slot,
            refused,
            host,
            layer_call,
            scene: square_and_glyph(),
        }
    }

    /// The slot reads `EVERY_MODE` as what its surfaces offer, so it can be
    /// configured from the start on the no-op adapter, which offers nothing.
    fn offers_every_mode(&mut self) {
        let (slot, _) = self.context.window_slot(self.slot).expect("a window slot");
        slot.doubles.offered = Some(offer(EVERY_MODE));
        slot.doubles.configure_script = Some(ScriptedConfigure::refusing(&[]));
    }

    fn rebuild(&mut self) {
        let (slot, gpu) = self.context.window_slot(self.slot).expect("a window slot");
        slot.rebuild_unchecked(&gpu)
            .expect("the slot configures from the offer");
    }

    fn resize(&mut self, width: i32, height: i32) {
        self.context
            .resize(self.slot, DeviceSize::new(width, height))
            .expect("the size is within the device's limit");
    }

    fn present(&mut self) -> crate::error::Result<PresentOutcome> {
        let (answered, _) = window_frame(
            &mut self.context,
            self.slot,
            drawn_frame(),
            &self.scene,
            DamageRegion::Full(FullReason::FirstFrame),
        );
        answered
    }

    fn presents(&mut self) {
        let answered = self.present();
        assert!(
            matches!(answered, Ok(PresentOutcome::Presented)),
            "{answered:?}"
        );
    }

    /// The size of the swap chain the last frame was presented through.
    fn presented_chain(&mut self) -> (u32, u32) {
        let (window, _) = self.context.window_slot(self.slot).expect("a window slot");
        let texture = window.last_presented().expect("a presented frame");
        (texture.width(), texture.height())
    }

    /// The size of the image the last frame was drawn in before its swap chain;
    /// `None` where it was drawn straight into that.
    fn intermediate(&mut self) -> Option<(u32, u32)> {
        let (window, _) = self.context.window_slot(self.slot).expect("a window slot");
        let texture = window.retained_texture()?;
        Some((texture.width(), texture.height()))
    }

    /// The one layer added since the last question, not shown yet.
    fn added(&self) -> Weak<FakeWindow> {
        let layer = match self.layer_call.try_recv() {
            Ok(LayerCall::Added(layer)) => layer,
            other => panic!("one layer added, not {other:?}"),
        };
        self.asks_nothing();
        layer
    }

    /// The one thing asked since the last question is to show `layer`.
    fn shows(&self, layer: &Weak<FakeWindow>) {
        match self.layer_call.try_recv() {
            Ok(LayerCall::Shown(shown)) => assert!(Weak::ptr_eq(&shown, layer), "another layer"),
            other => panic!("a layer shown, not {other:?}"),
        }
        self.asks_nothing();
    }

    /// Takes `width` by `height` at rest and shows it: a new layer, whose swap chain
    /// is that size.
    fn resizes_to_a_chain_of(&mut self, width: i32, height: i32) -> Weak<FakeWindow> {
        self.resize(width, height);
        let layer = self.added();
        self.presents();
        self.shows(&layer);
        assert_eq!(
            self.presented_chain(),
            (width.cast_unsigned(), height.cast_unsigned())
        );
        layer
    }

    fn is_refused_a_layer(&self) {
        let layer_call = self.layer_call.try_recv();
        assert!(
            matches!(layer_call, Ok(LayerCall::Refused)),
            "{layer_call:?}"
        );
        self.asks_nothing();
    }

    fn asks_nothing(&self) {
        let layer_call = self.layer_call.try_recv();
        assert!(layer_call.is_err(), "{layer_call:?}");
    }
}

/// While a window is resized it shows the frame it has until one of the new size
/// is presented: the surface before lives, and the layer of the new one is shown
/// after its first present and not at any later one.
///
/// Red-check: configure the held surface in `WindowSlot::reconfigure` instead of
/// an added one and no layer is added; drop `before` in
/// `LayeredChains::replaced` and the first layer is gone before the second is
/// shown; show the layer as it is added and it is shown before a present; leave
/// `waiting` set in `presented` and the second present shows it again.
/// ```diff
/// src/surface/slot.rs
/// -        let added = self.layers.as_mut().and_then(LayeredChains::add);
/// -        let (Some(held), Some(surface_settings)) = (
/// +        let added: Option<HeldSurface> = None;
/// +        let (Some(held), Some(surface_settings)) = (
/// ```
/// ```diff
/// src/surface/layers.rs
/// -            self.shown = before;
/// +            drop(before);
/// ```
/// ```diff
/// src/surface/layers.rs
/// -        self.source.add()
/// +        let added = self.source.add();
/// +        if let Some(surface) = &added {
/// +            let _ = self.source.show(surface);
/// +        }
/// +        added
/// ```
/// ```diff
/// src/surface/layers.rs
/// -        self.waiting = false;
/// ```
#[test]
fn a_resized_window_shows_its_last_frame_until_one_of_the_new_size_is_presented() {
    let mut window = LayeredWindow::new();
    window.resize(300, 150);
    let first = window.added();
    window.presents();
    window.shows(&first);
    window.presents();
    window.asks_nothing();

    window.resize(600, 300);
    let second = window.added();
    assert!(first.upgrade().is_some(), "the window still shows it");
    window.presents();
    window.shows(&second);
    assert!(first.upgrade().is_none(), "nothing shows it any more");
    assert!(second.upgrade().is_some());
}

/// Sizes that follow each other without a frame between them leave the window on
/// what it shows, and the layers it never showed are dropped.
///
/// Red-check: put `before` in `shown` whether or not a layer waits, and the frame
/// on the screen is dropped for one nobody saw.
/// ```diff
/// src/surface/layers.rs
/// -        } else if !self.waiting {
/// +        } else {
/// ```
#[test]
fn a_layer_replaced_before_its_first_present_is_dropped_and_the_shown_one_stays() {
    let mut window = LayeredWindow::new();
    window.resize(300, 150);
    let shown = window.added();
    window.presents();
    window.shows(&shown);

    window.resize(600, 300);
    let unseen = window.added();
    window.resize(1200, 600);
    let last = window.added();
    assert!(shown.upgrade().is_some(), "the window still shows it");
    assert!(unseen.upgrade().is_none(), "the window never showed it");
    window.presents();
    window.shows(&last);
    assert!(shown.upgrade().is_none());
    assert!(last.upgrade().is_some());
}

/// The window goes to the layer its frame was presented on, not to the one added
/// last: a layer added after it whose surface took no configuration is gone.
#[test]
fn a_layer_that_took_no_configuration_is_never_shown() {
    let mut window = LayeredWindow::new();
    window.resize(300, 150);
    let waiting = window.added();
    {
        let (slot, _) = window
            .context
            .window_slot(window.slot)
            .expect("a window slot");
        let unused = slot.add_a_layer();
        assert!(unused.is_some());
    }
    let unused = window.added();
    assert!(unused.upgrade().is_none());
    window.presents();
    window.shows(&waiting);
}

/// A swap chain made while the window's size keeps changing has room, and a size
/// within it configures nothing: the window's frames are of its own size, in the
/// chain's corner.
///
/// Red-check: give every chain the window's size in `SurfaceSettings::chain_on_resize`
/// and the first size within a chain makes another; leave `SurfaceSettings::extent` at the
/// size before and the frame is drawn at that one.
/// ```diff
/// src/surface/configuration.rs
/// -        (!serves).then_some(room)
/// +        let _ = serves;
/// +        (held != size).then_some(size)
/// ```
/// ```diff
/// src/surface/slot.rs
/// -            surface_settings.extent = size;
/// ```
#[test]
fn a_size_within_the_swap_chain_configures_nothing() {
    let mut window = LayeredWindow::new();
    let _first = window.resizes_to_a_chain_of(210, 100);
    window.resize(220, 100);
    let layer = window.added();
    window.presents();
    window.shows(&layer);
    assert_eq!(window.presented_chain(), (320, 128));
    let _ = configures_refused(&window.refused);

    for size in [(260, 110), (320, 128), (130, 70)] {
        window.resize(size.0, size.1);
        window.presents();
        window.asks_nothing();
        assert_eq!(window.presented_chain(), (320, 128), "{size:?}");
        assert_eq!(
            window.intermediate(),
            Some((size.0.cast_unsigned(), size.1.cast_unsigned()))
        );
    }
    assert_eq!(configures_refused(&window.refused), 0);

    window.resize(321, 32);
    let _layer = window.added();
}

/// A window dragged far smaller than its swap chain gets one with room for its
/// size and no more, before the drag ends.
///
/// Red-check: ask only whether the held chain holds the size in
/// `SurfaceSettings::chain_on_resize`, and the last size adds no layer.
/// ```diff
/// src/surface/configuration.rs
/// -        let serves = size.0 <= held.0 && size.1 <= held.1 && texels(held) <= 2 * texels(room);
/// +        let serves = size.0 <= held.0 && size.1 <= held.1;
/// ```
#[test]
fn a_window_dragged_much_smaller_gives_its_large_swap_chain_back() {
    let mut window = LayeredWindow::new();
    let _first = window.resizes_to_a_chain_of(1000, 800);
    window.resize(990, 790);
    window.asks_nothing();
    window.resize(700, 600);
    window.asks_nothing();
    window.presents();
    assert_eq!(window.presented_chain(), (1000, 800));

    window.resize(500, 400);
    let layer = window.added();
    window.presents();
    window.shows(&layer);
    assert_eq!(window.presented_chain(), (640, 512));
}

/// A chain's room ends at the largest texture of the device, up to which every
/// size of a window is one a chain can have.
///
/// Red-check: leave `max` out of `side_with_room` and the chain is asked for past the
/// device's limit.
/// ```diff
/// src/surface/configuration.rs
/// -    if room < max { room } else { max }
/// +    let _ = max;
/// +    room
/// ```
#[test]
fn the_room_of_a_swap_chain_ends_at_the_devices_limit() {
    let mut window = LayeredWindow::new();
    let max = window
        .context
        .gpu()
        .device
        .limits()
        .max_texture_dimension_2d
        .cast_signed();
    let _first = window.resizes_to_a_chain_of(210, 100);
    window.resize(max - 1, 100);
    let layer = window.added();
    window.presents();
    window.shows(&layer);
    assert_eq!(window.presented_chain(), (max.cast_unsigned(), 128));
    window.resize(max, 100);
    window.asks_nothing();
}

/// A window that kept its size for a while gets a swap chain of that size, once,
/// and the next size after that one of exactly itself, larger or smaller: a
/// window maximized or restored holds no room it does not need.
///
/// Red-check: drop the `fit_chain` call from the present and no layer is added
/// at the last present; count presents over sizes and the chain is made anew in
/// the middle of a drag; ask for room whatever `Settling` answers, or only where
/// the size outgrew the chain, and the sizes after are not the window's.
/// ```diff
/// src/surface/slot/draw.rs
/// -        self.fit_chain(&draw.gpu);
/// ```
/// ```diff
/// src/surface/slot.rs
/// -            surface_settings.settling = Settling::from_now();
/// +            if surface_settings.settling.is_over() {
/// +                surface_settings.settling = Settling::from_now();
/// +            }
/// ```
/// ```diff
/// src/surface/configuration.rs
/// -        if self.settling.is_over() {
/// +        if false {
/// ```
/// ```diff
/// src/surface/configuration.rs
/// -            return (held != size).then_some(size);
/// +            return (size.0 > held.0 || size.1 > held.1).then_some(size);
/// ```
#[test]
fn a_window_that_keeps_its_size_gets_a_swap_chain_of_that_size() {
    let mut window = LayeredWindow::new();
    let _first = window.resizes_to_a_chain_of(210, 100);
    window.resize(220, 100);
    let layer = window.added();
    window.presents();
    window.shows(&layer);
    for _ in 0..29 {
        window.resize(230, 100);
        window.presents();
        window.resize(220, 100);
        window.presents();
    }
    window.asks_nothing();
    for _ in 1..30 {
        window.presents();
    }
    window.asks_nothing();
    assert_eq!(window.presented_chain(), (320, 128));

    window.presents();
    let layer_calls: Vec<LayerCall> = window.layer_call.try_iter().collect();
    let [LayerCall::Added(added), LayerCall::Shown(shown)] = &*layer_calls else {
        panic!("a layer added and shown, not {layer_calls:?}");
    };
    assert!(Weak::ptr_eq(added, shown));
    assert_eq!(window.presented_chain(), (220, 100));

    for size in [(1000, 700), (400, 300)] {
        for _ in 0..30 {
            window.presents();
        }
        window.asks_nothing();
        let _layer = window.resizes_to_a_chain_of(size.0, size.1);
    }
}

/// A frame smaller than its swap chain is drawn beside it and blitted into the
/// corner, on a surface that takes a full frame straight as well.
///
/// Red-check: leave the two sizes out of `SurfaceSettings::needs_intermediate` and the
/// second frame is drawn over the whole chain.
/// ```diff
/// src/surface/configuration.rs
/// -            || self.extent != self.chain.size()
/// ```
#[test]
fn a_frame_smaller_than_its_swap_chain_reaches_it_through_a_blit() {
    let mut window = LayeredWindow::with(|layers| layers, WindowSlot::offering_copy_src);
    let _first = window.resizes_to_a_chain_of(210, 100);
    assert_eq!(window.intermediate(), None);

    window.resize(220, 100);
    let layer = window.added();
    window.presents();
    window.shows(&layer);
    assert_eq!(window.presented_chain(), (320, 128));
    assert_eq!(window.intermediate(), Some((220, 100)));
}

/// Whatever makes a swap chain anew makes it on a layer of its own: a rebuilt
/// device, another latency or present mode, not a size alone.
///
/// Red-check: configure the held surface in `WindowSlot::configure`,
/// `set_frame_latency` or `set_swap_mode` and that call adds no layer.
/// ```diff
/// src/surface/slot.rs
/// -        let added = self.layers.as_mut().and_then(LayeredChains::add);
/// -        if added.is_none() && self.lease.surface().is_some_and(HeldSurface::is_on_window) {
/// -            // The window takes a swap chain of its own only without the layers.
/// -            self.layers = None;
/// -        }
/// +        let added: Option<HeldSurface> = None;
/// ```
/// ```diff
/// src/surface/slot.rs
/// +        let layers = self.layers.take();
///          let reconfigure_outcome = self.reconfigure(gpu, config, self.swap.clone());
/// +        self.layers = layers;
///          // Committed once the surface took it, as a resize is.
/// ```
/// ```diff
/// src/surface/slot.rs
///          config.present_mode = resolved;
/// +        let layers = self.layers.take();
///          let reconfigure_outcome = self.reconfigure(gpu, config, swap);
/// +        self.layers = layers;
/// ```
#[test]
fn a_rebuild_another_latency_and_another_swap_mode_are_new_layers_too() {
    let mut window = LayeredWindow::new();
    window.offers_every_mode();
    window.rebuild();
    let layer = window.added();
    window.presents();
    window.shows(&layer);

    window
        .context
        .set_frame_latency(window.slot, FrameLatency::Low);
    let layer = window.added();
    window.presents();
    window.shows(&layer);

    window.context.set_swap_mode(window.slot, SwapMode::Newest);
    let layer = window.added();
    window.presents();
    window.shows(&layer);
}

/// A released surface takes the window's layers with it, those shown and those
/// not: its swap chains are the ones a suspended application must not keep.
///
/// Red-check: leave `layers` in `WindowSlot::release` and the shown layer lives.
/// ```diff
/// src/surface/slot.rs
/// -        self.layers = None;
///          self.unconfigure();
///          self.background_downgrade_warned = false;
/// ```
#[test]
fn a_released_window_keeps_no_layer() {
    let mut window = LayeredWindow::new();
    let shown = window.resizes_to_a_chain_of(300, 150);
    window.resize(600, 300);
    let waiting = window.added();
    window.context.release(window.slot);
    assert!(shown.upgrade().is_none());
    assert!(waiting.upgrade().is_none());
}

/// The surface made on the window itself outlives its replacement by layers: a
/// display's HDR range is read through it, and no surface on a layer tells it.
///
/// Red-check: keep it in `shown` and the first present drops it.
/// ```diff
/// src/surface/layers.rs
/// -        if before.as_ref().is_some_and(HeldSurface::is_on_window) {
/// -            self.window = before;
/// -        } else if !self.waiting {
/// +        if !self.waiting {
/// ```
#[test]
fn the_windows_own_surface_is_kept_beside_the_layers() {
    let (context, factory) = noop_context();
    let surface = factory
        .create(Arc::new(FakeWindow::new(7)))
        .expect("the no-op backend makes a surface for any window");
    let mut lease = surface.lease;
    let (asks, _asked) = mpsc::channel();
    let mut layers = LayeredChains::from_source(FakeLayers::new(surface.instance, asks));
    assert!(layers.window().is_none(), "the slot holds it itself");
    for _ in 0..2 {
        let added = layers.add().expect("a layer");
        layers.replaced(lease.replace(added));
        assert!(layers.window().is_some());
        let held = lease.surface().expect("the surface just added");
        assert!(layers.presented(held, context.gpu().device, &FakeWindow::new(7)));
        assert!(layers.window().is_some());
    }
}

/// The host hears that a frame is about to be seen right before it is: before the
/// present on a layer the window shows, and before the window shows a layer, after
/// that layer's first present, once for each time it is seen. What the host then has
/// finished is drawn when it is shown.
///
/// Red-check: tell it before the first present of a layer too and it hears of that
/// frame twice; show the layer first and the frame is on the screen before the host
/// said when; have nothing finished, and a frame the host waited for is still drawn
/// as its window takes the size.
/// ```diff
/// src/surface/slot/draw.rs
/// -        if !self.layers.as_ref().is_some_and(LayeredChains::is_waiting) {
/// +        if true {
/// ```
/// ```diff
/// src/surface/layers.rs
/// -        target.before_shown(&|| {});
///          if !self.source.show(held) {
///              return false;
///          }
/// +        target.before_shown(&|| {});
/// ```
/// ```diff
/// src/surface/slot/draw.rs
/// -                .before_shown(&|| wait_for_gpu(draw.gpu.device, Some(DRAWN_WITHIN)));
/// +                .before_shown(&|| {});
/// ```
#[test]
fn a_host_hears_of_a_frame_right_before_it_is_seen() {
    let mut window = LayeredWindow::new();
    window.presents();
    assert_eq!(window.host.about_to_show(), [0], "before its present");
    window.resize(300, 150);
    window.presents();
    assert_eq!(window.host.about_to_show(), [0, 2], "after its present");
    window.host.draws_on(window.context.gpu().queue);
    window.presents();
    assert_eq!(window.host.about_to_show(), [0, 2, 2]);
    assert!(window.host.was_shown_drawn());

    let (context, factory) = noop_context();
    let host = Arc::new(FakeWindow::new(7));
    let surface = factory
        .create(Arc::<FakeWindow>::clone(&host))
        .expect("the no-op backend makes a surface for any window");
    let mut lease = surface.lease;
    let (asks, layer_call) = mpsc::channel();
    let mut layers = LayeredChains::from_source(FakeLayers {
        host: Some(Arc::clone(&host)),
        ..FakeLayers::new(surface.instance, asks)
    });
    let layer = layers.add().expect("a layer");
    layers.replaced(lease.replace(layer));
    let held = lease.surface().expect("the surface just added");
    assert!(layers.presented(held, context.gpu().device, &*host));
    assert!(matches!(layer_call.try_recv(), Ok(LayerCall::Added(_))));
    assert!(matches!(layer_call.try_recv(), Ok(LayerCall::Shown(_))));
}

/// Where the window system gives no layer, the swap chain changes its size in
/// place, as on a window without layers. One configured from the start on the
/// window itself asks for no layer again: the two do not go together.
///
/// Red-check: leave the held chain as it is in `WindowSlot::reconfigure` for a refused
/// layer and nothing is configured at the new size; keep the layers in
/// `WindowSlot::configure` and the last resize asks for one.
/// ```diff
/// src/surface/slot.rs
/// +        if added.is_none() && self.layers.is_some() {
/// +            return unchanged(config, swap);
/// +        }
///          let (Some(held), Some(surface_settings)) = (
/// ```
/// ```diff
/// src/surface/slot.rs
///              // The window takes a swap chain of its own only without the layers.
/// -            self.layers = None;
/// ```
#[test]
fn a_window_that_gets_no_layer_resizes_its_swap_chain_in_place() {
    let mut window = LayeredWindow::with(
        |layers| FakeLayers {
            refuses_to_add: true,
            ..layers
        },
        |slot| slot,
    );
    let _ = configures_refused(&window.refused);
    window.resize(210, 100);
    window.is_refused_a_layer();
    assert_eq!(configures_refused(&window.refused), 1);
    window.presents();
    window.asks_nothing();

    window.offers_every_mode();
    window.rebuild();
    window.is_refused_a_layer();
    window.presents();
    window.resize(600, 300);
    window.presents();
    window.asks_nothing();
    assert_eq!(window.presented_chain(), (600, 300));
}

/// A layer the window system refuses to show is presented on where nobody sees
/// it: the frame is not shown and owed again, and the next one goes to a swap
/// chain on the window itself, of the window's own size.
///
/// Red-check: ignore what `LayeredChains::presented` answers and the frame is
/// `Presented` on a window that shows none of it; keep the surface on the layer and
/// it is still there.
/// ```diff
/// src/surface/slot/draw.rs
/// -            && !layers.presented(held, draw.gpu.device, &*self.target)
/// +            && {
/// +                let _ = layers.presented(held, draw.gpu.device, &*self.target);
/// +                false
/// +            }
/// ```
/// ```diff
/// src/surface/slot.rs
/// -        drop(self.lease.replace(window));
/// +        drop(window);
/// ```
#[test]
fn a_layer_the_window_cannot_show_puts_the_swap_chain_on_the_window() {
    let mut window = LayeredWindow::with(refusing_to_show, |slot| slot);
    window.offers_every_mode();
    window.resize(210, 100);
    let layer = window.added();
    let answered = window.present();
    assert!(
        matches!(answered, Ok(PresentOutcome::NotShown)),
        "{answered:?}"
    );
    window.shows(&layer);
    assert!(layer.upgrade().is_none(), "the slot let its surface go");
    {
        let (slot, _) = window
            .context
            .window_slot(window.slot)
            .expect("a window slot");
        assert!(slot.needs_frame(), "the frame nobody saw is owed");
    }

    window.presents();
    window.resize(600, 300);
    window.presents();
    window.asks_nothing();
    assert_eq!(window.presented_chain(), (600, 300));
}

/// Where the window's own surface takes no swap chain either, the slot asks its
/// owner for another surface rather than hold one that never shows a frame, and
/// makes none of that one's swap chains on a layer.
///
/// Red-check: answer the configure's own error from `WindowSlot::leave_layers` and the
/// owner makes no surface; forget the refusal and the last assertion fails.
/// ```diff
/// src/surface/slot.rs
/// -            (Err(error), _) => error.to_string(),
/// +            (Err(error), _) => return Err(error),
/// ```
/// ```diff
/// src/surface/slot.rs
/// -        self.layers_refused = true;
/// ```
#[test]
fn a_window_that_shows_no_layer_and_takes_no_swap_chain_asks_for_a_surface() {
    for offers_a_configuration in [true, false] {
        let mut window = LayeredWindow::with(refusing_to_show, |slot| slot);
        window.resize(210, 100);
        let _layer = window.added();
        if offers_a_configuration {
            window.offers_every_mode();
            let (slot, _) = window
                .context
                .window_slot(window.slot)
                .expect("a window slot");
            slot.doubles.configure_script = Some(ScriptedConfigure::lost());
        }
        let answered = window.present();
        assert!(
            matches!(answered, Err(Error::SurfaceReplacementNeeded)),
            "{answered:?}"
        );
        let (slot, _) = window
            .context
            .window_slot(window.slot)
            .expect("a window slot");
        assert!(slot.surface().is_none());
        slot.compose_of(|| unreachable!("the window shows no layer"));
    }
}

fn refusing_to_show(layers: FakeLayers) -> FakeLayers {
    FakeLayers {
        refuses_to_show: true,
        ..layers
    }
}

/// The first native view of a window takes a new swap chain, for its alpha, and so a new layer.
/// Its views are settled once the window shows that layer and not after the present before: until
/// then the frame on the screen is the one before, with other holes. A frame whose layer the
/// window refuses to show settles unseen (ADR-0577 §4).
///
/// Red-check: settle them right after the present, and they move before the frame is seen.
///
/// ```diff
/// src/surface/slot/draw.rs
/// -        if is_seen {
/// +        if is_seen || underway.owes_views {
/// ```
#[test]
fn native_views_move_as_the_window_shows_the_layer_of_their_frame() {
    use crate::testing::ToldOfNativeViews::{OfFrame, Settled};
    use flui_platform::native_view::{NativeViewLayer, NativeViewTransforms};

    for is_shown in [true, false] {
        let mut window = LayeredWindow::with(
            |layers| FakeLayers {
                refuses_to_show: !is_shown,
                ..layers
            },
            |slot| slot,
        );
        window.offers_every_mode();
        let layer = NativeViewLayer::new(NativeViewTransforms::Upright);
        window.host.hold_native_views(Some(layer));
        let _answered = window.present();
        let _added = window.layer_call.try_recv().expect("a layer of its own");
        let told = window.host.take_told_of_native_views();
        let [
            OfFrame {
                presents_before: 0, ..
            },
            Settled {
                presented,
                shown_before: 1,
            },
        ] = told.as_slice()
        else {
            panic!("one frame told of, settled as it was shown, not {told:?}");
        };
        assert_eq!(*presented, is_shown);
    }
}
