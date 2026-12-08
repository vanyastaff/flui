//! The worker that builds a context's pipelines ahead of its frames
//! (ADR-0419 §2).
//!
//! Driver compilation dominates a cold first frame: the eager set
//! `PipelineSet::new` builds takes tens of milliseconds to hundreds on a
//! software driver, and the pipelines a set leaves to first use cost a frame
//! each when a frame builds them. `wgpu::Device` is `Send + Sync` on every
//! native target, so one worker per context builds both over a clone of the
//! device's `Arc`: for each format a slot names, first the set a first frame
//! draws with, then, for a format that asks for it, every pipeline the set
//! left to first use ([`PipelineSet::deferred`]), on a clone of the set that
//! crosses back as it grows. wasm32 has no thread to build on, and there the
//! frame builds what it draws with.
//!
//! Nothing is shared between the two threads but the device: orders go down
//! one channel and what was built comes back on another, so the frame's
//! thread takes what is ready without waiting, and waits only for a set its
//! own frame cannot draw without.

use std::{collections::VecDeque, sync::Arc, sync::mpsc};

use flui_foundation::panic::{FirstPanic, discard_payload};

use crate::{
    device::domain::DeviceDomain,
    pipelines::{
        PipelineDevice, WarmupScope,
        set::{DeferredPipeline, PipelineLibrary, PipelineSet},
        store::PipelineStore,
    },
};

/// Where the worker starts a format's set from.
pub(crate) enum WarmupStart {
    /// From nothing, for a context with no library: the worker answers with
    /// a library holding the format's set.
    Library,
    /// From nothing: the worker answers with the format's set.
    Set,
    /// From the set the context holds, which a frame built: the worker
    /// builds only what that set left to first use.
    Held(Box<PipelineSet>),
}

/// What a context asks its warm-up to build.
struct Order {
    format: wgpu::TextureFormat,
    scope: WarmupScope,
    start: WarmupStart,
    #[cfg(test)]
    panics: bool,
}

/// What the worker hands back.
pub(crate) enum Warmed {
    /// The library of a context that had none, holding its first format's
    /// set.
    Library(PipelineLibrary),
    /// A format's set: the one a first frame draws with, or a clone of it
    /// holding more of the pipelines it left to first use.
    Set(wgpu::TextureFormat, Box<PipelineSet>),
    /// This many orders are built and the pipeline cache saved; the worker
    /// waits for the next order.
    Settled(u64),
}

/// How many deferred pipelines the worker builds between two hand-overs of
/// a set, so a frame finds the likeliest ones early.
const HAND_OVER_EVERY: usize = 16;

/// A context's pipeline worker, the orders it has been given and what it
/// has built and not yet handed to the context.
///
/// Dropped (a device rebuild, the context's retirement), it stops the worker
/// after the pipeline it is building and waits for it, so no build or save
/// outlives its owner on a device the owner has let go; what nobody took,
/// and a panic nobody resumed, is discarded.
pub(crate) struct PipelineWarmup {
    orders: Option<mpsc::Sender<Order>>,
    built: mpsc::Receiver<Warmed>,
    worker: Option<std::thread::JoinHandle<()>>,
    /// The formats whose first set is ordered and not yet received.
    owed: Vec<wgpu::TextureFormat>,
    /// Whether the library is ordered and not yet received.
    owes_library: bool,
    /// The scope each format was ordered with, so an order is given once.
    ordered: Vec<(wgpu::TextureFormat, WarmupScope)>,
    /// How many orders the worker was given, and how many it has reported
    /// built.
    sent: u64,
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
    pub(crate) fn start(domain: Arc<DeviceDomain>, store: Option<PipelineStore>) -> Option<Self> {
        let (orders, taken) = mpsc::channel();
        let (hand_over, built) = mpsc::channel();
        std::thread::Builder::new()
            .name("flui-pipeline-warmup".to_owned())
            .spawn(move || work(&domain, store.as_ref(), &taken, &hand_over))
            .ok()
            .map(|worker| Self {
                orders: Some(orders),
                built,
                worker: Some(worker),
                owed: Vec::new(),
                owes_library: false,
                ordered: Vec::new(),
                sent: 0,
                settled: 0,
                #[cfg(test)]
                waited: VecDeque::new(),
                #[cfg(test)]
                panic_in_next_order: false,
            })
    }

    /// Makes the worker panic in the next order it is given.
    #[cfg(test)]
    pub(crate) fn panic_in_next_order(&mut self) {
        self.panic_in_next_order = true;
    }

