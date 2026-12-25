//! One GPU context serves every presentation as a slot (ADR-0305 §1, §2).
//!
//! [`GpuContext`] owns the instance, the adapter, the device and its queue,
//! the painter, whose glyph atlas, image and path caches every slot shares,
//! the presentation blitter, and the warm-up that builds pipelines ahead of
//! the frames. What is keyed by the presentation is the slot's: an offscreen
//! slot's target texture and frame protocol ([`offscreen`]), or a window
//! slot's surface, configuration and frame protocol (`surface::slot`). Every
//! frame of either kind runs one sequence, [`GpuContext::draw_slot`].
//!
//! Slots render one at a time on the context's one mutator, so sharing the
//! caches takes no lock: the context is `Send`, so a raster thread can own it,
//! and `!Sync`, so no `&GpuContext` crosses a thread.
//!
//! [`GpuContext::bootstrap`] makes the application's one context on the
//! host's display connection, and the [`SurfaceFactory`] the owner makes
//! every window's surface with on the same instance.
//!
//! Sub-concerns live in sibling modules:
//! - [`slots`]: slot table and device-rebuild refusal tracking
//! - [`offscreen`]: an offscreen slot and the steps of its frame
//! - [`rebuild`]: [`DeviceRecipe`], loss diagnostics, and ADR-0305 §8 rebuild/adoption
//! - [`warmup`]: pipeline cache persistence, orders to the warm-up, and shared [`FramePainter`] checkout
//! - [`poisoned`]: a frame drawn again without the entry whose recording panicked
//! - [`textures`]: per-slot external texture staging, flush containment, and painter lending

use std::{any::Any, cell::Cell, marker::PhantomData, sync::Arc};

use flui_foundation::{
    FrameStamp, geometry::DeviceSize, memory::MemoryPressureLevel, panic::FirstPanic,
};
use flui_layer::{DamageRegion, Scene, TextureUpdates};
use flui_platform::{DisplayColor, DisplayConnection, SettledFrames, SubpixelOrder, SurfaceTarget};

#[cfg(not(target_arch = "wasm32"))]
use crate::pipelines::store::PipelineStore;
use crate::{
    FrameLatency,
    blit::SurfaceBlitter,
    device::domain::DeviceDomain,
    device::recipe::{DeviceRecipe, GpuDevice},
    device::{DeviceRequestId, DeviceWaker},
    error::{Error, Result},
    executor::{PresentOutcome, RedrawOwed},
    executor::{RasterBackend, SlotConfig, SlotId, SlotTarget},
    frame::painter_reports::{PainterReports, SlotFrame, SlotReport},
    frame::protocol::FrameMeasure,
    gpu_context::pipeline_warmup::PipelineWarmup,
    painter::FramePainter,
    pipelines::registered::ProgramTable,
    resources::external_textures::KeptTextures,
    resources::memory::MemoryLedger,
    surface::factory::{PendingSurface, SurfaceFactory},
    surface::slot::{SlotDevice, WindowSlot},
};

#[cfg(test)]
thread_local! {
    /// `wgpu::Instance`s this thread's contexts created. `wgpu::Adapter`'s
    /// equality cannot tell whether two contexts share an instance (an
    /// adapter from a fresh instance compares equal), so tests count instead.
    /// Per thread, so tests running in parallel threads cannot move each
    /// other's count.
    #[cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local, reason = "Const initializer; Android std macro false positive: https://github.com/rust-lang/rust-clippy/issues/13422"))]
    pub(crate) static INSTANCES_CREATED: Cell<usize> = const { Cell::new(0) };
}

#[cfg(test)]
mod faults;
mod offscreen;
mod pipeline_warmup;
mod poisoned;
pub(crate) mod probe;
mod rebuild;
mod refusal;
mod scene_images;
mod slots;
mod snapshot;
mod textures;
mod warmup;

#[cfg(test)]
use faults::ContextFaults;
use offscreen::OffscreenSlot;
use probe::DeviceProbe;
use rebuild::install_device_diagnostics;
use slots::{ContextSlot, RebuildRefusals, SlotRecord, SlotTable};

/// The one GPU context of an application (ADR-0305 §1).
///
/// Owned by the code that rasterises; never a `static` and never reached
/// ambiently (ADR-0097). `Send`, so a raster thread can take it, and not
/// `Sync`, so it has one mutator and its caches need no lock.
pub struct GpuContext {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    can_mipmap_wide: bool,
    recipe: DeviceRecipe,
    domain: Arc<DeviceDomain>,
    rebuilding: bool,
    #[cfg(not(target_arch = "wasm32"))]
    requested:
        Option<crate::device::worker::DeviceWorker<(wgpu::Adapter, wgpu::Device, wgpu::Queue)>>,
    refusals: RebuildRefusals,
    // Boxed so checking out and returning the painter per frame moves one
    // pointer rather than the full batch/cache state; `None` while checked out
    // or torn down during a device rebuild.
    painter: Option<Box<FramePainter>>,
    /// Builds pipelines ahead of the frames: made by the first order, and let
    /// go with the device.
    warmup: Option<PipelineWarmup>,
    /// The format a renderer with no slot yet has said its captures take.
    capture_format: Option<wgpu::TextureFormat>,
    #[cfg(not(target_arch = "wasm32"))]
    pipeline_store: Option<PipelineStore>,
    /// The programs the application registered, shared with the painter and
    /// the warm-up: kept through a memory trim and a device rebuild
    /// (ADR-0513 §5).
    programs: ProgramTable,
    blit: Option<SurfaceBlitter>,
    slots: SlotTable,
    lineages: crate::record::cache::DrawnLineages<SlotId>,
    loss_wake: Option<Arc<dyn Fn() + Send + Sync>>,
    painter_reports: PainterReports,
    /// Whether every slot's timestamp ring writes pass scopes, captures
    /// included: the `testing` kit's arm (ADR-0459 §1).
    #[cfg(feature = "testing")]
    pass_scopes_armed: bool,
    /// The application's bound on cache and transient bytes; `None` derives
    /// it from the shown windows (ADR-0461). Every painter this context
    /// builds, a rebuilt device's included, takes it.
    memory_budget: Option<u64>,
    /// The ledger of a painter dropped after a panic: the windows' retained
    /// images it still counts, handed to the next painter.
    kept_memory: Option<MemoryLedger>,
    draw_clock: DrawClock,
    /// In-flight window snapshot copies awaiting non-blocking `map_async`
    /// completion (ADR-0472 §3).
    pending_snapshots: Vec<snapshot::PendingSnapshot>,
    /// Test hook: skip `map_async` on the next snapshot so the staging buffer
    /// times out at `SNAPSHOT_MAP_DEADLINE` as if wgpu dropped the callback.
    #[cfg(feature = "testing")]
    drop_next_snapshot_callback: bool,
    #[cfg(test)]
    faults: ContextFaults,
    _one_mutator: PhantomData<Cell<()>>,
}

/// When the painter's draw tick advances (ADR-0461).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DrawClock {
    /// Each frame is a draw of its own: a context driven frame by frame
    /// rather than by an executor.
    PerFrame,
    /// The executor's turn is the draw, whatever number of slots it draws;
    /// `advanced` once a frame of the turn began it.
    PerTurn { advanced: bool },
}

impl std::fmt::Debug for GpuContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuContext")
            .field("adapter", &self.adapter.get_info().name)
            .field("rebuilding", &self.rebuilding)
            .field("device_lost", &self.domain.is_lost())
            .finish_non_exhaustive()
    }
}

static_assertions::assert_impl_all!(GpuContext: Send);
static_assertions::assert_not_impl_any!(GpuContext: Sync);

/// The application's one GPU context, the factory its windows' surfaces are
/// made with, and the first window's surface when there was one
/// ([`GpuContext::bootstrap`]).
#[non_exhaustive]
pub struct GpuInit {
    /// The context, for the raster executor.
    pub context: GpuContext,
    /// The owner's factory over the context's instance.
    pub factory: SurfaceFactory,
    /// The first window's surface, for its slot's attach.
    pub first_surface: Option<PendingSurface>,
}

