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

#[cfg(test)]
use std::sync::Arc;

use std::cell::RefCell;

use flui_layer::LayerTree;

#[cfg(test)]
use crate::painter::FramePainter;
use crate::{
    error::{Error, Result},
    executor::{SlotId, SlotMint},
    gpu_context::GpuContext,
};

/// The pixel format headless capture renders and reads back in. RGBA8 maps
/// straight to a PNG without a channel swizzle.
const CAPTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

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
    #[cfg(feature = "testing")]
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
        Ok(Self::over(
            GpuContext::offscreen(
                wgpu::Features::DUAL_SOURCE_BLENDING
                    | wgpu::Features::TEXTURE_COMPRESSION_BC
                    | wgpu::Features::TEXTURE_COMPRESSION_ETC2
                    | wgpu::Features::TEXTURE_COMPRESSION_ASTC,
            )
            .await?,
        ))
    }

    fn over(mut context: GpuContext) -> Self {
        // Every capture draws in one format, so its pipelines can be built
        // while the caller prepares the first tree.
        context.warm_pipelines(CAPTURE_FORMAT, crate::pipelines::WarmupScope::FirstFrame);
        #[cfg(feature = "testing")]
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
            #[cfg(feature = "testing")]
            adapter,
        }
    }

    /// A second renderer on this one's adapter, with
    /// [`wgpu::Features::DUAL_SOURCE_BLENDING`] withheld from its device even
    /// where the adapter exposes it.
    ///
    /// This is how a test reaches the folded fallback on hardware that has the
    /// feature. Every adapter this workspace's CI and dev machines run on has
    /// it — DX12 exposes it unconditionally — so without this the fallback
    /// would ship untested on every device able to exercise it, and the
    /// feathered result would have nothing to be compared against.
    ///
    /// The twin shares this renderer's adapter, and with it the `wgpu::Instance`.
    /// A twin built from an instance of its own left two instances' devices on
    /// one adapter, and tearing the pair down blocked inside the driver on a
    /// Windows host, intermittently, for the full nextest timeout
    /// (`twin_renderers_tear_down_without_blocking`).
    ///
    /// # Errors
    /// Returns [`Error`] when no GPU adapter or device is available.
    #[cfg(test)]
    pub(crate) async fn without_dual_source_blending(&self) -> Result<Self> {
        let twin = self.context().twin(wgpu::Features::empty());
        Ok(Self::over(twin.await?))
    }

    /// Whether this renderer's device can feather a coverage-destructive
    /// blend's clip edge — the same question
    /// `GpuCapabilities::supports_dual_source_blending` answers for the
    /// windowed renderer.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn supports_dual_source_blending(&self) -> bool {
        self.context()
            .features()
            .contains(wgpu::Features::DUAL_SOURCE_BLENDING)
    }

    /// The device's largest 2D texture side, the largest target it captures.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn max_texture_dimension(&self) -> u32 {
        self.context().max_texture_dimension()
    }

    /// Detaches the renderer's slot, as a closed window's is: the next
    /// capture attaches a new one.
    #[cfg(test)]
    pub(crate) fn detach_slot(&self) {
        let mut capture = self
            .capture
            .try_borrow_mut()
            .expect("BUG: a test detaches between captures");
        let Capture {
            context,
            slot,
            hdr_slot,
            ..
        } = &mut *capture;
        if let Some(slot) = slot.take() {
            assert!(context.detach(slot), "the slot was attached");
        }
        if let Some(hdr) = hdr_slot.take() {
            assert!(context.detach(hdr), "the HDR slot was attached");
        }
        #[cfg(feature = "testing")]
        {
            capture.last_slot = None;
        }
    }

    /// The context the captures render through, outside any capture.
    #[cfg(test)]
    pub(crate) fn context(&self) -> std::cell::RefMut<'_, GpuContext> {
        std::cell::RefMut::map(
            self.capture
                .try_borrow_mut()
                .expect("BUG: a test reads the context between captures"),
            |capture| &mut capture.context,
        )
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
        self.render_content(scene, size)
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
        )
    }

    /// What the last SDR capture's walk and recording did: zero before the
    /// first capture and after one that failed.
    #[cfg(test)]
    pub(crate) fn last_counters(&self) -> crate::frame::protocol::RasterCounters {
        let capture = self.capture.borrow();
        capture
            .slot
            .map_or_else(Default::default, |slot| capture.context.slot_counters(slot))
    }

    /// The adapter this renderer draws on, as wgpu reports it: its name and
    /// driver info are how a golden names the one adapter its references
    /// were drawn on (ADR-0400 §6).
    #[cfg(feature = "testing")]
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
    /// bytes from the next capture on; `None` derives it, at least 256 MiB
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
    pub(crate) fn take_pass_times(&self) -> Result<Vec<crate::device::timestamps::PassTime>> {
        let mut capture = self
            .capture
            .try_borrow_mut()
            .map_err(|_busy| Error::FrameAlreadyActive)?;
        let Some(slot) = capture.last_slot else {
            return Ok(Vec::new());
        };
        Ok(capture.context.take_pass_times(slot).1)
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
        drain(context)?;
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
            context.render_slot(slot, scene)?;
            let raw = context.read_slot_bytes(slot, 8)?;
            let mut out = Vec::with_capacity(raw.len() / 8);
            for px in raw.as_chunks::<8>().0 {
                out.push([
                    f16_to_f32(u16::from_le_bytes([px[0], px[1]])),
                    f16_to_f32(u16::from_le_bytes([px[2], px[3]])),
                    f16_to_f32(u16::from_le_bytes([px[4], px[5]])),
                    f16_to_f32(u16::from_le_bytes([px[6], px[7]])),
                ]);
            }
            Ok(out)
        })();
        let drained = drain(context);
        let pixels = captured?;
        drained?;
        Ok(pixels)
    }

    fn render_content(&self, content: &flui_layer::Scene, size: (u32, u32)) -> Result<Vec<u8>> {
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
        drain(context)?;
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
            context.render_slot(slot, content)?;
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
        let drained = drain(context);
        let pixels = captured?;
        drained?;
        Ok(pixels)
    }

    /// A capture that keeps its frames: see [`RetainedCapture`].
    ///
    /// # Errors
    /// [`Error::InvalidTargetSize`] for a zero or over-limit size.
    #[cfg(test)]
    pub(crate) fn retained_capture(&self, size: (u32, u32)) -> Result<RetainedCapture> {
        let domain = Arc::clone(self.context().domain());
        self.retained_capture_in_domain(size, domain)
    }

    #[cfg(test)]
    pub(crate) fn retained_capture_with_limits(
        &self,
        size: (u32, u32),
        limits: crate::device::domain::PreparedIrLimits,
    ) -> Result<RetainedCapture> {
        let domain =
            crate::device::domain::DeviceDomain::sharing_errors(self.context().domain(), limits);
        self.retained_capture_in_domain(size, domain)
    }

    #[cfg(test)]
    fn retained_capture_in_domain(
        &self,
        size: (u32, u32),
        domain: Arc<crate::device::domain::DeviceDomain>,
    ) -> Result<RetainedCapture> {
        let (width, height) = size;
        let max_dim = self.max_texture_dimension();
        if width == 0 || height == 0 || width > max_dim || height > max_dim {
            return Err(Error::InvalidTargetSize { width, height });
        }
        let device = Arc::clone(domain.device());
        let surface = create_capture_texture(&device, width, height);
        let surface_view = surface.create_view(&wgpu::TextureViewDescriptor::default());
        let timestamps =
            crate::device::timestamps::GpuTimestamps::try_new(domain.device(), domain.queue());
        Ok(RetainedCapture {
            domain: Arc::clone(&domain),
            queue: Arc::clone(domain.queue()),
            device,
            painter: FramePainter::with_domain(Arc::clone(&domain), CAPTURE_FORMAT, size),
            offscreen: crate::blit::SurfaceBlitter::with_domain(domain, None),
            surface,
            surface_view,
            frame: crate::frame::protocol::FrameProtocol::new(),
            size,
            intermediate_required: false,
            fail_after_begin: false,
            panic_after_record: false,
            fail_after_record: false,
            refused_call: None,
            last_plan: None,
            last_ir: None,
            keep_ir: false,
            lineage: crate::record::cache::DrawnLineages::new(),
            timestamps,
            epoch: flui_foundation::FrameEpoch::ZERO,
            reports: crate::frame::painter_reports::PainterReports::default(),
            report: crate::frame::protocol::RasterCounters::default(),
            present_again: None,
        })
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
    ) -> std::result::Result<Vec<u8>, flui_layer::testing::RasterizeError> {
        Ok(self.render_layer_tree(tree, size)?)
    }
}

