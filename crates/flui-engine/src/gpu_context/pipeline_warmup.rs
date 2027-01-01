//! The queue of pipelines a context builds ahead of its frames, and the threads that empty it
//! (ADR-0513 §4).
//!
//! A driver compiles a pipeline on the thread that creates it, for a millisecond to a quarter of
//! a second. The context orders what its slots' frames can ask for ([`Order`]), and each thread
//! takes one entry of the queue at a time and asks a [`PipelineSet`] of its own for it, as the
//! frame would. What was built is then in the device's table, where the frame finds it: nothing
//! is handed over, and a frame that needs an entry nobody has taken builds it itself.
//!
//! wasm32 has no thread to build on: there the context takes entries of the same queue between
//! frames ([`PipelineWarmup::step`]).

#[cfg(not(target_arch = "wasm32"))]
use std::thread::JoinHandle;
use std::{collections::VecDeque, sync::Arc};

use flui_foundation::{
    panic::FirstPanic,
    sync::{CrossThreadCondvar, CrossThreadMutex},
};
use rustc_hash::FxHashSet;

#[cfg(not(target_arch = "wasm32"))]
use crate::pipelines::store::PipelineStore;
use crate::{
    blit::PresentPipeline,
    device::{
        domain::DeviceDomain,
        frame_errors,
        pipeline_device::{BuildCount, PipelineSource},
    },
    error::log_contained,
    pipelines::{
        fragment_program::{FillOutput, ProgramPipelineKey},
        registered::ProgramTable,
    },
    replay::{pipeline_deferred::DeferredPipeline, pipeline_set::PipelineSet},
    resources::mipmap::MipmapPipeline,
};

/// What a context asks its warm-up for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Order {
    /// What the frames of a window draw into its working format with.
    Frames(wgpu::TextureFormat),
    /// What the glyphs of a window whose display has stripes are drawn with into this format.
    Stripes(wgpu::TextureFormat),
    /// What puts a finished frame on a surface of this format.
    Presentation(wgpu::TextureFormat),
    /// What draws the debug overlays on a surface of this format.
    Overlays(wgpu::TextureFormat),
    /// What the programs of this version of the context's list are drawn with into this format.
    Programs(wgpu::TextureFormat, u64),
}

impl Order {
    fn format(self) -> wgpu::TextureFormat {
        match self {
            Self::Frames(format)
            | Self::Stripes(format)
            | Self::Presentation(format)
            | Self::Overlays(format)
            | Self::Programs(format, _) => format,
        }
    }
}

/// A pipeline of the queue, or the few of one route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entry {
    Program(wgpu::TextureFormat, ProgramPipelineKey),
    Present(wgpu::TextureFormat, PresentPipeline),
    Frame(wgpu::TextureFormat, DeferredPipeline),
    /// The one kind that is of no slot's format.
    Mipmap(MipmapPipeline),
}

/// The shaders an entry is drawn with, those that differ by a constant alone as one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Shaders {
    Program(u64),
    Present(PresentPipeline),
    Frame(DeferredPipeline),
    Mipmap,
}

/// The shaders of an entry with the constant they are compiled with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Stages {
    shaders: Shaders,
    /// Whether `may_be_clipped` is false in them (ADR-0510 §6).
    reads_no_clip: bool,
}

impl Entry {
    fn format(self) -> Option<wgpu::TextureFormat> {
        match self {
            Self::Program(format, _) | Self::Present(format, _) | Self::Frame(format, _) => {
                Some(format)
            }
            Self::Mipmap(_) => None,
        }
    }

    fn shaders(self) -> Shaders {
        match self {
            Self::Program(_, (program, ..)) => Shaders::Program(program),
            Self::Present(_, which) => Shaders::Present(which),
            Self::Frame(_, which) => Shaders::Frame(which.shaders()),
            Self::Mipmap(_) => Shaders::Mipmap,
        }
    }

    /// What is compiled for it: a shader is compiled once more for each value of its constants.
    fn stages(self) -> Stages {
        let reads_no_clip = match self {
            Self::Program(_, (_, output, ..)) => output == FillOutput::UnclippedOver,
            Self::Frame(_, which) => which.reads_no_clip(),
            Self::Present(..) | Self::Mipmap(_) => false,
        };
        Stages {
            shaders: self.shaders(),
            reads_no_clip,
        }
    }
}

/// How much of a format's key space a warm-up builds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WarmUpExtent {
    /// Every pipeline a frame can ask for.
    KeySpace,
    /// The registered programs and what a plain first frame draws with; a frame builds the others
    /// it draws with.
    Likely,
}

impl WarmUpExtent {
    /// The likely entries alone on an adapter that is the processor (lavapipe, WARP): the
    /// frames are rasterised on the cores the warm-up compiles on, and what it compiles is
    /// memory of this process. The no-op backend compiles nothing.
    pub(crate) fn of(adapter: &wgpu::AdapterInfo) -> Self {
        let is_processor = adapter.device_type == wgpu::DeviceType::Cpu;
        if is_processor && adapter.backend != wgpu::Backend::Noop {
            Self::Likely
        } else {
            Self::KeySpace
        }
    }
}

/// How many threads a warm-up builds on.
#[derive(Clone, Copy, Debug)]
struct ThreadLimits {
    /// While something a first frame may wait for is left.
    #[cfg(not(target_arch = "wasm32"))]
    likely: usize,
    /// For the rest, built while frames are drawn.
    rest: usize,
}

impl ThreadLimits {
    /// Direct3D's compiler takes 2.07 s over 21 of the engine's shaders, all but one of them
    /// [`DeferredPipeline::LIKELY`]'s, on one thread of a Core i9-13900K, 0.34 s on eight and
    /// 0.29 s on twelve: the longest takes 0.23 s by itself.
    #[cfg(not(target_arch = "wasm32"))]
    const MOST_FOR_THE_LIKELY: usize = 8;
    #[cfg(not(target_arch = "wasm32"))]
    const MOST_FOR_THE_REST: usize = 4;

    /// None, where the context takes the entries itself.
    #[cfg(any(feature = "testing", target_arch = "wasm32"))]
    const NONE: Self = Self {
        #[cfg(not(target_arch = "wasm32"))]
        likely: 0,
        rest: 0,
    };

    #[cfg(not(target_arch = "wasm32"))]
    fn of(device: &wgpu::Device) -> Self {
        Self::on_cores(
            device.adapter_info().backend,
            std::thread::available_parallelism().map_or(1, usize::from),
        )
    }