impl std::fmt::Debug for GpuInit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GpuInit")
            .field("first_surface", &self.first_surface.is_some())
            .finish_non_exhaustive()
    }
}

impl GpuContext {
    /// The application's one context, on the host's `display`, with the
    /// factory the owner makes every window's surface with (ADR-0305 §2).
    ///
    /// Runs ADR-0244 decision 1's probe ([`Self::probe`]) over the `first`
    /// window when there is one, so the adapter chosen presents to it. The
    /// winning instance is the context's and the factory's until the
    /// application's retry of a given-up device probes again. `first` is
    /// `None` for a context of offscreen slots only.
    ///
    /// # Errors
    /// As [`Self::probe`].
    pub async fn bootstrap(
        display: Arc<dyn DisplayConnection>,
        first: Option<Arc<dyn SurfaceTarget>>,
    ) -> Result<GpuInit> {
        let DeviceProbe {
            device,
            factory,
            first_surface,
        } = Self::probe(display, first).await?;
        let GpuDevice {
            instance,
            adapter,
            device,
            queue,
            recipe,
        } = device;
        let context = Self::from_device(instance, adapter, device, queue, recipe);
        Ok(GpuInit {
            context,
            factory,
            first_surface,
        })
    }

    /// The device this context draws on now: its backend, its adapter and
    /// the limits the adapter lowered, read from the adapter, so after a
    /// rebuild it names the adapter the rebuild got.
    ///
    /// `None` while the device is lost, from the loss until a rebuild or an
    /// adopted device is installed (a given-up device included), since no
    /// device draws then; and `None` for a context of offscreen slots, whose
    /// device no backend attempt chose.
    #[must_use]
    pub fn device_report(&self) -> Option<crate::device::DeviceReport> {
        if self.rebuilding || self.domain.is_lost() {
            return None;
        }
        self.recipe.report(&self.adapter)
    }

