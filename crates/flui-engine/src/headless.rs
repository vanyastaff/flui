//! Windowless GPU capture: rasterize a `LayerTree` to an offscreen texture and
//! read the pixels back to the CPU.
//!
//! A window slot presents to a `wgpu::Surface` (its frame acquires a
//! swapchain texture). Golden-image and
//! screenshot tooling needs the same raster path against a texture instead,
//! so the headless renderer is a GPU context with one offscreen slot
//! (ADR-0305 §3): the context records and replays the tree with the painter
//! every slot of it shares, and the slot's texture is read back.
//!
//! The slot is sampleable, so advanced (dst-read) blends that sample the
//! destination render correctly.
//!
//! Layer effects and follower resolution use the same ordered recording path as windows.

use std::cell::RefCell;

use flui_layer::{LayerTree, TrackTime};

use crate::{
    device::readback::drain,
    error::{Error, Result},
    executor::{SlotId, SlotMint},
    gpu_context::GpuContext,
};

/// The pixel format headless capture renders and reads back in. RGBA8 maps
/// straight to a PNG without a channel swizzle.
const CAPTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// What a renderer asks its device for, of what the adapter offers.
pub(crate) const WANTED_FEATURES: wgpu::Features = wgpu::Features::DUAL_SOURCE_BLENDING
    .union(wgpu::Features::TEXTURE_COMPRESSION_BC)
    .union(wgpu::Features::TEXTURE_COMPRESSION_ETC2)
    .union(wgpu::Features::TEXTURE_COMPRESSION_ASTC);

/// A windowless renderer that turns a [`LayerTree`] into raw RGBA8 pixels.
///
/// Construct once (device creation is the expensive step), then call
/// [`Self::render_layer_tree`] per capture. It is a GPU context with one
/// offscreen slot, so captures reuse one device, one pipeline set and one
/// glyph atlas; it is `Send` and not `Sync`, since the context has one
/// mutator.
pub struct HeadlessRenderer {
    /// Owner-local: a capture borrows it for its length, and a capture that
    /// starts while another is running on the same renderer is refused with
    /// [`Error::FrameAlreadyActive`].
    capture: RefCell<Capture>,
    /// The adapter the device was made on, read once: it never changes, and
    /// a read during a capture would otherwise find `capture` borrowed.
    #[cfg(any(test, feature = "testing"))]
    adapter: wgpu::AdapterInfo,
}

impl std::fmt::Debug for HeadlessRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut debug = f.debug_struct("HeadlessRenderer");
        if let Ok(capture) = self.capture.try_borrow() {
            debug.field("attached", &capture.slot.is_some());
        } else {
            debug.field("busy", &true);
        }
        debug.finish_non_exhaustive()
    }
}

/// The context a headless renderer is, and the slot its captures use.
struct Capture {
    context: GpuContext,
    /// Attached by the first SDR capture and resized by a capture of another size.
    slot: Option<SlotId>,
    /// Attached on first `Rgba16Float` linear/HDR capture.
    hdr_slot: Option<SlotId>,
    /// Which slot (`slot` or `hdr_slot`) ran the most recent capture.
    #[cfg(feature = "testing")]
    last_slot: Option<SlotId>,
    mint: SlotMint,
}

static_assertions::assert_impl_all!(HeadlessRenderer: Send);
static_assertions::assert_not_impl_any!(HeadlessRenderer: Sync);

impl HeadlessRenderer {
    /// Acquire a surface-less GPU device for offscreen capture.
    ///
    /// Requests [`wgpu::Features::DUAL_SOURCE_BLENDING`] where the adapter
    /// exposes it, so a capture shows the same clip fringe a window does —
    /// `adapter::required_features` makes the same request for the same
    /// reason. Nothing else about the device is negotiated.
    ///
    /// Async because wgpu's adapter and device requests are async. Calling
    /// `GpuContext::bootstrap` and this from the same async context is the point: a
    /// blocking constructor would stall whichever executor thread it ran on,
    /// and the sync wrapper belongs to the caller (an example, a test) that
    /// owns its runtime, not to the library.
    ///
    /// # Errors
    /// Returns [`Error`] when no GPU adapter or device is available.
    pub async fn try_new() -> Result<Self> {
        Ok(Self::over(GpuContext::offscreen(WANTED_FEATURES).await?))
    }

