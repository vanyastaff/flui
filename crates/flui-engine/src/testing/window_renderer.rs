//! The renderer of a test's window (ADR-0406 §5): the engine's frames over an image it keeps,
//! which a test reads back.
//!
//! A swapchain image cannot be read, so the window's frames are drawn into a standing slot, whose
//! image the engine keeps from frame to frame and hands out (ADR-0554 §5). It is drawn by the
//! plan of a window whose surface cannot be copied from: a partial frame redraws its damage in
//! the image kept, one of nothing new draws nothing.

use std::{fmt, rc::Rc};

use flui_foundation::{
    FrameEpoch, FrameStamp, PresentationAddress, PresentationId, RasterCounters, SurfaceGeneration,
    UiRuntimeId,
};
use flui_layer::testing::{Present, RasterAdapter, RasterImage, RasterizeError, WindowFrame};
use flui_layer::{DamageRegion, Scene, TrackTime};

use crate::{
    device::{DeviceWatch, HostDevice, readback::readback_rgba, recipe::DeviceRecipe},
    error::{Error, Result},
    executor::{PresentOutcome, RasterBackend, RedrawOwed, SlotId, SlotMint},
    gpu_context::GpuContext,
    headless::WANTED_FEATURES,
};

/// Opens the renderers of a test's windows, all on one device.
///
/// The device is all they share: each has a painter, a glyph atlas and a set of kept recordings
/// of its own, so an image one keeps can be held against the same scene drawn by another that
/// has kept nothing.
///
/// Pipelines are not built ahead: a renderer is often opened for one frame, and builds what that
/// frame draws with.
///
/// ```no_run
/// use flui_engine::testing::WindowRenderers;
/// use flui_layer::testing::{Present, RasterizeError};
///
/// # async fn windows() -> flui_engine::error::Result<()> {
/// let windows = WindowRenderers::try_new().await?;
/// // What `flui_testing`'s `TestWindow::drawn_by` takes.
/// let open = move |size: (u32, u32)| -> Result<Box<dyn Present>, RasterizeError> {
///     Ok(Box::new(windows.open(size)?))
/// };
/// # let _ = open;
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
pub struct WindowRenderers {
    device: HostDevice,
    adapter: Rc<wgpu::AdapterInfo>,
}

impl fmt::Debug for WindowRenderers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WindowRenderers")
            .field("adapter", &self.adapter.name)
            .finish_non_exhaustive()
    }
}

impl WindowRenderers {
    /// Renderers on the adapter [`HeadlessRenderer::try_new`](crate::HeadlessRenderer::try_new)
    /// draws on.
    ///
    /// # Errors
    /// [`Error`] when no GPU adapter or device is available.
    pub async fn try_new() -> Result<Self> {
        Self::by(DeviceRecipe::offscreen(WANTED_FEATURES)).await
    }

    /// Renderers on the adapter that draws in software, also where the machine has a graphics
    /// card, as
    /// [`HeadlessRenderer::try_new_in_software`](crate::HeadlessRenderer::try_new_in_software)
    /// is.
    ///
    /// # Errors
    /// [`Error`] when the machine has no such adapter, or it gives no device.
    pub async fn try_new_in_software() -> Result<Self> {
        Self::by(DeviceRecipe::Offscreen {
            wanted_features: WANTED_FEATURES,
            in_software: true,
        })
        .await
    }

