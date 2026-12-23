//! The worker that builds a context's pipelines ahead of its frames
//! (ADR-0456 §6).
//!
//! Driver compilation dominates a cold first frame: the eager set
//! `PipelineSet::new` builds takes tens of milliseconds to hundreds on a
//! software driver, and the pipelines a set leaves to first use cost a frame
//! each when a frame builds them. `wgpu::Device` is `Send + Sync` on every
//! native target, so one worker per context builds both over a clone of the
//! device's `Arc`: for each format a slot names, first the set a first frame
//! draws with, then, for a format that asks for it, every pipeline the set
//! left to first use ([`PipelineSet::deferred`]), handing a copy of the set
//! over as it grows. Each order carries the context's registered programs,
//! whose pipelines the worker builds into a set before it answers with it.
//! wasm32 has no thread to build on: there the context builds the same lists
//! between frames (`GpuContext::step_warmup`).
//!
//! Pipelines cross between the two threads by value: orders go down one
//! channel and what was built comes back on another, so the frame's thread
//! takes what is ready without waiting, and waits only for a set its own
//! frame cannot draw without. What the threads share is the device, its
//! domain's loss flag, which the worker reads before each deferred pipeline
//! and each save, the flag that tells the worker to stop, and the storage
//! the pipeline cache is saved to.
//!
//! The worker itself builds on a few threads side by side
//! ([`WarmupThreads`]): a first set with the worker among the builders, for
//! nothing else can go on before it is done, and a deferred list beside the
//! worker, which looks at the orders and hands sets over as entries end.
//!
//! An order names what the worker answers it with ([`WarmupStart`]), and the
//! worker answers every order that way whatever it already holds. What to
//! order is the context's to decide, each time from what it holds and what
//! is on its way to it ([`PipelineWarmup::owes`]): the worker keeps every
//! set it built, so a context that lost one orders it again and is
//! answered with it.

use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

use flui_foundation::panic::{FirstPanic, discard_payload};

use crate::{
    device::{domain::DeviceDomain, pipeline_device::PipelineSource},
    executor::pulse::{self, Pulse},
    pipelines::{
        WarmupScope,
        build_pool::{BuildPool, Builders, WarmupThreads},
        discard_logged,
        registered::Programs,
        store::PipelineStore,
    },
    replay::{
        pipeline_deferred::DeferredPipeline, pipeline_library::PipelineLibrary,
        pipeline_set::PipelineSet,
    },
};

/// What the worker answers an order with.
pub(crate) enum WarmupStart {
    /// A library holding the format's set, for a context with no library.
    Library,
    /// The format's set, for a context whose library holds none for it, sharing
    /// the library's mipmap generator when one exists.
    Set(Option<crate::resources::mipmap::GpuMipmapGenerator>),
    /// Nothing: the context holds this set for the format, which a frame
    /// built or an earlier order answered, and the worker builds only what
    /// it leaves to first use, sharing the library's mipmap generator when
    /// one exists.
    Held(
        Box<PipelineSet>,
        Option<crate::resources::mipmap::GpuMipmapGenerator>,
    ),
}

/// What a context sends its warm-up worker.
enum Message {
    /// Build or grow `format`'s set.
    Build(Order),
    /// Replace the registered programs every held set keeps (ADR-0456 §1), so
    /// unregistered or narrowed-away pipelines leave the worker's sets without
    /// waiting for another build order.
    Programs(Programs),
}

/// What a context asks its warm-up to build.
struct Order {
    format: wgpu::TextureFormat,
    scope: WarmupScope,
    start: WarmupStart,
    /// The programs the context registered when it ordered, whose pipelines
    /// the answer carries (ADR-0456 §1).
    programs: Programs,
    #[cfg(test)]
    panics: bool,
    /// The last sender of the orders, which the worker drops as it starts
    /// this order's set: the context going while a set is built.
    #[cfg(test)]
    closes: Option<mpsc::Sender<Message>>,
    /// What a test does while this order's key space is built: the worker runs it once the
    /// first deferred pipeline is there.
    #[cfg(test)]
    midway: Option<Box<dyn FnOnce() + Send>>,
}

/// What the worker hands back.
pub(crate) enum Warmed {
    /// The answer to a [`WarmupStart::Library`] order.
    Library(PipelineLibrary),
    /// A format's set: the answer to a [`WarmupStart::Set`] order, or a
    /// copy of the set holding more of the pipelines it left to first use.
    Set(wgpu::TextureFormat, Box<PipelineSet>),
    /// This many orders are built and the pipeline cache saved; the worker
    /// waits for the next order.
    #[cfg(test)]
    Settled(u64),
}

/// How many deferred pipelines the worker builds between two hand-overs of
/// a set, so a frame finds the likeliest ones early.
const HAND_OVER_EVERY: u32 = 16;

/// A context's pipeline worker, the orders it has been given and what it
/// has not yet answered.
///
/// Dropped (a device rebuild, the context's retirement), it tells the worker
/// to stop, closes its orders and waits for it. The worker's threads look
/// for the stop before each build: a pipeline of a format's first set, or an
/// entry of a deferred list, which is one or two pipelines, or some tens
/// for the few entries that name a whole route
/// ([`DeferredPipeline::FourSample`]). So the wait is for what each thread
/// is building then. Orders it had not started are dropped unbuilt.
/// No build or save outlives its owner on a device the owner has let go;
/// what nobody took, and a panic nobody resumed, is discarded.
///
/// A worker that panicked stays in its owner's field, ended: it takes no
/// order, so its device's pipelines are not ordered again and the frames
/// build what they lack.
pub(crate) struct PipelineWarmup {
    orders: Option<mpsc::Sender<Message>>,
    built: mpsc::Receiver<Warmed>,
    /// Beaten by the worker with each pipeline it builds.
    pulse: Arc<Pulse>,
    worker: Option<std::thread::JoinHandle<()>>,
    /// Set once the owner lets the worker go: no thread of it starts a
    /// pipeline of a first set, or an entry of a deferred list, after that.
    stop: Arc<AtomicBool>,
    /// The formats whose set an order asked for (a [`WarmupStart::Set`], or
    /// the format a [`WarmupStart::Library`] is made over) and no hand-over
    /// has brought yet.
    owed: Vec<wgpu::TextureFormat>,
    /// Whether a [`WarmupStart::Library`] order is not yet answered.
    owes_library: bool,
    /// The widest scope each format was ordered with: what the worker holds
    /// or is building, whatever the context has kept of it.
    ordered: Vec<(wgpu::TextureFormat, WarmupScope)>,
    /// The programs the context registered, which each order carries.
    programs: Programs,
    /// How many orders the worker was given, and how many it has reported
    /// built.
    #[cfg(test)]
    sent: u64,
    #[cfg(test)]
    settled: u64,
    /// What a test's wait received ahead of the context taking it.
    #[cfg(test)]
    waited: VecDeque<Warmed>,
    #[cfg(test)]
    panic_in_next_order: bool,
}