    /// [`Self::try_new`] on the adapter that draws in software (Mesa's lavapipe, Direct3D's
    /// WARP), also where the machine has a graphics card: a golden's frames are the same on
    /// every machine with that version of it (ADR-0400 §6).
    ///
    /// # Errors
    /// Returns [`Error`] when the machine has no such adapter, as macOS has none, or it gives
    /// no device.
    #[cfg(feature = "testing")]
    pub async fn try_new_in_software() -> Result<Self> {
        let recipe = crate::device::recipe::DeviceRecipe::Offscreen {
            wanted_features: WANTED_FEATURES,
            in_software: true,
        };
        Ok(Self::over(GpuContext::windowless(recipe).await?))
    }

    fn over(mut context: GpuContext) -> Self {
        context.expect_captures(CAPTURE_FORMAT);
        #[cfg(any(test, feature = "testing"))]
        let adapter = context.adapter_info();
        Self {
            capture: RefCell::new(Capture {
                context,
                slot: None,
                hdr_slot: None,
                #[cfg(feature = "testing")]
                last_slot: None,
                mint: SlotMint::default(),
            }),
            #[cfg(any(test, feature = "testing"))]
            adapter,
        }
    }

    /// Rasterize `scene` at `size` (device pixels) and return tightly-packed
    /// (no row padding) RGBA8 pixels, top row first — ready for
    /// `image::save_buffer(.., ColorType::Rgba8)`. A retained version is
    /// walked in place, as the windowed renderer draws it (ADR-0304 §9).
    ///
    /// The surface is cleared to opaque white before the scene is drawn, so
    /// any area the scene does not paint reads as white rather than
    /// uninitialized GPU memory. A capture returns once the work it submitted
    /// has retired, refused or not, so the next one starts with no submission
    /// pending and nothing retiring in the memory ledger. A capture that failed or unwound costs the
    /// next one a fresh painter, not a failure.
    ///
    /// # Errors
    /// [`Error::InvalidTargetSize`] for a zero or over-limit size;
    /// [`Error::FrameAlreadyActive`] for a capture started while another
    /// is running on this renderer; [`Error::DeviceLost`] when the device is
    /// gone and wgpu refuses to map the readback; [`Error::ReadbackTimedOut`]
    /// when the readback's copy does not finish in time; otherwise [`Error`]
    /// when the render pass fails.
    pub fn render_scene(&self, scene: &flui_layer::Scene, size: (u32, u32)) -> Result<Vec<u8>> {
        self.render_content(scene, size, TrackTime::REST)
    }

    /// [`render_scene`](Self::render_scene) for a tree the caller keeps, made
    /// a version as [`Scene::new`](flui_layer::Scene::new) makes it.
    ///
    /// # Errors
    /// As [`render_scene`](Self::render_scene).
    pub fn render_layer_tree(&self, tree: &LayerTree, size: (u32, u32)) -> Result<Vec<u8>> {
        self.render_content(
            &flui_layer::Scene::from_version(flui_layer::SceneVersion::from_tree(tree)),
            size,
            TrackTime::REST,
        )
    }

    /// The adapter this renderer draws on, as wgpu reports it: its name and
    /// driver info are how a golden names the one adapter its references
    /// were drawn on (ADR-0400 §6).
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn adapter_info(&self) -> &wgpu::AdapterInfo {
        &self.adapter
    }

    /// Registers `draws`' program with the renderer's context, which builds
    /// its pipelines ahead of the captures that draw it and keeps them
    /// through a memory trim and a device rebuild
    /// ([`GpuContext::register_fragment_program`](crate::GpuContext::register_fragment_program)).
    ///
    /// # Errors
    /// [`Error::FrameAlreadyActive`] if a capture is active;
    /// [`Error::InvalidFragmentShader`] when `naga` rejects the program;
    /// [`Error::RegisteredProgramLimit`] when the context keeps
    /// [`crate::MAX_REGISTERED_PROGRAMS`] other programs.
    pub fn register_fragment_program(&self, draws: crate::ProgramDraws) -> Result<()> {
        let mut capture = self
            .capture
            .try_borrow_mut()
            .map_err(|_busy| Error::FrameAlreadyActive)?;
        capture.context.register_fragment_program(draws)
    }

