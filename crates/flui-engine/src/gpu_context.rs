//! One GPU context serves every presentation as a slot (ADR-0305 §1, §2).
//!
//! [`GpuContext`] owns the instance, the adapter, the device and its queue,
//! and one painter, whose pipeline library (one set per target format), glyph
//! atlas, image and path caches every slot shares, and the presentation blit
//! pipelines (one per surface format). What is keyed by the presentation is
//! the slot's: an offscreen slot's target texture, or a window slot's
//! surface, configuration and frame protocol (`surface::slot`).
//!
//! Slots render one at a time on the context's one mutator, so sharing the
//! caches takes no lock: the context is `Send`, so a raster thread can own it,
//! and `!Sync`, so no `&GpuContext` crosses a thread.
//!
//! [`GpuContext::bootstrap`] makes the application's one context on the
//! host's display connection, and the [`SurfaceFactory`] the owner makes
//! every window's surface with on the same instance.

use std::{cell::Cell, marker::PhantomData, sync::Arc};

use flui_foundation::{
    FrameStamp, geometry::DeviceSize, memory::MemoryPressureLevel, panic::FirstPanic,
};
use flui_layer::{DamageRegion, Scene, TextureUpdates};
use flui_platform::{DisplayColor, DisplayConnection, SurfaceTarget};
use rustc_hash::FxHashMap;

#[cfg(not(target_arch = "wasm32"))]
use crate::pipelines::store::PipelineStore;
#[cfg(not(target_arch = "wasm32"))]
use crate::pipelines::{
    set::PipelineSet,
    warmup::{Warmed, WarmupStart},
};
use crate::{
    FrameLatency,
    blit::SurfaceBlitter,
    device::backend::Attempt,
    device::domain::DeviceDomain,
    device::probe::{DeviceProbe, GpuDevice},
    error::{Error, Result},
    executor::PresentOutcome,
    executor::{DeviceRequestId, DeviceWaker, RasterBackend, SlotConfig, SlotId, SlotTarget},
    frame::painter_reports::{PainterReports, WindowFrame, WindowReport},
    layers::dispatcher::LayerDispatcher,
    painter::FramePainter,
    pipelines::WarmupScope,
    pipelines::library::PipelineLibrary,
    resources::external_textures::{ExternalTextureRegistry, KeptTextures},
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

mod slots;
use slots::{ContextSlot, OffscreenSlot, RebuildRefusals, SlotTable};

/// How a context's device was requested, so a rebuild asks for the same kind
/// on the same instance (ADR-0305 §8).
#[derive(Debug, Clone, Copy)]
pub(crate) enum DeviceRecipe {
    /// The backend ADR-0244's probe chose, with the device
    /// `adapter::device_on` negotiates from the adapter's capabilities.
    Probed(Attempt),
    /// wgpu's default device plus whichever of these features the adapter
    /// offers: offscreen contexts.
    Offscreen(wgpu::Features),
}

impl DeviceRecipe {
    /// An adapter on `instance` that presents to `surface` when one is named,
    /// and its device.
    async fn request(
        self,
        instance: &wgpu::Instance,
        surface: Option<&wgpu::Surface<'static>>,
    ) -> Result<(wgpu::Adapter, wgpu::Device, wgpu::Queue)> {
        let adapter = self.adapter(instance, surface).await?;
        let (device, queue) = self.device(&adapter).await?;
        Ok((adapter, device, queue))
    }

    /// An adapter on `instance` that presents to `surface` when one is named:
    /// what the rebuild asks on the executor's thread, since the surface is a
    /// slot's (ADR-0305 §8).
    async fn adapter(
        self,
        instance: &wgpu::Instance,
        surface: Option<&wgpu::Surface<'static>>,
    ) -> Result<wgpu::Adapter> {
        match self {
            Self::Probed(attempt) => {
                crate::device::adapter::adapter_for(instance, attempt, surface).await
            }
            Self::Offscreen(_) => instance
                .request_adapter(&crate::device::adapter::trusted_adapter_options(
                    wgpu::PowerPreference::HighPerformance,
                    surface,
                ))
                .await
                .map_err(Error::adapter_request),
        }
    }

    /// This recipe's device on `adapter`: what the rebuild asks on a worker,
    /// since the driver may take hundreds of milliseconds to answer it.
    async fn device(self, adapter: &wgpu::Adapter) -> Result<(wgpu::Device, wgpu::Queue)> {
        match self {
            Self::Probed(_) => crate::device::adapter::device_on(adapter)
                .await
                .map(|(_, device, queue)| (device, queue)),
            Self::Offscreen(wanted_features) => offscreen_device(adapter, wanted_features).await,
        }
    }
}

/// An offscreen context's device on `adapter`.
async fn offscreen_device(
    adapter: &wgpu::Adapter,
    wanted_features: wgpu::Features,
) -> Result<(wgpu::Device, wgpu::Queue)> {
    // Deliberately NOT `adapter::request_flui_device`: an offscreen context
    // wants wgpu's default (downlevel-friendly) device rather than the
    // probed attempt's capability-negotiated one, plus the features asked for,
    // which change what the rendered pixels look like, and the pipeline
    // cache and timestamp queries (ADR-0388), which change none, wherever the
    // adapter offers them.
    adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("FLUI GPU Context Device"),
            required_features: adapter.features()
                & (wanted_features
                    | wgpu::Features::PIPELINE_CACHE
                    | wgpu::Features::TIMESTAMP_QUERY),
            ..Default::default()
        })
        .await
        .map_err(Error::device_creation)
}

/// Wait for an adapter request on the executor's thread, which enumerates the
/// instance's adapters: its device is asked on a worker (ADR-0305 §8).
#[cfg(not(target_arch = "wasm32"))]
fn block_on<T>(request: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    pollster::block_on(request)
}

/// On the web a request is a future the owner spawns, which the inline
/// executor cannot wait for: the device stays lost.
#[cfg(target_arch = "wasm32")]
fn block_on<T>(request: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    drop(request);
    Err(Error::GpuUnavailable)
}

/// What a context has built over its life, read by the tests that pin the
/// sharing ADR-0305 §1 decides.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ContextBuilds {
    /// Devices requested: one per context.
    pub(crate) devices: usize,
    /// Glyph atlases built: one per painter the context built.
    pub(crate) glyph_atlases: usize,
    /// Pipeline sets built: one per painter and per further target format.
    pub(crate) pipeline_sets: usize,
}

/// The one GPU context of an application (ADR-0305 §1).
///
/// Owned by the code that rasterises; never a `static` and never reached
/// ambiently (ADR-0097). `Send`, so a raster thread can take it, and not
/// `Sync`, so it has one mutator and its caches need no lock.
pub struct GpuContext {
    /// The instance the factory makes every window surface on (ADR-0305 §2),
    /// made on the host's display connection. The executor makes no surface
    /// on it; the device rebuild (§8) requests its adapter here.
    instance: wgpu::Instance,
    /// The adapter the device was requested on; a rebuild can pick another.
    adapter: wgpu::Adapter,
    /// How the device was requested, so a rebuild asks for the same kind.
    recipe: DeviceRecipe,
    domain: Arc<DeviceDomain>,
    /// A device rebuild is under way: set before the new device replaces
    /// the old one and cleared once every slot is on it, so a rebuild that
    /// unwinds part way leaves the device lost (ADR-0305 §8).
    rebuilding: bool,
    /// The replacement device a rebuild asked for, under way on its worker
    /// until the executor installs it (ADR-0305 §8).
    #[cfg(not(target_arch = "wasm32"))]
    requested:
        Option<crate::device::worker::DeviceWorker<(wgpu::Adapter, wgpu::Device, wgpu::Queue)>>,
    /// What the attempts of the rebuild under way refused.
    refusals: RebuildRefusals,
    /// The painter every slot records and replays with: its pipelines per
    /// target format, the glyph atlas and the image and path caches.
    ///
    /// Taken for the length of a frame. A frame that unwinds tears what it
    /// was recording, so the painter is dropped then and only its pipeline
    /// library is kept, in `pipelines` (ADR-0305 §7). Boxed so `GpuContext`
    /// stays small on the stack and `take_painter` moves a pointer per frame.
    painter: Option<Box<FramePainter>>,
    /// The pipelines of a painter a frame unwound with, for the next painter
    /// to build on: a panic costs the caches every slot shares, not the
    /// pipelines.
    pipelines: Option<PipelineLibrary>,
    /// The worker that builds this device's pipelines ahead of the frames,
    /// with what it was ordered and what it still owes (ADR-0420 §2). `None`
    /// until a slot names a format, and where the OS refused the thread; a
    /// worker that panicked stays here, ended, so that nothing orders its
    /// device's pipelines again.
    #[cfg(not(target_arch = "wasm32"))]
    warmup: Option<crate::pipelines::warmup::PipelineWarmup>,
    /// The driver's pipeline cache every pipeline of the device is created
    /// through, and the storage it is saved in between runs; `None` until
    /// [`Self::load_pipeline_cache`], and where the device has none.
    #[cfg(not(target_arch = "wasm32"))]
    pipeline_store: Option<PipelineStore>,
    /// The presentation blit of window slots whose frames render into a
    /// retained target, one pipeline per surface format; built at the first
    /// window frame.
    blit: Option<SurfaceBlitter>,
    slots: SlotTable,
    /// Each slot's external textures: a presentation mints its texture ids
    /// alone, so two slots' ids collide in the shared painter, which is lent
    /// a slot's textures for the length of its frame. Kept from a slot's
    /// first update until it detaches, across device rebuilds.
    textures: FxHashMap<SlotId, KeptTextures>,
    /// The lineage each slot last drew a version of: the painter's
    /// recordings of one no slot draws any more are dropped.
    lineages: crate::record::cache::DrawnLineages<SlotId>,
    /// Each slot's frame timer, built at its first timed frame on a device
    /// with timestamp queries and dropped with the slot or the device
    /// (ADR-0388).
    gpu_timers: FxHashMap<SlotId, crate::device::timer::FrameGpuTimer>,
    /// What the driver's report of a lost device wakes, besides marking the
    /// device lost: the owner that replaces the context (the web).
    loss_wake: Option<Arc<dyn Fn() + Send + Sync>>,
    #[cfg(test)]
    builds: ContextBuilds,
    /// Flush submissions of texture writes a frame did not submit.
    #[cfg(test)]
    texture_flushes: Cell<usize>,
    /// Frames whose texture uploads wrote to the queue.
    #[cfg(test)]
    texture_writes: usize,
    /// How many of the next offscreen frames panic after their recording.
    #[cfg(test)]
    panics_ahead: u32,
    /// When set, the next offscreen frame fails after its recording, before
    /// its submission, as a refused submission does.
    #[cfg(test)]
    fail_next_frame: bool,
    /// When set, the next frame's painter setup panics, as a tracing
    /// subscriber can.
    #[cfg(test)]
    panic_in_next_setup: bool,
    /// When set, the next warm-up panics on its worker.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    panic_in_warmup: bool,
    /// When set, the next warm-up of a slot panics on this thread, as a
    /// tracing subscriber can.
    #[cfg(test)]
    panic_in_slot_warmup: bool,
    /// When set, no pipeline worker starts, as when the OS refuses its
    /// thread.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    worker_thread_refused: bool,
    /// When set, the next torn painter's drop panics.
    #[cfg(test)]
    panic_in_next_cleanup: bool,
    /// Unread frame reports keyed by the slot that rendered them.
    unread_counters: FxHashMap<SlotId, crate::frame::protocol::RasterCounters>,
    /// The painter's work on this device and what the committed reports of
    /// every slot counted of it: one record, so a frame of any slot reports
    /// the work since the previous one.
    painter_reports: PainterReports,
    /// Whether per-pass `RenderGraph` timestamp profiling is armed.
    pass_profiling: bool,
    /// How many of the next device rebuilds fail.
    #[cfg(test)]
    rebuilds_failing: u32,
    /// What the next device request waits on, on its worker, before it asks.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    request_hold: Option<std::sync::mpsc::Receiver<()>>,
    _one_mutator: PhantomData<Cell<()>>,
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