/// The retained capture's stand-in for a swapchain image.
#[cfg(test)]
fn create_capture_texture(device: &wgpu::Device, width: u32, height: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("FLUI Headless Capture Target"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: CAPTURE_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

/// Copies `texture` to a mappable buffer and de-pads the 256-byte-aligned
/// rows into a tight `width * height * 4` RGBA8 buffer.
///
/// The row arithmetic is `u64` throughout, and that is hardening rather
/// than a fix: every caller bounds both axes by `max_texture_dimension_2d`
/// before any GPU work, so `width * 4` cannot reach `u32::MAX` and the `u32`
/// form would not wrap today. It is `u64` so that the invariant is local to
/// this function instead of resting on a check in a different one — the
/// failure mode it avoids is a *silent* wrap (`width = 2^30` makes
/// `width * 4` zero) that would size the staging buffer at zero bytes and
/// re-enter the `wgpu-core` panic, which is worth one conversion not to have
/// to re-derive later.
pub(crate) fn readback_rgba(
    domain: &crate::device::domain::DeviceDomain,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
) -> Result<Vec<u8>> {
    readback_texels(domain, texture, width, height, 4)
}

pub(crate) fn readback_texels(
    domain: &crate::device::domain::DeviceDomain,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    bytes_per_pixel: u64,
) -> Result<Vec<u8>> {
    domain.poll()?;
    let device = domain.device();
    let align = u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let unpadded_row_bytes = u64::from(width) * bytes_per_pixel;
    let padded_row_bytes = unpadded_row_bytes.div_ceil(align) * align;

    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("FLUI Headless Capture Readback Staging"),
        size: padded_row_bytes * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let mut encoder = crate::frame::encoder::FrameEncoder::new(
        device,
        Some("FLUI Headless Capture Readback Encoder"),
    );
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                // `u32` because wgpu's layout field is. In range by
                // construction: every caller bounds `width` by
                // `max_texture_dimension_2d` before any GPU work, so
                // `width * 4` padded to 256 is far below `u32::MAX`.
                bytes_per_row: Some(u32::try_from(padded_row_bytes).expect(
                    "BUG: every capture bounds width by max_texture_dimension_2d \
                         before readback",
                )),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    let copied = domain.submit(domain.prepare(encoder.finish(), Vec::new())?)?;

    map_for_read(device, staging.slice(..), copied)?;

    let mapped = staging.slice(..).get_mapped_range().expect(
        "BUG: readback staging buffer must be mapped — map_for_read answered Ok for \
             this same slice",
    );
    // `usize` for indexing; the `u64` row math above is already known to
    // fit this address space or `create_buffer` would have failed first.
    let tight_size = (unpadded_row_bytes * u64::from(height)) as usize;
    let mut pixels = Vec::with_capacity(tight_size);
    for row in 0..u64::from(height) {
        let start = (row * padded_row_bytes) as usize;
        let end = start + unpadded_row_bytes as usize;
        pixels.extend_from_slice(&mapped[start..end]);
    }
    // The view holds the buffer's mapping; it ends before the de-padded copy
    // is checked and returned.
    drop(mapped);
    debug_assert_eq!(
        pixels.len(),
        tight_size,
        "the de-padded readback must be exactly width*height*bytes_per_pixel"
    );
    Ok(pixels)
}

/// Converts an IEEE-754 binary16 bit pattern (`f16`) to `f32`.
pub(crate) fn f16_to_f32(bits: u16) -> f32 {
    let sign = u32::from(bits >> 15) << 31;
    let exp = u32::from((bits >> 10) & 0x1F);
    let mant = u32::from(bits & 0x03FF);
    let f32_bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            // Subnormal f16 normalized into f32 exponent range.
            let mut m = mant;
            let mut e = 127u32 - 14;
            while (m & 0x0400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x03FF;
            sign | (e << 23) | (m << 13)
        }
    } else if exp == 0x1F {
        // Infinity or NaN.
        sign | (0xFF << 23) | (mant << 13)
    } else {
        sign | ((exp + 127 - 15) << 23) | (mant << 13)
    };
    f32::from_bits(f32_bits)
}

/// A windowless stand-in for a window slot's frame path, for
/// tests of partial frames: it keeps a [`FrameProtocol`] and a "surface"
/// texture across frames and runs each frame through the same
/// [`FrameProtocol::plan`] and [`FrameProtocol::run`] a window slot
/// does, recording content through the same `frame::protocol::record_frame_content`
/// (the partial-frame scissor and clear included). Only the clear, the
/// content encoding and presentation target are its own ([`FrameSteps`]),
/// and it owns its painter where a slot draws with the context's.
///
/// Crate-private and test-only: the public golden-image API is settled with
/// the CPU backend (ADR-0087 §2), and this exists to pin the GPU partial
/// path's pixels, which a swapchain cannot be read back to show.
///
/// [`FrameProtocol`]: crate::frame::protocol::FrameProtocol
/// [`FrameProtocol::plan`]: crate::frame::protocol::FrameProtocol::plan
/// [`FrameProtocol::run`]: crate::frame::protocol::FrameProtocol::run
/// [`FrameSteps`]: crate::frame::protocol::FrameSteps
#[cfg(test)]
pub(crate) struct RetainedCapture {
    domain: Arc<crate::device::domain::DeviceDomain>,
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    painter: FramePainter,
    offscreen: crate::blit::SurfaceBlitter,
    /// Stands in for the swapchain image the windowed path presents.
    surface: wgpu::Texture,
    surface_view: wgpu::TextureView,
    frame: crate::frame::protocol::FrameProtocol,
    size: (u32, u32),
    /// Stands in for a surface without `COPY_SRC`: every frame renders
    /// through the retained target.
    intermediate_required: bool,
    /// When set, the next frame's content pass fails (after the retained
    /// target was begun) and the flag clears itself.
    fail_after_begin: bool,
    /// When set, the next frame panics once its content is recorded, before
    /// it is submitted, and the flag clears itself.
    panic_after_record: bool,
    /// When set, the next frame fails once its content is recorded, before
    /// it is submitted, and the flag clears itself.
    fail_after_record: bool,
    /// A call wgpu refuses that the next frame's content makes, once.
    refused_call: Option<RefusedCall>,
    last_plan: Option<crate::frame::damage::FramePlan>,
    /// The IR the last frame that recorded content recorded.
    last_ir: Option<Vec<u8>>,
    /// Whether a frame keeps its IR in `last_ir`.
    keep_ir: bool,
    /// The lineage of the version the capture last drew, as the context
    /// keeps each slot's.
    lineage: crate::record::cache::DrawnLineages<()>,
    /// Times each frame on the GPU, as a window slot's ring does, where the
    /// device writes timestamps; each frame takes the next epoch.
    timestamps: Option<Box<crate::device::timestamps::GpuTimestamps>>,
    epoch: flui_foundation::FrameEpoch,
    /// The capture's painter work and what its reports counted, as a
    /// `GpuContext` keeps them for its painter.
    reports: crate::frame::painter_reports::PainterReports,
    /// The last frame's report ([`Self::counters`]).
    report: crate::frame::protocol::RasterCounters,
    /// The second pass of the next frame, when it presents twice
    /// ([`Self::present_again_next_frame`]); taken by that frame.
    present_again: Option<SecondPass>,
}

/// What the second pass of a frame presented twice meets, as a window
/// slot's re-present after a suboptimal present does.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SecondPass {
    /// The same scene is drawn again and presented.
    Drawn,
    /// The surface hands out no texture: the frame ends not shown.
    NotShown,
}

