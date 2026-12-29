//! How a window slot gets the image a frame draws into and hands it back: the
//! surface's own, or what a test's script lends in its place.

#[cfg(feature = "testing")]
use crate::surface::scripted::{ScriptedAcquire, SlotDoubles};
use crate::{
    frame::present_damage::PresentDamage,
    frame::protocol::FrameProtocol,
    surface::configuration::{HeldChain, configure_falling},
    surface::pacing::SwapChoice,
    surface::present::{SurfaceAcquireBackend, SurfaceAcquireOutcome},
    surface::slot::SlotDevice,
};

/// The texture one pass of a window frame draws into and presents.
pub(super) enum SwapchainTexture {
    /// The surface's own.
    Surface(wgpu::SurfaceTexture),
    /// What a test's scripted acquisition hands out in its place: wgpu's
    /// no-op surface hands out no texture, and no test can make a
    /// `wgpu::SurfaceTexture`.
    #[cfg(feature = "testing")]
    Scripted(crate::surface::scripted::ScriptedImage),
}

impl SwapchainTexture {
    pub(super) fn texture(&self) -> &wgpu::Texture {
        match self {
            Self::Surface(output) => &output.texture,
            #[cfg(feature = "testing")]
            Self::Scripted(image) => image.texture(),
        }
    }

    /// Hand the drawn texture back to its surface, which shows it, telling the
    /// compositor what changed since the surface's last present. The texture
    /// holds the whole frame, as wgpu asks: the frame drew all of it or
    /// blitted the retained target over all of it.
    #[cfg(feature = "testing")]
    pub(super) fn present(
        self,
        queue: &wgpu::Queue,
        damage: &PresentDamage,
    ) -> Option<wgpu::Texture> {
        match self {
            Self::Surface(output) => {
                queue.present_with_damage(output, damage.rects());
                None
            }
            Self::Scripted(image) => Some(image.texture().clone()),
        }
    }

    #[cfg(not(feature = "testing"))]
    pub(super) fn present(self, queue: &wgpu::Queue, damage: &PresentDamage) {
        match self {
            Self::Surface(output) => queue.present_with_damage(output, damage.rects()),
        }
    }
}

/// The acquire path's view of a slot: the surface it holds, the swap chain that
/// surface made, and the frame protocol a reconfigure invalidates.
pub(super) struct Acquire<'a, 'g> {
    pub(super) surface: &'a wgpu::Surface<'static>,
    pub(super) chain: &'a mut HeldChain,
    /// The slot's mode choice, which a reconfigure the surface refuses falls
    /// through.
    pub(super) swap: &'a mut SwapChoice,
    pub(super) frame: &'a mut FrameProtocol,
    pub(super) gpu: &'a SlotDevice<'g>,
    #[cfg(feature = "testing")]
    pub(super) doubles: &'a mut SlotDoubles,
}

impl SurfaceAcquireBackend for Acquire<'_, '_> {
    type Frame = SwapchainTexture;

    fn acquire(&mut self) -> SurfaceAcquireOutcome<Self::Frame> {
        #[cfg(feature = "testing")]
        if let Some(script) = self.doubles.acquire_answers.as_mut() {
            let answer = script.answer();
            let extra_usage = if self.doubles.is_surface_scripted {
                wgpu::TextureUsages::COPY_SRC
            } else {
                wgpu::TextureUsages::empty()
            };
            let image = || {
                SwapchainTexture::Scripted(script.lend(
                    self.gpu.device,
                    &self.chain.config,
                    extra_usage,
                ))
            };
            return match answer {
                ScriptedAcquire::Success => SurfaceAcquireOutcome::Success(image()),
                ScriptedAcquire::Suboptimal => SurfaceAcquireOutcome::Suboptimal(image()),
                ScriptedAcquire::Timeout => SurfaceAcquireOutcome::Timeout,
                ScriptedAcquire::Occluded => SurfaceAcquireOutcome::Occluded,
                ScriptedAcquire::Outdated => SurfaceAcquireOutcome::Outdated,
                ScriptedAcquire::Validation => SurfaceAcquireOutcome::Validation,
                ScriptedAcquire::Lost => SurfaceAcquireOutcome::Lost,
            };
        }
        SurfaceAcquireOutcome::from(self.surface.get_current_texture())
            .map(SwapchainTexture::Surface)
    }

    fn reconfigure(&mut self) {
        // The chain that made them is gone once the configure starts.
        self.chain.presents = 0;
        #[cfg(feature = "testing")]
        if self.doubles.is_surface_scripted {
            self.frame.surface_changed();
            return;
        }
        // Committed once the surface took it, as a resize is.
        let (config, swap) = configure_falling(
            self.surface,
            self.gpu.device,
            self.chain.config.clone(),
            self.swap.clone(),
            &self.chain.modes,
            #[cfg(all(test, feature = "testing"))]
            self.doubles.configure_script.as_ref(),
        );
        self.chain.replaced_by(config);
        *self.swap = swap;
        self.frame.surface_changed();
    }
}