    /// A context with no window: offscreen slots only (headless, tests).
    ///
    /// Requests whichever of `wanted_features` the adapter offers.
    /// `WGPU_BACKEND` picks the backend, so a readback suite runs on the GL
    /// fallback with `WGPU_BACKEND=gl` (ADR-0244 §1).
    ///
    /// # Errors
    /// [`Error`] when no GPU adapter or device is available.
    pub(crate) async fn offscreen(wanted_features: wgpu::Features) -> Result<Self> {
        #[cfg(test)]
        INSTANCES_CREATED.with(|created| created.set(created.get() + 1));
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle().with_env());
        let recipe = DeviceRecipe::Offscreen(wanted_features);
        let (adapter, device, queue) = recipe.request(&instance, None).await?;
        Ok(Self::from_device(instance, adapter, device, queue, recipe))
    }

    pub(crate) fn from_device(
        instance: wgpu::Instance,
        adapter: wgpu::Adapter,
        device: wgpu::Device,
        queue: wgpu::Queue,
        recipe: DeviceRecipe,
    ) -> Self {
        let can_mipmap_wide = crate::resources::mipmap::can_mipmap_wide_images(&adapter);
        let domain = DeviceDomain::new(Arc::new(device), Arc::new(queue));
        install_device_diagnostics(&domain, None);
        Self {
            instance,
            adapter,
            can_mipmap_wide,
            recipe,
            domain,
            rebuilding: false,
            #[cfg(not(target_arch = "wasm32"))]
            requested: None,
            refusals: RebuildRefusals::default(),
            painter: None,
            warmup: None,
            capture_format: None,
            #[cfg(not(target_arch = "wasm32"))]
            pipeline_store: None,
            programs: ProgramTable::default(),
            blit: None,
            slots: SlotTable::default(),
            lineages: crate::record::cache::DrawnLineages::new(),
            loss_wake: None,
            painter_reports: PainterReports::default(),
            #[cfg(feature = "testing")]
            pass_scopes_armed: false,
            memory_budget: None,
            kept_memory: None,
            draw_clock: DrawClock::PerFrame,
            pending_snapshots: Vec::new(),
            #[cfg(feature = "testing")]
            drop_next_snapshot_callback: false,
            #[cfg(test)]
            faults: ContextFaults::new(),
            _one_mutator: PhantomData,
        }
    }

    /// The device domain every slot submits through.
    pub(crate) fn domain(&self) -> &Arc<DeviceDomain> {
        &self.domain
    }

    /// The device's features.
    #[cfg(test)]
    pub(crate) fn features(&self) -> wgpu::Features {
        self.domain.device().features()
    }

    /// The adapter the device was made on, as wgpu reports it.
    #[cfg(feature = "testing")]
    pub(crate) fn adapter_info(&self) -> wgpu::AdapterInfo {
        self.adapter.get_info()
    }

    /// Test hook: drop the `map_async` callback of the next snapshot copy so
    /// it times out at `SNAPSHOT_MAP_DEADLINE` and drops its staging buffer
    /// without returning it to any pool (ADR-0472 §3).
    #[cfg(feature = "testing")]
    pub fn drop_next_snapshot_callback(&mut self) {
        self.drop_next_snapshot_callback = true;
    }

    /// The device's largest 2D texture side, the largest slot it renders.
    pub(crate) fn max_texture_dimension(&self) -> u32 {
        self.domain.device().limits().max_texture_dimension_2d
    }

    /// Attach an offscreen slot under `slot`, of `size` device pixels in
    /// `format`, an RGBA8, BGRA8, or `Rgba16Float` colour format.
    ///
    /// # Errors
    /// [`Error::InvalidTargetSize`] for a zero or over-limit side;
    /// [`Error::InvalidRenderTarget`] for another format or an id
    /// whose index holds a slot.
    pub(crate) fn attach_offscreen(
        &mut self,
        slot: SlotId,
        size: (u32, u32),
        format: wgpu::TextureFormat,
    ) -> Result<()> {
        if !matches!(
            format,
            wgpu::TextureFormat::Rgba8Unorm
                | wgpu::TextureFormat::Rgba8UnormSrgb
                | wgpu::TextureFormat::Bgra8Unorm
                | wgpu::TextureFormat::Bgra8UnormSrgb
                | wgpu::TextureFormat::Rgba16Float
        ) {
            return Err(Error::InvalidRenderTarget {
                reason: "an offscreen slot is RGBA8, BGRA8, or Rgba16Float",
            });
        }
        let texture = self.slot_texture(size, format)?;
        self.insert(
            slot,
            ContextSlot::Offscreen(Box::new(OffscreenSlot::new(Some(texture), format, size))),
        )?;
        self.warm_slot(slot);
        Ok(())
    }

    /// Attach a window slot under `slot`, presenting to `surface`.
    ///
    /// # Errors
    /// [`Error::IncompatibleSurface`] when the context's adapter cannot
    /// present to `surface`; [`Error::InvalidRenderTarget`] for an id
    /// whose index holds a slot.
    fn attach_window(
        &mut self,
        slot: SlotId,
        surface: PendingSurface,
        config: SlotConfig,
    ) -> Result<()> {
        let mut window = WindowSlot::attach(
            &self.gpu(),
            surface,
            (config.surface_color, config.display_color),
            (config.frame_latency, config.swap_mode),
            config.may_show_material,
        )?;
        window.set_shown(config.visibility.is_shown());
        window.set_debug_overlays(config.debug_overlays);
        self.insert(slot, ContextSlot::Window(Box::new(window)))?;
        self.warm_slot(slot);
        self.refresh_slot_memory();
        Ok(())
    }

    fn insert(&mut self, slot: SlotId, surface: ContextSlot) -> Result<()> {
        if self.slots.insert(slot, surface) {
            Ok(())
        } else {
            Err(Error::InvalidRenderTarget {
                reason: "the slot's index holds another slot",
            })
        }
    }

    /// Give `slot` a target of `size` device pixels; an offscreen slot's
    /// previous contents are dropped. Nothing changes for a size the slot
    /// already has.
    ///
    /// # Errors
    /// [`Error::InvalidTargetSize`] for a zero or over-limit side,
    /// which leaves the slot as it was; [`Error::InvalidRenderTarget`]
    /// for a slot that is not attached.
    pub(crate) fn resize_slot(&mut self, slot: SlotId, size: (u32, u32)) -> Result<()> {
        let max_dim = self.max_texture_dimension();
        let (adapter, domain) = (&self.adapter, &self.domain);
        let resized = match self.slots.get_mut(slot).map(|record| &mut record.target) {
            Some(ContextSlot::Offscreen(entry)) => {
                if entry.size == size && entry.texture.is_some() {
                    return Ok(());
                }
                entry.texture = Some(offscreen_texture(domain, max_dim, size, entry.format)?);
                entry.size = size;
                entry.last_frame = None;
                Ok(())
            }
            Some(ContextSlot::Window(window)) => window.resize(&slot_device(adapter, domain), size),
            None => Err(not_attached()),
        };
        self.refresh_slot_memory();
        resized
    }

    /// Detach `slot`; `false` for a stale id or one already detached.
    pub(crate) fn detach(&mut self, slot: SlotId) -> bool {
        self.pending_snapshots
            .retain(|pending| pending.slot() != slot);
        let Some(record) = self.slots.remove(slot) else {
            return false;
        };
        let SlotRecord {
            mut target,
            textures,
            timestamps,
            unread_counters,
            scene_images,
            poisoned: _,
            // Taken by the executor after each draw.
            left_out_panic: _,
            scope_answers,
            formats: _,
        } = record;
        scope_answers.close();
        // The scene images retire through the ledger, the painter's or the one
        // a torn painter left, after the submissions that may read them.
        match self.painter.as_mut() {
            Some(painter) => {
                painter.scene_images_mut().drop_detached(scene_images);
                painter.remove_slot_owed_textures(slot);
            }
            None => self.retire_unlent_cache(scene_images),
        }
        // The retained images' charges leave with them, each counted until
        // the submissions that may read its image complete.
        if let (Some(window), Some(ledger)) = (target.window_mut(), self.ledger_mut()) {
            window.release_images(ledger);
        }
        // The executor reports the slot detached even when this call panics,
        // and the host may then destroy the slot's window. So the target,
        // whose surface presents to that window, goes first, and each step
        // runs even when one before it unwound: a slot that is gone leaves
        // no surface, lineage or bind group behind. The first panic resumes
        // once all of them ran.
        let mut first = FirstPanic::new();
        first.contain(|| drop(target));
        first.contain(|| {
            #[cfg(test)]
            assert!(
                !self.faults.take_detach_panic(),
                "injected panic in a detach after the slot's target is released"
            );
            drop((textures, timestamps, unread_counters));
        });
        if let Some(dead) = self.lineages.draws(slot, None)
            && let Some(painter) = self.painter.as_mut()
        {
            first.contain(|| painter.drop_recordings_of(dead));
        }
        if let Some(blit) = self.blit.as_mut() {
            first.contain(|| blit.clear_bind_group_cache());
        }
        first.contain(|| self.forget_undrawn_formats());
        first.contain(|| self.reclaim_if_all_windows_hidden());
        first.contain(|| {
            self.domain.poll();
            self.refresh_slot_memory();
            if let Some(painter) = self.painter.as_mut() {
                painter.sweep_memory();
            }
            self.sweep_kept_memory();
        });
        first.resume();
        true
    }

    fn reclaim_if_all_windows_hidden(&mut self) {
        let any_shown = self
            .slots
            .iter()
            .any(|(_, record)| record.target.is_shown());
        if !any_shown && let Some(painter) = self.painter.as_mut() {
            painter.release_transient();
        }
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn transient_scratch_bytes(&mut self) -> Option<(usize, usize)> {
        self.painter
            .as_deref_mut()
            .map(FramePainter::transient_scratch_bytes)
    }

    /// The headroom the painter's last frame sampled its images for.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn sampled_image_headroom(&self) -> Option<f32> {
        self.painter
            .as_deref()
            .map(FramePainter::sampled_image_headroom)
    }
    /// The shared glyph atlas's misses, evictions, grows and closed frames
    /// since it was made.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn glyph_churn(&self) -> Option<crate::resources::glyph_atlas::GlyphChurn> {
        self.painter.as_deref().map(FramePainter::glyph_churn)
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn glyph_atlas_occupancy_permille(&self) -> Option<u16> {
        self.painter
            .as_ref()
            .map(|p| p.atlas_occupancies_permille().0)
    }

    /// Notes that `slot` draws `scene` with `painter`, which drops the
    /// recordings of the lineage the slot drew before once no slot draws it.
    fn note_lineage(
        &mut self,
        slot: SlotId,
        scene: &flui_layer::SceneVersion,
        painter: &mut FramePainter,
    ) {
        if let Some(dead) = self.lineages.draws(slot, Some(scene)) {
            painter.drop_recordings_of(dead);
        }
    }

    /// Draws `scene` into the whole of offscreen `slot`, cleared to the
    /// scene's background, as a headless capture does: untimed, every track
    /// at rest, replaying kept recordings. It runs the sequence of every
    /// slot frame ([`Self::draw_slot`]).
    ///
    /// # Errors
    /// [`Error::InvalidRenderTarget`] for a slot that is not an attached
    /// offscreen slot; otherwise as [`Self::draw_slot`].
    ///
    /// # Panics
    /// As [`Self::draw_slot`].
    pub(crate) fn render_slot(&mut self, slot: SlotId, scene: &Scene) -> Result<()> {
        self.draw_slot(slot, scene, SlotDraw::Capture).map(drop)
    }

    /// What `slot`'s last offscreen frame walk and recording did.
    #[cfg(test)]
    pub(crate) fn slot_counters(&self, slot: SlotId) -> crate::frame::protocol::RasterCounters {
        self.slots
            .get(slot)
            .and_then(|record| record.unread_counters)
            .unwrap_or_default()
    }

    /// Draws `scene` into `slot` as `draw` asks ([`Self::draw_once`]). A frame that unwinds in
    /// a display list or an effect layer is drawn again at once without it, by a painter made
    /// anew, and that draw's answer is the frame's (ADR-0540 §3). A capture and a lent scene
    /// leave nothing out: their caller waits for the pixels of this scene.
    ///
    /// # Errors
    /// As [`Self::draw_once`].
    ///
    /// # Panics
    /// As [`Self::draw_once`].
    fn draw_slot(&mut self, slot: SlotId, scene: &Scene, draw: SlotDraw) -> Result<PresentOutcome> {
        if let SlotDraw::Frame { .. } = draw
            && let Some(record) = self.slots.get_mut(slot)
        {
            record.poisoned.begin_frame();
        }
        loop {
            if let Some(outcome) = self.draw_once(slot, scene, draw)? {
                return Ok(outcome);
            }
            // Many draws may take longer than an owner waits for a thread that shows nothing.
            crate::pulse::beat();
        }
    }

    /// One draw of `scene` into `slot` as `draw` asks. Every frame of a slot runs
    /// this one sequence: a window's frame and tick, a scene lent to a
    /// window, an offscreen slot's frame and tick and a headless capture.
    ///
    /// 1. A device lost or being rebuilt, a slot not attached and a draw the
    ///    slot does not take are refused before any work; a window with no surface to
    ///    draw into answers [`PresentOutcome::NotShown`].
    /// 2. With texture writes waiting, a frame the submission ledger
    ///    refuses is refused before it writes them.
    /// 3. The slot's uploads and the setup of the painter and the
    ///    presentation blitter run under an error window of their own
    ///    ([`Self::prepare_frame`]).
    /// 4. The slot draws through its [`FrameProtocol::run`]: its submission
    ///    scope holds the frame's error window, whose fault is read before
    ///    anything commits, and its cleanup finishes the painter's frame on
    ///    every exit. A frame that returned reports what it did.
    /// 5. The slot's external textures come back from the painter on every
    ///    exit. A frame that unwound lets the painter go; one the device
    ///    refused also lets the slot's textures go (ADR-0460 §2); any other
    ///    puts the painter back. Texture writes no presented frame carried
    ///    are flushed.
    ///
    /// # Errors
    /// [`Error::DeviceLost`] on a lost device; [`Error::InvalidRenderTarget`]
    /// for a slot not attached or one `draw` does not reach;
    /// [`Error::InvalidTargetSize`] for an offscreen slot without a target;
    /// the ledger's refusal; [`Error::Gpu`] when the device refused the
    /// frame's setup or work; the frame's own errors.
    ///
    /// # Panics
    /// A panic of the frame is resumed once its cleanup ran (ADR-0305 §7).
    ///
    /// [`FrameProtocol::run`]: crate::frame::protocol::FrameProtocol::run
    fn draw_once(
        &mut self,
        slot: SlotId,
        scene: &Scene,
        draw: SlotDraw,
    ) -> Result<Option<PresentOutcome>> {
        if self.rebuilding || self.domain.is_lost() {
            return Err(Error::DeviceLost);
        }
        let mut window_formats = None;
        let target = match (self.slots.get(slot).map(|record| &record.target), draw) {
            (Some(ContextSlot::Window(window)), SlotDraw::Frame { .. } | SlotDraw::Lent { .. }) => {
                window_formats = window.formats();
                window.target_format()
            }
            (Some(ContextSlot::Offscreen(entry)), SlotDraw::Frame { .. } | SlotDraw::Capture) => {
                Some(entry.target_format()?)
            }
            (Some(ContextSlot::Window(_)), SlotDraw::Capture) => {
                return Err(Error::InvalidRenderTarget {
                    reason: "the slot is a window slot, which is not read back",
                });
            }
            (Some(ContextSlot::Offscreen(_)), SlotDraw::Lent { .. }) | (None, _) => {
                return Err(not_attached());
            }
        };
        let Some((format, size)) = target else {
            return Ok(Some(PresentOutcome::NotShown));
        };
        // Ordered before the frame asks: what it does not get to itself, a
        // thread builds beside it.
        if let Some(formats) = window_formats {
            self.warm_frame(slot, formats);
        }
        // Check admission ahead of `prepare_textures` only when texture writes
        // are pending: under a saturated ledger an unsubmitted `write_texture`
        // would accumulate unflushable staging bytes, whereas with no pending
        // writes `WindowSlot`'s protocol still returns its skip/`NotShown`
        // outcome first.
        if self
            .slots
            .get(slot)
            .and_then(|record| record.textures.as_ref())
            .is_some_and(|kept| kept.has_pending_writes(&self.domain))
        {
            self.domain.admits_frame()?;
        }
        let mut scope_collector = match draw {
            SlotDraw::Frame { frame, .. } if self.domain.uses_error_scopes() => {
                self.slots.get(slot).map(|record| {
                    crate::device::error_scopes::FrameScopeCollector::new(
                        Arc::clone(&record.scope_answers),
                        frame.epoch,
                    )
                })
            }
            _ => None,
        };
        let prepared = self.prepare_frame(slot, format, size, scope_collector.as_mut());
        let refusal::PreparedFrame {
            wrote,
            mut painter,
            mut blit,
        } = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                if let Some(mut collector) = scope_collector {
                    collector.mark_not_presented();
                    #[cfg(all(test, not(target_arch = "wasm32")))]
                    self.faults
                        .pending_scope_tasks
                        .extend(collector.take_tasks());
                    let _ = &mut collector;
                }
                return Err(error);
            }
        };
        if let SlotDraw::Frame { .. } = draw {
            self.swap_poisoned(slot, &mut painter);
        }
        // From here the painter is out of `self`: a panic before its frame
        // returns it through `drop_torn_painter`, which keeps its ledger.
        let mut caught = FirstPanic::new();
        let lent = caught.contain(|| {
            // Lent before the draw begins, so the draw's tick stamps them.
            scene_images::lend(&mut self.slots, &mut painter, Some(slot));
            self.begin_draw(&mut painter);
            #[cfg(test)]
            assert!(
                !self.faults.take_draw_setup_panic(),
                "injected panic between the painter's checkout and its frame"
            );
            painter.sample_tracks_at(match draw {
                SlotDraw::Frame { at, .. } => at,
                SlotDraw::Capture | SlotDraw::Lent { .. } => flui_layer::TrackTime::REST,
            });
            self.note_lineage(slot, scene.version(), &mut painter);
            painter.set_active_slot(Some(slot));
            self.lend_textures(slot, &mut painter)
        });
        let Some(own_textures) = lent else {
            if let SlotDraw::Frame { .. } = draw {
                self.swap_poisoned(slot, &mut painter);
            }
            painter.set_active_slot(None);
            scene_images::take_back(&mut self.slots, &mut painter);
            if let Some(mut collector) = scope_collector {
                collector.mark_not_presented();
                #[cfg(all(test, not(target_arch = "wasm32")))]
                self.faults
                    .pending_scope_tasks
                    .extend(collector.take_tasks());
                let _ = &mut collector;
            }
            self.blit = Some(blit);
            let _went = self.drop_torn_painter(painter, &mut caught);
            self.after_unwound_fault(slot, &mut caught);
            if wrote {
                let _flushed = caught.contain(|| self.flush_texture_writes());
            }
            caught.resume();
            unreachable!("BUG: a contained call that did not return holds its panic")
        };
        #[cfg(test)]
        self.lend_submit_faults(&mut painter);
        #[cfg(feature = "testing")]
        let armed = self.pass_scopes_armed;
        #[cfg(not(feature = "testing"))]
        let armed = false;
        let Self {
            adapter,
            domain,
            slots,
            painter_reports,
            ..
        } = self;
        let Some(SlotRecord {
            target, timestamps, ..
        }) = slots.get_mut(slot)
        else {
            unreachable!("BUG: the slot was found above and nothing removed it");
        };
        // One clock for this draw alone (ADR-0459 §2): a lent frame, or a
        // frame that was not shown, keeps its steps out of the report of the
        // frame after it.
        let mut clock = crate::device::phases::PhaseClock::default();
        let rendered = caught.contain(|| {
            let _frame = match draw {
                SlotDraw::Frame { frame, .. } => tracing::info_span!(
                    target: "flui.raster",
                    "frame",
                    %slot,
                    epoch = frame.epoch.get()
                ),
                SlotDraw::Lent { .. } | SlotDraw::Capture => {
                    tracing::info_span!(target: "flui.raster", "frame", %slot)
                }
            }
            .entered();
            painter.resize(size.0, size.1);
            let (drawn, rendered) = match (&mut *target, draw) {
                (ContextSlot::Window(window), SlotDraw::Frame { damage, frame, .. }) => {
                    let mut ring = slot_timestamps(timestamps, domain, armed, true);
                    let rendered = window.render(
                        &slot_device(adapter, domain),
                        (&mut painter, &mut blit),
                        scene,
                        damage,
                        frame,
                        ring.as_deref_mut(),
                        scope_collector.as_mut(),
                        &mut clock,
                    );
                    if let Some(ring) = ring {
                        ring.collect();
                    }
                    (SlotFrame::Managed, rendered)
                }
                (ContextSlot::Window(window), SlotDraw::Lent { font_reset }) => (
                    SlotFrame::Lent,
                    window.render_immediate(
                        &slot_device(adapter, domain),
                        &mut painter,
                        &mut blit,
                        scene,
                        font_reset,
                        &mut clock,
                    ),
                ),
                (ContextSlot::Offscreen(entry), SlotDraw::Frame { damage, frame, .. }) => {
                    let mut ring = slot_timestamps(timestamps, domain, armed, true);
                    let rendered = entry.render(
                        domain,
                        (&mut painter, &mut blit),
                        scene,
                        damage,
                        FrameMeasure {
                            timestamps: ring.as_deref_mut().map(|ring| (ring, frame.epoch)),
                            error_scopes: scope_collector.as_mut(),
                            clock: &mut clock,
                        },
                    );
                    if matches!(rendered, Ok(PresentOutcome::Presented)) {
                        entry.last_frame = Some(frame);
                    }
                    if let Some(ring) = ring {
                        ring.collect();
                    }
                    (SlotFrame::Managed, rendered)
                }
                (ContextSlot::Offscreen(entry), SlotDraw::Capture) => {
                    // A capture owes its whole target and may replay what the
                    // painter keeps. It is timed only while the pass scopes
                    // are armed, under no epoch of the owner's.
                    let mut ring = slot_timestamps(timestamps, domain, armed, false);
                    let rendered = entry.render(
                        domain,
                        (&mut painter, &mut blit),
                        scene,
                        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
                        FrameMeasure {
                            timestamps: ring
                                .as_deref_mut()
                                .map(|ring| (ring, flui_foundation::FrameEpoch::ZERO)),
                            error_scopes: None,
                            clock: &mut clock,
                        },
                    );
                    if let Some(ring) = ring {
                        ring.collect();
                    }
                    (SlotFrame::Managed, rendered)
                }
                (ContextSlot::Window(_), SlotDraw::Capture)
                | (ContextSlot::Offscreen(_), SlotDraw::Lent { .. }) => {
                    unreachable!("BUG: a draw the slot does not take was refused above")
                }
            };
            // Every draw closes its memory once, on every kind of slot: a
            // frame that ended before its content closes it here.
            painter.close_draw_memory();
            rendered.map(|outcome| {
                painter_reports.count_pipeline_builds(blit.take_pipeline_builds());
                let decided = SlotReport::of(drawn, outcome, target.counters().as_ref());
                (outcome, painter_reports.deliver(&mut painter, &decided))
            })
        });
        if let Some(mut collector) = scope_collector {
            if !matches!(rendered, Some(Ok((PresentOutcome::Presented, _)))) {
                collector.mark_not_presented();
            }
            #[cfg(all(test, not(target_arch = "wasm32")))]
            self.faults
                .pending_scope_tasks
                .extend(collector.take_tasks());
            let _ = &mut collector;
        }
        self.blit = Some(blit);
        #[cfg(test)]
        self.take_back_submit_faults(&mut painter);
        self.take_back_textures(slot, &mut painter, own_textures);
        if let SlotDraw::Frame { .. } = draw {
            self.swap_poisoned(slot, &mut painter);
        }
        scene_images::take_back(&mut self.slots, &mut painter);
        self.hold_cut_panic(slot, draw, &mut painter, &mut caught);
        let Some(rendered) = rendered else {
            let mut clean = self.drop_torn_painter(painter, &mut caught);
            self.after_unwound_fault(slot, &mut caught);
            clean &= self.domain.frame_errors().unwound().is_none();
            if wrote {
                clean &= caught.contain(|| self.flush_texture_writes()).is_some();
            }
            if clean
                && matches!(draw, SlotDraw::Frame { .. })
                && self.leave_out_poisoned(slot, scene.version(), &mut caught)
            {
                return Ok(None);
            }
            caught.resume();
            unreachable!("BUG: a contained call that did not return holds its panic")
        };
        if let Err(Error::Gpu { fault, .. }) = &rendered {
            let fault = *fault;
            self.reset_faulted_painter(slot, painter, &mut caught, fault);
            if wrote {
                let _flushed = caught.contain(|| self.flush_texture_writes());
            }
            self.resume_refused(caught, fault);
            return rendered.map(|(outcome, _)| Some(outcome));
        }
        self.painter = Some(painter);
        if wrote && !matches!(rendered, Ok((PresentOutcome::Presented, _))) {
            self.flush_texture_writes();
        }
        // Of a tessellation in a capture, or of a subscriber told of one.
        caught.resume();
        let (outcome, counters) = rendered?;
        if let Some(mut counters) = counters
            && let Some(record) = self.slots.get_mut(slot)
        {
            // Written after the present, which `FrameProtocol::run` has
            // folded no counters for: the draw's clock covers it.
            counters.phases = clock.phases();
            record.unread_counters = Some(counters);
        }
        Ok(Some(outcome))
    }

    /// Arms or disarms the pass scopes of every slot's timestamp ring from
    /// its next frame on, captures included: the `testing` kit's reader of
    /// pass scopes (ADR-0459 §1).
    #[cfg(feature = "testing")]
    pub(crate) fn arm_pass_scopes(&mut self, armed: bool) {
        self.pass_scopes_armed = armed;
        for (_, record) in self.slots.iter_mut() {
            if let Some(ring) = record.timestamps.as_mut() {
                ring.arm_pass_scopes(armed);
            }
        }
    }

    /// The pass times `slot`'s ring read back last under the current arm,
    /// with that frame's epoch; none for a slot without a ring.
    #[cfg(feature = "testing")]
    pub(crate) fn take_pass_times(
        &mut self,
        slot: SlotId,
    ) -> (
        Option<flui_foundation::FrameEpoch>,
        Vec<crate::device::timestamps::PassTime>,
    ) {
        self.domain.poll();
        self.slots
            .get_mut(slot)
            .and_then(|record| record.timestamps.as_mut())
            .map_or((None, Vec::new()), |ring| {
                ring.collect();
                ring.take_pass_times()
            })
    }

    /// Bounds the engine's GPU memory at `budget` bytes; `None` derives the
    /// bound from the shown windows and the kind of the device (ADR-0461). It
    /// holds from the next frame on, across device rebuilds. A window's
    /// retained image and what the frame in flight uses count toward it and
    /// are never evicted for it.
    pub fn set_memory_budget(&mut self, budget: Option<u64>) {
        self.memory_budget = budget;
        if let Some(painter) = self.painter.as_mut() {
            painter.memory_mut().set_explicit_budget(budget);
        }
        if let Some(kept) = self.kept_memory.as_mut() {
            kept.set_explicit_budget(budget);
        }
    }

    /// What the engine's GPU memory holds now, by class and holder, read
    /// from its ledger rather than from the last frame's report (ADR-0461).
    #[must_use]
    pub fn memory(&mut self) -> flui_foundation::EngineMemory {
        self.settle_windows();
        self.sweep_kept_memory();
        if let Some(memory) = self.with_scene_images(FramePainter::memory_snapshot) {
            return memory;
        }
        self.unlent_memory().unwrap_or_else(|| {
            MemoryLedger::on(self.domain.device(), self.memory_budget).snapshot()
        })
    }

    /// Releases the charges a panicked painter's ledger retired whose
    /// submissions completed: no painter sweeps it until one takes it over.
    fn sweep_kept_memory(&mut self) {
        if let Some(kept) = self.kept_memory.as_mut() {
            kept.sweep(
                self.domain.completed_submission(),
                self.domain.last_submission(),
            );
        }
    }

    /// Hands the ledger what the slots hold apart from the painter: the
    /// shown windows' share of the budget and the offscreen slots' targets.
    /// Called whenever a slot is shown, hidden, resized, attached or
    /// detached, and at each draw.
    fn refresh_slot_memory(&mut self) {
        let shares: Vec<(u32, u32, u32)> = self
            .slots
            .iter()
            .filter_map(|(_, record)| match &record.target {
                ContextSlot::Window(window) => window.budget_share(),
                ContextSlot::Offscreen(_) => None,
            })
            .collect();
        let offscreen = offscreen_bytes(&self.slots);
        let (completed, submitted) = (
            self.domain.completed_submission(),
            self.domain.last_submission(),
        );
        if let Some(ledger) = self.ledger_mut() {
            // A dropped target retires after the newest submission, which
            // may read it.
            ledger.sweep(completed, submitted);
            ledger.set_window_budget(shares);
            ledger.hold_offscreen_targets(offscreen);
        }
    }

    /// The ledger that counts the windows' retained images: the painter's,
    /// or the one a panicked painter left; `None` before the first painter
    /// of a device, when no image is charged.
    fn ledger_mut(&mut self) -> Option<&mut MemoryLedger> {
        match (self.painter.as_mut(), self.kept_memory.as_mut()) {
            (Some(painter), _) => Some(painter.memory_mut()),
            (None, kept) => kept,
        }
    }

    /// Gives back the memory `level` takes: the painter's holders and the
    /// slots' scene images through the ledger's order (`FramePainter::reclaim`),
    /// the scene images while no
    /// painter exists, the blitter's, and the charges whose submissions
    /// completed once the device is polled.
    pub(super) fn give_back_memory(&mut self, level: MemoryPressureLevel) {
        if level == MemoryPressureLevel::Critical {
            for (_, record) in self.slots.iter_mut() {
                if let ContextSlot::Window(window) = &mut record.target
                    && !window.is_shown()
                {
                    window.release_retained_target();
                }
            }
            self.settle_windows();
        }
        let _reclaimed = self.with_scene_images(|painter| painter.reclaim(level));
        self.reclaim_unlent_scene_images(level);
        if let Some(blit) = self.blit.as_mut() {
            blit.reclaim(level);
        }
        self.domain.poll();
        if let Some(painter) = self.painter.as_mut() {
            painter.sweep_memory();
        }
        self.sweep_kept_memory();
    }

    /// Hands the windows' released retained images to the ledger that
    /// counts them.
    fn settle_windows(&mut self) {
        let Some(ledger) = (match (self.painter.as_mut(), self.kept_memory.as_mut()) {
            (Some(painter), _) => Some(painter.memory_mut()),
            (None, kept) => kept,
        }) else {
            return;
        };
        for (_, record) in self.slots.iter_mut() {
            if let Some(window) = record.target.window_mut() {
                window.settle_memory(ledger);
            }
        }
    }

    /// Begins a draw of `painter`, checked out for a frame: the windows'
    /// released images reach its ledger, the budget follows the shown
    /// windows, and the draw tick advances once per turn, or per frame for
    /// a draw outside a turn. A painter built inside a turn draws at the
    /// turn's tick, and in a turn the memory pass waits for its end.
    fn begin_draw(&mut self, painter: &mut FramePainter) {
        let (advance, per_turn) = match &mut self.draw_clock {
            DrawClock::PerFrame => (true, false),
            DrawClock::PerTurn { advanced } => (!std::mem::replace(advanced, true), true),
        };
        // The painter is checked out: the slots' shares go to its ledger.
        let ledger = painter.memory_mut();
        ledger.set_window_budget(self.slots.iter().filter_map(
            |(_, record)| match &record.target {
                ContextSlot::Window(window) => window.budget_share(),
                ContextSlot::Offscreen(_) => None,
            },
        ));
        ledger.hold_offscreen_targets(offscreen_bytes(&self.slots));
        for (_, record) in self.slots.iter_mut() {
            if let Some(window) = record.target.window_mut() {
                window.settle_memory(ledger);
            }
        }
        painter.defer_memory_pass(per_turn);
        painter.begin_draw_at(advance);
    }

    /// The pixels offscreen `slot` holds, tightly packed, top row first,
    /// four bytes a pixel in the slot format's channel order.
    pub(crate) fn read_slot(&self, slot: SlotId) -> Result<Vec<u8>> {
        let entry = self.offscreen_slot(slot)?;
        crate::device::readback::readback_rgba(
            &self.domain,
            entry.target()?,
            entry.size.0,
            entry.size.1,
        )
    }

    /// Reads tightly-packed texels of `bytes_per_pixel` width from offscreen `slot`.
    pub(crate) fn read_slot_bytes(&self, slot: SlotId, bytes_per_pixel: u64) -> Result<Vec<u8>> {
        let entry = self.offscreen_slot(slot)?;
        crate::device::readback::readback_texels(
            &self.domain,
            entry.target()?,
            entry.size.0,
            entry.size.1,
            bytes_per_pixel,
        )
    }

    fn gpu(&self) -> SlotDevice<'_> {
        #[cfg(test)]
        return SlotDevice {
            any_surface: self.faults.any_surface,
            ..slot_device(&self.adapter, &self.domain)
        };
        #[cfg(not(test))]
        slot_device(&self.adapter, &self.domain)
    }

    fn offscreen_slot(&self, slot: SlotId) -> Result<&OffscreenSlot> {
        match self.slots.get(slot).map(|record| &record.target) {
            Some(ContextSlot::Offscreen(entry)) => Ok(entry),
            Some(ContextSlot::Window(_)) => Err(Error::InvalidRenderTarget {
                reason: "the slot is a window slot, which is not read back",
            }),
            None => Err(not_attached()),
        }
    }

    pub(super) fn window_slot(
        &mut self,
        slot: SlotId,
    ) -> Option<(&mut WindowSlot, SlotDevice<'_>)> {
        let Self {
            adapter,
            domain,
            slots,
            #[cfg(test)]
            faults,
            ..
        } = self;
        match slots.get_mut(slot).map(|record| &mut record.target) {
            Some(ContextSlot::Window(window)) => {
                #[cfg(test)]
                let gpu = SlotDevice {
                    any_surface: faults.any_surface,
                    ..slot_device(adapter, domain)
                };
                #[cfg(not(test))]
                let gpu = slot_device(adapter, domain);
                Some((window, gpu))
            }
            Some(ContextSlot::Offscreen(_)) | None => None,
        }
    }

    /// Attaches a scripted [`WindowSlot`] for `flui_engine::testing` and warms
    /// its pipelines.
    #[cfg(feature = "testing")]
    pub(crate) fn insert_scripted_window(
        &mut self,
        slot: SlotId,
        window: WindowSlot,
    ) -> Result<()> {
        self.insert(slot, ContextSlot::Window(Box::new(window)))?;
        self.warm_slot(slot);
        self.refresh_slot_memory();
        Ok(())
    }

    /// Arms a one-shot pipeline failure on the next debug-overlay draw.
    #[cfg(feature = "testing")]
    pub(crate) fn refuse_next_overlay_pipeline(&mut self) {
        if self.blit.is_none() {
            let source = self.pipeline_source();
            self.blit = Some(SurfaceBlitter::with_domain(
                Arc::clone(&self.domain),
                source,
            ));
        }
        if let Some(blit) = self.blit.as_mut() {
            blit.refuse_next_overlay_pipeline();
        }
    }

    /// Mutable access to an attached window slot for `flui_engine::testing`.
    #[cfg(feature = "testing")]
    pub(crate) fn scripted_window_mut(&mut self, slot: SlotId) -> Option<&mut WindowSlot> {
        self.slots.get_mut(slot)?.target.window_mut()
    }

    /// Draws every pass with tessellated edges in `shape` from now on, once a
    /// frame has made the painter.
    #[cfg(feature = "testing")]
    pub(crate) fn pin_edge_shape(&mut self, shape: crate::replay::edge_rects::EdgeShape) {
        if let Some(painter) = &mut self.painter {
            painter.edge_policy_mut().shape = shape;
        }
    }

    /// Polls the device and collects any completed GPU timestamps on `slot`.
    #[cfg(feature = "testing")]
    pub(crate) fn collect_slot_timestamps(&mut self, slot: SlotId) {
        self.domain.poll();
        if let Some(ring) = self
            .slots
            .get_mut(slot)
            .and_then(|record| record.timestamps.as_mut())
        {
            ring.collect();
        }
    }

    /// A slot target of `size` in `format`, bounded by the device's limit.
    fn slot_texture(&self, size: (u32, u32), format: wgpu::TextureFormat) -> Result<wgpu::Texture> {
        offscreen_texture(&self.domain, self.max_texture_dimension(), size, format)
    }
}