    /// A second context on this one's adapter and instance, its device
    /// requested with `wanted_features`.
    #[cfg(test)]
    pub(crate) fn twin(
        &self,
        wanted_features: wgpu::Features,
    ) -> impl std::future::Future<Output = Result<Self>> + use<> {
        Self::on_adapter(self.instance.clone(), self.adapter.clone(), wanted_features)
    }

    /// An offscreen context on `adapter` of `instance`.
    #[cfg(test)]
    async fn on_adapter(
        instance: wgpu::Instance,
        adapter: wgpu::Adapter,
        wanted_features: wgpu::Features,
    ) -> Result<Self> {
        let (device, queue) = offscreen_device(&adapter, wanted_features).await?;
        let recipe = DeviceRecipe::Offscreen(wanted_features);
        Ok(Self::from_device(instance, adapter, device, queue, recipe))
    }

    fn from_device(
        instance: wgpu::Instance,
        adapter: wgpu::Adapter,
        device: wgpu::Device,
        queue: wgpu::Queue,
        recipe: DeviceRecipe,
    ) -> Self {
        let domain = DeviceDomain::new(Arc::new(device), Arc::new(queue));
        install_device_diagnostics(&domain, None);
        Self {
            instance,
            adapter,
            recipe,
            domain,
            rebuilding: false,
            #[cfg(not(target_arch = "wasm32"))]
            requested: None,
            refusals: RebuildRefusals::default(),
            painter: None,
            pipelines: None,
            #[cfg(not(target_arch = "wasm32"))]
            warmup: None,
            #[cfg(not(target_arch = "wasm32"))]
            pipeline_store: None,
            blit: None,
            slots: SlotTable::default(),
            textures: FxHashMap::default(),
            lineages: crate::record::cache::DrawnLineages::new(),
            gpu_timers: FxHashMap::default(),
            loss_wake: None,
            #[cfg(test)]
            texture_flushes: Cell::new(0),
            #[cfg(test)]
            texture_writes: 0,
            #[cfg(test)]
            builds: ContextBuilds {
                devices: 1,
                glyph_atlases: 0,
                pipeline_sets: 0,
            },
            #[cfg(test)]
            panics_ahead: 0,
            #[cfg(test)]
            fail_next_frame: false,
            #[cfg(test)]
            panic_in_next_cleanup: false,
            #[cfg(test)]
            panic_in_slot_warmup: false,
            #[cfg(all(test, not(target_arch = "wasm32")))]
            worker_thread_refused: false,
            unread_counters: FxHashMap::default(),
            painter_reports: PainterReports::default(),
            pass_profiling: false,
            #[cfg(test)]
            panic_in_next_setup: false,
            #[cfg(all(test, not(target_arch = "wasm32")))]
            panic_in_warmup: false,
            #[cfg(test)]
            rebuilds_failing: 0,
            #[cfg(all(test, not(target_arch = "wasm32")))]
            request_hold: None,
            _one_mutator: PhantomData,
        }
    }