    /// Every core but one for what a first frame may wait for, which leaves that one to the
    /// application's first build, and a quarter of them behind the frames. One thread on OpenGL,
    /// whose context is current on one thread at a time and which wgpu waits for a second or a
    /// few before it panics.
    #[cfg(not(target_arch = "wasm32"))]
    fn on_cores(backend: wgpu::Backend, cores: usize) -> Self {
        let cores = if backend == wgpu::Backend::Gl {
            1
        } else {
            cores
        };
        Self {
            likely: cores.saturating_sub(1).clamp(1, Self::MOST_FOR_THE_LIKELY),
            rest: (cores / 4).clamp(1, Self::MOST_FOR_THE_REST),
        }
    }
}

/// What is ordered and not built, and what is being built.
#[derive(Debug, Default)]
struct Queue {
    /// The programs the application registered: it named them as what its frames draw, so they
    /// go before everything else.
    programs: VecDeque<Entry>,
    /// What a plain first frame draws with, of every format.
    likely: VecDeque<Entry>,
    /// The rest of the key space of every format.
    rest: VecDeque<Entry>,
    under_way: Vec<Entry>,
    /// The shaders compiled so far.
    compiled: FxHashSet<Stages>,
    /// How many threads take entries.
    threads: usize,
    /// The owner has let the warm-up go.
    stopped: bool,
    /// Pipelines built since the last save of what is kept.
    unsaved: usize,
    /// Whether anything was ordered or built since then: what a frame built is kept too, and
    /// reaches the storage with the next save.
    owes_a_save: bool,
    /// The likely entries have run out with some unsaved: a run that ends after its first
    /// frames still spares the next one those.
    save_now: bool,
    saving: bool,
    /// The next entry panics in place of its build.
    #[cfg(test)]
    panics: bool,
}

/// What a thread does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    Build(Entry),
    /// Save what is kept between runs.
    Save,
    /// Nothing until an entry under way ends.
    Wait,
    /// Nothing more for this thread.
    End,
}

/// How many pipelines are built between two saves of what is kept.
const SAVE_EVERY: usize = 64;

impl Queue {
    /// Takes the next thing to do for one of the threads `limits` allows.
    ///
    /// An entry waits while another compiles its shaders, up to a second each. On Direct3D 12
    /// wgpu compiles a shader twice for two pipelines that ask at once; where the engine keeps
    /// the bytecode, one thread would stand and wait for the other.
    fn next(&mut self, limits: ThreadLimits) -> Next {
        if self.stopped {
            return Next::End;
        }
        let is_empty = self.is_empty();
        let done = is_empty && self.under_way.is_empty();
        if !self.saving
            && (self.save_now || self.unsaved >= SAVE_EVERY || (done && self.owes_a_save))
        {
            self.saving = true;
            self.save_now = false;
            self.owes_a_save = false;
            self.unsaved = 0;
            return Next::Save;
        }
        let serves_the_rest = self.threads <= limits.rest || self.threads == 0;
        let mut waits = false;
        for (list, serves) in [
            (&mut self.programs, true),
            (&mut self.likely, true),
            (&mut self.rest, serves_the_rest),
        ] {
            if !serves {
                continue;
            }
            let startable = list.iter().position(|entry| {
                let shaders = entry.shaders();
                self.compiled.contains(&entry.stages())
                    || self.under_way.iter().all(|busy| busy.shaders() != shaders)
            });
            if let Some(entry) = startable.and_then(|index| list.remove(index)) {
                self.under_way.push(entry);
                return Next::Build(entry);
            }
            waits |= !list.is_empty();
        }
        if waits { Next::Wait } else { Next::End }
    }

    /// `entry` is built, and `built` pipelines were not ready before it; `None` where it failed,
    /// which may have left its shaders uncompiled.
    fn on_entry_built(&mut self, entry: Entry, built: Option<u32>) {
        let index = self.under_way.iter().position(|busy| *busy == entry);
        if let Some(index) = index {
            self.under_way.swap_remove(index);
        }
        if let Some(built) = built {
            self.compiled.insert(entry.stages());
            self.unsaved += built as usize;
            self.owes_a_save |= built > 0;
        }
        let is_likely = |busy: &Entry| match busy {
            Entry::Frame(_, which) => DeferredPipeline::LIKELY.contains(which),
            Entry::Present(..) | Entry::Mipmap(MipmapPipeline::Plain) => true,
            Entry::Program(..) | Entry::Mipmap(_) => false,
        };
        self.save_now |= self.unsaved > 0
            && is_likely(&entry)
            && self.likely.is_empty()
            && !self.under_way.iter().any(is_likely);
    }

    /// How many threads to start beside those there are: one for each entry a first frame may
    /// wait for, on top of the threads that are busy, and for the rest what `limits` leaves it.
    #[cfg(not(target_arch = "wasm32"))]
    fn threads_to_start(&self, limits: ThreadLimits) -> usize {
        let busy = self.under_way.len() + usize::from(self.saving);
        let soon = self.programs.len() + self.likely.len();
        let wanted = (busy + soon)
            .min(limits.likely)
            .max((busy + self.rest.len()).min(limits.rest));
        wanted.saturating_sub(self.threads)
    }

    fn is_empty(&self) -> bool {
        self.programs.is_empty() && self.likely.is_empty() && self.rest.is_empty()
    }

    fn lists_mut(&mut self) -> [&mut VecDeque<Entry>; 3] {
        [&mut self.programs, &mut self.likely, &mut self.rest]
    }
}

/// What a warm-up and its threads share.
struct Shared {
    domain: Arc<DeviceDomain>,
    source: PipelineSource,
    programs: ProgramTable,
    #[cfg(not(target_arch = "wasm32"))]
    store: Option<PipelineStore>,
    limits: ThreadLimits,
    /// ADR-0323 §2's `handle`: the context fills the queue and the threads empty it. Held for a
    /// look at the lists and never while a pipeline is built.
    queue: CrossThreadMutex<Queue>,
    /// Rung as something is ordered, an entry ends or the warm-up stops.
    changed: CrossThreadCondvar,
    /// Beaten by every thread with each pipeline it builds.
    #[cfg(not(target_arch = "wasm32"))]
    pulse: Arc<crate::pulse::Pulse>,
}

/// The sets one thread asks: one per format, made with the first entry of the format. They go
/// with the thread, and the table keeps what they found.
#[derive(Default)]
struct Asker {
    sets: Vec<PipelineSet>,
    /// Whether it asked for an entry: the shaders it read are there, whatever became of the sets.
    asked: bool,
}