/// A call wgpu refuses that a capture's frame makes in its content step
/// ([`RetainedCapture::refuse_next_frame_call`]).
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RefusedCall {
    /// A copy past the target's bounds, encoded on the frame's thread: the
    /// frame's own work.
    CopyOutOfBounds,
    /// A texture of no size, created on another thread while the frame's
    /// window is open: not the frame's work.
    TextureOnAnotherThread,
    /// [`Self::CopyOutOfBounds`] encoded and finished on another thread, as
    /// the encode worker records, and submitted with the frame's commands.
    CopyEncodedOnAnotherThread,
}

#[cfg(test)]
impl RetainedCapture {
    /// The next frame's content makes `call`, which wgpu refuses.
    pub(crate) fn refuse_next_frame_call(&mut self, call: RefusedCall) {
        self.refused_call = Some(call);
    }

    /// The surface's pixels as tight RGBA8 rows, top row first.
    ///
    /// # Errors
    /// [`Error::ReadbackTimedOut`] when the GPU stalls.
    pub(crate) fn read_rgba(&self) -> Result<Vec<u8>> {
        readback_rgba(&self.domain, &self.surface, self.size.0, self.size.1)
    }

    pub(crate) fn read_retained_rgba(&self) -> Result<Vec<u8>> {
        let texture = self
            .frame
            .retained_texture()
            .expect("a committed frame exists");
        readback_rgba(&self.domain, texture, self.size.0, self.size.1)
    }

    /// Writes `rgba` into `(x, y, width, height)` of the retained target, as
    /// a stale previous frame would have left it. Panics before the target
    /// exists.
    pub(crate) fn paint_retained(
        &self,
        (x, y, width, height): (u32, u32, u32, u32),
        rgba: [u8; 4],
    ) {
        let texture = self
            .frame
            .retained_texture()
            .expect("the retained target is allocated by a retained frame");
        let data: Vec<u8> = std::iter::repeat_n(rgba, (width * height) as usize)
            .flatten()
            .collect();
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            &data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
    }

    /// Makes the next frame panic once its content is recorded, before it is
    /// submitted: a raster-side panic in the middle of a frame.
    pub(crate) fn panic_after_next_record(&mut self) {
        self.panic_after_record = true;
    }

    /// Makes the next frame's content pass fail after it began the retained
    /// target.
    pub(crate) fn fail_next_frame_after_begin(&mut self) {
        self.fail_after_begin = true;
    }

    /// Makes the next frame's content pass fail once it is recorded, before
    /// it is submitted.
    pub(crate) fn fail_next_frame_after_record(&mut self) {
        self.fail_after_record = true;
    }

    /// Makes the next frame's submission fail, as a submission the device
    /// domain refuses does.
    pub(crate) fn refuse_next_submission(&mut self) {
        self.painter
            .lend_submit_faults(crate::painter::SubmitFaults {
                panics_ahead: 0,
                fail_next: true,
            });
    }

    /// The oldest GPU frame time read back and not taken yet (ADR-0388).
    pub(crate) fn take_gpu_time(&mut self) -> Option<crate::executor::GpuFrameTime> {
        self.timestamps.as_mut()?.take()
    }

    /// Whether the capture's device writes timestamps, so its frames are
    /// timed.
    pub(crate) const fn has_frame_timer(&self) -> bool {
        self.timestamps.is_some()
    }

    /// The capture's timestamp ring, where its device writes timestamps.
    pub(crate) fn timestamps_mut(
        &mut self,
    ) -> Option<&mut crate::device::timestamps::GpuTimestamps> {
        self.timestamps.as_deref_mut()
    }

    /// Sets the debug overlays drawn on this capture's frames (ADR-0459 §4).
    pub(crate) fn set_debug_overlays(&mut self, overlays: flui_foundation::DebugOverlays) {
        self.frame.set_debug_overlays(overlays);
    }

    /// Registers a one-texel external texture of `rgba` under `id`, or, when
    /// `id` is registered already, replaces its content through
    /// `ExternalTextureRegistry::update`, as a video decoder hands over its
    /// next frame behind the same id.
    /// Applies external-texture updates as the windowed renderer does.
    pub(crate) fn apply_texture_updates(
        &mut self,
        updates: flui_layer::TextureUpdates,
    ) -> Result<()> {
        self.painter.apply_texture_updates(updates)
    }

