//! Threads that build pipelines side by side (ADR-0456 §6).
//!
//! A driver compiles a pipeline on the thread that creates it, and Direct3D 12's compiler takes
//! up to a second over one, so a first set built one after another holds the first frame for
//! their sum. A [`BuildPool`] hands them to a few threads for the length of one call, in the order
//! they were asked for.

use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{Builder, Scope},
};

use flui_foundation::{
    panic::{CaughtPanic, catch},
    sync::{CrossThreadCondvar, CrossThreadMutex},
};

use crate::pulse::beating_as_this_thread;

/// How many threads a warm-up builds on.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug)]
pub(crate) struct WarmupThreads {
    /// For the set a first frame waits for.
    pub(crate) first_set: usize,
    /// For the pipelines built while frames are drawn.
    pub(crate) list: usize,
}

#[cfg(not(target_arch = "wasm32"))]
impl WarmupThreads {
    /// The most threads a first set is built on. Direct3D's compiler takes 2.07 s over its 21
    /// shaders on one thread of a Core i9-13900K, 0.34 s on eight and 0.29 s on twelve: the
    /// longest takes 0.23 s by itself.
    const MOST_FOR_A_FIRST_SET: usize = 8;
    /// The most threads what a set leaves to first use is built on.
    const MOST_FOR_A_LIST: usize = 4;

    /// The threads for `device` on this machine.
    pub(crate) fn of(device: &wgpu::Device) -> Self {
        Self::on_cores(
            device.adapter_info().backend,
            std::thread::available_parallelism().map_or(1, usize::from),
        )
    }

    /// Every core but one for a first set, which leaves that one to the application's first
    /// build, and a quarter of them behind the frames. One thread on OpenGL, whose context is
    /// current on one thread at a time and which wgpu waits for a second or a few before it
    /// panics.
    fn on_cores(backend: wgpu::Backend, cores: usize) -> Self {
        let cores = if backend == wgpu::Backend::Gl {
            1
        } else {
            cores
        };
        Self {
            first_set: cores.saturating_sub(1).clamp(1, Self::MOST_FOR_A_FIRST_SET),
            list: (cores / 4).clamp(1, Self::MOST_FOR_A_LIST),
        }
    }
}

/// Who builds, and what tells them to stop.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Builders<'a> {
    /// Threads beside the one that asks.
    helpers: usize,
    /// Whether the asking thread builds too while it waits. It does in any case while the pool
    /// has no helper.
    asker_builds: bool,
    /// Set once nobody waits for the pipelines: no build starts after it but the one a thread is
    /// taking from the queue just then.
    stop: Option<&'a AtomicBool>,
}

impl Builders<'_> {
    /// The calling thread alone, which nothing stops: a frame builds what it lacks this way,
    /// under its own thread's error scopes.
    pub(crate) const ALONE: Self = Self {
        helpers: 0,
        asker_builds: true,
        stop: None,
    };

    /// The calling thread and `helpers` beside it, which nothing stops.
    #[cfg(test)]
    pub(crate) const fn with_helpers(helpers: usize) -> Self {
        Self {
            helpers,
            asker_builds: true,
            stop: None,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl<'a> Builders<'a> {
    /// `threads` threads, the calling one among them, which has nothing else to do.
    pub(crate) fn with_the_caller(threads: usize, stop: &'a AtomicBool) -> Self {
        Self {
            helpers: threads.saturating_sub(1),
            asker_builds: true,
            stop: Some(stop),
        }
    }

    /// `threads` threads beside the calling one, which hands out builds and takes their answers
    /// and so must not be inside a build when the next answer comes; the calling thread alone
    /// for one.
    pub(crate) fn for_a_dispatcher(threads: usize, stop: &'a AtomicBool) -> Self {
        Self {
            helpers: if threads > 1 { threads } else { 0 },
            asker_builds: false,
            stop: Some(stop),
        }
    }
}

type Build<'scope> = Box<dyn FnOnce() + Send + 'scope>;

/// The builds asked for and not started, and who takes them.
struct Queue<'scope> {
    waiting: VecDeque<Build<'scope>>,
    helpers: usize,
    /// How many of `helpers` sleep on [`Shared::changed`].
    idle: usize,
    /// The pool is gone: a helper that finds nothing to build ends.
    closed: bool,
}

/// What the asking thread and the helpers share.
struct Shared<'scope> {
    queue: CrossThreadMutex<Queue<'scope>>,
    changed: CrossThreadCondvar,
}