    /// Start asking for a new device on the context's instance under
    /// `ticket` (ADR-0305 §8). The surfaces are kept: the adapter is asked,
    /// here, to present to the first window slot holding one, since that
    /// surface is the slot's; its device is asked on a worker, which calls
    /// `answered` once [`Self::install_requested`] can take it. A request
    /// under an earlier ticket is dropped.
    ///
    /// # Errors
    /// The adapter request failed, or the operating system refused the
    /// worker; the context keeps its lost device and every slot as it was.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            clippy::needless_pass_by_ref_mut,
            reason = "wasm32 has no worker to store on self and shares the backend trait signature \
                      with native"
        )
    )]
    fn request(&mut self, ticket: DeviceRequestId, answered: DeviceWaker) -> Result<()> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.requested = None;
            // A warm-up still building on the lost device is joined before
            // the new device is asked for. Where wgpu names its objects
            // (`InstanceFlags::DEBUG`), the Vulkan loader looks the named
            // pipeline's device up in lists that a device or instance created
            // on another thread changes, and the warm-up crashed on lavapipe
            // when it named a pipeline as a device was being made. The join
            // is short on a device wgpu has lost: it marks the device invalid
            // before its lost callback runs, and refuses every later create
            // on it without compiling. Until the new device is installed no
            // warm-up starts (`Self::warm_pipelines`).
            self.warmup = None;
        }
        #[cfg(test)]
        if self.rebuilds_failing > 0 {
            self.rebuilds_failing -= 1;
            return Err(Error::GpuUnavailable);
        }
        let compatible = self.slots.iter().find_map(|(_, slot)| match slot {
            ContextSlot::Window(window) => window.surface(),
            ContextSlot::Offscreen(_) => None,
        });
        let adapter = block_on(self.recipe.adapter(&self.instance, compatible))?;
        #[cfg(not(target_arch = "wasm32"))]
        {
            let recipe = self.recipe;
            #[cfg(test)]
            let hold = self.request_hold.take();
            self.requested = Some(crate::device::worker::DeviceWorker::start(
                ticket,
                answered,
                move || {
                    #[cfg(test)]
                    if let Some(held) = hold {
                        let _released = held.recv();
                    }
                    let (device, queue) = pollster::block_on(recipe.device(&adapter))?;
                    Ok((adapter, device, queue))
                },
            )?);
            Ok(())
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _unanswered = (adapter, ticket, answered);
            Err(Error::GpuUnavailable)
        }
    }

    /// Put the device the request under `ticket` answered in place of the
    /// lost one, and configure every slot on it again; `None` while the
    /// request is still asking. The pipelines, the glyph atlas, the image and
    /// path caches and the presentation blit were the old device's: the
    /// pipelines are ordered again for every slot and the next frame builds
    /// the rest; an offscreen slot gets a new target of
    /// its size, cleared.
    ///
    /// Answers the slots the new device cannot present to, with why; their
    /// surface was dropped.
    ///
    /// # Errors
    /// The device request failed, or no request under `ticket` is held; the
    /// context keeps its lost device and every slot as it was.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            clippy::unused_self,
            clippy::needless_pass_by_ref_mut,
            clippy::unnecessary_wraps,
            reason = "wasm32 has no worker to request a device on, so every request is refused \
                      through the shape the backend trait shares with native"
        )
    )]
    fn install_requested(
        &mut self,
        ticket: DeviceRequestId,
    ) -> Option<Result<Vec<(SlotId, Error)>>> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let Some(mut worker) = self.requested.take() else {
                return Some(Err(Error::GpuUnavailable));
            };
            if worker.request_id() != ticket {
                // An answer nobody waits for: its device goes with it.
                return Some(Err(Error::GpuUnavailable));
            }
            let Some(answer) = worker.try_answer() else {
                self.requested = Some(worker);
                return None;
            };
            Some(answer.map(|(adapter, device, queue)| self.install(adapter, device, queue)))
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = ticket;
            Some(Err(Error::GpuUnavailable))
        }
    }

    /// Adopt `probed`, a device the owner's probe answered in an instance of
    /// its own, in place of the device whose rebuilds were given up
    /// (ADR-0305 §8), then configure every slot on it as a rebuild does.
    /// Every window surface was made on the instance this one replaces, so
    /// each is dropped and its slot waits for the owner to make another with
    /// the probe's factory.
    ///
    /// Answers the slots the new device cannot serve, with why.
    fn adopt(&mut self, probed: GpuDevice) -> Vec<(SlotId, Error)> {
        let GpuDevice {
            instance,
            adapter,
            device,
            queue,
            recipe,
        } = probed;
        // A request still under way is for the instance this replaces.
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.requested = None;
        }
        // Lost until every slot is on the new device, as in a rebuild.
        self.rebuilding = true;
        // The instance is the probe's from here on, so a rebuild after an
        // adoption that unwinds asks the instance the owner's factory makes
        // surfaces on.
        self.instance = instance;
        self.recipe = recipe;
        for (_, slot) in self.slots.iter_mut() {
            if let ContextSlot::Window(window) = slot {
                window.release();
            }
        }
        self.install(adapter, device, queue)
    }

    /// Put the device `adapter` gave in place of the lost one and configure
    /// every slot on it. What the old device made goes first.
    fn install(
        &mut self,
        adapter: wgpu::Adapter,
        device: wgpu::Device,
        queue: wgpu::Queue,
    ) -> Vec<(SlotId, Error)> {
        // The device counts as lost until every slot is on the new one, so a
        // rebuild that unwinds part way is asked for again from the start.
        self.rebuilding = true;
        // What the old device made goes before the new device is used.
        self.painter = None;
        self.pipelines = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.warmup = None;
        }
        self.blit = None;
        // The timers' queries and readbacks are the lost device's, and so are
        // the times they had not read back.
        self.gpu_timers.clear();
        self.unread_counters.clear();
        // The lost device's painter work goes with its painter: the new
        // device's first report counts none of it.
        self.painter_reports = PainterReports::default();
        for kept in self.textures.values_mut() {
            kept.leave_device();
        }
        self.adapter = adapter;
        self.domain = DeviceDomain::new(Arc::new(device), Arc::new(queue));
        install_device_diagnostics(&self.domain, self.loss_wake.clone());
        // The lost device's cache goes unsaved, since a lost device's answers
        // are not trusted, and the new device's starts cold: the rebuild
        // waits for no storage read, and the pipeline worker saves the
        // new one as it saved the first.
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.pipeline_store = self
                .pipeline_store
                .take()
                .and_then(|lost| lost.restart(self.domain.device(), &self.adapter.get_info()));
        }
        #[cfg(test)]
        {
            self.builds.devices += 1;
        }
        let max_dim = self.max_texture_dimension();
        let Self {
            adapter,
            domain,
            slots,
            refusals,
            ..
        } = self;
        let gpu = slot_device(adapter, domain);
        for (id, slot) in slots.iter_mut() {
            let rebuilt = match slot {
                ContextSlot::Offscreen(entry) => {
                    // A target the new device cannot make at the slot's size
                    // is gone, not left on the old device: the slot renders
                    // nothing until a resize makes one.
                    let made = offscreen_texture(domain, max_dim, entry.size, entry.format);
                    entry.texture = made.as_ref().ok().cloned();
                    made.map(|_| true)
                }
                ContextSlot::Window(window) => {
                    window.rebuild(&gpu).map(|()| window.surface().is_some())
                }
            };
            // Each answer is recorded as it is found, so an attempt that
            // unwinds part way leaves what it refused for the next.
            match rebuilt {
                Ok(holds_target) => refusals.served(id, holds_target),
                Err(error) => refusals.refuse(id, error),
            }
        }
        self.rebuilding = false;
        // The new device's pipelines are ordered as the lost one's were
        // (ADR-0420 §2). A window that holds no surface now is ordered when
        // it is given one. The orders cannot unwind this installation, so
        // what the device refused always reaches the slots' owners.
        let attached: Vec<SlotId> = self.slots.iter().map(|(id, _)| id).collect();
        for id in attached {
            self.warm_slot(id);
        }
        let slots = &self.slots;
        self.refusals.take(|id| slots.get(id).is_some())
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
            ContextSlot::Offscreen(OffscreenSlot {
                texture: Some(texture),
                format,
                size,
                shown: true,
            }),
        )?;
        self.warm_pipelines(format, WarmupScope::FirstFrame);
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
            config.surface_color,
            config.display_color,
            config.frame_latency,
        )?;
        window.set_shown(config.visibility.is_shown());
        self.insert(slot, ContextSlot::Window(Box::new(window)))?;
        self.warm_slot(slot);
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
        match self.slots.get_mut(slot) {
            Some(ContextSlot::Offscreen(entry)) => {
                if entry.size == size && entry.texture.is_some() {
                    return Ok(());
                }
                entry.texture = Some(offscreen_texture(domain, max_dim, size, entry.format)?);
                entry.size = size;
                Ok(())
            }
            Some(ContextSlot::Window(window)) => window.resize(&slot_device(adapter, domain), size),
            None => Err(not_attached()),
        }
    }

    /// Call `wake` whenever the driver reports this context's device lost,
    /// after the device is marked lost: an owner that replaces a lost context
    /// itself (the web, ADR-0305 §8) hears of the loss with no frame to find
    /// it. `wake` only schedules the owner, since the driver may report the
    /// loss from inside a call of the context.
    pub fn on_device_lost(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.loss_wake = Some(Arc::clone(&wake));
        install_device_diagnostics(&self.domain, Some(wake));
    }

    /// Create the driver's pipeline cache from the data `storage` kept for
    /// this adapter, and save the cache's data there as the pipeline worker
    /// builds (ADR-0420 §2), off the frame path. A driver without a disk
    /// cache of its own (Android's Vulkan drivers) then compiles a pipeline
    /// once, not at every launch.
    ///
    /// Call it once, after [`Self::bootstrap`] and before the first slot
    /// attaches: a pipeline built before it is not in the cache. It does
    /// nothing where the device has no pipeline cache (every backend but
    /// Vulkan). It never fails: a value that cannot be read starts the cache
    /// cold, and one that is not this adapter's cache is emptied as well, so
    /// it is not read again.
    ///
    /// # Safety
    ///
    /// Nothing but this engine writes [`PIPELINE_CACHE`](crate::PIPELINE_CACHE)
    /// in `storage`. The driver trusts the cache data it is handed, and the
    /// stored envelope's digest proves the data unaltered by accident, not
    /// unforged: a value another writer put there with a matching digest
    /// reaches the driver as it is. Where `storage` is files in the
    /// application's own data directory, a host keeps the name from the
    /// storage it hands other code; a program that writes those files
    /// directly is trusted as with any file the application reads back.
    #[cfg(not(target_arch = "wasm32"))]
    #[expect(
        unsafe_code,
        reason = "the driver trusts the stored cache data, which only the storage's writers can keep honest"
    )]
    pub async unsafe fn load_pipeline_cache(&mut self, storage: Arc<dyn flui_platform::Storage>) {
        let adapter = self.adapter.get_info();
        // SAFETY: this function's contract is `PipelineStore::load`'s: only
        // the engine's `save` writes the name, so an envelope for this
        // adapter carries the bytes a cache's `get_data` returned for it.
        self.pipeline_store =
            unsafe { PipelineStore::load(self.domain.device(), &adapter, storage) }.await;
    }

    /// A cold pipeline cache saved to `storage`, for a context whose stored
    /// data could not be read in time: this run compiles every pipeline, and
    /// its warm-up still saves them for the next. Nothing where the device has
    /// no pipeline cache.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start_pipeline_cache_cold(&mut self, storage: Arc<dyn flui_platform::Storage>) {
        let adapter = self.adapter.get_info();
        self.pipeline_store = PipelineStore::cold(self.domain.device(), &adapter, storage);
    }

    /// Whether wgpu created the pipeline cache from stored data; `None`
    /// without a cache.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn is_pipeline_cache_seeded(&self) -> Option<bool> {
        self.pipeline_store.as_ref().map(PipelineStore::is_seeded)
    }

    /// The pipeline cache the device's pipelines are created through.
    #[cfg(not(target_arch = "wasm32"))]
    fn driver_cache(&self) -> Option<&wgpu::PipelineCache> {
        self.pipeline_store.as_ref().map(PipelineStore::cache)
    }

    /// WebGPU has no pipeline cache.
    #[cfg(target_arch = "wasm32")]
    #[expect(
        clippy::unused_self,
        reason = "WebGPU has no pipeline cache; native targets read the context's"
    )]
    fn driver_cache(&self) -> Option<&wgpu::PipelineCache> {
        None
    }

    /// Detach `slot`; `false` for a stale id or one already detached.
    pub(crate) fn detach(&mut self, slot: SlotId) -> bool {
        self.textures.remove(&slot);
        self.gpu_timers.remove(&slot);
        self.unread_counters.remove(&slot);
        if let Some(dead) = self.lineages.draws(slot, None)
            && let Some(painter) = self.painter.as_mut()
        {
            painter.drop_recordings_of(dead);
        }
        let removed = self.slots.remove(slot).is_some();
        if removed {
            if let Some(blit) = self.blit.as_mut() {
                blit.clear_bind_group_cache();
            }
            self.reclaim_if_all_windows_hidden();
            // Retire deferred DX12/Vulkan destructions even when no next frame runs.
            let _ = self.domain.poll();
        }
        removed
    }

    fn reclaim_if_all_windows_hidden(&mut self) {
        let any_shown = self.slots.iter().any(|(_, entry)| entry.is_shown());
        if !any_shown && let Some(painter) = self.painter.as_mut() {
            painter.reclaim_transient_pools();
        }
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn transient_scratch_bytes(&self) -> Option<(usize, usize)> {
        self.painter
            .as_deref()
            .map(FramePainter::transient_scratch_bytes)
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

    /// Apply `updates` to `slot`'s external textures.
    ///
    /// # Errors
    /// [`Error::InvalidRenderTarget`] for a slot that is not attached;
    /// the first frame no texture of the device can hold, the others still
    /// applied.
    pub(crate) fn apply_slot_textures(
        &mut self,
        slot: SlotId,
        updates: TextureUpdates,
    ) -> Result<()> {
        if self.slots.get(slot).is_none() {
            return Err(not_attached());
        }
        // A slot that never drew a texture keeps nothing for a retirement.
        if updates.frames.is_empty() && !self.textures.contains_key(&slot) {
            return Ok(());
        }
        self.textures
            .entry(slot)
            .or_default()
            .apply(&self.domain, updates)
    }

    /// Put `slot`'s external textures on the current device before its
    /// frame takes the painter, so the lend itself uploads nothing and a
    /// panic here (a tracing subscriber is not ours) costs neither the
    /// painter nor the blit. Answers whether it wrote to the queue: a frame
    /// that then submits nothing flushes the writes
    /// ([`Self::flush_texture_writes`]).
    fn prepare_textures(&mut self, slot: SlotId) -> bool {
        let Some(kept) = self.textures.get_mut(&slot) else {
            return false;
        };
        let domain = &self.domain;
        let mut caught = FirstPanic::new();
        let wrote = caught.contain(|| kept.prepare(domain));
        if wrote.is_none() {
            // Whatever the upload wrote before it unwound is flushed, so a
            // panic that repeats each frame cannot pile up staging memory.
            let _flushed = caught.contain(|| self.flush_texture_writes());
            caught.resume();
        }
        let wrote = wrote.unwrap_or(true);
        #[cfg(test)]
        {
            self.texture_writes += usize::from(wrote);
        }
        wrote
    }

    /// Run the frame setup that follows [`Self::prepare_textures`] (taking
    /// the painter, building the blit): a panic there (a tracing subscriber
    /// is not ours) flushes the texture writes the frame made, as a panic of
    /// the draw does, before it is resumed.
    fn after_uploads<T>(&mut self, wrote: bool, setup: impl FnOnce(&mut Self) -> T) -> T {
        let mut caught = FirstPanic::new();
        let made = caught.contain(|| setup(&mut *self));
        if let Some(made) = made {
            return made;
        }
        if wrote {
            let _flushed = caught.contain(|| self.flush_texture_writes());
        }
        caught.resume();
        unreachable!("BUG: a contained call that did not return holds its panic")
    }

    /// Submit the texture writes a frame made and did not submit:
    /// `write_texture` holds staging memory until a queue submission, and a
    /// frame can end without one (no damage, a surface not acquired, an
    /// error, a panic). Bounded by the domain's submission ledger as a frame
    /// is; a refused flush leaves the writes to the next submission, which a
    /// frame admitted by the same ledger makes.
    fn flush_texture_writes(&self) {
        let flushed = self
            .domain
            .prepare(Vec::new(), Vec::new())
            .and_then(|prepared| self.domain.submit(prepared));
        #[cfg(test)]
        self.texture_flushes.set(self.texture_flushes.get() + 1);
        drop(flushed);
    }

    /// Lend `slot`'s external textures to `painter` for the slot's frame,
    /// handing back the painter's own registry, which
    /// [`Self::take_back_textures`] returns to it.
    ///
    /// While lent, the slot keeps no allocations: a frame that unwinds before
    /// they come back leaves the slot to upload its kept images again on its
    /// next frame, never to draw from the painter's empty registry.
    fn lend_textures(
        &mut self,
        slot: SlotId,
        painter: &mut FramePainter,
    ) -> Option<ExternalTextureRegistry> {
        let mut lent = self.textures.get_mut(&slot)?.lend(&self.domain);
        painter.swap_external_textures(&mut lent);
        Some(lent)
    }

    /// Take `slot`'s external textures back from `painter`, giving the
    /// painter the registry [`Self::lend_textures`] handed out.
    fn take_back_textures(
        &mut self,
        slot: SlotId,
        painter: &mut FramePainter,
        own: Option<ExternalTextureRegistry>,
    ) {
        let Some(mut registry) = own else {
            return;
        };
        painter.swap_external_textures(&mut registry);
        if let Some(kept) = self.textures.get_mut(&slot) {
            kept.take_back(registry);
        }
    }

    /// Clear offscreen `slot` to the frame background and draw `tree` over it,
    /// replaying kept recordings as `reads` allows.
    ///
    /// # Errors
    /// [`Error::InvalidRenderTarget`] for a slot that is not an
    /// attached offscreen slot, or the frame's own render and submission
    /// errors.
    ///
    /// # Panics
    /// A panic of the frame is resumed once the painter's pipelines are kept
    /// for the next frame (ADR-0305 §7).
    pub(crate) fn render_slot(
        &mut self,
        slot: SlotId,
        scene: &flui_layer::SceneVersion,
        reads: crate::record::cache::CachePolicy,
        epoch: Option<flui_foundation::FrameEpoch>,
    ) -> Result<()> {
        self.render_slot_at(slot, scene, reads, epoch, flui_layer::TrackTime::REST)
    }

    /// [`render_slot`](Self::render_slot) with the scene's tracks sampled at `at` (ADR-0439
    /// §4), which `render_slot` reads at rest.
    ///
    /// # Errors
    /// As [`render_slot`](Self::render_slot).
    ///
    /// # Panics
    /// As [`render_slot`](Self::render_slot).
    fn render_slot_at(
        &mut self,
        slot: SlotId,
        scene: &flui_layer::SceneVersion,
        reads: crate::record::cache::CachePolicy,
        epoch: Option<flui_foundation::FrameEpoch>,
        at: flui_layer::TrackTime,
    ) -> Result<()> {
        let (texture, format, size) = {
            let entry = self.offscreen_slot(slot)?;
            (entry.target()?.clone(), entry.format, entry.size)
        };
        let submission_scope = self.domain.begin_frame_scope()?;
        let wrote = self.prepare_textures(slot);
        let mut painter = self.after_uploads(wrote, |this| {
            this.take_painter(format, size, WarmupScope::FirstFrame)
        });
        painter.sample_tracks_at(at);
        self.note_lineage(slot, scene, &mut painter);
        let own_textures = self.lend_textures(slot, &mut painter);
        #[cfg(test)]
        let fault = self.injected_fault();
        let domain = &self.domain;
        let timers = &mut self.gpu_timers;
        let painter_reports = &mut self.painter_reports;
        let mut caught = FirstPanic::new();
        let drawn = caught.contain(|| {
            let mut timer =
                epoch.and_then(|epoch| Some((frame_timer(timers, slot, domain)?, epoch)));
            painter.begin_frame_in_scope();
            painter.resize(size.0, size.1);
            let drawn = (|| {
                domain.poll()?;
                let mut counters = {
                    let mut backend = LayerDispatcher::new(&mut painter);
                    crate::layers::walk::record_scene(scene, None, reads, &mut backend)?
                };
                painter.settle_recording_cache();
                let mut encoder = crate::frame::encoder::FrameEncoder::new(
                    domain.device(),
                    Some("FLUI Slot Render Encoder"),
                );
                // The frame's first timestamp precedes its clear (ADR-0388).
                let timed = timer
                    .as_mut()
                    .and_then(|(timer, epoch)| timer.begin(encoder.untallied(), *epoch));
                // The clear folds into the frame's own encoder, so a frame that
                // fails or unwinds before its submission leaves the slot's
                // committed image in place (ADR-0100).
                painter.render_to_texture_with_load(
                    &texture,
                    wgpu::LoadOp::Clear(crate::frame::protocol::background_clear_value()),
                    &mut encoder,
                )?;
                if let (Some((timer, _)), Some(timed)) = (timer.as_mut(), timed) {
                    timer.end(encoder.untallied(), timed);
                }
                #[cfg(test)]
                match fault {
                    Some(InjectedFault::Panic) => {
                        panic!("injected panic between a slot's encoding and its submission")
                    }
                    Some(InjectedFault::Error) => return Err(Error::Timeout),
                    None => {}
                }
                let gpu = encoder.work();
                painter.submit_encoder(encoder)?;
                if let (Some((timer, _)), Some(timed)) = (timer.as_mut(), timed) {
                    timer.submitted(timed);
                }
                counters.gpu = gpu;
                Ok::<_, Error>(counters)
            })();
            // Earlier frames the GPU has finished are read back once this
            // one is submitted, whose poll ran their readbacks' callbacks.
            if let Some((timer, _)) = timer {
                timer.collect();
            }
            // Once a frame began, an error closes it as a completed frame
            // does, with its encoder discarded, as the window path's frame
            // protocol closes its own: the painter is whole for the next one.
            painter.finish_frame();
            // A frame that commits reports the painter's work since the
            // previous report, its close included; one that fails reports
            // nothing, and its work is in the next report of any slot.
            drawn.map(|counters| painter_reports.report(&mut painter, counters))
        });
        self.take_back_textures(slot, &mut painter, own_textures);
        drop(submission_scope);
        let Some(drawn) = drawn else {
            self.keep_pipelines(painter, &mut caught);
            if wrote {
                let _flushed = caught.contain(|| self.flush_texture_writes());
            }
            caught.resume();
            unreachable!("BUG: a contained call that did not return holds its panic")
        };
        self.painter = Some(painter);
        // A submitted frame carried the texture writes made before it.
        if wrote && drawn.is_err() {
            self.flush_texture_writes();
        }
        let counters = drawn?;
        self.unread_counters.insert(slot, counters);
        Ok(())
    }

    /// What `slot`'s last offscreen frame walk and recording did.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn slot_counters(&self, slot: SlotId) -> crate::frame::protocol::RasterCounters {
        self.unread_counters.get(&slot).copied().unwrap_or_default()
    }

    /// Render `scene` into window `slot` and present it, repainting at least
    /// `damage`.
    ///
    /// # Errors
    /// [`Error::DeviceLost`] once the device is lost; the frame's
    /// acquire, render and submission errors.
    ///
    /// # Panics
    /// A panic of the frame is resumed once the painter's pipelines and the
    /// blit pipelines are kept for the next frame (ADR-0305 §7).
    fn render_window(
        &mut self,
        slot: SlotId,
        frame: FrameStamp,
        scene: &Scene,
        damage: DamageRegion,
        at: flui_layer::TrackTime,
    ) -> Result<PresentOutcome> {
        self.draw_window(slot, scene, WindowDraw::Frame { damage, frame, at })
    }

    /// Draw `scene` into window `slot` as `draw` asks and present it, as
    /// [`render_window`](Self::render_window) does.
    fn draw_window(
        &mut self,
        slot: SlotId,
        scene: &Scene,
        draw: WindowDraw,
    ) -> Result<PresentOutcome> {
        if self.domain.is_lost() {
            return Err(Error::DeviceLost);
        }
        let target = match self.slots.get(slot) {
            Some(ContextSlot::Window(window)) => window.target_format(),
            Some(ContextSlot::Offscreen(_)) | None => return Err(not_attached()),
        };
        let Some((format, size)) = target else {
            // Released, or not sized yet: nothing to present into.
            return Ok(PresentOutcome::NotShown);
        };
        // The frame's submission scope opens inside the window's frame
        // protocol, after the uploads below: a frame with images to upload
        // that the ledger refuses (a GPU that retires nothing) is refused
        // here, before it writes, as the offscreen path refuses it at its
        // scope. Writes made for a refused frame could not be flushed either,
        // since the flush is refused by the same ledger, so each one would
        // hold more staging memory. A frame with nothing to upload keeps the
        // verdict its frame protocol gives (a skip, a surface not shown).
        if self
            .textures
            .get(&slot)
            .is_some_and(|kept| kept.has_pending_writes(&self.domain))
        {
            self.domain.admits_frame()?;
        }
        // Uploads run before the painter and the blit are taken, and the
        // painter is taken only once it is built and retargeted, so a panic
        // in either step (a tracing subscriber is not ours) costs neither.
        let wrote = self.prepare_textures(slot);
        let (mut painter, mut blit) = self.after_uploads(wrote, |this| {
            let painter = this.take_painter(format, size, WarmupScope::EveryKey);
            // The blit's pipelines, like the library's, are inserted only
            // once built, so an unwound frame leaves them whole.
            let blit = this.blit.take().unwrap_or_else(|| {
                let cache = this.driver_cache().cloned();
                SurfaceBlitter::with_domain(Arc::clone(&this.domain), cache)
            });
            (painter, blit)
        });
        // A frame's tracks are sampled at its tick; a lent scene's are read at rest.
        painter.sample_tracks_at(match draw {
            WindowDraw::Frame { at, .. } => at,
            WindowDraw::Immediate { .. } => flui_layer::TrackTime::REST,
        });
        self.note_lineage(slot, scene.version(), &mut painter);
        let own_textures = self.lend_textures(slot, &mut painter);
        let Self {
            adapter,
            domain,
            slots,
            gpu_timers,
            painter_reports,
            ..
        } = self;
        let Some(ContextSlot::Window(window)) = slots.get_mut(slot) else {
            unreachable!("BUG: the window slot was found above and nothing removed it");
        };
        let mut caught = FirstPanic::new();
        let rendered = caught.contain(|| {
            painter.resize(size.0, size.1);
            let gpu = slot_device(adapter, domain);
            let (drawn, rendered) = match draw {
                WindowDraw::Frame { damage, frame, .. } => {
                    let mut timer = frame_timer(gpu_timers, slot, domain);
                    let rendered = window.render(
                        &gpu,
                        (&mut painter, &mut blit),
                        scene,
                        damage,
                        frame,
                        timer.as_deref_mut(),
                    );
                    // Earlier frames the GPU has finished are read back once
                    // this one is submitted (ADR-0388).
                    if let Some(timer) = timer {
                        timer.collect();
                    }
                    (WindowFrame::Managed, rendered)
                }
                WindowDraw::Immediate { font_reset } => (
                    WindowFrame::Lent,
                    window.render_immediate(&gpu, &mut painter, &mut blit, scene, font_reset),
                ),
            };
            // What the frame reports is `WindowReport::of`'s to decide; a
            // frame that failed reports nothing, and its work waits.
            rendered.map(|outcome| {
                painter_reports.count_pipeline_builds(blit.take_pipeline_builds());
                let decided = WindowReport::of(drawn, outcome, window.counters());
                (outcome, painter_reports.deliver(&mut painter, decided))
            })
        });
        self.blit = Some(blit);
        self.take_back_textures(slot, &mut painter, own_textures);
        let Some(rendered) = rendered else {
            self.keep_pipelines(painter, &mut caught);
            if wrote {
                let _flushed = caught.contain(|| self.flush_texture_writes());
            }
            caught.resume();
            unreachable!("BUG: a contained call that did not return holds its panic")
        };
        // An error leaves the painter whole, as on the offscreen path:
        // acquire errors come before it records, and a recording error is
        // closed by the frame protocol's cleanup.
        self.painter = Some(painter);
        // A presented frame submitted the texture writes made before it.
        if wrote && !matches!(rendered, Ok((PresentOutcome::Presented, _))) {
            self.flush_texture_writes();
        }
        let (outcome, counters) = rendered?;
        if let Some(counters) = counters {
            self.unread_counters.insert(slot, counters);
        }
        Ok(outcome)
    }

    /// Drop `painter`, whose frame unwound, and keep its pipelines for the
    /// next painter: its glyph atlas, image and path caches and scratch pools
    /// can be torn, and every slot shares them.
    ///
    /// The drop runs under `caught`, which holds the frame's panic: a cached
    /// value's destructor is not ours, and one that panics costs the library
    /// too, while the frame's panic stays the one the slot's record gets.
    fn keep_pipelines(&mut self, mut painter: Box<FramePainter>, caught: &mut FirstPanic) {
        // The recording cache goes with the painter: what it and the library
        // counted reaches the next report first.
        let _bytes = self.painter_reports.gather(&mut painter);
        #[cfg(test)]
        let cleanup_panics = std::mem::take(&mut self.panic_in_next_cleanup);
        self.pipelines = caught.contain(|| {
            let pipelines = painter.into_pipelines();
            #[cfg(test)]
            assert!(!cleanup_panics, "injected panic dropping a torn painter");
            pipelines
        });
    }

    /// Validate and pre-compile `program` into this context's AOT pipeline
    /// library ahead of frame execution.
    ///
    /// # Errors
    /// [`Error::InvalidFragmentShader`] when `naga` validation rejects `program`.
    pub fn precompile_fragment_program(
        &mut self,
        program: &flui_painting::paint::FragmentProgram,
    ) -> Result<()> {
        if self.painter.is_none() {
            let painter = self.take_painter(
                wgpu::TextureFormat::Rgba8Unorm,
                (1, 1),
                WarmupScope::FirstFrame,
            );
            self.painter = Some(painter);
        }
        let Some(painter) = self.painter.as_mut() else {
            unreachable!("BUG: painter installed immediately above");
        };
        painter.precompile_fragment_program(program)
    }

    /// Arms or disarms per-pass GPU [`PassTiming`](crate::device::PassTiming) capture
    /// on this context's painter and every painter it builds later. Only
    /// [`HeadlessRenderer::set_pass_profiling`](crate::HeadlessRenderer::set_pass_profiling)
    /// arms it.
    ///
    /// When disabled (the default), `RenderGraph` passes write no timestamps and
    /// submit no `map_async` readback buffers.
    pub(crate) fn set_pass_profiling(&mut self, enabled: bool) {
        self.pass_profiling = enabled;
        if let Some(painter) = self.painter.as_mut() {
            painter.set_pass_profiling(enabled);
        }
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn pass_profiler_map_async_calls(&self) -> u64 {
        self.painter
            .as_deref()
            .map_or(0, FramePainter::pass_profiler_map_async_calls)
    }

    /// Drains the latest resolved per-pass GPU [`PassTiming`](crate::device::PassTiming)
    /// records from `RenderGraph` execution.
    pub(crate) fn take_pass_timings(&mut self) -> Vec<crate::device::PassTiming> {
        let _ = self.domain.poll();
        let Some(painter) = self.painter.as_mut() else {
            return Vec::new();
        };
        painter.take_pass_timings()
    }

    /// The pixels offscreen `slot` holds, tightly packed, top row first,
    /// four bytes a pixel in the slot format's channel order.
    ///
    /// # Errors
    /// [`Error::InvalidRenderTarget`] for a slot that is not an
    /// attached offscreen slot; a readback error.
    pub(crate) fn read_slot(&self, slot: SlotId) -> Result<Vec<u8>> {
        let entry = self.offscreen_slot(slot)?;
        crate::headless::readback_rgba(&self.domain, entry.target()?, entry.size.0, entry.size.1)
    }

    /// Reads tightly-packed texels of `bytes_per_pixel` width from offscreen `slot`.
    pub(crate) fn read_slot_bytes(&self, slot: SlotId, bytes_per_pixel: u64) -> Result<Vec<u8>> {
        let entry = self.offscreen_slot(slot)?;
        crate::headless::readback_texels(
            &self.domain,
            entry.target()?,
            entry.size.0,
            entry.size.1,
            bytes_per_pixel,
        )
    }

    /// What this context has built over its life.
    #[cfg(test)]
    pub(crate) fn builds(&self) -> ContextBuilds {
        self.builds
    }

    /// Whether the pipeline worker owes a library or a format's first set
    /// that no frame has taken.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn is_warming_up(&self) -> bool {
        self.warmup
            .as_ref()
            .is_some_and(crate::pipelines::warmup::PipelineWarmup::owes_a_first_set)
    }

    /// Wait until the pipeline worker has built everything ordered so far,
    /// which the next frame still takes: the worker then creates nothing
    /// until its next order.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn finish_warmup(&mut self) {
        if let Some(warmup) = self.warmup.as_mut() {
            warmup.settle();
        }
    }

    /// Wait for the pipeline worker to build everything ordered so far, its
    /// saves included, and end it.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn join_warmup(&mut self) {
        self.finish_warmup();
        self.warmup = None;
    }

    /// Orders every pipeline `format`'s set leaves to first use, as a
    /// window slot's attach does, and waits for the worker to build them;
    /// the next frame takes them.
    #[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
    pub(crate) fn warm_every_key(&mut self, format: wgpu::TextureFormat) {
        self.warm_pipelines(format, WarmupScope::EveryKey);
        self.finish_warmup();
    }

    /// Put this context on a fresh domain over the same device whose ledger
    /// admits at most `submissions` unretired submissions: zero refuses every
    /// frame and every flush, as a GPU that retires nothing does.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn limit_submissions(&mut self, submissions: usize) {
        let limits = crate::device::domain::PreparedIrLimits {
            submissions,
            ..crate::device::domain::PreparedIrLimits::default()
        };
        self.domain = DeviceDomain::with_limits(
            Arc::clone(self.domain.device()),
            Arc::clone(self.domain.queue()),
            limits,
        );
    }

    /// Make the next offscreen frame panic after its recording, before its
    /// submission.
    #[cfg(test)]
    pub(crate) fn panic_in_next_frame(&mut self) {
        self.panic_in_next_frames(1);
    }

    /// Make each of the next `frames` offscreen frames panic after its
    /// recording, whichever slots they are of.
    #[cfg(test)]
    pub(crate) fn panic_in_next_frames(&mut self, frames: u32) {
        self.panics_ahead = frames;
    }

    /// Make the next offscreen frame fail after its recording, before its
    /// submission.
    #[cfg(test)]
    pub(crate) fn fail_next_frame(&mut self) {
        self.fail_next_frame = true;
    }

    /// Make the next frame's painter setup panic, after its texture
    /// uploads, as a tracing subscriber can.
    #[cfg(test)]
    pub(crate) fn panic_in_next_setup(&mut self) {
        self.panic_in_next_setup = true;
    }

    /// Make the next pipeline warm-up panic on its worker, as wgpu's error
    /// handler can.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn panic_in_next_warmup(&mut self) {
        self.panic_in_warmup = true;
    }

    /// Make the next warm-up of a slot panic on this thread.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn panic_in_next_slot_warmup(&mut self) {
        self.panic_in_slot_warmup = true;
    }

    /// Start no pipeline worker from here on, as when the OS refuses its
    /// thread: the frames build what they draw with.
    #[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
    pub(crate) fn refuse_worker_thread(&mut self) {
        self.worker_thread_refused = true;
    }

    /// Make the drop of the next torn painter panic, as a cached value's
    /// destructor can.
    #[cfg(test)]
    pub(crate) fn panic_in_next_cleanup(&mut self) {
        self.panic_in_next_cleanup = true;
    }

    /// Lose the device, as wgpu's device-lost callback does.
    #[cfg(test)]
    pub(crate) fn lose_device(&self) {
        self.domain.mark_lost();
    }

    /// Make the next `rebuilds` device rebuilds fail before any request.
    #[cfg(test)]
    pub(crate) fn fail_next_rebuilds(&mut self, rebuilds: u32) {
        self.rebuilds_failing = rebuilds;
    }

    /// Hold the next device request on its worker until the answer this
    /// returns is sent (or dropped), so a test acts while it is under way.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn hold_next_device_request(&mut self) -> std::sync::mpsc::Sender<()> {
        let (release, held) = std::sync::mpsc::channel();
        self.request_hold = Some(held);
        release
    }

    /// Wait until the device request under way answered, so the executor's
    /// next turn installs its device; nothing when none is under way, which
    /// on wasm32 is always: a request there is refused, not started.
    #[cfg(test)]
    #[cfg_attr(
        target_arch = "wasm32",
        expect(clippy::unused_self, reason = "wasm32 starts no device request")
    )]
    pub(crate) fn await_device_request(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(worker) = self.requested.as_mut() {
            worker.wait();
        }
    }

    /// How many recordings the shared painter's cache keeps; `None` before
    /// a frame built the painter.
    #[cfg(test)]
    pub(crate) fn kept_recordings(&mut self) -> Option<usize> {
        self.painter
            .as_mut()
            .map(|painter| painter.recording_cache_work().0)
    }

    /// The fault this offscreen frame meets after its recording, counting it
    /// off.
    #[cfg(test)]
    fn injected_fault(&mut self) -> Option<InjectedFault> {
        if self.panics_ahead > 0 {
            self.panics_ahead -= 1;
            return Some(InjectedFault::Panic);
        }
        std::mem::take(&mut self.fail_next_frame).then_some(InjectedFault::Error)
    }

    /// Orders from the context's worker what it lacks of `format`'s
    /// pipelines, to `scope`: the set a first frame draws with, which
    /// overlaps the driver's compilation with the application's first build,
    /// and for [`WarmupScope::EveryKey`] every pipeline the set leaves to
    /// first use, so no frame builds one (ADR-0420 §2). wasm32 builds on the
    /// frame.
    ///
    /// What is ordered is read from what the context holds now, so a library
    /// or a set it lost (a torn painter whose drop panicked) is ordered
    /// again, and the worker answers with the set it kept. Every frame
    /// orders its own format first ([`Self::take_painter`]); the orders
    /// given where a slot is attached or given a surface only start the
    /// worker earlier.
    ///
    /// Nothing is ordered on a lost device or while its replacement is being
    /// installed, whose slots are ordered when the installation ends, nor
    /// from a worker that panicked.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            clippy::unused_self,
            clippy::needless_pass_by_ref_mut,
            reason = "wasm32 has no thread to warm pipelines on; the frame builds them"
        )
    )]
    pub(crate) fn warm_pipelines(&mut self, format: wgpu::TextureFormat, scope: WarmupScope) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.rebuilding || self.domain.is_lost() {
                return;
            }
            let has_library = self.painter.is_some() || self.pipelines.is_some();
            // The set a frame built, or an earlier order answered.
            let has_format = self.library_mut().is_some_and(|held| held.has(format));
            let (coming, reached) = self.warmup.as_ref().map_or((false, false), |warmup| {
                // A set on its way is no use to a context with no library
                // to hold it and none coming.
                let coming = warmup.owes(format) && (has_library || warmup.owes_library());
                (coming, warmup.covers(format, scope))
            });
            // A set the context holds is grown where the scope asks for it,
            // and one it lacks is ordered unless its answer is on the way.
            let lacks = !has_format && !coming;
            let widens = !reached && (scope == WarmupScope::EveryKey || !has_format);
            if !lacks && !widens {
                return;
            }
            if self.warmup.is_none() {
                #[cfg(test)]
                let refused = self.worker_thread_refused;
                #[cfg(not(test))]
                let refused = false;
                self.warmup = (!refused)
                    .then(|| {
                        crate::pipelines::warmup::PipelineWarmup::start(
                            Arc::clone(&self.domain),
                            self.pipeline_store.clone(),
                        )
                    })
                    .flatten();
            }
            let held = self
                .library_mut()
                .and_then(|held| held.set(format).map(PipelineSet::to_grow));
            let Some(warmup) = self.warmup.as_mut() else {
                return;
            };
            #[cfg(test)]
            if std::mem::take(&mut self.panic_in_warmup) {
                warmup.panic_in_next_order();
            }
            // The order names its answer, and the frame waits for exactly
            // that: a library where the context has none, the format's set
            // where its library lacks it.
            let start = if let Some(held) = held {
                WarmupStart::Held(Box::new(held))
            } else if has_library || warmup.owes_library() {
                WarmupStart::Set
            } else {
                WarmupStart::Library
            };
            // A scope the worker already reached is not asked of it again:
            // it answers from the set it grew.
            let scope = if reached {
                WarmupScope::FirstFrame
            } else {
                scope
            };
            let ordered = warmup.order(format, scope, start);
            #[cfg(test)]
            if ordered && !has_format {
                self.builds.pipeline_sets += 1;
            }
            #[cfg(not(test))]
            let _ = ordered;
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (format, scope);
    }

    /// Orders the pipelines the frames of `slot` draw with: an offscreen
    /// slot's first-frame set, and for a window its working format's whole
    /// key space (ADR-0420 §2) and the two presentation pipelines of its
    /// swapchain format, which are built here.
    ///
    /// Called wherever a window comes to hold a surface or changes the
    /// formats it draws in (its attach, a restored surface, a display colour
    /// change) and for every slot of a rebuilt device. A window that holds
    /// no surface is ordered nothing, and neither is any slot while the
    /// device is lost or being replaced.
    ///
    /// It decides no operation's outcome: the surface is attached, restored
    /// or configured before it runs, so a panic in it (the presentation
    /// pipelines log as they are created, and a subscriber is user code) is
    /// logged and discarded, and the slot's first frame orders and builds
    /// what was not reached.
    fn warm_slot(&mut self, slot: SlotId) {
        let mut caught = FirstPanic::new();
        caught.contain(|| self.order_slot(slot));
        if let Some(payload) = caught.into_payload() {
            crate::pipelines::discard_logged(
                payload,
                "warming a slot's pipelines panicked; its frames build what was not reached",
            );
        }
    }

    fn order_slot(&mut self, slot: SlotId) {
        if self.rebuilding || self.domain.is_lost() {
            return;
        }
        #[cfg(test)]
        assert!(
            !std::mem::take(&mut self.panic_in_slot_warmup),
            "injected panic warming a slot's pipelines"
        );
        if let Some(ContextSlot::Offscreen(entry)) = self.slots.get(slot) {
            let format = entry.format;
            self.warm_pipelines(format, WarmupScope::FirstFrame);
            return;
        }
        let Some(formats) = self
            .window_slot(slot)
            .and_then(|(window, gpu)| window.expected_formats(&gpu))
        else {
            return;
        };
        self.warm_pipelines(formats.working, WarmupScope::EveryKey);
        if self.blit.is_none() {
            let cache = self.driver_cache().cloned();
            self.blit = Some(SurfaceBlitter::with_domain(Arc::clone(&self.domain), cache));
        }
        if let Some(blit) = self.blit.as_mut() {
            blit.warm_format(formats.presented);
        }
    }

    /// Takes what the worker has built since the last frame, without
    /// waiting, into the library the frames draw with; waits only while the
    /// worker owes what this frame cannot draw without, the library or
    /// `format`'s set.
    ///
    /// The warm-up stays in its field throughout, so a panic here (the
    /// worker's, resumed on the frame that waited for it; the drop of a
    /// pipeline the library lets go) leaves it for the next frame.
    #[cfg(not(target_arch = "wasm32"))]
    fn adopt_warmed(&mut self, format: wgpu::TextureFormat) {
        loop {
            let has_library = self.painter.is_some() || self.pipelines.is_some();
            let has_format = self.library_mut().is_some_and(|held| held.has(format));
            let Some(warmup) = self.warmup.as_mut() else {
                return;
            };
            let needed =
                (!has_library && warmup.owes_library()) || (!has_format && warmup.owes(format));
            let warmed = if needed { warmup.wait() } else { warmup.poll() };
            match warmed {
                Some(Warmed::Library(library)) => match self.library_mut() {
                    Some(held) => held.adopt_library(library),
                    None => self.pipelines = Some(library),
                },
                Some(Warmed::Set(format, set)) => match self.library_mut() {
                    Some(held) => held.adopt(format, *set),
                    // No library to hold it: it went with a painter whose
                    // drop panicked, and the library that frame's order
                    // asked for is still on its way. The worker keeps the
                    // set, and the frame that draws in its format orders it
                    // again.
                    None => drop(set),
                },
                #[cfg(test)]
                Some(Warmed::Settled(_)) => {}
                None => return,
            }
        }
    }

    /// wasm32 warms nothing up: the frame builds the library.
    #[cfg(target_arch = "wasm32")]
    #[expect(
        clippy::unused_self,
        clippy::needless_pass_by_ref_mut,
        reason = "wasm32 has no thread to warm pipelines on; the frame builds them"
    )]
    fn adopt_warmed(&mut self, _format: wgpu::TextureFormat) {}

    /// The library the frames draw with: the painter's, or the one an
    /// unwound frame's painter left.
    #[cfg(not(target_arch = "wasm32"))]
    fn library_mut(&mut self) -> Option<&mut PipelineLibrary> {
        match self.painter.as_mut() {
            Some(painter) => Some(painter.pipelines_mut()),
            None => self.pipelines.as_mut(),
        }
    }

    /// The shared painter, retargeted to `format`; built first, sized for
    /// `size`, when no complete frame left one, over the pipelines an unwound
    /// frame's painter left.
    ///
    /// The frame first orders what the context lacks of `format` to
    /// `scope`, the one place where the format a frame draws in is known
    /// for certain, then takes what the worker built ahead, waiting for the
    /// library or the set it ordered. Where no worker answers (wasm32, a
    /// thread the OS refused, a worker that panicked) the library or the set
    /// is built here, and counts as this frame's builds (ADR-0420 §1).
    ///
    /// Everything that can fail runs while the painter and the library are
    /// still fields, and the painter is taken last: a panic here (a tracing
    /// subscriber, wgpu's error handler) leaves both for the next frame, as
    /// [`Self::keep_pipelines`] does for a panic of the draw.
    #[inline(never)]
    fn build_painter(
        domain: Arc<DeviceDomain>,
        pipelines: &mut Option<PipelineLibrary>,
        size: (u32, u32),
    ) -> Box<FramePainter> {
        Box::new(FramePainter::with_pipelines(domain, pipelines, size))
    }

    fn take_painter(
        &mut self,
        format: wgpu::TextureFormat,
        size: (u32, u32),
        scope: WarmupScope,
    ) -> Box<FramePainter> {
        self.warm_pipelines(format, scope);
        self.adopt_warmed(format);
        if self.painter.is_none() {
            #[cfg(test)]
            {
                self.builds.glyph_atlases += 1;
            }
            if self.pipelines.is_none() {
                #[cfg(test)]
                {
                    self.builds.pipeline_sets += 1;
                }
                self.pipelines = Some(PipelineLibrary::on_frame(
                    self.domain.device(),
                    self.driver_cache(),
                    format,
                ));
            }
            self.painter = Some(Self::build_painter(
                Arc::clone(&self.domain),
                &mut self.pipelines,
                size,
            ));
        }
        let painter = self
            .painter
            .as_mut()
            .expect("BUG: the painter was put in place above");
        #[cfg(test)]
        assert!(
            !std::mem::take(&mut self.panic_in_next_setup),
            "injected panic in a frame's painter setup"
        );
        #[cfg(test)]
        let sets_before = painter.pipeline_sets_built();
        painter.set_pass_profiling(self.pass_profiling);
        painter.retarget(format);
        #[cfg(test)]
        {
            self.builds.pipeline_sets += painter.pipeline_sets_built() - sets_before;
        }
        self.painter
            .take()
            .expect("BUG: the painter was put in place above")
    }

    fn gpu(&self) -> SlotDevice<'_> {
        slot_device(&self.adapter, &self.domain)
    }

    fn offscreen_slot(&self, slot: SlotId) -> Result<&OffscreenSlot> {
        match self.slots.get(slot) {
            Some(ContextSlot::Offscreen(entry)) => Ok(entry),
            Some(ContextSlot::Window(_)) => Err(Error::InvalidRenderTarget {
                reason: "the slot is a window slot, which is not read back",
            }),
            None => Err(not_attached()),
        }
    }

    fn window_slot(&mut self, slot: SlotId) -> Option<(&mut WindowSlot, SlotDevice<'_>)> {
        let Self {
            adapter,
            domain,
            slots,
            ..
        } = self;
        match slots.get_mut(slot) {
            Some(ContextSlot::Window(window)) => Some((window, slot_device(adapter, domain))),
            Some(ContextSlot::Offscreen(_)) | None => None,
        }
    }

    /// A slot target of `size` in `format`, bounded by the device's limit.
    fn slot_texture(&self, size: (u32, u32), format: wgpu::TextureFormat) -> Result<wgpu::Texture> {
        offscreen_texture(&self.domain, self.max_texture_dimension(), size, format)
    }
}