    /// Lets go of `program`'s registration
    /// ([`GpuContext::unregister_fragment_program`](crate::GpuContext::unregister_fragment_program)).
    ///
    /// # Errors
    /// [`Error::FrameAlreadyActive`] if a capture is active.
    pub fn unregister_fragment_program(
        &self,
        program: &flui_painting::paint::FragmentProgram,
    ) -> Result<()> {
        let mut capture = self
            .capture
            .try_borrow_mut()
            .map_err(|_busy| Error::FrameAlreadyActive)?;
        capture.context.unregister_fragment_program(program);
        Ok(())
    }

    /// Arms or disarms the pass scopes of the renderer's captures: the
    /// `testing` kit's reader of pass scopes (ADR-0459 §1). A capture is
    /// timed only while they are armed, and only on a device that writes
    /// timestamps.
    ///
    /// # Errors
    /// [`Error::FrameAlreadyActive`] if a capture is active.
    #[cfg(feature = "testing")]
    pub(crate) fn arm_pass_scopes(&self, armed: bool) -> Result<()> {
        let mut capture = self
            .capture
            .try_borrow_mut()
            .map_err(|_busy| Error::FrameAlreadyActive)?;
        capture.context.arm_pass_scopes(armed);
        Ok(())
    }

    /// Bounds the renderer's cache and transient GPU memory at `budget`
    /// bytes from the next capture on; `None` derives it
    /// (ADR-0461). See [`GpuContext::set_memory_budget`].
    ///
    /// # Errors
    /// [`Error::FrameAlreadyActive`] if a capture is active.
    pub fn set_memory_budget(&self, budget: Option<u64>) -> Result<()> {
        let mut capture = self
            .capture
            .try_borrow_mut()
            .map_err(|_busy| Error::FrameAlreadyActive)?;
        capture.context.set_memory_budget(budget);
        Ok(())
    }

    /// What the renderer's GPU memory holds now, by class and holder, read
    /// from the engine's ledger: between captures it shows what a
    /// memory-pressure release left, which the next capture's report would
    /// not (ADR-0461).
    ///
    /// # Errors
    /// [`Error::FrameAlreadyActive`] if a capture is active.
    pub fn memory(&self) -> Result<flui_foundation::EngineMemory> {
        let mut capture = self
            .capture
            .try_borrow_mut()
            .map_err(|_busy| Error::FrameAlreadyActive)?;
        Ok(capture.context.memory())
    }

    /// Releases memory as the application's executor does under `level` of
    /// memory pressure, between captures. A headless renderer has no
    /// operating system notice of its own: its host passes one here, and
    /// without one the ledger's budget alone bounds it.
    ///
    /// # Errors
    /// [`Error::FrameAlreadyActive`] if a capture is active.
    pub fn reclaim(&self, level: flui_foundation::memory::MemoryPressureLevel) -> Result<()> {
        let mut capture = self
            .capture
            .try_borrow_mut()
            .map_err(|_busy| Error::FrameAlreadyActive)?;
        crate::executor::RasterBackend::reclaim(&mut capture.context, level);
        Ok(())
    }

    /// The pass times the last capture read back under the current arm; none
    /// before a capture, while disarmed, or on a device without timestamps.
    ///
    /// # Errors
    /// [`Error::FrameAlreadyActive`] if a capture is active.
    #[cfg(feature = "testing")]
    pub(crate) fn take_pass_times(&self) -> Result<Vec<flui_foundation::GpuPassTime>> {
        let mut capture = self
            .capture
            .try_borrow_mut()
            .map_err(|_busy| Error::FrameAlreadyActive)?;
        let Some(slot) = capture.last_slot else {
            return Ok(Vec::new());
        };
        let times = capture.context.take_pass_times(slot);
        Ok(times.map_or_else(Vec::new, |times| times.passes))
    }

    /// Borrows the underlying [`GpuContext`] and [`SlotMint`] for
    /// `flui_engine::testing` harnesses.
    #[cfg(feature = "testing")]
    pub(crate) fn with_testing_context<R>(
        &self,
        run: impl FnOnce(&mut GpuContext, &mut SlotMint) -> Result<R>,
    ) -> Result<R> {
        let mut capture = self
            .capture
            .try_borrow_mut()
            .map_err(|_busy| Error::FrameAlreadyActive)?;
        let Capture { context, mint, .. } = &mut *capture;
        run(context, mint)
    }