impl<'scope> Shared<'scope> {
    /// The next build, `None` when none waits or `stop` is set.
    fn take(
        &self,
        stop: Option<&AtomicBool>,
        may_take: impl FnOnce(&Queue<'scope>) -> bool,
    ) -> Option<Build<'scope>> {
        let mut queue = self.queue.lock();
        // Read under the lock, whose release by the thread that asked for a build orders the
        // flag it had set before.
        let stopped = stop.is_some_and(|stop| stop.load(Ordering::Relaxed));
        // What a build captured is dropped once the lock is released.
        let dropped = if stopped {
            std::mem::take(&mut queue.waiting)
        } else {
            VecDeque::new()
        };
        let build = if may_take(&queue) {
            queue.waiting.pop_front()
        } else {
            None
        };
        drop(queue);
        drop(dropped);
        build
    }

    /// Builds what waits, and sleeps while nothing does, until the pool is gone.
    fn help(&self, stop: Option<&AtomicBool>) {
        loop {
            while let Some(build) = self.take(stop, |_| true) {
                build();
            }
            let mut queue = self.queue.lock();
            queue.idle += 1;
            while queue.waiting.is_empty() && !queue.closed {
                self.changed.wait(&mut queue);
            }
            queue.idle -= 1;
            if queue.waiting.is_empty() {
                return;
            }
        }
    }
}

/// A few threads that build for the length of one [`BuildPool::scope`].
pub(crate) struct BuildPool<'scope, 'env> {
    scope: &'scope Scope<'scope, 'env>,
    shared: Arc<Shared<'scope>>,
    builders: Builders<'env>,
}

impl<'scope, 'env> BuildPool<'scope, 'env> {
    /// Runs `ask` with a pool of `builders`, and returns once every build it started has ended.
    pub(crate) fn scope<T>(
        builders: Builders<'env>,
        ask: impl for<'any> FnOnce(&BuildPool<'any, 'env>) -> T,
    ) -> T {
        std::thread::scope(|scope| {
            ask(&BuildPool {
                scope,
                shared: Arc::new(Shared {
                    queue: CrossThreadMutex::new(Queue {
                        waiting: VecDeque::new(),
                        helpers: 0,
                        idle: 0,
                        closed: false,
                    }),
                    changed: CrossThreadCondvar::new(),
                }),
                builders,
            })
        })
    }

    /// How many builds run at once.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn threads(&self) -> usize {
        let asker = self.builders.asker_builds || self.builders.helpers == 0;
        self.builders.helpers + usize::from(asker)
    }

    /// Hands `build` to the next thread that is free, in the order asked. Where none is, the
    /// thread that waits for it builds it.
    pub(crate) fn start<T: Send + 'scope>(
        &self,
        build: impl FnOnce() -> T + Send + 'scope,
    ) -> Pending<'_, 'scope, 'env, T> {
        let (answer, built) = mpsc::sync_channel(1);
        self.push(Box::new(move || {
            // Nobody waits once the asking thread has unwound.
            let _ = answer.send(catch(build));
        }));
        Pending { pool: self, built }
    }

    /// Builds of one kind, answered as they end and not in the order asked.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn as_built<K, T>(&self) -> AsBuilt<'_, 'scope, 'env, K, T> {
        let (answers, built) = mpsc::channel();
        AsBuilt {
            pool: self,
            under_way: Vec::new(),
            answers,
            built,
        }
    }

    /// Puts `build` last in the queue, and starts a helper where none sleeps and one more is
    /// allowed.
    fn push(&self, build: Build<'scope>) {
        let mut queue = self.shared.queue.lock();
        queue.waiting.push_back(build);
        let spawns = queue.idle < queue.waiting.len() && queue.helpers < self.builders.helpers;
        queue.helpers += usize::from(spawns);
        drop(queue);
        self.shared.changed.notify_all();
        if spawns {
            let shared = Arc::clone(&self.shared);
            let stop = self.builders.stop;
            let helper = Builder::new()
                .name("flui-pipeline-build".to_owned())
                .spawn_scoped(
                    self.scope,
                    beating_as_this_thread(move || shared.help(stop)),
                );
            if helper.is_err() {
                // The OS refused the thread: the others build what it would have, the asking
                // thread where there are none.
                self.shared.queue.lock().helpers -= 1;
            }
        }
    }

    /// The next of `built`, this thread building what waits meanwhile where it is one of the
    /// builders; `None` once nothing is left that could answer.
    fn answer<A>(&self, built: &mpsc::Receiver<A>) -> Option<A> {
        let asker_builds = self.builders.asker_builds;
        loop {
            match built.try_recv() {
                Ok(answer) => return Some(answer),
                Err(mpsc::TryRecvError::Disconnected) => return None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
            let build = self.shared.take(self.builders.stop, |queue| {
                asker_builds || queue.helpers == 0
            });
            match build {
                Some(build) => build(),
                // A helper has it or will take it, or it was let go of just now.
                None => return built.recv().ok(),
            }
        }
    }
}