fn slot_device<'a>(adapter: &'a wgpu::Adapter, domain: &'a DeviceDomain) -> SlotDevice<'a> {
    SlotDevice {
        adapter,
        device: domain.device(),
        queue: domain.queue(),
    }
}

/// `slot`'s frame timer, built at its first timed frame; `None` on a device
/// without timestamp queries, where no frame is timed (ADR-0388).
fn frame_timer<'t>(
    timers: &'t mut FxHashMap<SlotId, crate::device::timer::FrameGpuTimer>,
    slot: SlotId,
    domain: &DeviceDomain,
) -> Option<&'t mut crate::device::timer::FrameGpuTimer> {
    match timers.entry(slot) {
        std::collections::hash_map::Entry::Occupied(timer) => Some(timer.into_mut()),
        std::collections::hash_map::Entry::Vacant(vacant) => Some(vacant.insert(
            crate::device::timer::FrameGpuTimer::try_new(domain.device(), domain.queue())?,
        )),
    }
}

fn not_attached() -> Error {
    Error::InvalidRenderTarget {
        reason: "the slot is not attached to this context",
    }
}

/// An offscreen slot's target of `size` in `format`, bounded by the device's
/// limit `max_dim` here, where the size enters: `create_texture` reports an
/// over-limit size through wgpu's uncaptured-error path, and wgpu rejects a
/// zero-sized texture and readback buffer by panicking.
fn offscreen_texture(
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
    }))
}