pub(super) fn slot_device<'a>(
    adapter: &'a wgpu::Adapter,
    domain: &'a DeviceDomain,
) -> SlotDevice<'a> {
    SlotDevice {
        adapter,
        device: domain.device(),
        queue: domain.queue(),
        #[cfg(test)]
        any_surface: false,
    }
}

/// The slot's timestamp ring, made on its first timed frame and armed as the
/// context's pass scopes are; `None` while the device offers no timestamp
/// queries, and asked again on the next frame. A draw that is not timed of
/// itself (`timed` false, a capture) has a ring only while the pass scopes
/// are armed.
fn slot_timestamps<'t>(
    ring: &'t mut Option<Box<crate::device::timestamps::GpuTimestamps>>,
    domain: &DeviceDomain,
    armed: bool,
    timed: bool,
) -> Option<&'t mut crate::device::timestamps::GpuTimestamps> {
    if !(timed || armed) {
        return None;
    }
    if ring.is_none() {
        *ring = crate::device::timestamps::GpuTimestamps::try_new(domain.device(), domain.queue());
    }
    let ring = ring.as_deref_mut()?;
    #[cfg(feature = "testing")]
    ring.arm_pass_scopes(armed);
    Some(ring)
}

pub(super) fn not_attached() -> Error {
    Error::InvalidRenderTarget {
        reason: "the slot is not attached to this context",
    }
}