    /// Orders `format` built to `scope` from `start`, and answers whether
    /// the worker was given the order. A format already ordered to that
    /// scope or a wider one is not ordered again, and a worker that has
    /// ended takes none: the next [`Self::poll`] or [`Self::wait`] finds
    /// that out.
    pub(crate) fn order(
        &mut self,
        format: wgpu::TextureFormat,
        scope: WarmupScope,
        start: WarmupStart,
    ) -> bool {
        let known = self
            .ordered
            .iter_mut()
            .find(|(ordered, _)| *ordered == format);
        let first = known.is_none();
        match known {
            Some((_, reached)) if *reached >= scope => return false,
            Some((_, reached)) => *reached = scope,
            None => self.ordered.push((format, scope)),
        }
        let Some(orders) = self.orders.as_ref() else {
            return false;
        };
        let (owes_library, owes_set) = match &start {
            WarmupStart::Library => (true, false),
            WarmupStart::Set => (false, first),
            WarmupStart::Held(_) => (false, false),
        };
        let order = Order {
            format,
            scope,
            start,
            #[cfg(test)]
            panics: std::mem::take(&mut self.panic_in_next_order),
        };
        if orders.send(order).is_err() {
            return false;
        }
        self.sent += 1;
        self.owes_library |= owes_library;
        if owes_set {
            self.owed.push(format);
        }
        true
    }

    /// Whether `format` is already ordered to `scope` or a wider one.
    pub(crate) fn covers(&self, format: wgpu::TextureFormat, scope: WarmupScope) -> bool {
        self.ordered
            .iter()
            .any(|(ordered, reached)| *ordered == format && *reached >= scope)
    }

    /// Whether the library is ordered and not yet received.
    pub(crate) fn owes_library(&self) -> bool {
        self.owes_library
    }

    /// Whether `format`'s first set is ordered and not yet received.
    pub(crate) fn owes(&self, format: wgpu::TextureFormat) -> bool {
        self.owed.contains(&format)
    }

    /// Whether a library or a first set is ordered and not yet received.
    #[cfg(test)]
    pub(crate) fn owes_a_first_set(&self) -> bool {
        self.owes_library || !self.owed.is_empty()
    }

    /// Whether the worker still runs, to take an order or hand something
    /// over.
    pub(crate) fn is_live(&self) -> bool {
        self.worker.is_some()
    }

    /// What the worker has built and not yet handed over, without waiting;
    /// `None` when there is nothing yet, or the worker has ended.
    ///
    /// # Panics
    /// Resumes the worker's panic as [`Self::wait`] does.
    pub(crate) fn poll(&mut self) -> Option<Warmed> {
        #[cfg(test)]
        if let Some(waited) = self.waited.pop_front() {
            return Some(self.note(waited));
        }
        match self.built.try_recv() {
            Ok(warmed) => Some(self.note(warmed)),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => self.ended(),
        }
    }

    /// What the worker hands over next, waiting for it; `None` when the
    /// worker has ended.
    ///
    /// # Panics
    /// A panic of the worker (wgpu's error handler, a tracing subscriber)
    /// resumes here, on the frame that waited, while a library or a first set
    /// is still owed: that frame has nothing to draw with. A panic past that
    /// point cost only pipelines a frame can build itself, and is logged.
    pub(crate) fn wait(&mut self) -> Option<Warmed> {
        #[cfg(test)]
        if let Some(waited) = self.waited.pop_front() {
            return Some(self.note(waited));
        }
        match self.built.recv() {
            Ok(warmed) => Some(self.note(warmed)),
            Err(mpsc::RecvError) => self.ended(),
        }
    }