impl PipelineWarmup {
    /// A worker over `domain`'s device, creating through `store`'s pipeline
    /// cache and saving it. `None` when the OS refuses the thread: the
    /// frames then build what they draw with.
    pub(crate) fn start(
        domain: Arc<DeviceDomain>,
        store: Option<PipelineStore>,
        can_mipmap_wide: bool,
    ) -> Option<Self> {
        let threads = WarmupThreads::of(domain.device());
        Self::start_on(threads, domain, store, can_mipmap_wide)
    }

    fn start_on(
        threads: WarmupThreads,
        domain: Arc<DeviceDomain>,
        store: Option<PipelineStore>,
        can_mipmap_wide: bool,
    ) -> Option<Self> {
        let (orders, taken) = mpsc::channel();
        let (hand_over, built) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let pulse = Arc::new(Pulse::default());
        let beaten = Arc::clone(&pulse);
        std::thread::Builder::new()
            .name("flui-pipeline-warmup".to_owned())
            .spawn(move || {
                beaten.is_of_this_thread();
                work(
                    &domain,
                    store.as_ref(),
                    can_mipmap_wide,
                    threads,
                    &stopped,
                    &taken,
                    &hand_over,
                );
            })
            .ok()
            .map(|worker| Self {
                orders: Some(orders),
                built,
                stop,
                pulse,
                worker: Some(worker),
                owed: Vec::new(),
                owes_library: false,
                ordered: Vec::new(),
                programs: Programs::default(),
                #[cfg(test)]
                sent: 0,
                #[cfg(test)]
                settled: 0,
                #[cfg(test)]
                waited: VecDeque::new(),
                #[cfg(test)]
                panic_in_next_order: false,
            })
    }

    /// The programs the orders from now on carry, and the programs the
    /// worker's held sets keep: their pipelines are in every set the worker
    /// answers with or hands over, and any pipeline a narrowing or
    /// unregistration dropped leaves the worker's sets (ADR-0456 §1).
    pub(crate) fn set_programs(&mut self, programs: &Programs) {
        if self.programs.is(programs) || (self.programs.is_empty() && programs.is_empty()) {
            return;
        }
        self.programs = programs.clone();
        if let Some(orders) = self.orders.as_ref()
            && orders
                .send(Message::Programs(self.programs.clone()))
                .is_ok()
        {
            #[cfg(test)]
            {
                self.sent += 1;
            }
        }
    }

    /// Makes the worker panic in the next order it is given.
    #[cfg(test)]
    pub(crate) fn panic_in_next_order(&mut self) {
        self.panic_in_next_order = true;
    }

    /// Orders `format` built to `scope`, answered as `start` says, and
    /// answers whether the worker was given the order. Whether there is
    /// anything to order is the context's to decide, from what it holds
    /// ([`Self::covers`], [`Self::owes`]). A worker that has ended takes no
    /// order: the next [`Self::poll`] or [`Self::wait`] finds that out.
    pub(crate) fn order(
        &mut self,
        format: wgpu::TextureFormat,
        scope: WarmupScope,
        start: WarmupStart,
    ) -> bool {
        let Some(orders) = self.orders.as_ref() else {
            return false;
        };
        let (owes_library, owes_set) = match &start {
            // A library is owed with its format's set, so a frame of
            // another format does not take an older hand-over for it.
            WarmupStart::Library => (true, true),
            WarmupStart::Set(_) => (false, true),
            WarmupStart::Held(..) => (false, false),
        };
        let order = Order {
            format,
            scope,
            start,
            programs: self.programs.clone(),
            #[cfg(test)]
            panics: std::mem::take(&mut self.panic_in_next_order),
            #[cfg(test)]
            closes: None,
            #[cfg(test)]
            midway: None,
        };
        if orders.send(Message::Build(order)).is_err() {
            return false;
        }
        #[cfg(test)]
        {
            self.sent += 1;
        }
        match self
            .ordered
            .iter_mut()
            .find(|(ordered, _)| *ordered == format)
        {
            Some((_, reached)) => *reached = (*reached).max(scope),
            None => self.ordered.push((format, scope)),
        }
        self.owes_library |= owes_library;
        if owes_set && !self.owed.contains(&format) {
            self.owed.push(format);
        }
        true
    }

    /// Whether the worker takes orders: `false` once it has ended, whether
    /// or not a [`Self::poll`] or [`Self::wait`] has found that yet. Its
    /// thread finishes only on a panic while this warm-up lives.
    pub(crate) fn serves(&self) -> bool {
        self.orders.is_some()
            && self
                .worker
                .as_ref()
                .is_some_and(|worker| !worker.is_finished())
    }

    /// Whether `format` is already ordered to `scope` or a wider one.
    pub(crate) fn covers(&self, format: wgpu::TextureFormat, scope: WarmupScope) -> bool {
        self.ordered
            .iter()
            .any(|(ordered, reached)| *ordered == format && *reached >= scope)
    }

    /// Whether a library is ordered and not yet received.
    pub(crate) fn owes_library(&self) -> bool {
        self.owes_library
    }

    /// Whether `format`'s set is ordered and not yet received.
    pub(crate) fn owes(&self, format: wgpu::TextureFormat) -> bool {
        self.owed.contains(&format)
    }

    /// Whether a library or a set is ordered and not yet received.
    pub(crate) fn owes_a_first_set(&self) -> bool {
        self.owes_library || !self.owed.is_empty()
    }

    /// What the worker has built and not yet handed over, without waiting;
    /// `None` when there is nothing yet, or the worker has ended.
    ///
    /// A panic of the worker found here is logged and discarded: the frame
    /// that asks waits for nothing, so it has what it draws with, and what
    /// the worker had not reached is built by the frames that draw it.
    pub(crate) fn poll(&mut self) -> Option<Warmed> {
        #[cfg(test)]
        if let Some(waited) = self.waited.pop_front() {
            return Some(self.note(waited));
        }
        match self.built.try_recv() {
            Ok(warmed) => Some(self.note(warmed)),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                if let Some(payload) = self.ended() {
                    discard_logged(
                        payload,
                        "the pipeline warm-up panicked; frames build the pipelines it had not reached",
                    );
                }
                None
            }
        }
    }

    /// What the worker hands over next, waiting for it; `None` when the
    /// worker has ended.
    ///
    /// # Panics
    /// A panic of the worker (wgpu's error handler, a tracing subscriber)
    /// resumes here, on the frame that waited for what the worker owed it.
    pub(crate) fn wait(&mut self) -> Option<Warmed> {
        #[cfg(test)]
        if let Some(waited) = self.waited.pop_front() {
            return Some(self.note(waited));
        }
        match pulse::standing_still_for(&self.pulse, || self.built.recv()) {
            Ok(warmed) => Some(self.note(warmed)),
            Err(mpsc::RecvError) => match self.ended() {
                Some(payload) => std::panic::resume_unwind(payload),
                None => None,
            },
        }
    }

    /// Waits until the worker has built every order so far and saved the
    /// pipeline cache, keeping what it built for the context to take; a
    /// panic of the worker is left for the frame that finds it, once the
    /// worker's thread has finished unwinding.
    #[cfg(test)]
    pub(crate) fn settle(&mut self) {
        while self.settled < self.sent {
            match self.built.recv() {
                Ok(Warmed::Settled(through)) => self.settled = through,
                Ok(warmed) => self.waited.push_back(warmed),
                Err(mpsc::RecvError) => {
                    while self
                        .worker
                        .as_ref()
                        .is_some_and(|worker| !worker.is_finished())
                    {
                        std::thread::yield_now();
                    }
                    return;
                }
            }
        }
    }

    /// Records what `warmed` settles of what was owed.
    fn note(&mut self, warmed: Warmed) -> Warmed {
        match &warmed {
            Warmed::Library(library) => {
                self.owes_library = false;
                self.owed.retain(|owed| !library.has(*owed));
            }
            Warmed::Set(format, _) => self.owed.retain(|owed| owed != format),
            #[cfg(test)]
            Warmed::Settled(through) => self.settled = *through,
        }
        warmed
    }

    /// The worker has ended without being stopped, which is a panic: nothing
    /// is owed any more, and the payload is the caller's to resume or
    /// discard. `None` once it has been taken.
    fn ended(&mut self) -> Option<Box<dyn std::any::Any + Send>> {
        self.orders = None;
        self.owes_library = false;
        self.owed.clear();
        #[cfg(test)]
        {
            self.settled = self.sent;
        }
        self.worker.take()?.join().err()
    }
}