/// The bytes of the offscreen slots' targets, the retained class.
fn offscreen_bytes(slots: &SlotTable) -> u64 {
    slots
        .iter()
        .filter_map(|(_, record)| match &record.target {
            ContextSlot::Offscreen(entry) => entry.texture.as_ref(),
            ContextSlot::Window(_) => None,
        })
        .fold(0_u64, |sum, texture| {
            let extent = texture.size();
            let texel = u64::from(texture.format().block_copy_size(None).unwrap_or(4));
            sum.saturating_add(u64::from(extent.width) * u64::from(extent.height) * texel)
        })
}

pub(super) fn offscreen_texture(
    domain: &DeviceDomain,
    max_dim: u32,
    size: (u32, u32),
    format: wgpu::TextureFormat,
) -> Result<wgpu::Texture> {
    let (width, height) = size;
    if width == 0 || height == 0 || width > max_dim || height > max_dim {
        return Err(Error::InvalidTargetSize { width, height });
    }
    Ok(domain.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("FLUI Offscreen Slot Target"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    }))
}

impl RasterBackend for GpuContext {
    fn attach(&mut self, slot: SlotId, target: SlotTarget, config: SlotConfig) -> Result<()> {
        match target {
            SlotTarget::Window(surface) => self.attach_window(slot, surface, config),
            SlotTarget::Offscreen { size, format } => {
                self.attach_offscreen(slot, device_extent(size)?, format)?;
                if let Some(record) = self.slots.get_mut(slot) {
                    record.target.set_shown(config.visibility.is_shown());
                    if let ContextSlot::Offscreen(entry) = &mut record.target {
                        entry.set_debug_overlays(config.debug_overlays);
                    }
                }
                if !config.debug_overlays.is_empty() {
                    self.warm_slot(slot);
                }
                self.refresh_slot_memory();
                Ok(())
            }
        }
    }

