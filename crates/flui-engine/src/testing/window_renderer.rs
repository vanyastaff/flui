//! The renderer of a test's window (ADR-0406 §5): the engine's frames over an image it keeps,
//! which a test reads back.
//!
//! A swapchain image cannot be read, so the window's frames are drawn into a standing slot, whose
//! image the engine keeps from frame to frame and hands out (ADR-0554 §5). It is drawn by the
//! plan of a window whose surface cannot be copied from: a partial frame redraws its damage in
//! the image kept, one of nothing new draws nothing.

use std::fmt;

use flui_foundation::{
    FrameEpoch, FrameStamp, PresentationAddress, PresentationId, RasterCounters, SurfaceGeneration,
    UiRuntimeId, panic::CaughtPanic,
};
use flui_layer::testing::{Present, RasterAdapter, RasterImage, RasterizeError, WindowFrame};
use flui_layer::{DamageRegion, Scene, TrackTime};

use crate::{
    device::{DeviceWatch, HostDevice, recipe::DeviceRecipe},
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
/// Each builds its own pipelines, and none ahead: a renderer is often opened for one frame, and
/// builds what that frame draws with.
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
}

impl fmt::Debug for WindowRenderers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WindowRenderers")
            .field("adapter", &self.device.adapter.get_info().name)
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
        Ok(Self {
            device: HostDevice::new(instance, adapter, device, queue, watch).warm_pipelines(false),
        })
    }

    /// A renderer of a window of `size` device pixels, which has kept nothing.
    ///
    /// # Errors
    /// [`Error::InvalidTargetSize`] for a zero or over-limit side; [`Error::DeviceLost`] once
    /// the device is gone.
    pub fn open(&self, size: (u32, u32)) -> Result<WindowRenderer> {
        WindowRenderer::try_over(GpuContext::try_on_host_device(self.device.clone())?, size)
    }
}

/// The renderer of one window of a test, opened by [`WindowRenderers::open`].
pub struct WindowRenderer {
    context: GpuContext,
    slot: SlotId,
    size: (u32, u32),
    epoch: FrameEpoch,
    adapter: wgpu::AdapterInfo,
}