impl Asker {
    fn set(&mut self, shared: &Shared, format: wgpu::TextureFormat) -> &mut PipelineSet {
        let held = self
            .sets
            .iter()
            .position(|set| set.surface_format() == format);
        let index = held.unwrap_or_else(|| {
            let gpu = shared.source.ahead(shared.domain.device());
            self.sets
                .push(PipelineSet::new(gpu, format, &shared.programs));
            self.sets.len() - 1
        });
        &mut self.sets[index]
    }

    /// Asks for `entry`, and answers how many of its pipelines were not ready; `None` where the
    /// device refused something.
    fn ask(&mut self, shared: &Shared, entry: Entry) -> Option<u32> {
        self.asked = true;
        let device = shared.domain.device();
        let raised = frame_errors::raised_on_this_thread();
        let built = match entry {
            Entry::Frame(format, which) => {
                let set = self.set(shared, format);
                set.find(device, which);
                set.take_pipeline_builds()
            }
            Entry::Program(format, key) => {
                let set = self.set(shared, format);
                set.find_registered_program(device, key);
                set.take_pipeline_builds()
            }
            Entry::Present(format, which) => {
                let asked = BuildCount::default();
                which.find(shared.source.on_frame(device, &asked), format);
                asked.take()
            }
            Entry::Mipmap(which) => {
                let asked = BuildCount::default();
                _ = which.find(shared.source.on_frame(device, &asked));
                asked.take()
            }
        };
        (frame_errors::raised_on_this_thread() == raised).then_some(built)
    }
}

impl Shared {
    /// Builds `entry`, which [`Queue::next`] took from the queue, and answers whether a pipeline
    /// of it was not ready. A panic (a tracing subscriber, wgpu's error handler) and a refusal
    /// cost that entry alone: the frame that needs it builds it.
    fn build(&self, asker: &mut Asker, entry: Entry) -> bool {
        #[cfg(test)]
        let panics = std::mem::take(&mut self.queue.lock().panics);
        let mut caught = FirstPanic::new();
        let built = caught
            .contain(|| {
                #[cfg(test)]
                assert!(!panics, "injected panic in a pipeline warm-up");
                asker.ask(self, entry)
            })
            .flatten();
        if built.is_none() {
            // A set keeps the group layouts it was made with, a refused one too: the next entry is
            // asked of a new one.
            asker.sets.clear();
        }
        self.queue.lock().on_entry_built(entry, built);
        self.changed.notify_all();
        if let Some(caught) = caught.into_caught() {
            log_contained(
                caught,
                "building a pipeline ahead of the frames panicked; the frame that needs it builds it",
            );
        }
        built != Some(0)
    }

    /// Saves what is kept between runs, which [`Queue::next`] asked for.
    fn save(&self) {
        #[cfg(not(target_arch = "wasm32"))]
        PipelineStore::save_contained(&self.domain, self.store.as_ref());
        self.queue.lock().saving = false;
    }

    /// Lets go of what only the build of a pipeline reads: everything ordered is there. A window's
    /// shaders are some 20 MiB as naga reads them, and the next order reads its own again in
    /// 0.2 s of the threads' time.
    #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
    fn forget_parsed(&self) {
        self.source.forget_parsed();
        self.programs.forget_parsed();
    }

    /// A thread of the warm-up: it takes what the queue has until nothing is left for it, the
    /// device is lost or the owner stops it. The last to leave an empty queue lets go of what the
    /// builds alone needed and reports it.
    #[cfg(not(target_arch = "wasm32"))]
    fn work(&self) {
        let _engine = self.domain.enter();
        let mut asker = Asker::default();
        loop {
            // A lost device refuses every create: what is left is the next device's.
            let lost = self.domain.is_lost();
            let mut idle = false;
            let next = {
                let mut queue = self.queue.lock();
                let next = if lost {
                    Next::End
                } else {
                    queue.next(self.limits)
                };
                match next {
                    Next::Wait => self.changed.wait(&mut queue),
                    // Under the lock an order looks at the count with, so that none finds a
                    // thread here that takes nothing more.
                    Next::End => {
                        queue.threads -= 1;
                        idle = !lost && !queue.stopped && queue.threads == 0 && queue.is_empty();
                    }
                    Next::Build(_) | Next::Save => {}
                }
                next
            };
            match next {
                Next::Build(entry) => _ = self.build(&mut asker, entry),
                Next::Save => self.save(),
                Next::Wait => {}
                Next::End => {
                    if idle {
                        #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
                        self.forget_parsed();
                        report_idle();
                    }
                    return;
                }
            }
        }
    }
}

/// Reports, at debug level, that every entry ordered so far is built and what is kept
/// saved. A subscriber is an application's code: its panic costs the report alone.
#[cfg(not(target_arch = "wasm32"))]
fn report_idle() {
    let mut caught = FirstPanic::new();
    caught.contain(|| tracing::debug!("the pipeline warm-up has built every order"));
    if let Some(payload) = caught.into_payload() {
        flui_foundation::panic::discard_payload(payload);
    }
}

/// The pipelines a context builds ahead of its frames.
///
/// Dropped (a device rebuild, the context's retirement), it empties the queue and waits for its
/// threads, each at the end of the entry it is building: no build or save outlives its owner on
/// a device the owner has let go.
pub(crate) struct PipelineWarmup {
    shared: Arc<Shared>,
    /// What was ordered for a format some slot draws, so that each is queued once.
    ordered: Vec<Order>,
    extent: WarmUpExtent,
    can_mipmap_wide: bool,
    mipmaps_ordered: bool,
    #[cfg(not(target_arch = "wasm32"))]
    threads: Vec<JoinHandle<()>>,
    /// Every thread this asks the system for is refused.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    refuses_threads: bool,
    /// What [`Self::step`] asks, until the queue is empty.
    stepping: Asker,
}