    fn resize(&mut self, slot: SlotId, size: DeviceSize) -> Result<()> {
        self.resize_slot(slot, device_extent(size)?)
    }

    fn release(&mut self, slot: SlotId) {
        if let Some(record) = self.slots.get_mut(slot)
            && let ContextSlot::Window(window) = &mut record.target
        {
            window.release();
            record.scene_images.clear();
            if let Some(blit) = self.blit.as_mut() {
                blit.clear_bind_group_cache();
            }
            self.domain.poll();
        }
    }

    fn restore(&mut self, slot: SlotId, surface: PendingSurface) -> Result<()> {
        let Some((window, gpu)) = self.window_slot(slot) else {
            return Err(Error::InvalidRenderTarget {
                reason: "a surface is restored to an attached window slot",
            });
        };
        let before = window.headroom();
        let restored = window.restore(&gpu, surface);
        let headroom_changed = before != window.headroom();
        self.warm_slot(slot);
        if headroom_changed && let Some(record) = self.slots.get_mut(slot) {
            record.scene_images.clear();
        }
        restored
    }

    fn set_display_color(&mut self, slot: SlotId, color: DisplayColor) -> Result<()> {
        match self.window_slot(slot) {
            Some((window, gpu)) => {
                let before = window.headroom();
                let configured = window.set_display_color(&gpu, color);
                let headroom_changed = before.is_some_and(|prev| window.headroom() != Some(prev));
                self.warm_slot(slot);
                if headroom_changed && let Some(record) = self.slots.get_mut(slot) {
                    record.scene_images.clear();
                }
                configured
            }
            None => Ok(()),
        }
    }