    pub(crate) fn set_solid_texture(&mut self, id: flui_painting::paint::TextureId, rgba: [u8; 4]) {
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("retained capture external texture"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let registry = self.painter.external_texture_registry_mut();
        if registry.get(id).is_some() {
            registry
                .update(id, texture)
                .expect("registered compatible texture");
        } else {
            registry
                .register(
                    id,
                    texture,
                    crate::resources::external_textures::ExternalTextureDescriptor::new(
                        crate::resources::external_textures::ExternalSampling::Nearest,
                        crate::resources::external_textures::ExternalAlpha::Straight,
                        crate::resources::external_textures::ExternalColorEncoding::EncodedSrgb,
                    ),
                )
                .expect("supported test texture");
        }
    }

    /// Renders every later frame through the retained target, as on a
    /// surface without `COPY_SRC`.
    pub(crate) fn require_intermediate(&mut self) {
        self.intermediate_required = true;
    }

    /// Reclaims the painter's caches at `level`, between frames, as the
    /// windowed renderer does under memory pressure.
    pub(crate) fn reclaim(&mut self, level: flui_foundation::memory::MemoryPressureLevel) {
        self.painter.reclaim(level);
    }

    /// Makes every later glyph placement that needs room miss as a full
    /// glyph atlas does, until `full` is `false`.
    pub(crate) fn hold_glyph_atlas_full(&mut self, full: bool) {
        self.painter.hold_glyph_atlas_full(full);
    }

    /// Marks the painter's image atlas full, so the frame boundary resets it
    /// once an entry goes a frame unused.
    pub(crate) fn mark_image_atlas_full(&mut self) {
        self.painter.mark_image_atlas_full();
    }

    /// The capture's glyph atlas misses and evictions since its painter was
    /// made.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn glyph_churn(&self) -> crate::resources::glyph_atlas::GlyphChurn {
        self.painter.glyph_churn()
    }

    /// How many faces the capture's glyph rasterizer has registered.
    pub(crate) fn glyph_face_count(&mut self) -> usize {
        self.painter.glyph_face_count()
    }

    /// Keeps the IR each later frame records, for [`Self::last_ir`].
    pub(crate) fn keep_recorded_ir(&mut self) {
        self.keep_ir = true;
    }

    /// The IR the last frame recorded before its replay, as bytes; `None`
    /// before a frame recorded with [`Self::keep_recorded_ir`] on.
    pub(crate) fn last_ir(&self) -> Option<&[u8]> {
        self.last_ir.as_deref()
    }

    /// The plan the last frame ran.
    pub(crate) fn last_plan(&self) -> Option<crate::frame::damage::FramePlan> {
        self.last_plan
    }

    /// Whether the retained target holds a valid committed frame.
    #[cfg(feature = "testing")]
    pub(crate) fn is_retained_valid(&self) -> bool {
        self.frame.is_retained_valid()
    }

    /// Applies a late browser WebGPU error-scope fault to this capture's frame
    /// protocol, as `WindowSlot::reset_after_late_fault` does (ADR-0460 §1, §3).
    #[cfg(feature = "testing")]
    pub(crate) fn reset_after_late_fault(&mut self) {
        self.frame
            .reset_after_late_fault(Some(self.painter.memory_mut()));
    }

    /// How many recordings the painter's cache keeps, and the entries its
    /// evictions looked at since the last call.
    pub(crate) fn recording_cache_work(&mut self) -> (usize, u64) {
        self.painter.recording_cache_work()
    }

    /// Bounds the painter's cache and transient memory at `budget` bytes.
    pub(crate) fn set_memory_budget(&mut self, budget: u64) {
        self.painter.memory_mut().set_explicit_budget(Some(budget));
    }

    /// The capture's painter, for a test that reads or changes its caches
    /// between frames.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn painter_mut(&mut self) -> &mut FramePainter {
        &mut self.painter
    }

    /// Renders `scene` as a window slot renders a lent scene: a frame no
    /// damage producer accounted for, which no report carries.
    ///
    /// # Errors
    /// The frame's failure.
    pub(crate) fn render_unmanaged(
        &mut self,
        scene: &flui_layer::Scene,
    ) -> Result<crate::executor::PresentOutcome, Error> {
        self.frame.begin_unmanaged();
        let result =
            self.render_with_fonts(scene, crate::frame::protocol::FontSource::Ordinary, false);
        self.frame.end_unmanaged();
        self.report_frame(crate::frame::painter_reports::SlotFrame::Lent, &result);
        result
    }

    /// The headless twin of `WindowSlot::render_immediate`: a plugin's scene, with
    /// the fonts it carries, rendered outside the damage protocol.
    pub(crate) fn render_immediate(
        &mut self,
        scene: &flui_layer::Scene,
        reset_fonts: bool,
    ) -> Result<crate::executor::PresentOutcome, Error> {
        self.frame.begin_unmanaged();
        let result = self.render_with_fonts(
            scene,
            crate::frame::protocol::FontSource::Plugin,
            reset_fonts,
        );
        self.frame.end_unmanaged();
        self.report_frame(crate::frame::painter_reports::SlotFrame::Lent, &result);
        result
    }

    /// Exercises the same source admission before managed damage planning.
    pub(crate) fn render_plugin_frame(
        &mut self,
        scene: &flui_layer::Scene,
        reset_fonts: bool,
    ) -> Result<crate::executor::PresentOutcome, Error> {
        let rendered = self.render_with_fonts(
            scene,
            crate::frame::protocol::FontSource::Plugin,
            reset_fonts,
        );
        self.report_frame(crate::frame::painter_reports::SlotFrame::Managed, &rendered);
        rendered
    }

    /// Opens a frame and renders `scene` with the fonts of `source`
    /// (`reset_fonts` drops the ones an earlier plugin scene registered).
    fn render_with_fonts(
        &mut self,
        scene: &flui_layer::Scene,
        source: crate::frame::protocol::FontSource,
        reset_fonts: bool,
    ) -> Result<crate::executor::PresentOutcome, Error> {
        self.frame.begin_frame();
        self.frame.apply_external_texture_damage(
            self.painter.external_texture_registry_mut(),
            None,
            self.size,
        );
        self.frame
            .select_font_source(&mut self.painter, source, reset_fonts);
        self.render_frame_inner(scene)
    }

    /// The report of the frame just run, decided as `GpuContext::draw_slot`
    /// decides a slot's (`SlotReport::of`); a frame that failed, a
    /// withheld report included, shows zero.
    fn report_frame(
        &mut self,
        drawn: crate::frame::painter_reports::SlotFrame,
        rendered: &Result<crate::executor::PresentOutcome, Error>,
    ) {
        let counters = self.frame.counters();
        self.report = rendered
            .as_ref()
            .ok()
            .and_then(|&outcome| {
                let decided = crate::frame::painter_reports::SlotReport::of(
                    drawn,
                    outcome,
                    counters.as_ref(),
                );
                self.reports.deliver(&mut self.painter, &decided)
            })
            .unwrap_or_default();
    }

    /// Makes the next frame present twice, as a window slot presents a frame
    /// again after a suboptimal present: the surface is reconfigured and the
    /// second pass of the same frame meets `second`.
    pub(crate) fn present_again_next_frame(&mut self, second: SecondPass) {
        self.present_again = Some(second);
    }
}