/// Route the device's faults through `tracing`, and mark the domain lost when
/// the driver reports the device gone, so the next window frame answers
/// [`Error::DeviceLost`] instead of failing blind.
///
/// wgpu's default turns an uncaptured error into a panic; the callbacks run on
/// whichever thread wgpu reports from and reach the domain through a weak
/// reference, since the device the domain holds owns them.
fn install_device_diagnostics(
    domain: &Arc<DeviceDomain>,
    loss_wake: Option<Arc<dyn Fn() + Send + Sync>>,
) {
    let device = domain.device();
    device.on_uncaptured_error(Arc::new(|error: wgpu::Error| {
        tracing::error!(
            %error,
            "wgpu uncaptured error (validation / out-of-memory / internal)",
        );
    }));
    let lost = Arc::downgrade(domain);
    device.set_device_lost_callback(move |reason, message| {
        tracing::error!(?reason, %message, "wgpu device lost: the GPU context is gone");
        let Some(domain) = lost.upgrade() else {
            return;
        };
        domain.mark_lost();
        // After the mark, so the owner the wake runs reads the device lost.
        if let Some(wake) = &loss_wake {
            wake();
        }
    });
}

/// The context as the raster executor's backend. An offscreen slot renders in
/// full each frame and counts as presented once submitted; a window slot
/// renders its damage and presents.
impl RasterBackend for GpuContext {
    fn attach(&mut self, slot: SlotId, target: SlotTarget, config: SlotConfig) -> Result<()> {
        match target {
            SlotTarget::Window(surface) => self.attach_window(slot, surface, config),
            SlotTarget::Offscreen { size, format } => {
                self.attach_offscreen(slot, device_extent(size)?, format)?;
                if let Some(entry) = self.slots.get_mut(slot) {
                    entry.set_shown(config.visibility.is_shown());
                }
                Ok(())
            }
        }
    }