    fn set_subpixels(&mut self, slot: SlotId, order: Option<SubpixelOrder>) {
        if let Some((window, _)) = self.window_slot(slot) {
            window.set_subpixels(order);
            self.warm_slot(slot);
        }
    }

    fn set_frame_latency(&mut self, slot: SlotId, latency: FrameLatency) {
        if let Some((window, gpu)) = self.window_slot(slot) {
            window.set_frame_latency(&gpu, latency);
        }
    }

    fn set_swap_mode(&mut self, slot: SlotId, mode: flui_foundation::SwapMode) {
        if let Some((window, gpu)) = self.window_slot(slot) {
            window.set_swap_mode(&gpu, mode);
        }
    }

    fn set_debug_overlays(
        &mut self,
        slot: SlotId,
        overlays: flui_foundation::DebugOverlays,
    ) -> Result<()> {
        match self.slots.get_mut(slot).map(|record| &mut record.target) {
            Some(ContextSlot::Window(window)) => {
                window.set_debug_overlays(overlays);
                if !overlays.is_empty() {
                    self.warm_slot(slot);
                }
                Ok(())
            }
            Some(ContextSlot::Offscreen(entry)) => {
                entry.set_debug_overlays(overlays);
                if !overlays.is_empty() {
                    self.warm_slot(slot);
                }
                Ok(())
            }
            None => Err(not_attached()),
        }
    }

    fn present_grant(&self, slot: SlotId) -> Option<flui_foundation::PresentGrant> {
        match &self.slots.get(slot)?.target {
            ContextSlot::Window(window) => window.present_grant(),
            ContextSlot::Offscreen(_) => None,
        }
    }

    fn owes_redraw(&self, slot: SlotId) -> Option<RedrawOwed> {
        (self.slots.get(slot)).and_then(|record| record.target.owes_redraw())
    }

    fn take_left_out_panic(&mut self, slot: SlotId) -> Option<Box<dyn Any + Send>> {
        self.take_slot_left_out_panic(slot)
    }

    fn set_visibility(&mut self, slot: SlotId, visibility: crate::executor::SlotVisibility) {
        let shown = visibility.is_shown();
        if let Some(record) = self.slots.get_mut(slot) {
            record.target.set_shown(shown);
        } else {
            return;
        }
        self.settle_windows();
        self.refresh_slot_memory();
        if !shown {
            if let Some(blit) = self.blit.as_mut() {
                blit.clear_bind_group_cache();
            }
            self.reclaim_if_all_windows_hidden();
            self.domain.poll();
        }
    }

    fn apply_textures(&mut self, slot: SlotId, updates: TextureUpdates) -> Result<()> {
        self.apply_slot_textures(slot, updates)
    }

    fn render(
        &mut self,
        slot: SlotId,
        frame: FrameStamp,
        scene: &Scene,
        damage: DamageRegion,
        at: flui_layer::TrackTime,
    ) -> Result<PresentOutcome> {
        self.draw_slot(slot, scene, SlotDraw::Frame { damage, frame, at })
    }

    fn render_immediate(
        &mut self,
        slot: SlotId,
        scene: &Scene,
        font_reset: crate::executor::FontReset,
    ) -> Result<PresentOutcome> {
        self.draw_slot(slot, scene, SlotDraw::Lent { font_reset })
    }

    fn detach(&mut self, slot: SlotId) {
        Self::detach(self, slot);
    }

    fn kept_textures(&self, slot: SlotId) -> TextureUpdates {
        self.slots
            .get(slot)
            .and_then(|record| record.textures.as_ref())
            .map_or_else(TextureUpdates::default, KeptTextures::newest)
    }

    fn set_memory_budget(&mut self, budget: Option<u64>) {
        GpuContext::set_memory_budget(self, budget);
    }

    fn reclaim(&mut self, level: MemoryPressureLevel) {
        // ADR-0464 §1: each shown window holds one retained image with no
        // spare to drop under pressure; reclaim releases cache and transient
        // holders.
        self.give_back_memory(level);
    }

    fn reclaim_transient(&mut self) {
        if let Some(painter) = self.painter.as_mut() {
            painter.release_transient();
        }
        // The pools' buffers and textures are destroyed once the device is
        // polled, not when the pools drop them.
        self.domain.poll();
        if let Some(painter) = self.painter.as_mut() {
            painter.sweep_memory();
        }
    }

    fn begin_turn(&mut self) {
        self.draw_clock = DrawClock::PerTurn { advanced: false };
    }