/// The capture's side of `FrameProtocol::run`.
#[cfg(test)]
struct CaptureFrame<'a> {
    painter: &'a mut FramePainter,
    offscreen: &'a mut crate::blit::SurfaceBlitter,
    scene: &'a flui_layer::Scene,
    fail: &'a mut bool,
    panic: &'a mut bool,
    fail_recorded: &'a mut bool,
    refused_call: Option<RefusedCall>,
    /// The IR the frame recorded, read before it is replayed.
    ir: Option<&'a mut Option<Vec<u8>>>,
}

#[cfg(test)]
impl crate::frame::protocol::FrameSteps for CaptureFrame<'_> {
    fn content(
        &mut self,
        _view: &wgpu::TextureView,
        texture: &wgpu::Texture,
        _retained: bool,
        partial: Option<&flui_layer::Region>,
        reads: crate::record::cache::CachePolicy,
        encoder: &mut crate::frame::encoder::FrameEncoder,
    ) -> Result<crate::frame::protocol::RasterCounters> {
        if std::mem::take(self.fail) {
            return Err(Error::Timeout);
        }
        // The capture's texture keeps alpha, so a transparent background
        // reads as alpha 0 (ADR-0469 §2).
        let clear = crate::frame::clear::ClearColor::offscreen(self.scene.version().background());
        let recorded = crate::frame::protocol::record_frame_content(
            self.painter,
            self.scene,
            partial,
            reads,
            clear,
        )?;
        if let Some(ir) = self.ir.as_deref_mut() {
            *ir = Some(self.painter.recorded_ir());
        }
        assert!(
            !std::mem::take(self.panic),
            "injected panic after the frame was recorded"
        );
        if std::mem::take(self.fail_recorded) {
            return Err(Error::Timeout);
        }
        let initial_load = if partial.is_none() {
            wgpu::LoadOp::Clear(clear.wgpu())
        } else {
            wgpu::LoadOp::Load
        };
        self.painter
            .render_to_texture_with_load(texture, initial_load, encoder)?;
        let copy_out_of_bounds = |encoder: &mut crate::frame::encoder::FrameEncoder| {
            let size = texture.size();
            encoder.copy_texture_to_texture(
                texture.as_image_copy(),
                wgpu::TexelCopyTextureInfo {
                    origin: wgpu::Origin3d {
                        x: size.width,
                        y: 0,
                        z: 0,
                    },
                    ..texture.as_image_copy()
                },
                size,
            );
        };
        match self.refused_call {
            Some(RefusedCall::CopyOutOfBounds) => copy_out_of_bounds(encoder),
            Some(RefusedCall::CopyEncodedOnAnotherThread) => {
                let device = self.painter.domain().device();
                let commands = std::thread::scope(|scope| {
                    scope
                        .spawn(|| {
                            let mut worker =
                                crate::frame::encoder::FrameEncoder::new(device, Some("worker"));
                            copy_out_of_bounds(&mut worker);
                            worker.finish()
                        })
                        .join()
                        .expect("the worker encodes")
                });
                let at = encoder.split();
                let _after =
                    encoder.insert(at, commands, crate::frame::encoder::GpuWork::default());
            }
            Some(RefusedCall::TextureOnAnotherThread) => {
                let device = self.painter.domain().device();
                std::thread::scope(|scope| {
                    let _refused = scope.spawn(|| {
                        device.create_texture(&wgpu::TextureDescriptor {
                            label: Some("refused on another thread"),
                            size: wgpu::Extent3d {
                                width: 0,
                                height: 0,
                                depth_or_array_layers: 1,
                            },
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format: CAPTURE_FORMAT,
                            usage: wgpu::TextureUsages::TEXTURE_BINDING,
                            view_formats: &[],
                            texture_binding_view_dimension: None,
                        })
                    });
                });
            }
            None => {}
        }
        Ok(recorded)
    }

    fn blit(
        &mut self,
        retained: &wgpu::Texture,
        surface: &wgpu::Texture,
        view: &wgpu::TextureView,
        encoder: &mut crate::frame::encoder::FrameEncoder,
    ) -> Result<Arc<crate::device::domain::PreparedPermit>> {
        self.offscreen.encode_presentation(
            retained,
            surface,
            view,
            (
                crate::surface::color::OutputEncoding::Identity,
                crate::frame::clear::ClearColor::offscreen(self.scene.version().background()),
            ),
            encoder,
        )
    }

    fn submit(
        &mut self,
        encoder: crate::frame::encoder::FrameEncoder,
        permits: crate::device::domain::SubmissionPermits,
    ) -> Result<()> {
        self.painter
            .submit_frame_encoder(encoder, permits)
            .map(|_| ())
    }

    fn committed(&mut self) {
        self.painter.commit_scene_images();
    }

    fn unwound(&mut self) {
        self.painter.drop_recordings();
    }

    fn finish(&mut self) {
        self.painter.finish_frame();
    }

    fn ledger(&mut self) -> &mut crate::resources::memory::MemoryLedger {
        self.painter.memory_mut()
    }

    fn inspect_overlays(&mut self) -> Result<()> {
        crate::frame::protocol::inspect_scene_overlay_marks(self.painter, self.scene)
    }

    fn overlay(
        &mut self,
        overlays: flui_foundation::DebugOverlays,
        recorded_tint_phase: u8,
        damage: crate::blit::overlay::OverlayDamage<'_>,
        target: crate::frame::protocol::FrameTarget<'_>,
        encoder: &mut crate::frame::encoder::FrameEncoder,
    ) -> crate::blit::overlay::OverlayEncoded {
        crate::frame::protocol::encode_frame_overlays(
            (
                self.painter,
                self.offscreen,
                crate::surface::color::OutputEncoding::Identity,
            ),
            (overlays, recorded_tint_phase),
            damage,
            target,
            encoder,
        )
    }

    fn painter(&mut self) -> &mut FramePainter {
        self.painter
    }
}

#[cfg(test)]
impl RetainedCapture {
    fn render_frame_inner(
        &mut self,
        scene: &flui_layer::Scene,
    ) -> Result<crate::executor::PresentOutcome, Error> {
        use crate::executor::PresentOutcome;
        use crate::frame::damage::FramePlan;

        // The capture is driven frame by frame: each frame is a draw.
        self.frame.settle_memory(self.painter.memory_mut());
        self.painter.begin_draw();
        let plan = self.frame.plan_scene(
            &mut self.painter,
            &mut self.lineage,
            scene,
            self.size,
            self.intermediate_required,
        );
        self.last_plan = Some(plan);
        if plan == FramePlan::Skip {
            // A frame with no damage still ages the entries, as a window's.
            self.painter.end_frame_memory();
            return Ok(PresentOutcome::NoDamage);
        }
        let mut steps = CaptureFrame {
            painter: &mut self.painter,
            offscreen: &mut self.offscreen,
            scene,
            fail: &mut self.fail_after_begin,
            panic: &mut self.panic_after_record,
            fail_recorded: &mut self.fail_after_record,
            refused_call: self.refused_call.take(),
            ir: self.keep_ir.then_some(&mut self.last_ir),
        };
        self.epoch = self.epoch.next();
        let epoch = self.epoch;
        let ran = self.frame.run(
            plan,
            &self.domain,
            crate::frame::protocol::FrameTarget {
                view: &self.surface_view,
                texture: &self.surface,
                size: self.size,
                format: CAPTURE_FORMAT,
            },
            &mut steps,
            crate::frame::protocol::FrameMeasure {
                timestamps: self.timestamps.as_deref_mut().map(|ring| (ring, epoch)),
                error_scopes: None,
                clock: &mut crate::frame::phases::PhaseClock::default(),
            },
        );
        if let Some(ring) = self.timestamps.as_mut() {
            ring.collect();
        }
        let (_, owed) = ran?;
        owed.paid();
        // As a window slot after a suboptimal present: the reconfigure owes
        // a full repaint, and the same scene is presented again as a second
        // pass of this frame, which a surface that hands out no texture ends
        // not shown.
        match self.present_again.take() {
            Some(SecondPass::Drawn) => {
                self.frame.surface_changed();
                self.render_frame_inner(scene)
            }
            Some(SecondPass::NotShown) => {
                self.frame.surface_changed();
                Ok(PresentOutcome::NotShown)
            }
            None => Ok(PresentOutcome::Presented),
        }
    }
}