impl Drop for BuildPool<'_, '_> {
    /// Lets the helpers end, and lets go of the builds nobody waits for: those the asking thread
    /// left as it returned early or unwound.
    fn drop(&mut self) {
        let mut queue = self.shared.queue.lock();
        queue.closed = true;
        let left = std::mem::take(&mut queue.waiting);
        drop(queue);
        self.shared.changed.notify_all();
        drop(left);
    }
}

/// A build [`BuildPool::start`] was asked for.
#[must_use = "a build is asked for to be waited for"]
pub(crate) struct Pending<'pool, 'scope, 'env, T> {
    pool: &'pool BuildPool<'scope, 'env>,
    built: mpsc::Receiver<Result<T, CaughtPanic>>,
}

impl<T> Pending<'_, '_, '_, T> {
    /// What was built, once it is; this thread builds what waits meanwhile where it is one of the
    /// builders. `None` when the pool was stopped before the build started.
    ///
    /// # Panics
    /// A panic of the build resumes here.
    pub(crate) fn wait(self) -> Option<T> {
        self.pool.answer(&self.built).map(unwound)
    }
}

/// What a build answered, its panic resumed on this thread.
fn unwound<T>(built: Result<T, CaughtPanic>) -> T {
    match built {
        Ok(built) => built,
        Err(panic) => panic.raise(),
    }
}

/// Builds of [`BuildPool::as_built`], each under the key it was started with.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct AsBuilt<'pool, 'scope, 'env, K, T> {
    pool: &'pool BuildPool<'scope, 'env>,
    under_way: Vec<K>,
    answers: mpsc::Sender<Answer<K, T>>,
    built: mpsc::Receiver<Answer<K, T>>,
}

/// The key of a build and what it answered, `None` from one the pool let go of.
#[cfg(not(target_arch = "wasm32"))]
type Answer<K, T> = (K, Option<Result<T, CaughtPanic>>);

#[cfg(not(target_arch = "wasm32"))]
impl<'scope, K, T> AsBuilt<'_, 'scope, '_, K, T>
where
    K: Copy + PartialEq + Send + 'scope,
    T: Send + 'scope,
{
    /// The keys of the builds started and not answered yet.
    pub(crate) fn under_way(&self) -> &[K] {
        &self.under_way
    }

    /// Hands `build` to the next thread that is free, in the order asked.
    pub(crate) fn start(&mut self, key: K, build: impl FnOnce() -> T + Send + 'scope) {
        let mut unanswered = Unanswered {
            key: Some(key),
            answers: self.answers.clone(),
        };
        self.under_way.push(key);
        self.pool.push(Box::new(move || {
            let built = catch(build);
            unanswered.answer(Some(built));
        }));
    }

    /// The build that ends next and its key; this thread builds what waits meanwhile where it is
    /// one of the builders. `None` when none is under way, or the pool was stopped before one of
    /// them started.
    ///
    /// # Panics
    /// A panic of the build resumes here.
    pub(crate) fn next(&mut self) -> Option<(K, T)> {
        if self.under_way.is_empty() {
            return None;
        }
        let (key, built) = self.pool.answer(&self.built)?;
        if let Some(index) = self
            .under_way
            .iter()
            .position(|under_way| *under_way == key)
        {
            self.under_way.swap_remove(index);
        }
        built.map(|built| (key, unwound(built)))
    }
}