    fn resize(&mut self, slot: SlotId, size: DeviceSize) -> Result<()> {
        self.resize_slot(slot, device_extent(size)?)
    }

    fn release(&mut self, slot: SlotId) {
        if let Some((window, _)) = self.window_slot(slot) {
            window.release();
            if let Some(blit) = self.blit.as_mut() {
                blit.clear_bind_group_cache();
            }
            let _ = self.domain.poll();
        }
    }

    fn restore(&mut self, slot: SlotId, surface: PendingSurface) -> Result<()> {
        let Some((window, gpu)) = self.window_slot(slot) else {
            return Err(Error::InvalidRenderTarget {
                reason: "a surface is restored to an attached window slot",
            });
        };
        // The slot holds the surface even where its configure is refused
        // (a size the device cannot make), and the resize that configures
        // it then gives no order: its pipelines are ordered now either way.
        let restored = window.restore(&gpu, surface);
        self.warm_slot(slot);
        restored
    }

    fn set_display_color(&mut self, slot: SlotId, color: DisplayColor) -> Result<()> {
        match self.window_slot(slot) {
            Some((window, gpu)) => {
                let configured = window.set_display_color(&gpu, color);
                // The display's colour can move the window to another
                // working format, whose pipelines no slot has ordered yet;
                // a configure refused for its size leaves the colour set.
                self.warm_slot(slot);
                configured
            }
            None => Ok(()),
        }
    }