#[cfg(test)]
/// The frame entry points a readback test drives, as the windowed renderer's.
impl RetainedCapture {
    /// Render `scene` with the damage the capture holds.
    pub(crate) fn render_scene(
        &mut self,
        scene: &flui_layer::Scene,
    ) -> Result<crate::executor::PresentOutcome, Error> {
        let rendered =
            self.render_with_fonts(scene, crate::frame::protocol::FontSource::Ordinary, false);
        self.report_frame(crate::frame::painter_reports::SlotFrame::Managed, &rendered);
        rendered
    }

    pub(crate) fn resize(&mut self, _width: u32, _height: u32) {
        // The capture's size is fixed at construction; a resize is modelled
        // by what the windowed renderer does to its frame state.
        self.frame.surface_changed();
    }

    pub(crate) fn mark_dirty(&mut self, rect: flui_foundation::geometry::Rect<f64>) {
        self.frame.mark_dirty(rect, self.size);
    }

    /// Owes `damage`, as a window slot applies a publication's damage:
    /// a region rect by rect.
    pub(crate) fn apply_damage(&mut self, damage: flui_layer::DamageRegion) {
        self.frame.apply_damage(damage);
    }

    /// The last frame's report: what its passes' walk, recording and
    /// encoding did, with the painter's work since the previous report; zero
    /// for a skipped, failed or not-shown frame and after a lent scene, which
    /// leave the painter's work to the next report.
    pub(crate) fn counters(&self) -> crate::frame::protocol::RasterCounters {
        self.report
    }

    pub(crate) fn mark_full_repaint(&mut self) {
        self.frame.mark_full_repaint();
    }

    /// The next frame's error window records `fault` as it opens, as the
    /// device's handler records an error of the frame's work.
    pub(crate) fn fault_next_frame(&self, fault: flui_foundation::GpuFault) {
        self.domain.frame_errors().arm(fault);
    }

    /// The fault of a frame that unwound, as its owner takes it.
    pub(crate) fn take_unwound_fault(&self) -> Option<flui_foundation::GpuFault> {
        self.domain.frame_errors().take_unwound()
    }

    /// Whether the frame protocol holds a retained target.
    pub(crate) fn holds_retained_target(&self) -> bool {
        self.frame.retained_texture().is_some()
    }

    /// Why the next frame repaints in full, when it does.
    pub(crate) fn owed_full(&self) -> Option<flui_layer::FullReason> {
        self.frame.owed_full()
    }

    /// The calls the capture's painter made into a lyon tessellator since it
    /// was made.
    pub(crate) const fn tessellator_calls(&self) -> u64 {
        self.painter.batcher.tessellator.lyon_calls()
    }
}

/// How long a capture waits for its readback before reporting the GPU stalled.
///
/// Generous against a software rasterizer on a loaded CI runner, and far below
/// nextest's ten-minute kill, so a stall is a failure the caller sees, not a
/// process that never returns.
const READBACK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// The readback's poll: wait for `submission` (the copy the capture just
/// submitted), or for every submission when wgpu gave no index for it (a
/// submission that did not start), at most [`READBACK_TIMEOUT`].
///
/// Generic over the index (`wgpu::PollType` is this enum at
/// `wgpu::SubmissionIndex`) so a test can inspect the wait without a device.
const fn readback_wait<T>(submission: Option<T>) -> wgpu::wgt::PollType<T> {
    wgpu::wgt::PollType::Wait {
        submission_index: submission,
        timeout: Some(READBACK_TIMEOUT),
    }
}

/// The poll that drains a capture's device: every submission so far, at most
/// [`READBACK_TIMEOUT`].
const fn drain_wait() -> wgpu::wgt::PollType<wgpu::SubmissionIndex> {
    wgpu::wgt::PollType::Wait {
        submission_index: None,
        timeout: Some(READBACK_TIMEOUT),
    }
}

/// Waits for every submission on `context`'s device and retires what it held.
fn drain(context: &GpuContext) -> Result<()> {
    readback_wait_outcome(
        &context.domain().device().poll(drain_wait()),
        READBACK_TIMEOUT,
    )?;
    context.domain().poll()?;
    Ok(())
}

/// The readback wait's outcome as the capture's result: a wait that ran out
/// is [`Error::ReadbackTimedOut`]; a wrong submission index cannot
/// happen, because the index is the one the copy's own submit returned.
fn readback_wait_outcome(
    polled: &Result<wgpu::PollStatus, wgpu::PollError>,
    waited: std::time::Duration,
) -> Result<()> {
    match polled {
        Ok(_) => Ok(()),
        Err(wgpu::PollError::Timeout) => Err(Error::ReadbackTimedOut { waited }),
        // A backend that cannot block (WebGPU, where the browser drives
        // progress) answers every wait so; the readback cannot complete there.
        Err(wgpu::PollError::CantWait) => Err(Error::GpuProgress {
            source: wgpu::PollError::CantWait,
        }),
        Err(wgpu::PollError::WrongSubmissionIndex(requested, completed)) => unreachable!(
            "BUG: the readback waits on the index its own submit returned, yet wgpu \
             reported index {requested} (last completed {completed}) as never submitted"
        ),
    }
}