impl fmt::Debug for WindowRenderer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WindowRenderer")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl WindowRenderer {
    /// A renderer of a window of `size`, which draws with `context` alone.
    pub(crate) fn try_over(mut context: GpuContext, size: (u32, u32)) -> Result<Self> {
        let slot = SlotMint::default().mint()?;
        context.attach_window_image(slot, size)?;
        Ok(Self {
            adapter: context.adapter_info(),
            context,
            slot,
            size,
            epoch: FrameEpoch::ZERO.next(),
        })
    }

    /// Draws `frame`, and once more for glyphs that had no room on their page. The text is of the
    /// draw that made the image, printed where `prints` asks.
    fn draw_frame(
        &mut self,
        frame: WindowFrame<'_>,
        prints: bool,
    ) -> Result<(RasterCounters, Option<String>)> {
        if !frame.textures.is_empty() {
            RasterBackend::apply_textures(&mut self.context, self.slot, frame.textures.clone())?;
        }
        let scene = Scene::from_version(frame.version.clone());
        let (mut counters, mut printed) = self.draw(&scene, frame.damage, prints)?;
        // The other thing a slot may owe, entries left out for a panic, is of no slot here: a
        // frame that left one out is refused, and its slot is let go.
        if self.context.owes_redraw(self.slot) == Some(RedrawOwed::Glyphs) {
            let again = self.draw(&scene, DamageRegion::Unchanged, prints)?;
            counters += again.0;
            printed = again.1;
        }
        Ok((counters, printed))
    }

    /// One draw of `scene` into the image kept: what it cost, and what it recorded.
    fn draw(
        &mut self,
        scene: &Scene,
        damage: DamageRegion,
        prints: bool,
    ) -> Result<(RasterCounters, Option<String>)> {
        let stamp = FrameStamp::new(
            PresentationAddress {
                ui_runtime_id: UiRuntimeId::new(1),
                presentation_id: PresentationId::new(1),
            },
            self.epoch,
            SurfaceGeneration::ZERO,
        );
        self.epoch = self.epoch.next();
        if prints {
            self.context.print_next_draw();
        }
        let drawn = self
            .context
            .render(self.slot, stamp, scene, damage, TrackTime::REST);
        let counters = self.context.take_last_counters(self.slot);
        let printed = self.context.take_printed();
        match drawn? {
            PresentOutcome::NotShown => Err(Error::DeviceLost),
            outcome if outcome.delivers_counters() => Ok((counters.unwrap_or_default(), printed)),
            _ => Ok((RasterCounters::default(), printed)),
        }
    }

    /// [`Self::draw_frame`], its frame refused where the engine drew it around a panic.
    fn drawn_or_refused(
        &mut self,
        frame: WindowFrame<'_>,
        prints: bool,
    ) -> std::result::Result<(RasterCounters, Option<String>), RasterizeError> {
        if self.context.take_left_out_panic(self.slot).is_some() {
            // Of a frame that unwound out of this call: a subscriber told of it panicked too.
            self.start_over();
        }
        let drawn = self.draw_frame(frame, prints);
        // Asked whatever the draw answered.
        let panic = self.context.take_left_out_panic(self.slot);
        let refused: RasterizeError = match (drawn, panic) {
            (Ok(drawn), None) => return Ok(drawn),
            (Ok(_), Some(panic)) => went_on_without(&panic).into(),
            (Err(error), None) => error.into(),
            (Err(error), Some(panic)) => {
                format!("{}, then: {error}", went_on_without(&panic)).into()
            }
        };
        self.start_over();
        Err(refused)
    }

    /// Lets go of what a refused frame left, the lists its panics keep out of later frames
    /// included: the next frame is drawn whole. The textures stay.
    fn start_over(&mut self) {
        let textures = self.context.kept_textures(self.slot);
        let _was_attached = self.context.detach(self.slot);
        let attached = self.context.attach_window_image(self.slot, self.size);
        let kept = attached
            .and_then(|()| RasterBackend::apply_textures(&mut self.context, self.slot, textures));
        if let Err(error) = kept {
            tracing::warn!(%error, "a test's window has no image after a refused frame");
        }
    }
}

/// What a frame that went on without `panic` is refused with.
fn went_on_without(panic: &CaughtPanic) -> String {
    let what = panic.text().unwrap_or("a payload that is not text");
    let at = (panic.location()).map_or_else(String::new, |at| format!(" at {at}"));
    format!("the engine drew the frame around a panic{at}: {what}")
}

impl Present for WindowRenderer {
    fn adapter(&self) -> RasterAdapter<'_> {
        RasterAdapter::new(
            &self.adapter.name,
            &self.adapter.driver_info,
            self.adapter.backend.to_str(),
        )
    }

    /// # Errors
    ///
    /// The engine's own, and a panic of a display list or an effect layer the engine left out of
    /// the frame (ADR-0540). An application's window shows such a frame; a test hears of it. The
    /// renderer then keeps no image, and draws the next frame whole.
    fn present(
        &mut self,
        frame: WindowFrame<'_>,
    ) -> std::result::Result<RasterCounters, RasterizeError> {
        let (counters, _) = self.drawn_or_refused(frame, false)?;
        Ok(counters)
    }

    /// The Command IR (`record::command_ir::printed`).
    ///
    /// # Errors
    ///
    /// As [`Self::present`].
    fn present_recorded(
        &mut self,
        frame: WindowFrame<'_>,
    ) -> std::result::Result<String, RasterizeError> {
        let (_, printed) = self.drawn_or_refused(frame, true)?;
        Ok(printed.unwrap_or_default())
    }

    fn kept(&self) -> std::result::Result<RasterImage, RasterizeError> {
        let rgba = (self.context.read_window_image(self.slot)?)
            .ok_or("the window's renderer has no image: it drew no frame, or refused the last")?;
        let (width, height) = self.size;
        Ok(RasterImage::try_new(width, height, rgba)
            .expect("BUG: a readback answers four bytes a pixel of its size"))
    }
}