impl Drop for PipelineWarmup {
    fn drop(&mut self) {
        // The worker finishes what its threads build now and starts no
        // further entry, and drops the orders it had not started once it
        // finds them closed.
        self.stop.store(true, Ordering::Relaxed);
        self.orders = None;
        if let Some(worker) = self.worker.take()
            && let Err(payload) = pulse::standing_still_for(&self.pulse, || worker.join())
        {
            discard_payload(payload);
        }
    }
}

/// A format whose deferred pipelines the worker is building.
struct Growing {
    format: wgpu::TextureFormat,
    left: VecDeque<DeferredPipeline>,
    /// The shaders of the entries built so far ([`DeferredPipeline::shaders`]).
    compiled: Vec<DeferredPipeline>,
    /// Pipelines built since the set was last handed over.
    unsent: u32,
}

impl Growing {
    fn new(format: wgpu::TextureFormat, left: Vec<DeferredPipeline>) -> Self {
        Self {
            format,
            left: VecDeque::from(left),
            compiled: Vec::new(),
            unsent: 0,
        }
    }

    /// Takes from the list the first entry whose shaders none of `under_way` compiles now.
    ///
    /// Direct3D 12 compiles a shader for the first pipeline that asks and hands the result to
    /// the rest (`wgpu-hal`), so two that ask at once each compile it, up to a second each.
    fn next_beside(&mut self, under_way: &[DeferredPipeline]) -> Option<DeferredPipeline> {
        let index = self.left.iter().position(|next| {
            let shaders = next.shaders();
            self.compiled.contains(&shaders)
                || under_way
                    .iter()
                    .all(|building| building.shaders() != shaders)
        })?;
        self.left.remove(index)
    }

    /// Builds what is left of the list into `set` side by side, a copy of the set for each
    /// entry, until the list is done, an order waits or the device is lost. `false` once the
    /// context has gone.
    ///
    /// `order_waits` answers whether an order does, `None` once the context has gone, and
    /// `hand_over` whether the context took what it was given.
    fn build<'scope>(
        &mut self,
        pool: &BuildPool<'scope, '_>,
        domain: &'scope DeviceDomain,
        set: &mut PipelineSet,
        mut order_waits: impl FnMut() -> Option<bool>,
        mut hand_over: impl FnMut(Warmed) -> bool,
        #[cfg(test)] midway: &mut Option<Box<dyn FnOnce() + Send>>,
    ) -> bool {
        // An entry takes from a millisecond to a second, so each is taken as it ends: taken in
        // the order of the list, the longest would leave the other threads idle.
        let mut builds = pool.as_built();
        loop {
            while builds.under_way().len() < pool.threads() {
                let Some(order_waits) = order_waits() else {
                    return false;
                };
                // A lost device refuses every create: what is left is the next device's
                // warm-up to build.
                if order_waits || domain.is_lost() {
                    break;
                }
                let Some(which) = self.next_beside(builds.under_way()) else {
                    break;
                };
                let mut copy = set.clone();
                builds.start(which, move || {
                    let built = copy.build_deferred(domain.device(), which);
                    (copy, built)
                });
            }
            if builds.under_way().is_empty() {
                break;
            }
            let Some((which, (copy, built))) = builds.next() else {
                return false;
            };
            set.absorb(copy);
            self.compiled.push(which.shaders());
            self.unsent = self.unsent.saturating_add(built);
            #[cfg(test)]
            if let Some(midway) = midway.take() {
                midway();
            }
            let done = self.left.is_empty() && builds.under_way().is_empty();
            let completes = done && !set.is_deferred_complete();
            if done {
                set.mark_deferred_complete();
            }
            let sends = self.unsent > 0
                && (done || which.hands_over_at_once() || self.unsent >= HAND_OVER_EVERY);
            if (completes || sends) && !self.hand_over(set, &mut hand_over) {
                return false;
            }
        }
        // What a lost device had built goes to the context as well.
        !domain.is_lost() || self.unsent == 0 || self.hand_over(set, &mut hand_over)
    }

    /// Hands a copy of `set` over; `false` once the context has gone.
    fn hand_over(&mut self, set: &PipelineSet, hand_over: &mut impl FnMut(Warmed) -> bool) -> bool {
        self.unsent = 0;
        hand_over(Warmed::Set(self.format, Box::new(set.clone())))
    }
}

/// Moves every message the context has sent into `waiting`. `false` once the
/// context has closed the channel: the worker ends then, whatever orders it
/// holds, since std's channel still delivers what was sent before the
/// close and each of those would be a first set built for nobody.
fn take_orders(orders: &mpsc::Receiver<Message>, waiting: &mut VecDeque<Message>) -> bool {
    loop {
        match orders.try_recv() {
            Ok(message) => waiting.push_back(message),
            Err(mpsc::TryRecvError::Empty) => return true,
            Err(mpsc::TryRecvError::Disconnected) => return false,
        }
    }
}