    fn set_frame_latency(&mut self, slot: SlotId, latency: FrameLatency) {
        if let Some((window, gpu)) = self.window_slot(slot) {
            window.set_frame_latency(&gpu, latency);
        }
    }

    fn set_visibility(&mut self, slot: SlotId, visibility: crate::executor::SlotVisibility) {
        let shown = visibility.is_shown();
        if let Some(entry) = self.slots.get_mut(slot) {
            entry.set_shown(shown);
        } else {
            return;
        }
        if !shown {
            if let Some(blit) = self.blit.as_mut() {
                blit.clear_bind_group_cache();
            }
            self.reclaim_if_all_windows_hidden();
            let _ = self.domain.poll();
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
        // A rebuild that unwound part way left slots on the old device.
        if self.rebuilding {
            return Err(Error::DeviceLost);
        }
        match self.slots.get(slot) {
            Some(ContextSlot::Window(_)) => self.render_window(slot, frame, scene, damage, at),
            Some(ContextSlot::Offscreen(_)) | None => {
                self.render_slot_at(
                    slot,
                    scene.version(),
                    crate::record::cache::CachePolicy::for_damage(&damage),
                    Some(frame.epoch),
                    at,
                )?;
                Ok(PresentOutcome::Presented)
            }
        }
    }

    fn render_immediate(
        &mut self,
        slot: SlotId,
        scene: &Scene,
        font_reset: crate::executor::FontReset,
    ) -> Result<PresentOutcome> {
        if self.rebuilding {
            return Err(Error::DeviceLost);
        }
        match self.slots.get(slot) {
            Some(ContextSlot::Window(_)) => {
                self.draw_window(slot, scene, WindowDraw::Immediate { font_reset })
            }
            Some(ContextSlot::Offscreen(_)) | None => Err(not_attached()),
        }
    }

    fn detach(&mut self, slot: SlotId) {
        Self::detach(self, slot);
    }

    fn kept_textures(&self, slot: SlotId) -> TextureUpdates {
        self.textures
            .get(&slot)
            .map_or_else(TextureUpdates::default, KeptTextures::newest)
    }

    fn reclaim(&mut self, level: MemoryPressureLevel) {
        if let Some(painter) = self.painter.as_mut() {
            painter.reclaim(level);
        }
        if let Some(blit) = self.blit.as_mut() {
            blit.reclaim(level);
        }
        let _ = self.domain.poll();
    }

    fn is_device_lost(&self) -> bool {
        self.rebuilding || self.domain.is_lost()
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

    fn can_request_devices(&self) -> bool {
        cfg!(not(target_arch = "wasm32"))
    }

    fn take_gpu_time(&mut self, slot: SlotId) -> Option<crate::executor::GpuFrameTime> {
        self.gpu_timers.get_mut(&slot)?.take()
    }

    fn take_last_counters(
        &mut self,
        slot: SlotId,
    ) -> Option<crate::frame::protocol::RasterCounters> {
        self.unread_counters.remove(&slot)
    }
}

/// What a window slot draws: one of its frames, or a scene lent outside
/// them.
#[derive(Clone, Copy)]
enum WindowDraw {
    /// A frame, repainting at least its damage, presented with its stamp, its tracks sampled
    /// at `at`.
    Frame {
        damage: DamageRegion,
        frame: FrameStamp,
        at: flui_layer::TrackTime,
    },
    /// A lent scene, in full, with the fonts it carries.
    Immediate {
        font_reset: crate::executor::FontReset,
    },
}

/// A fault a test injects into an offscreen frame after its recording.
#[cfg(test)]
#[derive(Clone, Copy, Debug)]
enum InjectedFault {
    /// The frame panics.
    Panic,
    /// The frame fails, as a refused submission does.
    Error,
}

/// `size` as a texture extent; a side of zero or less is refused.
fn device_extent(size: DeviceSize) -> Result<(u32, u32)> {
    match (u32::try_from(size.width), u32::try_from(size.height)) {
        (Ok(width), Ok(height)) if width > 0 && height > 0 => Ok((width, height)),
        _ => Err(Error::InvalidTargetSize {
            width: u32::try_from(size.width).unwrap_or(0),
            height: u32::try_from(size.height).unwrap_or(0),
        }),
    }
}

#[cfg(test)]
mod tests;
#[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
mod warm_up_tests;