    /// Rasterizes `scene` into a 16-bit floating-point (`Rgba16Float`) offscreen
    /// target and returns tightly-packed `[r, g, b, a]` `f32` pixels, preserving
    /// sub-LSB linear precision and extended-range HDR / wide-gamut values.
    ///
    /// # Errors
    /// As [`render_scene`](Self::render_scene).
    pub fn render_scene_rgba16f(
        &self,
        scene: &flui_layer::Scene,
        size: (u32, u32),
    ) -> Result<Vec<[f32; 4]>> {
        let mut capture = self
            .capture
            .try_borrow_mut()
            .map_err(|_busy| Error::FrameAlreadyActive)?;
        let Capture {
            context,
            hdr_slot,
            #[cfg(feature = "testing")]
            last_slot,
            mint,
            ..
        } = &mut *capture;
        drain(context.domain())?;
        let captured: Result<Vec<[f32; 4]>> = (|| {
            let slot = if let Some(attached) = *hdr_slot {
                context.resize_slot(attached, size)?;
                attached
            } else {
                let id = mint.mint()?;
                context.attach_offscreen(id, size, wgpu::TextureFormat::Rgba16Float)?;
                *hdr_slot.insert(id)
            };
            #[cfg(feature = "testing")]
            {
                *last_slot = Some(slot);
            }
            context.render_slot(slot, scene, TrackTime::REST)?;
            let raw = context.read_slot_bytes(slot, 8)?;
            let mut out = Vec::with_capacity(raw.len() / 8);
            for px in raw.as_chunks::<8>().0 {
                out.push([
                    flui_foundation::half_float::decode(u16::from_le_bytes([px[0], px[1]])),
                    flui_foundation::half_float::decode(u16::from_le_bytes([px[2], px[3]])),
                    flui_foundation::half_float::decode(u16::from_le_bytes([px[4], px[5]])),
                    flui_foundation::half_float::decode(u16::from_le_bytes([px[6], px[7]])),
                ]);
            }
            Ok(out)
        })();
        let drained = drain(context.domain());
        let pixels = captured?;
        drained?;
        Ok(pixels)
    }

    fn render_content(
        &self,
        content: &flui_layer::Scene,
        size: (u32, u32),
        at: TrackTime,
    ) -> Result<Vec<u8>> {
        let mut capture = self
            .capture
            .try_borrow_mut()
            .map_err(|_busy| Error::FrameAlreadyActive)?;
        let Capture {
            context,
            slot,
            #[cfg(feature = "testing")]
            last_slot,
            mint,
            ..
        } = &mut *capture;
        // One that unwound partway left its work in flight too.
        drain(context.domain())?;
        let captured: Result<Vec<u8>> = (|| {
            let slot = if let Some(attached) = *slot {
                context.resize_slot(attached, size)?;
                attached
            } else {
                let id = mint.mint()?;
                context.attach_offscreen(id, size, CAPTURE_FORMAT)?;
                *slot.insert(id)
            };
            #[cfg(feature = "testing")]
            {
                *last_slot = Some(slot);
            }
            context.render_slot(slot, content, at)?;
            context.read_slot(slot)
        })();
        // A capture is synchronous, so it returns once its work has retired,
        // refused or not. One that reaches its readback has waited for that
        // work already; one refused partway (a frame past the prepared
        // budget) closes its frame with permits wgpu releases only on a poll
        // (`on_submitted_work_done`), and on a hardware queue the next capture
        // would find that room still held and answer `GpuBackpressure` for
        // room that is only late. The capture's own failure is the one it
        // reports.
        let drained = drain(context.domain());
        let pixels = captured?;
        drained?;
        Ok(pixels)
    }
}

/// The engine's own frames for a golden of the test kit (ADR-0400 §6): the
/// renderer an application presents through, reading back what it drew.
#[cfg(feature = "testing")]
impl flui_layer::testing::Rasterize for HeadlessRenderer {
    fn adapter(&self) -> flui_layer::testing::RasterAdapter<'_> {
        flui_layer::testing::RasterAdapter::new(
            &self.adapter.name,
            &self.adapter.driver_info,
            self.adapter.backend.to_str(),
        )
    }

    fn rasterize(
        &self,
        tree: &LayerTree,
        size: (u32, u32),
        at: TrackTime,
    ) -> std::result::Result<Vec<u8>, flui_layer::testing::RasterizeError> {
        let version = flui_layer::SceneVersion::from_tree(tree);
        Ok(self.render_content(&flui_layer::Scene::from_version(version), size, at)?)
    }
}

#[cfg(test)]
mod tests;