/// Maps `slice` of a readback staging buffer for reading once `submission`,
/// the copy into it, has finished, waiting at most [`READBACK_TIMEOUT`].
///
/// Waits for that copy, not the whole queue (unless wgpu gave the copy no
/// index, see [`readback_wait`]): the renderer is
/// another thread's slow capture must not run this one out of time. The
/// staging buffer is the caller's own, made `MAP_READ` for this readback and
/// neither mapped nor destroyed before, so wgpu refuses the map only when the
/// device is gone (lost, or destroyed): that refusal is
/// [`Error::DeviceLost`]. A wait that runs out is
/// [`Error::ReadbackTimedOut`].
pub(crate) fn map_for_read(
    device: &wgpu::Device,
    slice: wgpu::BufferSlice<'_>,
    submission: Option<wgpu::SubmissionIndex>,
) -> Result<()> {
    let (answer, answered) =
        std::sync::mpsc::sync_channel::<std::result::Result<(), wgpu::BufferAsyncError>>(1);
    slice.map_async(wgpu::MapMode::Read, move |outcome| {
        // A send fails only when the wait below gave up and dropped the
        // receiver; that readback already answered `ReadbackTimedOut`.
        answer.send(outcome).ok();
    });
    readback_wait_outcome(&device.poll(readback_wait(submission)), READBACK_TIMEOUT)?;
    match answered.try_recv() {
        Ok(Ok(())) => Ok(()),
        Ok(Err(wgpu::BufferAsyncError)) => Err(Error::DeviceLost),
        Err(not_answered) => unreachable!(
            "BUG: wgpu runs a map's callback by the time a wait for the submission \
             that last used the buffer returns, yet the readback's map is \
             unanswered ({not_answered})"
        ),
    }
}

#[cfg(test)]
mod target_size_tests {
    use super::HeadlessRenderer;
    use crate::error::Error;
    use flui_layer::LayerTree;

    /// A zero-sized capture is a `Result`, not a panic.
    ///
    /// wgpu rejects a zero-byte `MAP_READ` buffer by panicking inside
    /// `wgpu-core` (`BufferSize::new(..).unwrap()`), so without this guard a
    /// caller that took the size from user input — a zero-sized screenshot
    /// request — aborts the process. The guard
    /// runs before any GPU work, so this needs no device: the assertions below
    /// are reached even where `HeadlessRenderer::try_new` would fail.
    pub(super) fn zero_sized_capture_is_a_typed_error() {
        let Ok(renderer) = pollster::block_on(HeadlessRenderer::try_new()) else {
            // No adapter on this host, so no renderer to ask.
            return;
        };
        let tree = LayerTree::default();

        // `2^30` is the case that matters most: it is NOT zero, so it passes a
        // naive zero-check, and `width * 4` in `u32` wraps to exactly zero —
        // which would size the staging buffer at zero bytes and re-enter the
        // panic this guard exists to prevent.
        for size in [(0, 760), (900, 0), (0, 0), (1 << 30, 1), (65536, 65536)] {
            match renderer.render_layer_tree(&tree, size) {
                Err(Error::InvalidTargetSize { width, height }) => {
                    assert_eq!((width, height), size, "the error carries the request");
                }
                other => panic!("expected InvalidTargetSize for {size:?}, got {other:?}"),
            }
        }
    }
}

/// Serialized with the other GPU readbacks: its module name matches the
/// `gpu-readback` test group in `.config/nextest.toml`.
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod warmup_readback_tests {
    use super::HeadlessRenderer;
    use flui_layer::LayerTree;

    /// A headless renderer starts its capture format's pipelines on a worker
    /// when it is made, and its first capture takes them (ADR-0456 §6).
    ///
    /// Red-check: drop the `warm_pipelines` call from `HeadlessRenderer::over`
    /// and no warm-up is under way before the first capture.
    #[test]
    fn a_new_renderer_warms_its_capture_pipelines_and_the_first_capture_takes_them() {
        let renderer = match pollster::block_on(HeadlessRenderer::try_new()) {
            Ok(renderer) => renderer,
            Err(error) => {
                crate::tests::support::resolve_unavailable_gpu(
                    &error.to_string(),
                    crate::tests::support::is_gpu_required(),
                );
                return;
            }
        };
        assert!(renderer.context().is_warming_up(), "made, it is warming up");
        renderer
            .render_layer_tree(&LayerTree::default(), (8, 8))
            .expect("the capture draws");
        let context = renderer.context();
        assert!(!context.is_warming_up(), "the capture took the warm-up");
        assert_eq!(context.builds().pipeline_sets, 1);
    }
}

/// Serialized with the other GPU readbacks: its module name matches the
/// `gpu-readback` test group in `.config/nextest.toml`.
#[cfg(all(test, feature = "testing"))]
mod map_failure_readback_tests {
    use super::map_for_read;
    use crate::error::Error;

    /// A readback whose device is gone answers `DeviceLost`, where it once
    /// discarded the refused map and panicked at `get_mapped_range` with a
    /// `BUG:` message.
    ///
    /// `Device::destroy` makes the device invalid at once, the state a lost
    /// device is in, so wgpu refuses the map on every backend without waiting
    /// for a driver to drop the device.
    #[test]
    fn a_readback_on_a_destroyed_device_answers_device_lost() {
        let Some((device, queue)) =
            crate::tests::support::try_test_device_and_queue("map_failure_readback_tests")
        else {
            return;
        };
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("map_failure_readback_tests staging"),
            size: u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let submitted = queue.submit(std::iter::empty());
        device.destroy();

        let mapped = map_for_read(&device, staging.slice(..), submitted);

        assert!(
            matches!(mapped, Err(Error::DeviceLost)),
            "a map refused because the device is gone is DeviceLost, got {mapped:?}"
        );
    }
}

/// Serialized with the other GPU readbacks: its module name matches the
/// `gpu-readback` test group in `.config/nextest.toml`.
#[cfg(test)]
mod twin_readback_tests {
    use flui_layer::LayerTree;