impl PipelineWarmup {
    /// A warm-up of `domain`'s device that creates through `source`, saves to `store` what is
    /// kept of the pipelines, and starts with nothing to do.
    pub(crate) fn new(
        domain: Arc<DeviceDomain>,
        source: PipelineSource,
        programs: ProgramTable,
        #[cfg(not(target_arch = "wasm32"))] store: Option<PipelineStore>,
        can_mipmap_wide: bool,
        extent: WarmUpExtent,
    ) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        let limits = ThreadLimits::of(domain.device());
        #[cfg(target_arch = "wasm32")]
        let limits = ThreadLimits::NONE;
        Self {
            shared: Arc::new(Shared {
                domain,
                source,
                programs,
                #[cfg(not(target_arch = "wasm32"))]
                store,
                limits,
                queue: CrossThreadMutex::default(),
                changed: CrossThreadCondvar::new(),
                #[cfg(not(target_arch = "wasm32"))]
                pulse: Arc::default(),
            }),
            ordered: Vec::new(),
            extent,
            can_mipmap_wide,
            mipmaps_ordered: false,
            #[cfg(not(target_arch = "wasm32"))]
            threads: Vec::new(),
            #[cfg(all(test, not(target_arch = "wasm32")))]
            refuses_threads: false,
            stepping: Asker::default(),
        }
    }

    /// Queues what each of `orders` names; nothing for one that was queued before.
    pub(crate) fn order(&mut self, orders: impl IntoIterator<Item = Order>) {
        let mut queued = false;
        for order in orders {
            queued |= self.enqueue(order);
        }
        if queued {
            self.shared.changed.notify_all();
            self.start_threads();
        }
    }

    /// Queues what `order` names, and answers whether that is anything new.
    fn enqueue(&mut self, order: Order) -> bool {
        if self.ordered.contains(&order) {
            return false;
        }
        let (programs, likely, mut rest) = self.entries(order);
        if self.extent == WarmUpExtent::Likely {
            rest.clear();
        }
        if let Order::Programs(format, _) = order {
            // The list it names holds what is left of the one before.
            self.ordered
                .retain(|older| !matches!(older, Order::Programs(of, _) if *of == format));
            let mut queue = self.shared.queue.lock();
            queue
                .programs
                .retain(|entry| entry.format() != Some(format));
        }
        self.ordered.push(order);
        if programs.is_empty() && likely.is_empty() && rest.is_empty() {
            return false;
        }
        let mut queue = self.shared.queue.lock();
        queue.programs.extend(programs);
        if matches!(order, Order::Presentation(_)) {
            // Every frame of a window needs one of the two.
            for entry in likely.into_iter().rev() {
                queue.likely.push_front(entry);
            }
        } else {
            queue.likely.extend(likely);
        }
        queue.rest.extend(rest);
        queue.owes_a_save = true;
        true
    }

    /// What `order` queues for the programs, the likely list and the rest.
    fn entries(&mut self, order: Order) -> (Vec<Entry>, Vec<Entry>, Vec<Entry>) {
        match order {
            Order::Frames(format) => {
                let device = self.shared.domain.device();
                let entry = |which| Entry::Frame(format, which);
                let mut likely: Vec<_> = DeferredPipeline::LIKELY.map(entry).into();
                let mut rest = Vec::new();
                if !std::mem::replace(&mut self.mipmaps_ordered, true) {
                    likely.push(Entry::Mipmap(MipmapPipeline::Plain));
                    rest.extend(MipmapPipeline::later(self.can_mipmap_wide).map(Entry::Mipmap));
                }
                rest.extend(
                    DeferredPipeline::unlikely(device, format)
                        .into_iter()
                        .map(entry),
                );
                (Vec::new(), likely, rest)
            }
            Order::Stripes(format) => {
                let mut likely = DeferredPipeline::stripes(self.shared.domain.device()).into_iter();
                let first = likely.by_ref().take(DeferredPipeline::STRIPES_LIKELY);
                let entry = |which| Entry::Frame(format, which);
                let first = first.map(entry).collect();
                (Vec::new(), first, likely.map(entry).collect())
            }
            Order::Presentation(format) => (
                Vec::new(),
                [PresentPipeline::Identity, PresentPipeline::Transform]
                    .map(|which| Entry::Present(format, which))
                    .into(),
                Vec::new(),
            ),
            Order::Overlays(format) => (
                Vec::new(),
                vec![Entry::Present(format, PresentPipeline::Overlay)],
                Vec::new(),
            ),
            Order::Programs(format, _) => (
                self.shared
                    .programs
                    .pipeline_keys()
                    .into_iter()
                    .map(|key| Entry::Program(format, key))
                    .collect(),
                Vec::new(),
                Vec::new(),
            ),
        }
    }

    /// Lets go of what is still queued for a format none of `formats` names; an order of it is
    /// queued anew after that.
    pub(crate) fn keep_formats(&mut self, formats: &[wgpu::TextureFormat]) {
        let draws = |format: wgpu::TextureFormat| formats.contains(&format);
        if self.ordered.iter().all(|order| draws(order.format())) {
            return;
        }
        self.ordered.retain(|order| draws(order.format()));
        let mut queue = self.shared.queue.lock();
        for list in queue.lists_mut() {
            list.retain(|entry| entry.format().is_none_or(draws));
        }
    }

    /// Starts as many threads as the entries left and the machine allow. The system may refuse
    /// one: those that run take the work, and with none [`Self::step`] does.
    #[cfg(not(target_arch = "wasm32"))]
    fn start_threads(&mut self) {
        self.threads.retain(|thread| !thread.is_finished());
        let mut starting = {
            let mut queue = self.shared.queue.lock();
            let starting = queue.threads_to_start(self.shared.limits);
            queue.threads += starting;
            starting
        };
        while starting > 0 {
            let shared = Arc::clone(&self.shared);
            let started = self.spawn(move || {
                shared.pulse.bind_to_this_thread();
                shared.work();
            });
            let Ok(thread) = started else {
                self.shared.queue.lock().threads -= starting;
                return;
            };
            self.threads.push(thread);
            starting -= 1;
        }
    }

    /// Starts one thread of the warm-up.
    #[cfg(not(target_arch = "wasm32"))]
    #[cfg_attr(
        not(test),
        expect(clippy::unused_self, reason = "a test's warm-up refuses threads")
    )]
    fn spawn(&self, work: impl FnOnce() + Send + 'static) -> std::io::Result<JoinHandle<()>> {
        #[cfg(test)]
        if self.refuses_threads {
            return Err(std::io::Error::other("injected refusal of a thread"));
        }
        std::thread::Builder::new()
            .name("flui-pipeline-warmup".to_owned())
            .spawn(work)
    }

    #[cfg(target_arch = "wasm32")]
    #[expect(
        clippy::unused_self,
        clippy::needless_pass_by_ref_mut,
        reason = "wasm32 has no thread to start; `step` takes the entries"
    )]
    fn start_threads(&mut self) {}

    /// Builds on the calling thread for about `budget`, one entry that was not ready at least,
    /// and answers whether anything is left; nothing, and `false`, while a thread takes the
    /// entries.
    pub(crate) fn step(&mut self, budget: web_time::Duration) -> bool {
        let shared = &self.shared;
        let started = web_time::Instant::now();
        let mut built = false;
        loop {
            let next = {
                let mut queue = shared.queue.lock();
                if queue.threads > 0 {
                    return false;
                }
                // The last save follows the last entry whatever is left of the budget.
                if built && !queue.is_empty() && started.elapsed() >= budget {
                    return true;
                }
                queue.next(shared.limits)
            };
            match next {
                Next::Build(entry) => built |= shared.build(&mut self.stepping, entry),
                Next::Save => shared.save(),
                Next::Wait | Next::End => break,
            }
        }
        if self.stepping.asked {
            self.stepping = Asker::default();
            #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
            self.shared.forget_parsed();
        }
        false
    }
}

