//! A surface as its slot holds it: what it is made on, and the image it lent
//! that no frame has shown yet.

use flui_platform::LayerSurface;

use crate::{frame::present_damage::PresentDamage, surface::present::SurfaceAcquireOutcome};

/// A surface as its slot holds it, with what it is made on.
///
/// # An image stays with its surface until a present
///
/// A frame can end between the image it is given and the present: the engine
/// refuses its scene, or code it calls unwinds. wgpu 31.0.1 gives such an image
/// back to no swap chain. On Vulkan it is gone
/// (<https://github.com/gfx-rs/wgpu/issues/5723>), so a chain is used up by as
/// many such frames as it has images, and on Direct3D 12 one dropped by an
/// unwinding thread stays counted, so later frames are drawn to another buffer
/// than the one the present after them shows. So the surface keeps the image,
/// a frame draws into a handle to its texture, and the frame after one that
/// showed nothing is given the same image. A new configuration lets go of it
/// first, as wgpu asks.
pub(crate) struct HeldSurface {
    /// Dropped before the surface it is an image of.
    unshown: Option<Unshown>,
    /// Dropped before the layer: DXGI leaves the handle to its maker.
    surface: wgpu::Surface<'static>,
    on_window: bool,
    #[cfg_attr(
        not(windows),
        expect(dead_code, reason = "no value of it exists off Windows")
    )]
    layer: Option<LayerSurface>,
    /// Whether `surface` stands in for one of the device's own `wgpu::Instance`
    /// (the no-op factory paired with a hardware `HeadlessRenderer` device), so
    /// that wgpu is given no configuration of it.
    #[cfg(feature = "testing")]
    placeholder: bool,
}

/// An image a frame was given and did not show.
struct Unshown {
    image: SwapchainTexture,
    /// Whether the surface called it suboptimal, which each frame it is given
    /// to is told.
    suboptimal: bool,
}

impl HeldSurface {
    /// A surface made on the window itself.
    pub(crate) const fn on_window(surface: wgpu::Surface<'static>) -> Self {
        Self {
            unshown: None,
            surface,
            on_window: true,
            layer: None,
            #[cfg(feature = "testing")]
            placeholder: false,
        }
    }

    /// A surface made on `layer`; a test's has none.
    #[cfg(any(windows, all(test, feature = "testing")))]
    pub(crate) const fn on_layer(
        surface: wgpu::Surface<'static>,
        layer: Option<LayerSurface>,
    ) -> Self {
        Self {
            unshown: None,
            surface,
            on_window: false,
            layer,
            #[cfg(feature = "testing")]
            placeholder: false,
        }
    }

    /// The surface never reaches wgpu's configuration from here on.
    #[cfg(feature = "testing")]
    pub(crate) const fn stand_in(&mut self) {
        self.placeholder = true;
    }

    /// Whether the surface is a [`Self::stand_in`].
    #[cfg(feature = "testing")]
    pub(crate) const fn is_placeholder(&self) -> bool {
        self.placeholder
    }

    pub(crate) const fn surface(&self) -> &wgpu::Surface<'static> {
        &self.surface
    }

    /// The layer the surface is made on; `None` on the window itself.
    #[cfg(windows)]
    pub(crate) const fn layer(&self) -> Option<&LayerSurface> {
        self.layer.as_ref()
    }

    pub(crate) const fn is_on_window(&self) -> bool {
        self.on_window
    }

    /// Give the surface a new swap chain; the image of the one before goes.
    pub(crate) fn configure(&mut self, device: &wgpu::Device, config: &wgpu::SurfaceConfiguration) {
        self.unshown = None;
        #[cfg(feature = "testing")]
        if self.placeholder {
            return;
        }
        self.surface.configure(device, config);
    }

    /// The texture the next frame draws into: of the image the frame before was
    /// given and did not show, or else of the one `ask` gets of the surface.
    pub(crate) fn acquire(
        &mut self,
        ask: impl FnOnce(&wgpu::Surface<'static>) -> SurfaceAcquireOutcome<SwapchainTexture>,
    ) -> SurfaceAcquireOutcome<wgpu::Texture> {
        // A canvas takes its image back when the browser shows the page, whatever became of the
        // frame, and has the next one for the asking (WebGPU, "Expire the current texture").
        #[cfg(target_arch = "wasm32")]
        {
            self.unshown = None;
        }
        let lent = match self.unshown.take() {
            Some(Unshown { image, suboptimal }) if suboptimal => {
                SurfaceAcquireOutcome::Suboptimal(image)
            }
            Some(Unshown { image, .. }) => SurfaceAcquireOutcome::Success(image),
            None => ask(&self.surface),
        };
        let suboptimal = matches!(lent, SurfaceAcquireOutcome::Suboptimal(_));
        lent.map(|image| {
            let texture = image.texture().clone();
            self.unshown = Some(Unshown { image, suboptimal });
            texture
        })
    }

    /// The image [`Self::acquire`] gave the frame that is drawn, for its present.
    pub(crate) fn take_drawn(&mut self) -> SwapchainTexture {
        let drawn = self.unshown.take();
        drawn
            .expect("BUG: a frame presents the image it was given")
            .image
    }
}

/// The texture one pass of a window frame draws into and presents.
pub(crate) enum SwapchainTexture {
    /// The surface's own.
    Surface(wgpu::SurfaceTexture),
    /// What a test's scripted acquisition hands out in its place: wgpu's
    /// no-op surface hands out no texture, and no test can make a
    /// `wgpu::SurfaceTexture`.
    #[cfg(feature = "testing")]
    Scripted(wgpu::Texture),
}

impl SwapchainTexture {
    fn texture(&self) -> &wgpu::Texture {
        match self {
            Self::Surface(output) => &output.texture,
            #[cfg(feature = "testing")]
            Self::Scripted(texture) => texture,
        }
    }

    /// Hand the drawn texture back to its surface, which shows it, telling the
    /// compositor what changed since the surface's last present. The texture
    /// holds the whole frame, as wgpu asks: the frame drew all of it or
    /// blitted the retained target over all of it.
    #[cfg(feature = "testing")]
    pub(crate) fn present(
        self,
        queue: &wgpu::Queue,
        damage: &PresentDamage,
    ) -> Option<wgpu::Texture> {
        match self {
            Self::Surface(output) => {
                queue.present_with_damage(output, damage.rects());
                None
            }
            Self::Scripted(texture) => Some(texture),
        }
    }

    #[cfg(not(feature = "testing"))]
    pub(crate) fn present(self, queue: &wgpu::Queue, damage: &PresentDamage) {
        match self {
            Self::Surface(output) => queue.present_with_damage(output, damage.rects()),
        }
    }
}