    fn repeated_capture_resizes_and_recovers_after_invalid_geometry() {
        use flui_foundation::geometry::Rect;
        use flui_layer::{Layer, LayerNode, PictureLayer};
        use flui_painting::{Canvas, paint::Paint, styling::Color};

        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };
        let picture = |size: u32, invalid: bool, clipped: bool| {
            let mut canvas = Canvas::new();
            if invalid {
                // Finite but inverted: the engine refuses it as a fault of
                // the list.
                canvas.clip_rect(Rect::from_xywh(1.0, 0.0, -1.0, 1.0));
            } else if clipped {
                canvas.clip_rect(Rect::from_xywh(
                    0.0,
                    0.0,
                    f64::from(size) / 2.0,
                    f64::from(size),
                ));
            }
            canvas.draw_rect(
                Rect::from_xywh(0.0, 0.0, f64::from(size), f64::from(size)),
                &Paint::fill(if clipped { Color::RED } else { Color::BLUE }).with_anti_alias(false),
            );
            LayerTree::new(LayerNode::new(Layer::from(PictureLayer::new(
                canvas.finish(),
            ))))
        };
        for size in [8, 16, 4] {
            let pixels = renderer
                .render_layer_tree(&picture(size, false, true), (size, size))
                .expect("cached capture resizes its viewport and clip");
            for y in 0..size {
                for x in 0..size {
                    let index = ((y * size + x) * 4) as usize;
                    let expected = if x < size / 2 {
                        [255, 0, 0, 255]
                    } else {
                        [255, 255, 255, 255]
                    };
                    assert_eq!(
                        &pixels[index..index + 4],
                        &expected,
                        "clipped capture size={size} pixel=({x},{y})"
                    );
                }
            }
            let pixels = renderer
                .render_layer_tree(&picture(size, false, false), (size, size))
                .expect("the next capture has no stale clip");
            for (index, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
                assert_eq!(
                    *pixel,
                    [0, 0, 255, 255],
                    "unclipped capture size={size} pixel=({},{})",
                    index % size as usize,
                    index / size as usize
                );
            }
        }
        // The inverted clip is a fault of its list, which is left out
        // (ADR-0463 §1): the capture presents without it.
        let pixels = renderer
            .render_layer_tree(&picture(8, true, false), (8, 8))
            .expect("a list with an inverted clip is left out of its capture");
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| *pixel == [255, 255, 255, 255]),
            "nothing of the left-out list is drawn"
        );
        let pixels = renderer
            .render_layer_tree(&picture(8, false, false), (8, 8))
            .expect("the capture after a left-out list draws");
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| *pixel == [0, 0, 255, 255])
        );
    }

    /// A capture returns once its work has retired, so one refused partway
    /// leaves nothing in flight that holds the budget: the next capture of a
    /// frame that does not fit is refused for good, as when nothing came
    /// before it, not held back with `GpuBackpressure`.
    ///
    /// A capture of a frame refused partway, then the whole budget reserved
    /// at once.
    ///
    /// Red-check: drop the drain after the capture in `render_content` and
    /// the reserve answers `Backpressure`.
    fn a_refused_capture_returns_with_its_work_retired() {
        use crate::error::Error;
        use flui_foundation::geometry::Rect;
        use flui_layer::{BackdropFilterLayer, Layer, PictureLayer};
        use flui_painting::paint::{BlendMode, ImageFilter, ImageSampling, ImageTransform};

        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };
        // On a target as wide as the device allows, a shifted backdrop's
        // halo takes its copy past the texture limit, after the picture
        // under it was prepared.
        let widest = renderer.max_texture_dimension();
        let span = f64::from(widest);
        let mut canvas = flui_painting::Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, span, 4.0),
            &flui_painting::paint::Paint::fill(flui_painting::styling::Color::WHITE),
        );
        let mut tree = LayerTree::new(Layer::from(PictureLayer::new(canvas.finish())));
        tree.push_child(
            tree.root(),
            Layer::from(BackdropFilterLayer::new(
                ImageFilter::Transform {
                    transform: ImageTransform::try_new(1.0, 0.0, 0.0, 1.0, 0.25, 0.0)
                        .expect("a translation"),
                    sampling: ImageSampling::Linear,
                },
                BlendMode::Src,
                Rect::from_xywh(0.0, 0.0, span, 4.0),
            )),
        );
        // Refused partway: its encoder is discarded unsubmitted, and the
        // frame's permits wait for the next poll.
        let outcome = renderer.render_layer_tree(&tree, (widest, 4));
        assert!(
            matches!(
                outcome,
                Err(Error::PreparedResourceLimit {
                    resource: "backdrop copy dimension",
                    ..
                })
            ),
            "{:?}",
            outcome.map(|bytes| bytes.len())
        );
        let domain = std::sync::Arc::clone(renderer.context().domain());
        let whole = crate::device::domain::PreparedIrLimits::default().cost;
        let reserved = domain.reserve(whole).map(drop);
        assert!(
            reserved.is_ok(),
            "the refused capture's work still holds the budget: {reserved:?}"
        );
    }

    /// A capture that unwinds in the middle of its frame costs the next one a
    /// fresh painter over the same pipelines, not a failure: the painter is
    /// taken for the frame, so the unwound frame's half-recorded state never
    /// reaches the next one, and the device domain's frame scope ends with
    /// the unwind.
    fn an_unwound_capture_leaves_the_next_capture_drawing() {
        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };
        renderer
            .render_layer_tree(&LayerTree::default(), (8, 8))
            .expect("an empty tree captures");
        let built = renderer.context().builds();
        renderer.context().panic_in_next_frame();
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _pixels = renderer.render_layer_tree(&LayerTree::default(), (8, 8));
        }));
        assert!(failed.is_err(), "the injected panic unwinds the capture");
        let pixels = renderer
            .render_layer_tree(&LayerTree::default(), (4, 4))
            .expect("the capture after an unwound one draws");
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| *pixel == [255, 255, 255, 255])
        );
        assert_eq!(
            renderer.context().builds().glyph_atlases,
            built.glyph_atlases + 1,
            "the unwound frame's painter is discarded and the next frame builds one"
        );
        assert_eq!(
            renderer.context().builds().pipeline_sets,
            built.pipeline_sets,
            "the unwound frame's pipelines are kept for the next painter"
        );
    }

    /// The twin used to come from a `wgpu::Instance` of its own, which left two
    /// instances' devices on one adapter; on a Windows host tearing such a pair
    /// down blocked inside the driver about once in eight, until nextest killed
    /// the test after ten minutes. Twelve cycles make a regression near-certain
    /// to show there.
    ///
    /// The instance count is the deterministic half: the hang only shows on
    /// some hosts and some runs, but a twin built from a fresh instance makes
    /// the pair cost two instances every time. (`wgpu::Adapter` equality cannot
    /// say this: an adapter from a fresh instance compares equal.)
    ///
    /// Red-check: build the twin with `HeadlessRenderer::acquire` (a fresh
    /// instance) instead of from the first renderer's adapter.
    #[test]
    fn twin_renderers_tear_down_without_blocking() {
        // Also here, so the one headless GPU test carries both contracts: a
        // zero-sized or overflowing capture is a typed error, not a panic.
        super::target_size_tests::zero_sized_capture_is_a_typed_error();
        an_unwound_capture_leaves_the_next_capture_drawing();
        a_refused_capture_returns_with_its_work_retired();
        repeated_capture_resizes_and_recovers_after_invalid_geometry();
        let instances = || crate::gpu_context::INSTANCES_CREATED.with(std::cell::Cell::get);
        for _ in 0..12 {
            let before = instances();
            let Some(renderer) = crate::tests::support::renderer_or_skip() else {
                return;
            };
            let twin = pollster::block_on(renderer.without_dual_source_blending())
                .expect("an adapter that answered once must answer again with fewer features");
            let created = instances() - before;
            if created != 1 {
                // Leaked, not dropped: dropping two instances' devices is the
                // teardown that blocks, and the failure should report at once.
                #[expect(
                    clippy::mem_forget,
                    reason = "leaked so a failing check reports before the blocking device teardown"
                )]
                std::mem::forget(twin);
                #[expect(
                    clippy::mem_forget,
                    reason = "leaked so a failing check reports before the blocking device teardown"
                )]
                std::mem::forget(renderer);
                panic!("a renderer and its twin must share one wgpu::Instance; created {created}");
            }
            let tree = LayerTree::default();
            for capture in [&renderer, &twin] {
                let pixels = capture
                    .render_layer_tree(&tree, (8, 8))
                    .expect("an empty tree captures");
                assert_eq!(pixels.len(), 8 * 8 * 4);
            }
            drop(twin);
            drop(renderer);
        }
    }
}