    async fn by(recipe: DeviceRecipe) -> Result<Self> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle().with_env());
        let (adapter, device, queue) = recipe.request(&instance, None).await?;
        let watch = DeviceWatch::install(
            &device,
            |error| tracing::error!(%error, "a GPU error no renderer of the test raised"),
            |reason, message| tracing::error!(?reason, message, "the test's device is lost"),
        );
        let info = Rc::new(adapter.get_info());
        Ok(Self {
            device: HostDevice::new(instance, adapter, device, queue, watch).warm_pipelines(false),
            adapter: info,
        })
    }

    /// A renderer of a window of `size` device pixels, which has kept nothing.
    ///
    /// # Errors
    /// [`Error::InvalidTargetSize`] for a zero or over-limit side; [`Error::DeviceLost`] once
    /// the device is gone.
    pub fn open(&self, size: (u32, u32)) -> Result<WindowRenderer> {
        let mut context = GpuContext::try_on_host_device(self.device.clone())?;
        let slot = SlotMint::default().mint()?;
        context.attach_window_image(slot, size)?;
        Ok(WindowRenderer {
            context,
            slot,
            size,
            epoch: FrameEpoch::ZERO.next(),
            adapter: Rc::clone(&self.adapter),
        })
    }
}

/// The renderer of one window of a test, opened by [`WindowRenderers::open`].
pub struct WindowRenderer {
    context: GpuContext,
    slot: SlotId,
    size: (u32, u32),
    epoch: FrameEpoch,
    adapter: Rc<wgpu::AdapterInfo>,
}

impl fmt::Debug for WindowRenderer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WindowRenderer")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl WindowRenderer {
    /// One draw of `scene` into the image kept, and what it cost.
    fn draw(&mut self, scene: &Scene, damage: DamageRegion) -> Result<RasterCounters> {
        let stamp = FrameStamp::new(
            PresentationAddress {
                ui_runtime_id: UiRuntimeId::new(1),
                presentation_id: PresentationId::new(1),
            },
            self.epoch,
            SurfaceGeneration::ZERO,
        );
        self.epoch = self.epoch.next();
        let drawn = self
            .context
            .render(self.slot, stamp, scene, damage, TrackTime::REST);
        let counters = self.context.take_last_counters(self.slot);
        match drawn? {
            PresentOutcome::NotShown => Err(Error::DeviceLost),
            outcome if outcome.delivers_counters() => Ok(counters.unwrap_or_default()),
            _ => Ok(RasterCounters::default()),
        }
    }
}

impl Present for WindowRenderer {
    fn adapter(&self) -> RasterAdapter<'_> {
        RasterAdapter::new(
            &self.adapter.name,
            &self.adapter.driver_info,
            self.adapter.backend.to_str(),
        )
    }

    /// Draws `frame`, and once more for glyphs that had no room on their page, as the executor
    /// asks of an application's frame.
    ///
    /// # Errors
    ///
    /// The engine's own, and the panic of a display list or an effect layer the engine left out
    /// of the frame (ADR-0540): the image shows the scene without it.
    fn present(
        &mut self,
        frame: WindowFrame<'_>,
    ) -> std::result::Result<RasterCounters, RasterizeError> {
        if !frame.textures.is_empty() {
            RasterBackend::apply_textures(&mut self.context, self.slot, frame.textures.clone())?;
        }
        let scene = Scene::from_version(frame.version.clone());
        let mut counters = self.draw(&scene, frame.damage)?;
        if self.context.owes_redraw(self.slot) == Some(RedrawOwed::Glyphs) {
            counters += self.draw(&scene, DamageRegion::Unchanged)?;
        }
        if let Some(panic) = self.context.take_left_out_panic(self.slot) {
            let what = panic.text().unwrap_or("a payload that is not text");
            let at = (panic.location()).map_or_else(String::new, |at| format!(" at {at}"));
            return Err(
                format!("a part of the scene was left out for its panic{at}: {what}").into(),
            );
        }
        Ok(counters)
    }

    fn kept(&self) -> std::result::Result<RasterImage, RasterizeError> {
        let image = self
            .context
            .standing_image(self.slot)
            .ok_or("the window's renderer has drawn no frame")?;
        let (width, height) = self.size;
        let rgba = readback_rgba(self.context.domain(), image.texture(), width, height)?;
        Ok(RasterImage::try_new(width, height, rgba)
            .expect("BUG: a readback answers four bytes a pixel of its size"))
    }
}