/// The worker's loop: the answers to orders before deferred pipelines, the
/// orders looked at before each of either, the cache saved after each
/// hand-over and when nothing is left, and [`report_idle`] once every order
/// taken is built.
///
/// The worker holds one set per format, the fullest there is on its side:
/// every answer and every hand-over is a copy of it.
fn work(
    domain: &DeviceDomain,
    store: Option<&PipelineStore>,
    can_mipmap_wide: bool,
    threads: WarmupThreads,
    stop: &AtomicBool,
    orders: &mpsc::Receiver<Message>,
    hand_over: &mpsc::Sender<Warmed>,
) {
    let device = domain.device();
    let source = PipelineSource::new(store.map(PipelineStore::cache), domain.shader_modules());
    let gpu = source.ahead(device);
    let mut sets: Vec<(wgpu::TextureFormat, PipelineSet)> = Vec::new();
    let mut mipmaps: Option<crate::resources::mipmap::GpuMipmapGenerator> = None;
    let mut warm_mipmaps = false;
    let mut waiting: VecDeque<Message> = VecDeque::new();
    let mut growing: VecDeque<Growing> = VecDeque::new();
    #[cfg(test)]
    let mut midway = None;
    // Whether anything was built or ordered since the last save.
    let mut unsaved = false;
    // How many orders the worker has taken, and how many it had built when it
    // last went idle.
    let (mut taken, mut settled) = (0_u64, 0_u64);
    loop {
        if !take_orders(orders, &mut waiting) {
            return;
        }
        let idle = waiting.is_empty() && !warm_mipmaps && growing.is_empty();
        if idle && std::mem::take(&mut unsaved) {
            PipelineStore::save_contained(domain, store);
        }
        if idle {
            if settled < taken {
                settled = taken;
                report_idle(settled);
                // Nobody takes this once the context has gone, and then the
                // orders are closed too.
                #[cfg(test)]
                let _ = hand_over.send(Warmed::Settled(settled));
            }
            match orders.recv() {
                Ok(message) => waiting.push_back(message),
                Err(mpsc::RecvError) => return,
            }
            continue;
        }
        if let Some(message) = waiting.pop_front() {
            taken += 1;
            let order = match message {
                Message::Build(order) => order,
                Message::Programs(programs) => {
                    for (_, set) in &mut sets {
                        set.adopt_programs(&programs);
                    }
                    continue;
                }
            };
            #[cfg(test)]
            assert!(!order.panics, "injected panic in a pipeline warm-up");
            #[cfg(test)]
            let closes = order.closes;
            #[cfg(test)]
            if order.midway.is_some() {
                midway = order.midway;
            }
            // A pipeline a frame built since the last save reaches the
            // stored cache with this order.
            unsaved = true;
            let known = sets.iter().position(|(built, _)| *built == order.format);
            let (held, answers_with_library) = match order.start {
                WarmupStart::Library => (None, Some(true)),
                WarmupStart::Set(held_mipmaps) => {
                    if let Some(held_mipmaps) = held_mipmaps {
                        mipmaps = Some(held_mipmaps);
                    }
                    (None, Some(false))
                }
                WarmupStart::Held(held, held_mipmaps) => {
                    if let Some(held_mipmaps) = held_mipmaps {
                        mipmaps = Some(held_mipmaps);
                    }
                    (Some(held), None)
                }
            };
            let builds_set = known.is_none() && held.is_none();
            let index = match (known, held) {
                (Some(index), Some(held)) => {
                    // What the frames built since is kept, not built again:
                    // the order's list first, so the programs the context
                    // built for it are among what this set takes.
                    sets[index].1.adopt_programs(&order.programs);
                    sets[index].1.absorb(*held);
                    index
                }
                (Some(index), None) => index,
                (None, Some(held)) => {
                    sets.push((order.format, *held));
                    sets.len() - 1
                }
                (None, None) => {
                    #[cfg(test)]
                    drop(closes);
                    let builders = Builders::with_the_caller(threads.first_set, stop);
                    let Some(set) = PipelineSet::on_threads(gpu, order.format, builders) else {
                        return;
                    };
                    sets.push((order.format, set));
                    // The context may have gone while the last of the set was built.
                    if !take_orders(orders, &mut waiting) {
                        return;
                    }
                    sets.len() - 1
                }
            };
            // The registered programs are part of what the answer carries:
            // a frame after a device rebuild draws them with what the
            // worker built.
            let set = &mut sets[index].1;
            set.adopt_programs(&order.programs);
            set.build_deferred(device, DeferredPipeline::Programs);
            let set = &sets[index].1;
            let answer = answers_with_library.map(|with_library| {
                if with_library {
                    let generator = mipmaps
                        .get_or_insert_with(|| {
                            crate::resources::mipmap::GpuMipmapGenerator::new(gpu)
                        })
                        .clone();
                    Warmed::Library(PipelineLibrary::with_mipmaps(
                        order.format,
                        set.clone(),
                        generator,
                    ))
                } else {
                    Warmed::Set(order.format, Box::new(set.clone()))
                }
            });
            if let Some(answer) = answer
                && hand_over.send(answer).is_err()
            {
                return;
            }
            if builds_set {
                // A set that was just built is saved as soon as it is
                // handed over: a run that ends after its first frame still
                // spares the next run that compilation.
                PipelineStore::save_contained(domain, store);
                unsaved = false;
            }
            if order.scope == WarmupScope::EveryKey {
                if !mipmaps
                    .as_ref()
                    .is_some_and(|generator| generator.is_warm(can_mipmap_wide))
                {
                    warm_mipmaps = true;
                }
                if growing.iter().all(|held| held.format != order.format) {
                    growing.push_back(Growing::new(order.format, set.deferred(device)));
                }
            }
            continue;
        }
        if warm_mipmaps {
            // One pipeline a turn, so an order that waits is taken between two.
            warm_mipmaps = !domain.is_lost()
                && mipmaps
                    .get_or_insert_with(|| crate::resources::mipmap::GpuMipmapGenerator::new(gpu))
                    .warm_next(device, can_mipmap_wide);
            if warm_mipmaps {
                unsaved = true;
                continue;
            }
        }
        let Some(held) = growing.front_mut() else {
            continue;
        };
        let Some((_, set)) = sets.iter_mut().find(|(built, _)| *built == held.format) else {
            growing.pop_front();
            continue;
        };
        let mut hands_over = |warmed| {
            // The context goes: nobody takes the set, and a save would hold its drop.
            if stop.load(Ordering::Relaxed) {
                return false;
            }
            let taken = hand_over.send(warmed).is_ok();
            if taken {
                // A run that ends part way through the list keeps what it
                // compiled: the next run's list finds it in the stored cache.
                PipelineStore::save_contained(domain, store);
                unsaved = false;
            }
            taken
        };
        let goes_on = BuildPool::scope(Builders::for_a_dispatcher(threads.list, stop), |pool| {
            held.build(
                pool,
                domain,
                set,
                || take_orders(orders, &mut waiting).then_some(!waiting.is_empty()),
                &mut hands_over,
                #[cfg(test)]
                &mut midway,
            )
        });
        if !goes_on {
            return;
        }
        if held.left.is_empty() || domain.is_lost() {
            growing.pop_front();
        }
    }
}

