//! The swap chains of a window that is composed of layers (ADR-0500): each
//! chain is a surface of its own on a layer of its own, and the window goes from
//! one to the next once the next holds a finished frame.

use std::sync::Arc;

use flui_platform::{LayerSurface, SurfaceTarget};

/// A surface as its slot holds it, with what it is made on.
pub(crate) struct HeldSurface {
    /// Dropped before the layer: DXGI leaves the handle to its maker.
    surface: wgpu::Surface<'static>,
    on_window: bool,
    #[cfg_attr(
        not(windows),
        expect(dead_code, reason = "no value of it exists off Windows")
    )]
    layer: Option<LayerSurface>,
}

impl HeldSurface {
    /// A surface made on the window itself.
    pub(crate) const fn on_window(surface: wgpu::Surface<'static>) -> Self {
        Self {
            surface,
            on_window: true,
            layer: None,
        }
    }

    /// A surface made on `layer`; a test's has none.
    #[cfg(any(windows, all(test, feature = "testing")))]
    pub(crate) const fn on_layer(
        surface: wgpu::Surface<'static>,
        layer: Option<LayerSurface>,
    ) -> Self {
        Self {
            surface,
            on_window: false,
            layer,
        }
    }

    pub(crate) const fn surface(&self) -> &wgpu::Surface<'static> {
        &self.surface
    }

    pub(crate) const fn is_on_window(&self) -> bool {
        self.on_window
    }
}

/// Where the surface of each new swap chain comes from.
pub(crate) trait LayerSource: Send {
    /// A surface on a new layer, which the window does not show yet; `None`
    /// where the window system or wgpu refuses.
    fn add(&mut self) -> Option<HeldSurface>;

    /// The window shows the layer of `surface` and no longer the one before.
    fn show(&mut self, surface: &HeldSurface) -> bool;
}

/// The layers of a slot's window, and which of them the window shows.
pub(crate) struct LayeredChains {
    source: Box<dyn LayerSource>,
    /// The slot presents on a layer the window does not show yet.
    waiting: bool,
    /// What the window shows meanwhile: the surface the slot held before.
    shown: Option<HeldSurface>,
    /// The surface made on the window itself, which has no swap chain: wgpu tells
    /// a display's HDR range through the window alone.
    window: Option<HeldSurface>,
}

impl LayeredChains {
    /// The layers of `target`'s window, where its host composes it of layers and
    /// `adapter` presents through DXGI, the only one that takes their surfaces.
    pub(crate) fn of(
        target: &Arc<dyn SurfaceTarget>,
        instance: &wgpu::Instance,
        adapter: &wgpu::Adapter,
    ) -> Option<Self> {
        #[cfg(windows)]
        {
            if adapter.get_info().backend != wgpu::Backend::Dx12
                || !crate::device::recipe::presents_through_composition()
            {
                return None;
            }
            Some(Self::from_source(HostLayers {
                instance: instance.clone(),
                layers: target.layers()?,
            }))
        }
        #[cfg(not(windows))]
        {
            let _ = (target, instance, adapter);
            None
        }
    }

    #[cfg(any(windows, all(test, feature = "testing")))]
    pub(crate) fn from_source(source: impl LayerSource + 'static) -> Self {
        Self {
            source: Box::new(source),
            waiting: false,
            shown: None,
            window: None,
        }
    }

    /// A surface for the slot's next swap chain, on a layer the window does not
    /// show; [`Self::replaced`] follows once the slot presents through it.
    pub(crate) fn add(&mut self) -> Option<HeldSurface> {
        self.source.add()
    }

    /// The slot presents through the surface [`Self::add`] gave last, and held
    /// `before` until now: the window goes on showing that one, unless it never
    /// showed it, until [`Self::presented`].
    pub(crate) fn replaced(&mut self, before: Option<HeldSurface>) {
        if before.as_ref().is_some_and(HeldSurface::is_on_window) {
            self.window = before;
        } else if !self.waiting {
            self.shown = before;
        }
        self.waiting = true;
    }

    /// The surface made on the window itself, once the slot presents on a layer.
    pub(crate) fn window(&self) -> Option<&wgpu::Surface<'static>> {
        self.window.as_ref().map(HeldSurface::surface)
    }

    /// The window shows none of its layers any more: the surface made on the
    /// window itself, for the slot to present through.
    pub(crate) fn into_window(self) -> Option<HeldSurface> {
        self.window
    }

    /// The slot presented a frame through `held`. The first of a layer has the
    /// window show that layer, once the GPU drew it: composed before, it is an
    /// empty window. The wait is the one wgpu makes to resize a swap chain in place,
    /// for all the work the GPU was given.
    ///
    /// `false` where the window system refuses the layer: the slot then presents
    /// where nobody sees it.
    pub(crate) fn presented(&mut self, held: &HeldSurface, device: &wgpu::Device) -> bool {
        if !self.waiting {
            return true;
        }
        if let Err(error) = device.poll(wgpu::PollType::wait_indefinitely()) {
            tracing::warn!(
                target: "flui.gpu",
                %error,
                "a window's new swap chain is shown without word that its first frame is drawn"
            );
        }
        if !self.source.show(held) {
            return false;
        }
        self.waiting = false;
        self.shown = None;
        true
    }
}

/// The layers the window's host makes.
#[cfg(windows)]
struct HostLayers {
    instance: wgpu::Instance,
    layers: Box<dyn flui_platform::SurfaceLayers>,
}

#[cfg(windows)]
impl LayerSource for HostLayers {
    fn add(&mut self) -> Option<HeldSurface> {
        let layer = self.layers.add()?;
        match surface_on(&self.instance, &layer) {
            Ok(surface) => Some(HeldSurface::on_layer(surface, Some(layer))),
            Err(error) => {
                tracing::warn!(
                    target: "flui.gpu",
                    %error,
                    "a window's swap chain changes its size in place"
                );
                None
            }
        }
    }

    fn show(&mut self, surface: &HeldSurface) -> bool {
        surface
            .layer
            .as_ref()
            .is_some_and(|layer| self.layers.show(layer))
    }
}

/// A surface whose swap chain `layer` shows.
///
/// A production `unsafe` the crate's `ARCHITECTURE.md` lists: wgpu takes a
/// composition surface as a raw handle alone.
#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "wgpu makes a surface on a composition handle only through its unsafe constructor"
)]
fn surface_on(
    instance: &wgpu::Instance,
    layer: &LayerSurface,
) -> Result<wgpu::Surface<'static>, wgpu::CreateSurfaceError> {
    use std::os::windows::io::{AsHandle, AsRawHandle};

    let handle = layer.as_handle().as_raw_handle();
    // SAFETY: `handle` is an open composition surface handle, which a
    // `LayerSurface` is made of, and the caller holds that layer in the
    // `HeldSurface` beside this surface, whose field order drops the surface
    // first.
    unsafe { instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::SurfaceHandle(handle)) }
}