    fn end_turn(&mut self) {
        let drew = matches!(self.draw_clock, DrawClock::PerTurn { advanced: true });
        // A draw outside a turn (an immediate render) is a draw of its own.
        self.draw_clock = DrawClock::PerFrame;
        if drew {
            let _passed = self.with_scene_images(FramePainter::memory_pass);
        }
        // The web has no thread to warm pipelines on: each turn that drew
        // builds a slice of what the slots ordered (ADR-0513 §6).
        #[cfg(target_arch = "wasm32")]
        if drew {
            let _left = self.step_warmup(warmup::STEP_AFTER_A_FRAME);
        }
    }

    fn is_device_lost(&self) -> bool {
        self.rebuilding || self.domain.is_lost()
    }

    fn device_report(&self) -> Option<crate::device::DeviceReport> {
        GpuContext::device_report(self)
    }

    fn lose_device(&mut self) {
        self.domain.mark_lost();
    }

    fn take_unwound_fault(&mut self) -> Option<flui_foundation::GpuFault> {
        self.domain.frame_errors().take_unwound()
    }

    fn request_device(&mut self, request_id: DeviceRequestId, waker: DeviceWaker) -> Result<()> {
        self.request(request_id, waker)
    }

    fn install_requested_device(
        &mut self,
        request_id: DeviceRequestId,
    ) -> Option<Result<Vec<(SlotId, Error)>>> {
        self.install_requested(request_id)
    }

    fn adopt_device(&mut self, device: GpuDevice) -> Vec<(SlotId, Error)> {
        self.adopt(device)
    }
    fn frame_not_presented(&mut self, slot: SlotId, settled: SettledFrames) {
        if let Some(ContextSlot::Window(window)) = self.slots.get(slot).map(|record| &record.target)
        {
            window.surface_target().frames_settled_notify(settled);
        }
    }

    fn tick_has_room(&mut self, slot: SlotId, interval: std::time::Duration) -> bool {
        match self.slots.get(slot).map(|record| &record.target) {
            Some(ContextSlot::Window(window)) => window.surface_target().tick_has_room(interval),
            Some(ContextSlot::Offscreen(_)) | None => true,
        }
    }

    fn tick_not_presented(&mut self, slot: SlotId) {
        if let Some(ContextSlot::Window(window)) = self.slots.get(slot).map(|record| &record.target)
        {
            window.surface_target().tick_settled_notify();
        }
    }

    fn can_request_devices(&self) -> bool {
        cfg!(not(target_arch = "wasm32"))
    }

    fn take_gpu_time(&mut self, slot: SlotId) -> Option<crate::executor::GpuFrameTime> {
        self.slots.get_mut(slot)?.timestamps.as_mut()?.take()
    }

    fn take_last_counters(
        &mut self,
        slot: SlotId,
    ) -> Option<crate::frame::protocol::RasterCounters> {
        self.slots.get_mut(slot)?.unread_counters.take()
    }

    fn register_fragment_program(&mut self, draws: crate::ProgramDraws) -> Result<()> {
        Self::register_fragment_program(self, draws)
    }

    fn unregister_fragment_program(&mut self, program: &flui_painting::paint::FragmentProgram) {
        Self::unregister_fragment_program(self, program);
    }

    fn set_slot_waker(&mut self, slot: SlotId, waker: crate::executor::SlotFrameWaker) {
        if let Some(record) = self.slots.get(slot) {
            record.scope_answers.set_waker(waker);
        }
    }

    fn has_pending_frame_errors(&self, slot: SlotId) -> bool {
        self.slots
            .get(slot)
            .is_some_and(|record| record.scope_answers.has_pending())
    }

    fn poll_scope_event(&mut self, slot: SlotId) -> Option<crate::executor::ScopeEvent> {
        self.slots.get(slot)?.scope_answers.pop_ready()
    }

    fn apply_late_fault(&mut self, slot: SlotId, fault: flui_foundation::GpuFault) {
        self.apply_slot_late_fault(slot, fault);
    }

    fn keep_next_image(&mut self, slot: SlotId) {
        if let Some(record) = self.slots.get_mut(slot)
            && let ContextSlot::Window(window) = &mut record.target
        {
            window.keep_next_image();
        }
    }

    fn start_snapshot(
        &mut self,
        slot: SlotId,
        ticket: crate::executor::SnapshotTicket,
        region: Option<flui_foundation::geometry::DeviceRect>,
        now: web_time::Instant,
        wake: crate::executor::SnapshotWaker,
    ) -> Option<crate::executor::SnapshotAnswer> {
        if self.rebuilding || self.domain.is_lost() {
            return Some(crate::executor::SnapshotAnswer::Refused(
                crate::executor::SnapshotRefusal::DeviceLost,
            ));
        }
        let source = match self.slots.get(slot).map(|record| &record.target) {
            Some(ContextSlot::Window(window)) => window.snapshot_source(),
            Some(ContextSlot::Offscreen(entry)) => entry.snapshot_source(),
            None => None,
        };
        let Some((texture, format, size, frame)) = source else {
            return Some(crate::executor::SnapshotAnswer::Refused(
                crate::executor::SnapshotRefusal::NoImage,
            ));
        };
        #[cfg(feature = "testing")]
        let drop_callback = std::mem::take(&mut self.drop_next_snapshot_callback);
        #[cfg(not(feature = "testing"))]
        let drop_callback = false;
        match snapshot::PendingSnapshot::start(
            slot,
            ticket,
            &self.domain,
            texture,
            format,
            size,
            frame,
            region,
            now,
            wake,
            drop_callback,
        ) {
            Ok(pending) => {
                self.pending_snapshots.push(pending);
                None
            }
            Err(refusal) => Some(crate::executor::SnapshotAnswer::Refused(refusal)),
        }
    }

    fn poll_snapshots(
        &mut self,
        now: web_time::Instant,
        into: &mut Vec<(SlotId, crate::executor::SnapshotOutcome)>,
    ) -> bool {
        snapshot::poll_pending(
            &mut self.pending_snapshots,
            &self.domain,
            self.rebuilding || self.domain.is_lost(),
            now,
            into,
        )
    }

    fn has_pending_snapshots(&self) -> bool {
        !self.pending_snapshots.is_empty()
    }
}

/// What a slot's frame draws ([`GpuContext::draw_slot`]).
#[derive(Clone, Copy)]
enum SlotDraw {
    /// A frame or a tick the executor settles, of either kind of slot:
    /// `frame` stamps it, `damage` is what it owes on top of the slot's debt,
    /// and its tracks are sampled at `at`.
    Frame {
        damage: DamageRegion,
        frame: FrameStamp,
        at: flui_layer::TrackTime,
    },
    /// A headless capture into an offscreen slot: drawn whole, untimed,
    /// every track at rest.
    Capture,
    /// A scene lent to a window outside its frames
    /// (`RasterExecutor::render_immediate`), with the fonts it carries.
    Lent {
        font_reset: crate::executor::FontReset,
    },
}

fn device_extent(size: DeviceSize) -> Result<(u32, u32)> {
    match (u32::try_from(size.width), u32::try_from(size.height)) {
        (Ok(width), Ok(height)) if width > 0 && height > 0 => Ok((width, height)),
        _ => Err(Error::InvalidTargetSize {
            width: u32::try_from(size.width).unwrap_or(0),
            height: u32::try_from(size.height).unwrap_or(0),
        }),
    }
}

#[cfg(all(test, feature = "testing", target_os = "windows"))]
mod bytecode_tests;
#[cfg(all(test, feature = "testing"))]
mod ktx2_refusal_tests;
#[cfg(all(test, feature = "testing"))]
mod layer_walk_tests;
#[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
mod layered_chain_tests;
#[cfg(all(test, feature = "testing"))]
mod memory_tests;
#[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
mod poisoned_tests;
#[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
mod refusal_tests;
#[cfg(all(test, feature = "testing"))]
mod scene_image_tests;
#[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
mod sequence_tests;
#[cfg(all(test, feature = "testing"))]
mod shared_glyph_atlas_tests;
#[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
mod swap_mode_tests;
#[cfg(test)]
mod tests;
#[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
mod unpresented_frame_tests;
#[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
mod warm_up_tests;