/// The answer a build owes. Dropped with the build, it says that nothing will come: the waiting
/// thread holds a sender of its own, so the channel does not close by itself.
#[cfg(not(target_arch = "wasm32"))]
struct Unanswered<K, T> {
    key: Option<K>,
    answers: mpsc::Sender<Answer<K, T>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl<K, T> Unanswered<K, T> {
    fn answer(&mut self, built: Option<Result<T, CaughtPanic>>) {
        if let Some(key) = self.key.take() {
            // Nobody waits once the asking thread has unwound.
            let _ = self.answers.send((key, built));
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl<K, T> Drop for Unanswered<K, T> {
    fn drop(&mut self) {
        self.answer(None);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::{
        panic::{AssertUnwindSafe, catch_unwind},
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        time::Duration,
    };

    use flui_foundation::sync::CrossThreadMutex;

    use super::{BuildPool, Builders, Pending, WarmupThreads};
    use crate::pulse::{Pulse, beat};

    /// Longer than any thread here takes to start, on a machine however busy.
    const PATIENCE: Duration = Duration::from_secs(20);

    /// Whoever waits for the thread that hands builds out sees it alive while a helper builds
    /// (ADR-0305 §9).
    ///
    /// Red-check: start the helper without the pulse of the thread that asks.
    #[test]
    fn a_helpers_build_is_a_beat_of_the_asking_thread() {
        let own = std::sync::Arc::new(Pulse::default());
        own.is_of_this_thread();
        let asked = web_time::Instant::now();
        let stop = AtomicBool::new(false);
        let built = BuildPool::scope(Builders::for_a_dispatcher(2, &stop), |pool| {
            pool.start(beat).wait()
        });
        assert_eq!(built, Some(()));
        assert!(own.beat_since(asked));
    }

    /// A first set leaves one core to the application, a list takes a quarter, each up to its
    /// bound, and OpenGL has one thread for either.
    ///
    /// Red-check: leave the backend out of `on_cores` and OpenGL builds on several.
    #[test]
    fn a_warm_up_takes_its_share_of_the_cores() {
        use wgpu::Backend::{Dx12, Gl, Vulkan};
        for (backend, cores, first_set, list) in [
            (Vulkan, 1, 1, 1),
            (Vulkan, 2, 1, 1),
            (Dx12, 8, 7, 2),
            (Dx12, 32, 8, 4),
            (Gl, 32, 1, 1),
        ] {
            let threads = WarmupThreads::on_cores(backend, cores);
            assert_eq!(
                (threads.first_set, threads.list),
                (first_set, list),
                "{backend:?} on {cores} cores"
            );
        }
    }

    /// The calling thread alone builds in the order it asked, not in the order it waits.
    ///
    /// Red-check: take the last of the queue in `take` and the order is the reverse.
    #[test]
    fn a_thread_alone_builds_in_the_order_asked() {
        let order = CrossThreadMutex::new(Vec::new());
        BuildPool::scope(Builders::ALONE, |pool| {
            let builds = [0, 1, 2].map(|name| {
                let order = &order;
                pool.start(move || order.lock().push(name))
            });
            for build in builds.into_iter().rev() {
                assert_eq!(build.wait(), Some(()));
            }
        });
        assert_eq!(*order.lock(), [0, 1, 2]);
    }

    /// As many builds run at once as the pool has threads, the one that waits among them: each
    /// of three here ends only once all three have started.
    ///
    /// Red-check: with one helper fewer, or with the waiting thread not building, a build runs
    /// out of patience.
    #[test]
    fn a_pool_builds_on_every_thread_it_has() {
        let started = [const { AtomicBool::new(false) }; 3];
        let met = BuildPool::scope(Builders::with_helpers(2), |pool| {
            assert_eq!(pool.threads(), 3);
            let builds = [0, 1, 2].map(|name| {
                let started = &started;
                pool.start(move || {
                    started[name].store(true, Ordering::Relaxed);
                    let since = web_time::Instant::now();
                    while !started.iter().all(|other| other.load(Ordering::Relaxed)) {
                        if since.elapsed() > PATIENCE {
                            return false;
                        }
                        std::thread::yield_now();
                    }
                    true
                })
            });
            builds.map(Pending::wait)
        });
        assert_eq!(met, [Some(true); 3]);
    }

    /// A helper that has nothing to build waits for the next build: the asking thread does not
    /// wait for the pool here, so nobody else could build it, and no second thread is started.
    ///
    /// Red-check: let `help` return once the queue is empty and no helper is ever idle; count no
    /// sleeping helper in `push` and a second thread is started for it.
    #[test]
    fn a_build_asked_for_later_finds_the_thread_that_built_the_first() {
        BuildPool::scope(Builders::with_helpers(2), |pool| {
            for _ in 0..3 {
                let (tell, told) = mpsc::channel();
                let build = pool.start(move || tell.send(()).unwrap());
                told.recv_timeout(PATIENCE).expect("a helper builds it");
                assert_eq!(build.wait(), Some(()));
                let since = web_time::Instant::now();
                while pool.shared.queue.lock().idle == 0 {
                    assert!(since.elapsed() < PATIENCE, "the helper waits for more");
                    std::thread::yield_now();
                }
                assert_eq!(pool.shared.queue.lock().helpers, 1);
            }
        });
    }

    /// A thread that hands out builds takes none while it has a helper, however many wait, so an
    /// answer is taken as it comes; with one thread there is no helper and it builds.
    ///
    /// Red-check: let `answer` build whatever `asker_builds` says and the asking thread builds
    /// one of the many; leave the count of helpers out of it and the pool of one thread waits
    /// for nobody.
    #[test]
    fn a_dispatcher_builds_only_without_a_helper() {
        let asker = std::thread::current().id();
        let stop = AtomicBool::new(false);
        for (threads, builds_itself) in [(1, true), (2, false)] {
            BuildPool::scope(Builders::for_a_dispatcher(threads, &stop), |pool| {
                assert_eq!(pool.threads(), threads);
                let mut builds = pool.as_built();
                for name in 0..64 {
                    builds.start(name, || std::thread::current().id());
                }
                let builders: Vec<_> = std::iter::from_fn(|| builds.next()).collect();
                assert_eq!(builders.len(), 64);
                assert!(
                    builders
                        .iter()
                        .all(|(_, builder)| (*builder == asker) == builds_itself),
                    "{threads} threads"
                );
            });
        }
    }

    /// A panic of a build resumes on the thread that waits for the build, with its own payload,
    /// whichever thread built it.
    ///
    /// Red-check: let a build run without `catch` and the scope panics with a message of its own.
    #[test]
    fn a_panic_of_a_build_resumes_where_it_is_waited_for() {
        for helpers in [0, 1] {
            let unwound = catch_unwind(AssertUnwindSafe(|| {
                BuildPool::scope(Builders::with_helpers(helpers), |pool| {
                    let (tell, told) = mpsc::channel();
                    let failed = pool.start(move || {
                        tell.send(()).unwrap();
                        panic!("the driver refused");
                    });
                    if helpers > 0 {
                        told.recv_timeout(PATIENCE).expect("the helper has it");
                    }
                    failed.wait()
                })
            }));
            let payload = unwound.expect_err("the build's panic");
            assert_eq!(
                payload.downcast_ref(),
                Some(&"the driver refused"),
                "{helpers} helpers"
            );
        }
    }

    /// Once the pool is stopped no build starts, and a wait for one of them answers `None`; the
    /// build under way then ends and is answered.
    ///
    /// Red-check: leave the flag out of `take` and the second build runs.
    #[test]
    fn a_stopped_pool_starts_nothing_more() {
        for helpers in [0, 2] {
            let stop = AtomicBool::new(false);
            let late = AtomicBool::new(false);
            let builders = Builders::with_the_caller(helpers + 1, &stop);
            BuildPool::scope(builders, |pool| {
                let under_way = pool.start(|| {
                    stop.store(true, Ordering::Relaxed);
                    "built"
                });
                assert_eq!(under_way.wait(), Some("built"), "{helpers} helpers");
                let waiting = pool.start(|| late.store(true, Ordering::Relaxed));
                assert_eq!(waiting.wait(), None, "{helpers} helpers");
                let mut waiting = pool.as_built();
                waiting.start("late", || late.store(true, Ordering::Relaxed));
                assert_eq!(waiting.next(), None, "{helpers} helpers");
                assert_eq!(waiting.under_way(), [""; 0]);
            });
            assert!(!late.load(Ordering::Relaxed), "{helpers} helpers");
        }
    }

    /// Builds of one kind are answered as they end: the first asked for here ends after the
    /// second was answered, and only then.
    ///
    /// Red-check: answer them in the order asked and the first runs out of patience.
    #[test]
    fn builds_are_answered_as_they_end() {
        BuildPool::scope(Builders::with_helpers(2), |pool| {
            let (release, released) = mpsc::channel();
            let (start, started) = mpsc::channel();
            let mut builds = pool.as_built();
            let slow_starts = start.clone();
            builds.start("slow", move || {
                slow_starts.send(()).unwrap();
                released.recv_timeout(PATIENCE).is_ok()
            });
            builds.start("quick", move || start.send(()).is_ok());
            for _ in 0..2 {
                started.recv_timeout(PATIENCE).expect("a helper each");
            }
            assert_eq!(builds.under_way(), ["slow", "quick"]);
            assert_eq!(builds.next(), Some(("quick", true)));
            assert_eq!(builds.under_way(), ["slow"]);
            release.send(()).unwrap();
            assert_eq!(builds.next(), Some(("slow", true)));
            assert_eq!(builds.next(), None, "none is under way");
        });
    }
}