    /// Waits until the worker has built every order so far and saved the
    /// pipeline cache, keeping what it built for the context to take; a
    /// panic of the worker is left for the frame that finds it.
    #[cfg(test)]
    pub(crate) fn settle(&mut self) {
        while self.settled < self.sent {
            match self.built.recv() {
                Ok(Warmed::Settled(through)) => self.settled = through,
                Ok(warmed) => self.waited.push_back(warmed),
                Err(mpsc::RecvError) => return,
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
            Warmed::Settled(through) => self.settled = *through,
        }
        warmed
    }

    /// The worker has ended without being stopped: it panicked.
    fn ended(&mut self) -> Option<Warmed> {
        self.orders = None;
        let owed_a_first_set = self.owes_library || !self.owed.is_empty();
        self.owes_library = false;
        self.owed.clear();
        self.settled = self.sent;
        let payload = self.worker.take()?.join().err()?;
        if owed_a_first_set {
            std::panic::resume_unwind(payload);
        }
        tracing::error!(
            panic = flui_foundation::panic::payload_text(&*payload).unwrap_or("<non-text payload>"),
            "the pipeline warm-up panicked; frames build the pipelines it had not reached"
        );
        discard_payload(payload);
        None
    }
}

impl Drop for PipelineWarmup {
    fn drop(&mut self) {
        // The worker sees its orders gone before its next pipeline.
        self.orders = None;
        if let Some(worker) = self.worker.take()
            && let Err(payload) = worker.join()
        {
            discard_payload(payload);
        }
    }
}

/// A set whose deferred pipelines the worker is building.
struct Growing {
    format: wgpu::TextureFormat,
    set: PipelineSet,
    left: VecDeque<DeferredPipeline>,
    /// Built since the set was last handed over.
    unsent: usize,
}

/// The worker's loop: first sets before deferred pipelines, an order looked
/// for between any two pipelines, the cache saved whenever nothing is left.
fn work(
    domain: &DeviceDomain,
    store: Option<&PipelineStore>,
    orders: &mpsc::Receiver<Order>,
    hand_over: &mpsc::Sender<Warmed>,
) {
    let device = domain.device();
    let cache = store.map(PipelineStore::cache);
    // Each format's set as it was first handed over: an order that widens a
    // format's scope grows a clone of it.
    let mut first_sets: Vec<(wgpu::TextureFormat, PipelineSet)> = Vec::new();
    let mut growing: VecDeque<Growing> = VecDeque::new();
    let mut taken: u64 = 0;
    let mut settled: u64 = 0;
    let mut unsaved = false;
    loop {
        let order = if growing.is_empty() {
            if std::mem::take(&mut unsaved) {
                save(domain, store);
            }
            if settled < taken {
                settled = taken;
                // Nobody takes this once the context has gone, and then the
                // orders are gone too.
                let _ = hand_over.send(Warmed::Settled(settled));
            }
            match orders.recv() {
                Ok(order) => Some(order),
                Err(mpsc::RecvError) => return,
            }
        } else {
            match orders.try_recv() {
                Ok(order) => Some(order),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => return,
            }
        };
        if let Some(order) = order {
            taken += 1;
            #[cfg(test)]
            assert!(!order.panics, "injected panic in a pipeline warm-up");
            let held = first_sets
                .iter()
                .position(|(built, _)| *built == order.format);
            let set = match (held, order.start) {
                (Some(held), _) => first_sets[held].1.clone(),
                (None, WarmupStart::Held(set)) => {
                    first_sets.push((order.format, (*set).clone()));
                    *set
                }
                (None, start) => {
                    let gpu = PipelineDevice::ahead(device, cache);
                    let set = PipelineSet::new(gpu, order.format);
                    first_sets.push((order.format, set.clone()));
                    let warmed = if matches!(start, WarmupStart::Library) {
                        Warmed::Library(PipelineLibrary::over(gpu, order.format, set.clone()))
                    } else {
                        Warmed::Set(order.format, Box::new(set.clone()))
                    };
                    if hand_over.send(warmed).is_err() {
                        return;
                    }
                    // The first format's pipelines are most of what a
                    // launch compiles, so they are saved as soon as they
                    // are handed over.
                    save(domain, store);
                    set
                }
            };
            let grows = order.scope == WarmupScope::EveryKey
                && growing.iter().all(|held| held.format != order.format);
            if grows {
                let left = VecDeque::from(set.deferred(device));
                growing.push_back(Growing {
                    format: order.format,
                    set,
                    left,
                    unsent: 0,
                });
            }
            continue;
        }
        let Some(held) = growing.front_mut() else {
            continue;
        };
        // A lost device refuses every create: what is left is the next
        // device's warm-up to build.
        let next = (!domain.is_lost()).then(|| held.left.pop_front()).flatten();
        if let Some(which) = next {
            held.set.build_deferred(device, which);
            held.unsent += 1;
            unsaved = true;
        }
        let finished = next.is_none() || held.left.is_empty();
        if held.unsent > 0 && (finished || held.unsent >= HAND_OVER_EVERY) {
            held.unsent = 0;
            let warmed = Warmed::Set(held.format, Box::new(held.set.clone()));
            if hand_over.send(warmed).is_err() {
                return;
            }
        }
        if finished {
            growing.pop_front();
        }
    }
}

/// Saves the pipeline cache, off the frame path; a lost device's data is
/// not saved. A storage that panics costs the save, not the warm-up.
fn save(domain: &DeviceDomain, store: Option<&PipelineStore>) {
    let Some(store) = store.filter(|_| !domain.is_lost()) else {
        return;
    };
    let mut caught = FirstPanic::new();
    caught.contain(|| store.save());
    if let Some(payload) = caught.into_payload() {
        tracing::error!(
            panic = flui_foundation::panic::payload_text(&*payload).unwrap_or("<non-text payload>"),
            "the storage panicked saving the pipeline cache"
        );
        discard_payload(payload);
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use std::sync::Arc;

    use super::{PipelineWarmup, Warmed, WarmupStart};
    use crate::{
        device::domain::DeviceDomain,
        pipelines::{WarmupScope, set::PipelineSet},
    };

    const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

    fn warmup_or_skip(label: &str) -> Option<(PipelineWarmup, Arc<DeviceDomain>)> {
        let (device, queue) = crate::tests::support::try_test_device_and_queue(label)?;
        let domain = DeviceDomain::new(device, queue);
        let warmup =
            PipelineWarmup::start(Arc::clone(&domain), None).expect("the worker's thread starts");
        Some((warmup, domain))
    }

    /// How many pipelines a frame would still build after `set` drew through
    /// every cache it fills on first use.
    fn left_to_build(set: &mut PipelineSet, domain: &DeviceDomain) -> u32 {
        let _ = set.take_pipeline_builds();
        for which in set.deferred(domain.device()) {
            set.build_deferred(domain.device(), which);
        }
        set.take_pipeline_builds()
    }

    /// How many times the worker hands a set over while it builds every
    /// deferred pipeline of it.
    fn hand_overs_of_a_key_space(set: &PipelineSet, domain: &DeviceDomain) -> usize {
        set.deferred(domain.device())
            .len()
            .div_ceil(super::HAND_OVER_EVERY)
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
        let Some((mut warmup, domain)) = warmup_or_skip("warm-up order") else {
            return;
        };
        assert!(warmup.order(FORMAT, WarmupScope::EveryKey, WarmupStart::Library));
        assert!(warmup.owes_library());
        let Some(Warmed::Library(mut library)) = warmup.wait() else {
            panic!("the worker hands the library over first");
        };
        assert!(!warmup.owes_library(), "the library is taken");
        let first = library.set(FORMAT).expect("the library holds the set");
        let expected = hand_overs_of_a_key_space(first, &domain);
        assert!(
            left_to_build(&mut first.clone(), &domain) > 0,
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
        assert_eq!(grown, expected, "the set crosses back as it grows");
        let mut set = library
            .set(FORMAT)
            .expect("the library holds the set")
            .clone();
        assert_eq!(left_to_build(&mut set, &domain), 0);
    }

    /// A format ordered again to a wider scope grows the set already handed
    /// over: the worker builds no second first set.
    ///
    /// Red-check: forget `first_sets` in `work` and the second order hands
    /// a second first set over ahead of the grown ones.
    #[test]
    fn widening_a_formats_scope_grows_the_set_already_handed_over() {
        let Some((mut warmup, domain)) = warmup_or_skip("warm-up widening") else {
            return;
        };
        assert!(warmup.order(FORMAT, WarmupScope::FirstFrame, WarmupStart::Library));
        assert!(
            !warmup.order(FORMAT, WarmupScope::FirstFrame, WarmupStart::Set),
            "a scope already ordered is not ordered again"
        );
        let Some(Warmed::Library(mut library)) = warmup.wait() else {
            panic!("the worker hands the library over first");
        };
        assert!(matches!(warmup.wait(), Some(Warmed::Settled(1))));
        let mut first = library.set(FORMAT).expect("the set").clone();
        let expected = hand_overs_of_a_key_space(&first, &domain);
        assert!(
            left_to_build(&mut first, &domain) > 0,
            "a first set leaves pipelines to first use"
        );

        assert!(warmup.order(FORMAT, WarmupScope::EveryKey, WarmupStart::Set));
        assert!(
            !warmup.owes(FORMAT),
            "the context holds the format's first set"
        );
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
        let mut set = library.set(FORMAT).expect("the set").clone();
        assert_eq!(left_to_build(&mut set, &domain), 0);
    }

    /// A warm-up dropped with a key space under way stops the worker and
    /// waits for it: the drop returns with the thread ended.
    ///
    /// Red-check: leave the join out of `Drop` and the worker still holds the
    /// device when the drop returns.
    #[test]
    fn a_dropped_warm_up_ends_its_worker() {
        let Some((mut warmup, domain)) = warmup_or_skip("warm-up drop") else {
            return;
        };
        assert!(warmup.order(FORMAT, WarmupScope::EveryKey, WarmupStart::Library));
        assert!(matches!(warmup.wait(), Some(Warmed::Library(_))));
        assert_eq!(
            Arc::strong_count(&domain),
            2,
            "the worker holds the device while it runs"
        );
        drop(warmup);
        assert_eq!(
            Arc::strong_count(&domain),
            1,
            "the worker ended, and let the device go, before the drop returned"
        );
    }
}