/// Reports, at debug level, that the worker has built the `orders` it has
/// taken so far and saved the pipeline cache, where it has one, and now waits
/// for the next order with nothing left to build. A subscriber is user code:
/// its panic costs the report, not the worker.
fn report_idle(orders: u64) {
    let mut caught = FirstPanic::new();
    caught.contain(|| {
        tracing::debug!(
            orders,
            "the pipeline warm-up has built every order and waits for the next"
        );
    });
    if let Some(payload) = caught.into_payload() {
        discard_payload(payload);
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };

    use web_time::{Duration, Instant};

    use flui_painting::paint::BlendMode;

    use super::{Message, Order, PipelineWarmup, Warmed, WarmupStart, WarmupThreads};
    use crate::{
        device::{
            domain::DeviceDomain,
            samples::{PassDepth, Samples},
        },
        executor::pulse::Pulse,
        pipelines::{WarmupScope, registered::Programs},
        replay::{pipeline_deferred::DeferredPipeline, pipeline_set::PipelineSet},
    };

    const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
    const SECOND: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;

    /// A domain on wgpu's no-op backend: these tests read what the worker built and in which
    /// order, never a pixel. Its device blends from one source.
    fn noop_domain() -> Arc<DeviceDomain> {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        DeviceDomain::new(device, queue)
    }

    /// A worker that builds a first set and the list on `threads` threads, whatever machine the
    /// test runs on.
    fn on(threads: usize) -> WarmupThreads {
        WarmupThreads {
            first_set: threads,
            list: threads,
        }
    }

    fn warmup_on(threads: usize) -> (PipelineWarmup, Arc<DeviceDomain>) {
        let domain = noop_domain();
        let warmup = PipelineWarmup::start_on(on(threads), Arc::clone(&domain), None, true)
            .expect("the worker's thread starts");
        (warmup, domain)
    }

    fn started_warmup() -> (PipelineWarmup, Arc<DeviceDomain>) {
        warmup_on(1)
    }

    /// The numbers of threads a list is built on in these tests: one, whose hand-overs come in
    /// the order of the list, and several, whose hand-overs come as the entries end.
    const LISTS: [usize; 2] = [1, 4];

    /// How many pipelines a frame would still build after a copy of `set`
    /// drew through every cache it fills on first use.
    fn left_to_build(set: &PipelineSet, domain: &DeviceDomain) -> u32 {
        let mut set = set.clone();
        set.deferred(domain.device())
            .into_iter()
            .map(|which| set.build_deferred(domain.device(), which))
            .sum()
    }

    /// How many times the worker hands a set over while it builds every
    /// deferred pipeline of `set`: after each entry of the head of the list,
    /// after each [`super::HAND_OVER_EVERY`] pipelines of the rest, and once
    /// more for what is left when the list is done.
    fn hand_overs_of_a_key_space(set: &PipelineSet, domain: &DeviceDomain) -> usize {
        let mut set = set.clone();
        let deferred = set.deferred(domain.device());
        let last = deferred.len() - 1;
        let (mut unsent, mut hand_overs) = (0, 0);
        for (index, which) in deferred.into_iter().enumerate() {
            unsent += set.build_deferred(domain.device(), which);
            if unsent > 0
                && (index == last || which.hands_over_at_once() || unsent >= super::HAND_OVER_EVERY)
            {
                unsent = 0;
                hand_overs += 1;
            }
        }
        hand_overs
    }

    /// An order for a format's whole key space hands the first set over
    /// before anything else, so the first frame waits only for it, and then
    /// the set grown until nothing is left for a frame to build.
    ///
    /// Red-check: build the deferred pipelines in `work` before the first
    /// hand-over and the library handed over first leaves none to first use;
    /// hand a grown set over only when its list is done and it crosses once.
    #[test]
    fn the_first_set_is_handed_over_before_the_rest_of_the_key_space() {
        for threads in LISTS {
            let (mut warmup, domain) = warmup_on(threads);
            assert!(warmup.order(FORMAT, WarmupScope::EveryKey, WarmupStart::Library));
            assert!(warmup.owes_library());
            let Some(Warmed::Library(mut library)) = warmup.wait() else {
                panic!("the worker hands the library over first");
            };
            assert!(!warmup.owes_library(), "the library is taken");
            let first = library.set(FORMAT).expect("the library holds the set");
            let expected = hand_overs_of_a_key_space(first, &domain);
            assert!(
                left_to_build(first, &domain) > 0,
                "the first hand-over waits for no deferred pipeline"
            );
            let mut grown = 0;
            loop {
                match warmup.wait() {
                    Some(Warmed::Set(format, set)) => {
                        assert_eq!(format, FORMAT);
                        library.adopt(format, *set);
                        grown += 1;
                    }
                    Some(Warmed::Settled(orders)) => {
                        assert_eq!(orders, 1, "one order is built");
                        break;
                    }
                    Some(Warmed::Library(_)) => panic!("one library is ordered"),
                    None => panic!("the worker runs until it is dropped"),
                }
            }
            assert!(expected >= 2, "a key space is several hand-overs long");
            if threads == 1 {
                assert_eq!(grown, expected, "the set crosses back as it grows");
            } else {
                // Which entries end together decides how many pipelines wait for the next one.
                assert!(grown >= 2, "the set crosses back as it grows");
            }
            let set = library.set(FORMAT).expect("the library holds the set");
            assert_eq!(left_to_build(set, &domain), 0, "on {threads} threads");
        }
    }

    /// A format ordered again to a wider scope, by a context that holds its
    /// set, grows that set: the worker answers with no second first set.
    ///
    /// Red-check: answer a `WarmupStart::Held` order with the set in `work`
    /// and a first set crosses ahead of the grown ones.
    #[test]
    fn widening_a_formats_scope_grows_the_set_the_context_holds() {
        let (mut warmup, domain) = started_warmup();
        assert!(warmup.order(FORMAT, WarmupScope::FirstFrame, WarmupStart::Library));
        assert!(warmup.covers(FORMAT, WarmupScope::FirstFrame));
        assert!(
            !warmup.covers(FORMAT, WarmupScope::EveryKey),
            "the first set alone is ordered"
        );
        let Some(Warmed::Library(mut library)) = warmup.wait() else {
            panic!("the worker hands the library over first");
        };
        assert!(matches!(warmup.wait(), Some(Warmed::Settled(1))));
        let first = library.set(FORMAT).expect("the set").clone();
        let expected = hand_overs_of_a_key_space(&first, &domain);
        assert!(
            left_to_build(&first, &domain) > 0,
            "a first set leaves pipelines to first use"
        );

        assert!(warmup.order(
            FORMAT,
            WarmupScope::EveryKey,
            WarmupStart::Held(Box::new(first), None)
        ));
        assert!(!warmup.owes(FORMAT), "the context holds the format's set");
        let mut grown = 0;
        loop {
            match warmup.wait() {
                Some(Warmed::Set(format, set)) => {
                    library.adopt(format, *set);
                    grown += 1;
                }
                Some(Warmed::Settled(orders)) => {
                    assert_eq!(orders, 2);
                    break;
                }
                Some(Warmed::Library(_)) | None => panic!("the worker grows the held set"),
            }
        }
        assert_eq!(
            grown, expected,
            "only grown sets cross, no second first set"
        );
        let set = library.set(FORMAT).expect("the set");
        assert_eq!(left_to_build(set, &domain), 0);
    }

    /// The worker answers an order with what the order asks for, whatever it
    /// holds: a context that lost its library and asks for one again, for a
    /// format the worker has built, gets a library, so the frame that waits
    /// for it is served.
    ///
    /// Red-check: answer in `work` only an order for a format the worker
    /// does not hold yet and the second order brings no library.
    #[test]
    fn an_order_is_answered_as_it_asks_whatever_the_worker_holds() {
        let (mut warmup, _domain) = started_warmup();
        assert!(warmup.order(FORMAT, WarmupScope::FirstFrame, WarmupStart::Library));
        assert!(matches!(warmup.wait(), Some(Warmed::Library(_))));
        assert!(matches!(warmup.wait(), Some(Warmed::Settled(1))));

        assert!(warmup.order(FORMAT, WarmupScope::EveryKey, WarmupStart::Library));
        assert!(warmup.owes_library(), "the second library is owed");
        // Everything the order brings is in hand before it is looked at, so
        // a worker that answers with nothing fails the test and hangs none.
        warmup.settle();
        assert!(
            matches!(warmup.poll(), Some(Warmed::Library(library)) if library.has(FORMAT)),
            "the answer to the order comes ahead of the grown sets"
        );
        assert!(!warmup.owes_library());
    }

    /// The worker reports on its own thread, once per idle, that it has built
    /// every order and waits for the next: after a whole key space, not after
    /// each of its pipelines, and again after a later order. An application's
    /// test of an idle window waits for the report.
    ///
    /// Red-check: leave `report_idle` out of `work` and nothing is reported;
    /// report after each deferred pipeline and the first order reports many
    /// times.
    #[test]
    fn the_worker_reports_each_time_it_has_built_every_order() {
        let domain = noop_domain();
        let (orders, taken) = mpsc::channel();
        let (hand_over, built) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            flui_testing::log_capture::capture(|| {
                super::work(
                    &domain,
                    None,
                    false,
                    on(1),
                    &AtomicBool::new(false),
                    &taken,
                    &hand_over,
                );
            })
            .1
        });
        let settle = |through: u64| loop {
            match built.recv() {
                Ok(Warmed::Settled(settled)) => {
                    assert_eq!(settled, through, "one order is built at a time");
                    break;
                }
                Ok(Warmed::Library(_) | Warmed::Set(..)) => {}
                Err(mpsc::RecvError) => panic!("the worker ended before it settled"),
            }
        };
        for (through, (format, scope, start)) in (1_u64..).zip([
            (FORMAT, WarmupScope::EveryKey, WarmupStart::Library),
            (SECOND, WarmupScope::FirstFrame, WarmupStart::Set(None)),
        ]) {
            orders
                .send(Message::Build(Order {
                    format,
                    scope,
                    start,
                    programs: Programs::default(),
                    panics: false,
                    closes: None,
                    midway: None,
                }))
                .expect("the worker takes orders");
            settle(through);
        }
        drop(orders);
        let log = worker.join().expect("the worker ends without a panic");
        let reports: Vec<Option<&str>> = log
            .records()
            .iter()
            .filter(|record| record.contains("waits for the next"))
            .map(|record| record.field("orders"))
            .collect();
        assert_eq!(
            reports,
            [Some("1"), Some("2")],
            "one report per idle, each counting the orders built: {log}"
        );
    }

    /// The worker builds the first set and hands the list out: with threads for the list, every
    /// pipeline of it is created on one of them, so the worker is never inside an entry of a
    /// second while another ends or an order comes.
    ///
    /// Red-check: build the list with `Builders::with_the_caller` and the worker's thread
    /// creates entries of it.
    #[test]
    fn a_worker_with_threads_for_the_list_builds_none_of_it() {
        let created = |log: &flui_testing::log_capture::CapturedLog| {
            log.records()
                .iter()
                .filter(|record| record.contains("created a render pipeline"))
                .filter(|record| !record.contains("Mipmap"))
                .count()
        };
        let domain = noop_domain();
        let (_, first_set) = flui_testing::log_capture::capture(|| {
            PipelineSet::new(
                crate::device::pipeline_device::PipelineSource::default().ahead(domain.device()),
                FORMAT,
            )
        });
        let threads = WarmupThreads {
            first_set: 1,
            list: 4,
        };
        let (orders, taken) = mpsc::channel();
        let (hand_over, built) = mpsc::channel();
        orders
            .send(Message::Build(Order {
                format: FORMAT,
                scope: WarmupScope::EveryKey,
                start: WarmupStart::Library,
                programs: Programs::default(),
                panics: false,
                closes: None,
                midway: None,
            }))
            .expect("the channel is open");
        let worker = std::thread::spawn(move || {
            flui_testing::log_capture::capture(|| {
                let stop = AtomicBool::new(false);
                super::work(&domain, None, false, threads, &stop, &taken, &hand_over);
            })
            .1
        });
        let settled = built
            .iter()
            .any(|warmed| matches!(warmed, Warmed::Settled(1)));
        assert!(settled, "the worker builds the whole list");
        drop(orders);
        let log = worker.join().expect("the worker ends without a panic");
        assert!(created(&first_set) > 0, "each create is an event");
        assert_eq!(created(&log), created(&first_set), "{log}");
    }

    /// An order that arrives while a key space is being built is answered
    /// before the next entry of the list starts: a second format's first frame
    /// waits for its own set, not for the first format's list.
    ///
    /// Red-check: look at the orders in `work`, or answer them, only when
    /// nothing is growing and the second format's set crosses after the
    /// first format's grown sets.
    #[test]
    fn a_second_formats_set_is_built_ahead_of_the_first_formats_key_space() {
        let build = |format, scope, start, midway| {
            Message::Build(Order {
                format,
                scope,
                start,
                programs: Programs::default(),
                panics: false,
                closes: None,
                midway,
            })
        };
        for threads in LISTS {
            let domain = noop_domain();
            let (orders, taken) = mpsc::channel();
            let (hand_over, built) = mpsc::channel();
            let later = orders.clone();
            let second = build(
                SECOND,
                WarmupScope::FirstFrame,
                WarmupStart::Set(None),
                None,
            );
            orders
                .send(build(
                    FORMAT,
                    WarmupScope::EveryKey,
                    WarmupStart::Library,
                    Some(Box::new(move || {
                        later.send(second).expect("the worker takes orders");
                    })),
                ))
                .expect("the channel is open");
            let worker = std::thread::spawn(move || {
                super::work(
                    &domain,
                    None,
                    false,
                    on(threads),
                    &AtomicBool::new(false),
                    &taken,
                    &hand_over,
                );
            });
            let mut crossed = Vec::new();
            loop {
                match built
                    .recv()
                    .expect("the worker runs until its orders close")
                {
                    Warmed::Library(_) => crossed.push("library"),
                    Warmed::Set(FORMAT, _) => crossed.push("grown"),
                    Warmed::Set(..) => crossed.push("second"),
                    Warmed::Settled(2) => break,
                    Warmed::Settled(_) => {}
                }
            }
            drop(orders);
            worker.join().expect("the worker ends without a panic");
            assert_eq!(crossed[0], "library");
            let second = crossed.iter().position(|what| *what == "second");
            assert!(
                second.is_some_and(|at| at <= 1 + threads),
                "no more than the entries under way cross first: {crossed:?}"
            );
            assert!(crossed.len() > 4, "and the key space follows: {crossed:?}");
        }
    }

    /// A worker whose orders are closed ends before it builds the orders it
    /// had not started, so a context's retirement waits for no set nobody
    /// will draw with.
    ///
    /// Red-check: take one order at a time from the channel in `work`, as
    /// std's channel hands them over after the close, and both sets are
    /// built and handed over.
    #[test]
    fn orders_still_waiting_when_the_context_goes_are_not_built() {
        let domain = noop_domain();
        let (orders, taken) = mpsc::channel();
        let (hand_over, built) = mpsc::channel();
        for (format, start) in [
            (FORMAT, WarmupStart::Library),
            (SECOND, WarmupStart::Set(None)),
        ] {
            orders
                .send(Message::Build(Order {
                    format,
                    scope: WarmupScope::EveryKey,
                    start,
                    programs: Programs::default(),
                    panics: false,
                    closes: None,
                    midway: None,
                }))
                .expect("the channel is open");
        }
        drop(orders);
        super::work(
            &domain,
            None,
            false,
            on(1),
            &AtomicBool::new(false),
            &taken,
            &hand_over,
        );
        assert!(
            built.try_recv().is_err(),
            "the worker built nothing for a context that had gone"
        );
    }

    /// A context that goes while the worker builds a set gets no answer and
    /// no save for it: the worker looks at its orders again once the set is
    /// built, before it hands anything over.
    ///
    /// Red-check: drop the look at the orders that follows `PipelineSet::on_threads`
    /// in `work` and the library is handed over to nobody.
    #[test]
    fn a_context_that_goes_while_a_set_is_built_is_handed_nothing() {
        let domain = noop_domain();
        let (orders, taken) = mpsc::channel();
        let (hand_over, built) = mpsc::channel();
        let last = orders.clone();
        orders
            .send(Message::Build(Order {
                format: FORMAT,
                scope: WarmupScope::EveryKey,
                start: WarmupStart::Library,
                programs: Programs::default(),
                panics: false,
                // The worker drops the last sender as it starts the set.
                closes: Some(last),
                midway: None,
            }))
            .expect("the channel is open");
        drop(orders);
        super::work(
            &domain,
            None,
            false,
            on(1),
            &AtomicBool::new(false),
            &taken,
            &hand_over,
        );
        assert!(
            built.try_recv().is_err(),
            "the set built for a context that had gone is handed to nobody"
        );
    }

    /// A worker that is told to stop ends though its orders are open: before the first set it
    /// was ordered, or among the entries a set leaves to first use, with those under way.
    ///
    /// Red-check: build the first set or the list on a pool that has no flag to look at, and the
    /// worker goes on until its orders close.
    #[test]
    fn a_worker_told_to_stop_starts_no_further_build() {
        for (stopped_at_first, list) in [(true, 1), (false, 1), (false, 4)] {
            let domain = noop_domain();
            let (orders, taken) = mpsc::channel();
            let (hand_over, built) = mpsc::channel();
            let stop = Arc::new(AtomicBool::new(stopped_at_first));
            let stops = Arc::clone(&stop);
            orders
                .send(Message::Build(Order {
                    format: FORMAT,
                    scope: WarmupScope::EveryKey,
                    start: WarmupStart::Library,
                    programs: Programs::default(),
                    panics: false,
                    closes: None,
                    midway: Some(Box::new(move || stops.store(true, Ordering::Relaxed))),
                }))
                .expect("the channel is open");
            let worker = std::thread::spawn(move || {
                super::work(&domain, None, false, on(list), &stop, &taken, &hand_over);
            });
            let crossed = std::iter::from_fn(|| {
                match built.recv_timeout(std::time::Duration::from_secs(20)) {
                    Ok(warmed) => Some(warmed),
                    Err(mpsc::RecvTimeoutError::Disconnected) => None,
                    Err(mpsc::RecvTimeoutError::Timeout) => panic!("the worker waits for orders"),
                }
            })
            .count();
            worker.join().expect("the worker ends without a panic");
            drop(orders);
            // The library, the entry it was stopped after and those beside it.
            let most = if stopped_at_first { 0 } else { 1 + list };
            assert!(crossed <= most, "{crossed} hand-overs on {list} threads");
        }
    }

    /// An entry whose shaders another build compiles now waits for it, and the next one goes
    /// ahead; once they are compiled it is taken in its turn.
    ///
    /// Red-check: take the front of the list and the second shape is built beside the first.
    #[test]
    fn an_entry_waits_for_the_build_that_compiles_its_shaders() {
        let shape = |mode| DeferredPipeline::Shape(mode, Samples::One, PassDepth::None);
        let [plus, multiply, clear] =
            [BlendMode::Plus, BlendMode::Modulate, BlendMode::Clear].map(shape);
        let mut growing = super::Growing::new(
            FORMAT,
            vec![plus, multiply, DeferredPipeline::PathShadow, clear],
        );
        assert_eq!(growing.next_beside(&[]), Some(plus));
        assert_eq!(
            growing.next_beside(&[plus]),
            Some(DeferredPipeline::PathShadow)
        );
        assert_eq!(
            growing.next_beside(&[plus, DeferredPipeline::PathShadow]),
            None
        );
        growing.compiled.push(plus.shaders());
        assert_eq!(growing.next_beside(&[multiply]), Some(multiply));
        assert_eq!(growing.next_beside(&[multiply]), Some(clear));
    }

    /// A library is owed together with the set of the format it was ordered
    /// for, so a frame of that format keeps waiting while older hand-overs
    /// of another format arrive, and stops once its own library is taken.
    ///
    /// Red-check: record no format for a `WarmupStart::Library` order in
    /// `PipelineWarmup::order` and the second format is owed nothing.
    #[test]
    fn a_library_is_owed_with_the_set_of_its_format() {
        let (mut warmup, _domain) = started_warmup();
        assert!(warmup.order(FORMAT, WarmupScope::EveryKey, WarmupStart::Library));
        assert!(warmup.owes(FORMAT), "the library is made over this format");
        assert!(matches!(warmup.wait(), Some(Warmed::Library(_))));
        // The first format's grown sets wait to be taken, and the context
        // loses its library.
        warmup.settle();
        assert!(warmup.order(SECOND, WarmupScope::FirstFrame, WarmupStart::Library));
        let mut older = 0;
        loop {
            assert!(warmup.owes(SECOND), "nothing of the second format came yet");
            match warmup.wait() {
                Some(Warmed::Library(library)) => {
                    assert!(library.has(SECOND));
                    break;
                }
                Some(Warmed::Set(FORMAT, _)) => older += 1,
                Some(Warmed::Settled(_)) => {}
                Some(Warmed::Set(..)) | None => panic!("the second order asks for a library"),
            }
        }
        assert!(older > 0, "the first format's hand-overs came ahead of it");
        assert!(!warmup.owes(SECOND));
        assert!(!warmup.owes_library());

        // A set ordered without a library is owed the same way.
        let third = wgpu::TextureFormat::Rgba16Float;
        assert!(warmup.order(third, WarmupScope::FirstFrame, WarmupStart::Set(None)));
        assert!(warmup.owes(third));
        let brought = loop {
            match warmup.wait() {
                Some(Warmed::Set(format, _)) => break format,
                Some(Warmed::Settled(_)) => {}
                Some(Warmed::Library(_)) | None => panic!("the third order asks for a set"),
            }
        };
        assert_eq!(brought, third);
        assert!(!warmup.owes(third));
    }

    /// A device lost before a key space is built ends the list: the worker
    /// answers the order, builds no deferred pipeline on the lost device and
    /// goes back to waiting.
    ///
    /// Red-check: build the next deferred pipeline in `work` whatever
    /// `DeviceDomain::is_lost` answers and grown sets cross.
    #[test]
    fn a_lost_device_ends_the_key_space_under_way() {
        let (mut warmup, domain) = started_warmup();
        domain.mark_lost();
        assert!(warmup.order(FORMAT, WarmupScope::EveryKey, WarmupStart::Library));
        assert!(
            matches!(warmup.wait(), Some(Warmed::Library(_))),
            "the order is answered, so no frame waits for it"
        );
        assert!(
            matches!(warmup.wait(), Some(Warmed::Settled(1))),
            "no grown set crosses"
        );
    }

    /// The raster thread whose frame waits for the worker's pipelines is as alive as
    /// the worker, which shows it with each pipeline (ADR-0305 §9).
    ///
    /// Red-check: receive in `PipelineWarmup::wait` without standing still for the
    /// worker, or leave the worker's thread without its pulse, and an owner that
    /// waits for the raster thread sees neither.
    #[test]
    fn a_wait_for_the_worker_shows_its_pipelines_as_signs_of_life() {
        let (mut warmup, _domain) = started_warmup();
        let own = Arc::new(Pulse::default());
        own.is_of_this_thread();
        let (seen, worker) = (Arc::clone(&own), Arc::clone(&warmup.pulse));
        let (told, lived) = mpsc::channel();
        let asked = Instant::now();
        warmup
            .orders
            .as_ref()
            .expect("the worker takes orders")
            .send(Message::Build(Order {
                format: FORMAT,
                scope: WarmupScope::EveryKey,
                start: WarmupStart::Library,
                programs: Programs::default(),
                panics: false,
                closes: None,
                midway: Some(Box::new(move || {
                    let mut waits = false;
                    while !waits && asked.elapsed() < Duration::from_secs(10) {
                        std::thread::yield_now();
                        waits = seen.lives_by(&worker);
                    }
                    told.send(waits).expect("the test listens");
                })),
            }))
            .expect("the worker takes orders");
        loop {
            assert!(warmup.wait().is_some(), "the worker runs");
            if let Ok(lives) = lived.try_recv() {
                assert!(lives, "the wait counts for this thread");
                break;
            }
        }
        assert!(!own.lives_by(&warmup.pulse), "and the wait is over");
        assert!(
            warmup.pulse.beat_since(asked),
            "a pipeline is a beat of the worker"
        );
    }

    /// A warm-up dropped with a key space under way tells the worker to start no further
    /// pipeline and waits for it: the drop returns with the thread ended.
    ///
    /// Red-check: leave the store out of `Drop` and the flag stays down; leave the join out and
    /// the worker still holds the device when the drop returns.
    #[test]
    fn a_dropped_warm_up_ends_its_worker() {
        let (mut warmup, domain) = started_warmup();
        assert!(warmup.order(FORMAT, WarmupScope::EveryKey, WarmupStart::Library));
        assert!(matches!(warmup.wait(), Some(Warmed::Library(_))));
        assert_eq!(
            Arc::strong_count(&domain),
            2,
            "the worker holds the device while it runs"
        );
        let stop = Arc::clone(&warmup.stop);
        drop(warmup);
        assert!(stop.load(Ordering::Relaxed), "no further build starts");
        assert_eq!(
            Arc::strong_count(&domain),
            1,
            "the worker ended, and let the device go, before the drop returned"
        );
    }

    /// The next set the worker hands over, past its reports of being idle.
    fn next_set(warmup: &mut PipelineWarmup) -> Box<PipelineSet> {
        loop {
            match warmup.wait() {
                Some(Warmed::Set(format, set)) => {
                    assert_eq!(format, FORMAT);
                    return set;
                }
                Some(Warmed::Settled(_)) => {}
                Some(Warmed::Library(_)) => panic!("a set was ordered"),
                None => panic!("the worker ended"),
            }
        }
    }

    /// A held set whose registered program the frame thread built, ordered
    /// under the list that registers it, keeps that pipeline in the
    /// worker's set: the worker takes the order's list before the set, so
    /// it builds the program no second time.
    ///
    /// Red-check: absorb the held set before `adopt_programs` in `work` and
    /// the set the worker hands over holds a pipeline it built again.
    #[test]
    fn a_held_sets_registered_program_is_not_built_again_by_the_worker() {
        let (mut warmup, domain) = started_warmup();
        let device = domain.device();
        assert!(warmup.order(FORMAT, WarmupScope::FirstFrame, WarmupStart::Set(None)));
        let mut held = next_set(&mut warmup);
        let program = flui_painting::paint::FragmentProgram::try_new(
            "held",
            "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {
                return vec4<f32>(0.0, 0.5, 0.0, 1.0);
            }",
            0,
        )
        .expect("a constant colour is a valid fragment program");
        let listed = Programs::default()
            .with(crate::ProgramDraws::new(program.clone()))
            .expect("an empty list takes a program");
        held.adopt_programs(&listed);
        held.build_programs(device).expect("the program compiles");
        let key = (
            program.id().get(),
            flui_painting::paint::BlendMode::SrcOver,
            crate::pipelines::fragment_program::ProgramGeometry::Quad,
            crate::pipelines::fragment_program::ProgramUse::Paint,
        );
        let registered = |set: &PipelineSet| {
            set.fragment_programs
                .as_ref()
                .and_then(|cache| cache.registered_pipelines().get(&key).cloned())
        };
        let built = registered(&held).expect("the frame thread built the program");

        warmup.set_programs(&listed);
        assert!(warmup.order(
            FORMAT,
            WarmupScope::EveryKey,
            WarmupStart::Held(Box::new(held.to_grow()), None),
        ));
        let grown = next_set(&mut warmup);
        assert!(
            registered(&grown) == Some(built),
            "the worker kept the pipeline the frame thread built"
        );

        // Dropping the registration tells the worker without another build
        // order, so its held set lets go of the program list and its pipelines
        // once earlier hand-overs in the channel are drained.
        drop(held);
        drop(grown);
        warmup.set_programs(&Programs::default());
        warmup.settle();
        while warmup.poll().is_some() {}
        assert_eq!(
            listed.strong_count(),
            1,
            "the worker's held set dropped the unregistered program list"
        );
    }

    /// When a frame-held set already built the tail of its deferred list so the
    /// worker's final deferred entries create zero new pipelines (`unsent == 0`),
    /// the worker still hands over the completed set once so the context's set
    /// receives `deferred_complete == true`.
    ///
    /// Red-check: require `self.unsent > 0` for the last hand-over of `Growing::build`
    /// and no `Warmed::Set` crosses for `held`, leaving `!held.is_deferred_complete()`.
    #[test]
    fn a_held_set_whose_deferred_entries_were_built_on_frame_still_hands_over_completion() {
        let (mut warmup, domain) = started_warmup();
        let device = domain.device();
        let mut held = PipelineSet::new(
            crate::device::pipeline_device::PipelineSource::default().ahead(device),
            FORMAT,
        );
        for which in held.deferred(device) {
            held.build_deferred(device, which);
        }
        assert!(
            !held.is_deferred_complete(),
            "on-frame builds do not mark deferred_complete by themselves"
        );
        assert!(warmup.order(
            FORMAT,
            WarmupScope::EveryKey,
            WarmupStart::Held(Box::new(held.to_grow()), None),
        ));
        let completed = next_set(&mut warmup);
        assert!(
            completed.is_deferred_complete(),
            "worker hands over the completed set even when unsent == 0"
        );
        held.absorb(*completed);
        assert!(held.is_deferred_complete());
    }
}