impl Drop for PipelineWarmup {
    fn drop(&mut self) {
        {
            let mut queue = self.shared.queue.lock();
            queue.stopped = true;
            for list in queue.lists_mut() {
                list.clear();
            }
        }
        self.shared.changed.notify_all();
        #[cfg(not(target_arch = "wasm32"))]
        for thread in self.threads.drain(..) {
            let joined = crate::pulse::standing_still_for(&self.shared.pulse, || thread.join());
            if let Err(payload) = joined {
                flui_foundation::panic::discard_payload(payload);
            }
        }
    }
}

#[cfg(feature = "testing")]
impl PipelineWarmup {
    /// The warm-up with no thread, as where the system refuses every one.
    pub(crate) fn without_threads(mut self) -> Self {
        let shared = Arc::get_mut(&mut self.shared).expect("no thread runs before the first order");
        shared.limits = ThreadLimits::NONE;
        self
    }
}

#[cfg(test)]
impl PipelineWarmup {
    /// Has the system refuse every thread this asks for.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn refuse_threads(&mut self) {
        self.refuses_threads = true;
    }

    /// Has every order from now on name its whole key space, whatever the adapter is.
    #[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
    pub(crate) fn cover_the_key_space(&mut self) {
        self.extent = WarmUpExtent::KeySpace;
    }

    /// Makes the next entry a thread takes panic.
    pub(crate) fn panic_in_next_entry(&self) {
        self.shared.queue.lock().panics = true;
    }

    /// Waits until the threads have built everything ordered so far and saved the driver's
    /// cache.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn settle(&mut self) {
        for thread in self.threads.drain(..) {
            if let Err(payload) = thread.join() {
                std::panic::resume_unwind(payload);
            }
        }
    }

    /// Whether `order` was queued and its format is still drawn.
    #[cfg(feature = "testing")]
    pub(crate) fn has_ordered(&self, order: Order) -> bool {
        self.ordered.contains(&order)
    }

    /// Whether anything is queued or being built.
    #[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
    pub(crate) fn is_busy(&self) -> bool {
        let queue = self.shared.queue.lock();
        !queue.is_empty() || !queue.under_way.is_empty()
    }
}

#[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use flui_painting::paint::{BlendMode, FragmentProgram};

    use super::{
        Entry, MipmapPipeline, Next, Order, PipelineWarmup, Queue, SAVE_EVERY, ThreadLimits,
        WarmUpExtent,
    };
    use crate::{
        blit::PresentPipeline,
        device::{
            domain::DeviceDomain,
            pipeline_device::PipelineSource,
            samples::{PassDepth, Samples},
        },
        pipelines::{
            registered::{ProgramDraws, ProgramTable},
            variants::{BlendKey, ShapeGeometry},
        },
        pulse::Pulse,
        replay::pipeline_deferred::DeferredPipeline,
        shaders::keys::PipelineKey,
        tests::support,
    };

    const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
    const ONE_THREAD: ThreadLimits = ThreadLimits { likely: 1, rest: 1 };

    fn warmup_on(limits: ThreadLimits) -> (PipelineWarmup, Arc<DeviceDomain>) {
        let (device, queue) = support::noop_device_and_queue();
        let domain = DeviceDomain::new(device, queue);
        let source = PipelineSource::new(None, domain.pipeline_table());
        let mut warmup = PipelineWarmup::new(
            Arc::clone(&domain),
            source,
            ProgramTable::default(),
            None,
            false,
            WarmUpExtent::KeySpace,
        );
        Arc::get_mut(&mut warmup.shared)
            .expect("no thread runs before the first order")
            .limits = limits;
        (warmup, domain)
    }

    const fn frame(which: DeferredPipeline) -> Entry {
        Entry::Frame(FORMAT, which)
    }

    /// An adapter that is the processor is warmed with the likely pipelines, whichever backend
    /// names it, and any other with its whole key space.
    ///
    /// Red-check: leave the backend out of `WarmUpExtent::of` and the no-op device, which says
    /// it is a processor, builds the likely alone.
    /// ```diff
    /// src/gpu_context/pipeline_warmup.rs
    /// -        if is_processor && adapter.backend != wgpu::Backend::Noop {
    /// +        if is_processor {
    /// ```
    #[test]
    fn a_software_adapter_is_warmed_with_the_likely_alone() {
        use wgpu::{Backend, DeviceType};
        for (device_type, backend, extent) in [
            (DeviceType::Cpu, Backend::Vulkan, WarmUpExtent::Likely),
            (DeviceType::Cpu, Backend::Dx12, WarmUpExtent::Likely),
            (DeviceType::Cpu, Backend::Gl, WarmUpExtent::Likely),
            (DeviceType::Cpu, Backend::Noop, WarmUpExtent::KeySpace),
            (
                DeviceType::IntegratedGpu,
                Backend::Vulkan,
                WarmUpExtent::KeySpace,
            ),
            (
                DeviceType::DiscreteGpu,
                Backend::Dx12,
                WarmUpExtent::KeySpace,
            ),
            (
                DeviceType::VirtualGpu,
                Backend::Vulkan,
                WarmUpExtent::KeySpace,
            ),
            (
                DeviceType::Other,
                Backend::BrowserWebGpu,
                WarmUpExtent::KeySpace,
            ),
        ] {
            let adapter = wgpu::AdapterInfo::new(device_type, backend);
            assert_eq!(
                WarmUpExtent::of(&adapter),
                extent,
                "{device_type:?}, {backend:?}"
            );
        }
    }

    /// The likely pipelines leave one core to the application and the rest take a quarter, each
    /// up to its bound, and OpenGL has one thread for either.
    ///
    /// Red-check: leave the backend out of `on_cores` and OpenGL builds on several.
    /// ```diff
    /// src/gpu_context/pipeline_warmup.rs
    /// -        let cores = if backend == wgpu::Backend::Gl {
    /// +        let cores = if false {
    /// ```
    #[test]
    fn a_warm_up_takes_its_share_of_the_cores() {
        use wgpu::Backend::{Dx12, Gl, Vulkan};
        for (backend, cores, likely, rest) in [
            (Vulkan, 1, 1, 1),
            (Vulkan, 2, 1, 1),
            (Dx12, 8, 7, 2),
            (Dx12, 32, 8, 4),
            (Gl, 32, 1, 1),
        ] {
            let limits = ThreadLimits::on_cores(backend, cores);
            assert_eq!(
                (limits.likely, limits.rest),
                (likely, rest),
                "{backend:?} on {cores} cores"
            );
        }
    }

    /// An entry whose shaders another thread compiles now waits for it, and the next one goes
    /// ahead; once they are compiled it is taken in its turn. A thread that finds nothing but
    /// such entries waits for one to end.
    ///
    /// Red-check: take the front of the list in `Queue::next` and the second shape is built
    /// beside the first.
    /// ```diff
    /// src/gpu_context/pipeline_warmup.rs
    /// -            if let Some(entry) = startable.and_then(|index| list.remove(index)) {
    /// +            if let Some(entry) = list.pop_front() {
    /// ```
    #[test]
    fn an_entry_waits_for_the_build_that_compiles_its_shaders() {
        let shape = |mode| {
            frame(DeferredPipeline::Shape(
                ShapeGeometry::Baked,
                PipelineKey::with_blend(mode),
                Samples::One,
                PassDepth::None,
            ))
        };
        let [plus, modulate, clear] =
            [BlendMode::Plus, BlendMode::Modulate, BlendMode::Clear].map(shape);
        let shadow = frame(DeferredPipeline::PathShadow);
        let mut queue = Queue {
            rest: [plus, modulate, shadow, clear].into(),
            threads: 3,
            ..Queue::default()
        };
        let limits = ThreadLimits { likely: 3, rest: 3 };
        assert_eq!(queue.next(limits), Next::Build(plus));
        assert_eq!(queue.next(limits), Next::Build(shadow));
        assert_eq!(queue.next(limits), Next::Wait);
        queue.on_entry_built(plus, Some(1));
        assert_eq!(queue.next(limits), Next::Build(modulate));
        assert_eq!(queue.next(limits), Next::Build(clear), "side by side");
        assert_eq!(queue.next(limits), Next::End, "nothing is left to take");
    }

    /// A shader compiled with no clip in it is not the same compiled with one: the first entry
    /// with a clip compiles it again, and the next waits for that.
    ///
    /// Red-check: let `Queue::next` take an entry's shaders as compiled whatever constant they
    /// were compiled with and both start at once.
    /// ```diff
    /// src/gpu_context/pipeline_warmup.rs
    /// -                self.compiled.contains(&entry.stages())
    /// +                self.compiled.iter().any(|done| done.shaders == shaders)
    /// ```
    #[test]
    fn an_entry_waits_for_the_build_that_compiles_its_constant() {
        let gradient = |blend, depth| {
            let kind = crate::pipelines::effects::GradientKind::Radial;
            frame(DeferredPipeline::Gradient(kind, blend, Samples::One, depth))
        };
        let over = BlendKey::Fixed(BlendMode::SrcOver);
        let unclipped = gradient(BlendKey::UnclippedOver, PassDepth::None);
        let clipped = [PassDepth::None, PassDepth::Tested].map(|depth| gradient(over, depth));
        let mut queue = Queue {
            rest: [unclipped, clipped[0], clipped[1]].into(),
            threads: 2,
            ..Queue::default()
        };
        let limits = ThreadLimits { likely: 2, rest: 2 };
        assert_eq!(queue.next(limits), Next::Build(unclipped));
        assert_eq!(queue.next(limits), Next::Wait);
        queue.on_entry_built(unclipped, Some(0));
        assert_eq!(queue.next(limits), Next::Build(clipped[0]));
        assert_eq!(queue.next(limits), Next::Wait);
        queue.on_entry_built(clipped[0], Some(0));
        assert_eq!(queue.next(limits), Next::Build(clipped[1]));
    }

    /// The threads that hurry through what a first frame may wait for end with it: the rest is
    /// built beside the frames, by as many as may.
    ///
    /// Red-check: answer `true` for `serves_the_rest` in `Queue::next` and all three go on.
    /// ```diff
    /// src/gpu_context/pipeline_warmup.rs
    /// -        let serves_the_rest = self.threads <= limits.rest || self.threads == 0;
    /// +        let serves_the_rest = true;
    /// ```
    #[test]
    fn the_rest_is_left_to_fewer_threads() {
        let mut queue = Queue {
            rest: [DeferredPipeline::PathShadow, DeferredPipeline::ClipMasks]
                .map(frame)
                .into(),
            threads: 3,
            ..Queue::default()
        };
        let limits = ThreadLimits { likely: 3, rest: 1 };
        for left in [2, 1] {
            assert_eq!(queue.next(limits), Next::End);
            queue.threads = left;
        }
        assert!(matches!(queue.next(limits), Next::Build(_)));
    }

    /// The driver's cache is saved once what a first frame may wait for is built, so a run that
    /// ends there spares the next one that; then every so many pipelines, and at the end. One
    /// thread saves, and the others build on.
    ///
    /// Red-check: leave `save_now` out of `Queue::on_entry_built` and the first save comes with the
    /// sixty-fourth pipeline; leave `saving` out of `Queue::next` and two threads save.
    /// ```diff
    /// src/gpu_context/pipeline_warmup.rs
    /// -        self.save_now |= self.unsaved > 0
    /// +        let _ = self.unsaved > 0
    /// ```
    /// ```diff
    /// src/gpu_context/pipeline_warmup.rs
    /// -        if !self.saving
    /// +        if true
    /// ```
    #[test]
    fn the_cache_is_saved_after_the_likely_then_now_and_then_and_at_the_end() {
        let likely = frame(DeferredPipeline::LIKELY[0]);
        let every_rest = DeferredPipeline::unlikely(&support::noop_device(), FORMAT);
        let rest = every_rest.into_iter().take(SAVE_EVERY + 10).map(frame);
        let mut queue = Queue {
            likely: [likely].into(),
            rest: rest.collect(),
            threads: 1,
            ..Queue::default()
        };
        assert_eq!(queue.next(ONE_THREAD), Next::Build(likely));
        queue.on_entry_built(likely, Some(1));
        assert_eq!(queue.next(ONE_THREAD), Next::Save);
        assert!(
            matches!(queue.next(ONE_THREAD), Next::Build(_)),
            "no second"
        );
        let first = *queue.under_way.first().expect("it was taken");
        queue.on_entry_built(first, Some(1));
        queue.saving = false;

        let mut saved_after = Vec::new();
        let mut built = 1;
        loop {
            match queue.next(ONE_THREAD) {
                Next::Build(entry) => {
                    built += 1;
                    queue.on_entry_built(entry, Some(1));
                }
                Next::Save => {
                    saved_after.push(built);
                    queue.saving = false;
                }
                Next::Wait => panic!("one thread waits for nobody"),
                Next::End => break,
            }
        }
        assert_eq!(saved_after, [SAVE_EVERY, SAVE_EVERY + 10]);
        // An entry that was ready changes nothing the driver holds.
        queue.on_entry_built(first, Some(0));
        assert_eq!(queue.next(ONE_THREAD), Next::End);
        // A save that comes due while another thread saves waits for it.
        let mut saving = Queue {
            saving: true,
            unsaved: SAVE_EVERY,
            threads: 2,
            ..Queue::default()
        };
        assert_eq!(saving.next(ONE_THREAD), Next::End);
    }

    /// Every frame of a window needs one of the two pipelines that present it, whatever it
    /// draws, so they go before what was ordered before them; the programs the application named
    /// go before both.
    ///
    /// Red-check: extend the likely list with them at its end and a rectangle comes first.
    /// ```diff
    /// src/gpu_context/pipeline_warmup.rs
    /// -        if matches!(order, Order::Presentation(_)) {
    /// +        if false {
    /// ```
    #[test]
    fn what_presents_a_frame_is_built_first() {
        let (mut warmup, _domain) = warmup_on(ThreadLimits::NONE);
        warmup.order([Order::Frames(FORMAT)]);
        warmup.order([Order::Presentation(FORMAT)]);
        warmup.order([Order::Presentation(FORMAT)]);
        let queue = warmup.shared.queue.lock();
        let mut expected = vec![
            Entry::Present(FORMAT, PresentPipeline::Identity),
            Entry::Present(FORMAT, PresentPipeline::Transform),
        ];
        expected.extend(DeferredPipeline::LIKELY.map(frame));
        expected.push(Entry::Mipmap(MipmapPipeline::Plain));
        assert_eq!(Vec::from(queue.likely.clone()), expected, "each once");
    }

    /// The last thread to leave an empty queue says so, once, and a thread that others outlive, or
    /// that the owner stopped, does not. An application's test of an idle window waits for that
    /// line, and so may a reader of a log.
    ///
    /// Red-check: leave the thread count, `stopped` or the lists out of what `Shared::work` calls
    /// idle and a line is written where none is due; leave out `report_idle` and there is none.
    /// ```diff
    /// src/gpu_context/pipeline_warmup.rs
    /// -                        idle = !lost && !queue.stopped && queue.threads == 0 && queue.is_empty();
    /// +                        idle = !lost && !queue.stopped && queue.is_empty();
    /// ```
    /// ```diff
    /// src/gpu_context/pipeline_warmup.rs
    /// -                        idle = !lost && !queue.stopped && queue.threads == 0 && queue.is_empty();
    /// +                        idle = !lost && queue.threads == 0 && queue.is_empty();
    /// ```
    /// ```diff
    /// src/gpu_context/pipeline_warmup.rs
    /// -                        idle = !lost && !queue.stopped && queue.threads == 0 && queue.is_empty();
    /// +                        idle = !lost && !queue.stopped && queue.threads == 0;
    /// ```
    /// ```diff
    /// src/gpu_context/pipeline_warmup.rs
    /// -                        report_idle();
    /// ```
    #[test]
    fn the_last_thread_says_that_everything_is_built() {
        let (mut warmup, _domain) = warmup_on(ThreadLimits::NONE);
        warmup.order([Order::Presentation(FORMAT)]);
        let lines_of_a_thread = || {
            let ((), log) = flui_testing::log_capture::capture(|| warmup.shared.work());
            log.records()
                .iter()
                .filter(|record| record.contains("has built every order"))
                .count()
        };
        warmup.shared.queue.lock().threads = 2;
        assert_eq!(lines_of_a_thread(), 0, "another thread is at work");
        assert_eq!(lines_of_a_thread(), 1);

        let rest = Entry::Frame(FORMAT, DeferredPipeline::PathShadow);
        warmup.shared.queue.lock().rest.push_back(rest);
        warmup.shared.queue.lock().threads = 1;
        assert_eq!(lines_of_a_thread(), 0, "the rest is left to other threads");
        warmup.shared.queue.lock().rest.clear();
        warmup.shared.queue.lock().threads = 1;
        warmup.shared.queue.lock().stopped = true;
        assert_eq!(lines_of_a_thread(), 0, "the owner stopped it");
    }

    /// What a first frame may wait for gets threads of its own, whatever the ones there are do:
    /// a program registered while the rest is built or saved waits for neither.
    ///
    /// Red-check: leave `busy` out of the first sum in `Queue::threads_to_start` and the program
    /// gets no thread; leave it out of the second and nor does the second entry of the rest.
    /// ```diff
    /// src/gpu_context/pipeline_warmup.rs
    /// -        let wanted = (busy + soon)
    /// +        let wanted = soon
    /// ```
    /// ```diff
    /// src/gpu_context/pipeline_warmup.rs
    /// -            .max((busy + self.rest.len()).min(limits.rest));
    /// +            .max(self.rest.len().min(limits.rest));
    /// ```
    #[test]
    fn an_urgent_order_waits_for_no_busy_thread() {
        let [slow, next] = [DeferredPipeline::PathShadow, DeferredPipeline::ClipMasks].map(frame);
        let urgent = Entry::Present(FORMAT, PresentPipeline::Overlay);
        let limits = ThreadLimits { likely: 3, rest: 1 };
        let to_start = |queue: Queue, limits| queue.threads_to_start(limits);

        let builds_the_rest = |likely: &[Entry], rest: &[Entry]| Queue {
            likely: likely.to_vec().into(),
            rest: rest.to_vec().into(),
            under_way: vec![slow],
            threads: 1,
            ..Queue::default()
        };
        assert_eq!(to_start(builds_the_rest(&[urgent], &[next]), limits), 1);
        assert_eq!(to_start(builds_the_rest(&[], &[next]), limits), 0);
        let two_for_the_rest = ThreadLimits { likely: 3, rest: 2 };
        assert_eq!(to_start(builds_the_rest(&[], &[next]), two_for_the_rest), 1);
        let saves = Queue {
            likely: [urgent].into(),
            saving: true,
            threads: 1,
            ..Queue::default()
        };
        assert_eq!(to_start(saves, limits), 1);
        let idle = Queue {
            likely: [urgent].into(),
            threads: 1,
            ..Queue::default()
        };
        assert_eq!(to_start(idle, limits), 0, "the thread there is takes it");
    }

    /// A set keeps the layouts it was made with, so once the device refused something the next
    /// entry is asked of a set made anew, and the shaders of the refused entry do not count as
    /// compiled.
    ///
    /// Red-check: leave the sets as they are in `Shared::build` and the set with what was refused
    /// serves on; take the shaders in `Queue::on_entry_built` whatever came of the entry.
    /// ```diff
    /// src/gpu_context/pipeline_warmup.rs
    /// -            asker.sets.clear();
    /// ```
    /// ```diff
    /// src/gpu_context/pipeline_warmup.rs
    /// -        if let Some(built) = built {
    /// -            self.compiled.insert(entry.stages());
    /// +        self.compiled.insert(entry.stages());
    /// +        if let Some(built) = built {
    /// ```
    #[test]
    fn a_refusal_costs_the_sets_that_may_hold_it() {
        let (mut warmup, domain) = warmup_on(ThreadLimits::NONE);
        let first = DeferredPipeline::LIKELY[0];
        let watch = domain.pipeline_table().watch.clone();
        warmup.order([Order::Frames(FORMAT)]);
        watch.refuse("Instanced Rect Opaque Early-Z Pipeline");
        assert!(warmup.step(Duration::ZERO), "more is left");
        assert_eq!(watch.begun(), ["Instanced Rect Opaque Early-Z Pipeline"]);
        assert!(warmup.stepping.sets.is_empty());
        let stages = frame(first).stages();
        assert!(!warmup.shared.queue.lock().compiled.contains(&stages));

        assert!(warmup.step(Duration::ZERO), "more is left");
        assert_eq!(warmup.stepping.sets.len(), 1);
        assert_eq!(warmup.shared.queue.lock().compiled.len(), 1);

        // A panic may have cut short a build the device had refused.
        warmup.panic_in_next_entry();
        assert!(warmup.step(Duration::ZERO), "more is left");
        assert!(warmup.stepping.sets.is_empty());
    }

    /// The threads leave a lost device alone: it refuses every create, and what is queued is the
    /// next device's.
    ///
    /// Red-check: answer `false` for `lost` in `Shared::work` and the thread builds what a first
    /// frame may wait for.
    /// ```diff
    /// src/gpu_context/pipeline_warmup.rs
    /// -            let lost = self.domain.is_lost();
    /// +            let lost = false;
    /// ```
    #[test]
    fn a_lost_device_ends_the_threads_with_the_queue_as_it_is() {
        let (mut warmup, domain) = warmup_on(ThreadLimits::NONE);
        warmup.order([Order::Frames(FORMAT)]);
        warmup.shared.queue.lock().threads = 1;
        domain.mark_lost();
        warmup.shared.work();
        assert_eq!(domain.pipeline_table().watch.begun(), [""; 0]);
        let queue = warmup.shared.queue.lock();
        assert!(!queue.is_empty());
        assert_eq!(queue.threads, 0);
    }

    /// Each registration orders the whole list anew, and what the one before queued goes: a
    /// format has a program's pipeline in the queue once.
    ///
    /// Red-check: leave the queued programs in place in `PipelineWarmup::enqueue` and three
    /// registrations queue twenty-four entries.
    /// ```diff
    /// src/gpu_context/pipeline_warmup.rs
    /// -                .retain(|entry| entry.format() != Some(format));
    /// +                .retain(|_| true);
    /// ```
    #[test]
    fn a_program_is_queued_once_however_often_the_list_changes() {
        let (mut warmup, _domain) = warmup_on(ThreadLimits::NONE);
        let programs = warmup.shared.programs.clone();
        for name in ["first", "second", "third"] {
            let red = "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> { return vec4<f32>(1.0, 0.0, 0.0, 1.0); }";
            let program = FragmentProgram::try_new(name, red, 0).expect("a valid program");
            programs
                .register(ProgramDraws::new(program))
                .expect("the list has room");
            let orders = [FORMAT, wgpu::TextureFormat::Bgra8Unorm]
                .map(|format| Order::Programs(format, programs.version()));
            warmup.order(orders);
        }
        // Two formats, three programs, each rectangle with a clip and without.
        assert_eq!(warmup.shared.queue.lock().programs.len(), 2 * 3 * 2);
    }

    /// A warm-up dropped with its queue half built starts no further pipeline and waits for the
    /// thread that is building one, which lets the device go before the drop returns. The
    /// thread that waits is as alive as the one it waits for (ADR-0305 §9).
    ///
    /// Red-check: leave the lists as they are in `Drop` and unset `stopped` and the thread
    /// builds them all; leave the join out and the thread still holds the device; join without
    /// standing still for the thread and nobody releases the build.
    /// ```diff
    /// src/gpu_context/pipeline_warmup.rs
    /// -            queue.stopped = true;
    /// -            for list in queue.lists_mut() {
    /// -                list.clear();
    /// -            }
    /// ```
    /// ```diff
    /// src/gpu_context/pipeline_warmup.rs
    /// -            let joined = crate::pulse::standing_still_for(&self.shared.pulse, || thread.join());
    /// +            let joined: std::thread::Result<()> = {
    /// +                drop(thread);
    /// +                Ok(())
    /// +            };
    /// ```
    /// ```diff
    /// src/gpu_context/pipeline_warmup.rs
    /// -            let joined = crate::pulse::standing_still_for(&self.shared.pulse, || thread.join());
    /// +            let joined = thread.join();
    /// ```
    #[test]
    fn a_dropped_warm_up_builds_nothing_more() {
        let (mut warmup, domain) = warmup_on(ONE_THREAD);
        let held = Arc::strong_count(&domain);
        let watch = domain.pipeline_table().watch.clone();
        let first = watch.hold("Instanced Rect Opaque Early-Z Pipeline");
        warmup.order([Order::Frames(FORMAT)]);
        first.reached();

        let own = Arc::new(Pulse::default());
        own.bind_to_this_thread();
        let worker = Arc::clone(&warmup.shared.pulse);
        std::thread::scope(|threads| {
            threads.spawn(|| {
                let asked = Instant::now();
                while !own.lives_by(&worker) {
                    assert!(
                        asked.elapsed() < Duration::from_secs(10),
                        "the wait counts for the thread that waits"
                    );
                    std::thread::yield_now();
                }
                first.release();
            });
            drop(warmup);
        });
        assert!(!own.lives_by(&worker), "the wait is over");
        assert_eq!(watch.begun().len(), 1);
        assert_eq!(
            Arc::strong_count(&domain),
            held - 1,
            "the thread and the warm-up let the device go"
        );
    }
}
