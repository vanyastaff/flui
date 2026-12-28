//! Threads that take turns: what lets a test choose the order in which they
//! meet (`testing::schedules`).
//!
//! A thread of an explored run executes only while it holds the run's turn.
//! It offers the turn before each operation another thread can see (a lock, a
//! notification, an atomic, a hand-over named by [`super::crossing`]), and the
//! run's [`Policy`] says who goes on. Between two such operations a thread
//! touches only what is its own, so the orders of the operations are all the
//! orders there are, up to the processor's reordering of weaker atomics, which
//! this does not show.
//!
//! The threads are the operating system's: thread-locals and
//! `std::thread::panicking` answer as they do in the application. A thread of
//! no run takes none of these paths.

use std::cell::{Cell, RefCell};
use std::fmt::Write as _;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex, MutexGuard};

thread_local! {
    /// The explored thread this one is; `None` outside a run.
    static CURRENT: RefCell<Option<Task>> = const { RefCell::new(None) };
    /// Whether `CURRENT` holds a task: all that a thread of no run pays at
    /// each operation.
    static IS_EXPLORED: Cell<bool> = const { Cell::new(false) };
}

/// The explored thread that calls, if it is one. `None` too while its
/// thread-locals are destroyed: it gave its last turn away by then.
fn current() -> Option<Task> {
    if !IS_EXPLORED.get() {
        return None;
    }
    CURRENT
        .try_with(|current| current.borrow().clone())
        .ok()
        .flatten()
}

/// Another thread may go on before what the caller does next.
pub(super) fn step() {
    if let Some(task) = current() {
        task.step();
    }
}

/// The caller looks again at what another thread has to change first.
pub(super) fn spin() {
    if let Some(task) = current() {
        task.run.state.lock().policy.demote(task.id);
        task.step();
    }
}

/// What `attempt` takes, once it can be taken; `None` outside a run, where
/// the caller blocks on the lock itself.
pub(super) fn take<G>(mut attempt: impl FnMut() -> Option<G>) -> Option<G> {
    let task = current()?;
    task.step();
    loop {
        if let Some(taken) = attempt() {
            return Some(taken);
        }
        task.contend();
    }
}

/// Wait to be notified through the condition at `condition`, then until
/// `is_free` holds of the lock the caller takes again. Only a thread of a run
/// calls it ([`is_explored`]), with the lock released.
pub(super) fn wait(condition: usize, is_free: impl Fn() -> bool) {
    let Some(task) = current() else {
        return;
    };
    task.stop_until(Status::Waits(condition));
    while !is_free() {
        task.contend();
    }
}

/// Whether the caller is a thread of a run.
pub(super) fn is_explored() -> bool {
    IS_EXPLORED.get()
}

/// Let every thread waiting through the condition at `condition` go on; how
/// many waited. `None` outside a run.
pub(super) fn notify(condition: usize) -> Option<usize> {
    let task = current()?;
    task.step();
    let mut state = task.run.state.lock();
    let mut woken = 0;
    for other in &mut state.tasks {
        if other.status == Status::Waits(condition) {
            other.status = Status::Ready;
            woken += 1;
        }
    }
    Some(woken)
}

/// A thread of a run: which run, and which of its threads.
#[derive(Clone)]
pub(super) struct Task {
    run: Arc<Run>,
    id: usize,
}

impl Task {
    /// A place in the caller's run for a thread it is about to start; `None`
    /// outside a run.
    pub(super) fn beside_current(name: &str) -> Option<Self> {
        let parent = current()?;
        let id = parent.run.state.lock().admit(name);
        Some(Self {
            run: parent.run,
            id,
        })
    }

    /// Be this task on the calling thread, from its first turn until the
    /// answer drops.
    pub(super) fn begin(self) -> Turns {
        CURRENT.set(Some(self.clone()));
        IS_EXPLORED.set(true);
        let state = self.run.state.lock();
        self.await_turn(state);
        Turns(self)
    }

    /// Its thread was not started.
    pub(super) fn never_began(&self) {
        self.run.state.lock().end(self.id);
    }

    /// Wait until the thread of this task ended.
    pub(super) fn await_end(&self) {
        let Some(waiter) = current() else {
            return;
        };
        let has_ended = {
            let mut state = self.run.state.lock();
            let joined = &mut state.tasks[self.id];
            joined.is_joined = true;
            joined.status == Status::Ended
        };
        if !has_ended {
            waiter.stop_until(Status::Joins(self.id));
        }
    }

    fn step(&self) {
        let mut state = self.run.state.lock();
        state.steps += 1;
        state.progress += 1;
        state.policy.stepped(self.id);
        if state.steps > state.limit {
            let limit = state.limit;
            let threads = state.describe();
            self.run.stop(
                state,
                format!("the threads were still at work after {limit} steps: {threads}"),
            );
        }
        self.pass_on(state);
    }

    /// The lock the caller tried is held: let the others go on until one of
    /// them moved.
    fn contend(&self) {
        let mut state = self.run.state.lock();
        let seen = state.progress;
        state.tasks[self.id].status = Status::Contends { seen };
        self.pass_on(state);
    }

    fn stop_until(&self, status: Status) {
        let mut state = self.run.state.lock();
        // The caller may have released a lock another thread tried before.
        state.progress += 1;
        state.tasks[self.id].status = status;
        self.pass_on(state);
    }

    /// Give the turn to the thread the policy picks, and wait for the next
    /// turn of this one.
    fn pass_on(&self, mut state: MutexGuard<'_, State>) {
        state.tasks[self.id].is_unwinding = std::thread::panicking();
        if let Some(next) = state.pick() {
            if next != self.id {
                state.tasks[next].turn.notify_one();
            }
        } else {
            let threads = state.describe();
            self.run
                .stop(state, format!("no thread can go on: {threads}"));
        }
        self.await_turn(state);
    }

    fn await_turn(&self, mut state: MutexGuard<'_, State>) {
        let turn = Arc::clone(&state.tasks[self.id].turn);
        while state.holder != Some(self.id) {
            turn.wait(&mut state);
        }
        state.tasks[self.id].status = Status::Ready;
    }
}

/// The turns of a started thread. Dropping it is the thread's last act in the
/// run, an unwind included.
pub(super) struct Turns(Task);

impl Drop for Turns {
    fn drop(&mut self) {
        IS_EXPLORED.set(false);
        CURRENT.set(None);
        let Task { run, id } = &self.0;
        let mut state = run.state.lock();
        state.tasks[*id].is_unwinding = std::thread::panicking();
        state.end(*id);
        if state.failure.is_some() {
            // The scenario panicked: the others would go on over what it left
            // half made, and what they do then hides why it failed.
            state.holder = None;
            state.is_over = true;
            run.over.notify_one();
        } else if let Some(next) = state.pick() {
            state.tasks[next].turn.notify_one();
        } else {
            let has_ended = |task: &Thread| task.status == Status::Ended;
            if !state.tasks.iter().all(has_ended) {
                let threads = state.describe();
                let stuck = format!("no thread can go on: {threads}");
                state.failure.get_or_insert(stuck);
            }
            if let Some(lost) = state.unheard_panic() {
                state.failure.get_or_insert(lost);
            }
            state.is_over = true;
            run.over.notify_one();
        }
    }
}

/// What a thread of a run does while it has no turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    /// It goes on with its next turn.
    Ready,
    /// It tried a held lock when the run had made `seen` moves; trying again
    /// before another is made finds it held.
    Contends {
        seen: u64,
    },
    /// It waits for a notification through the condition at this address.
    Waits(usize),
    /// It waits for this thread to end.
    Joins(usize),
    Ended,
}

struct Thread {
    name: String,
    status: Status,
    /// It gave its last turn away while a panic unwound it.
    is_unwinding: bool,
    /// Another thread asked for its end, and hears of its panic.
    is_joined: bool,
    turn: Arc<Condvar>,
}

struct State {
    tasks: Vec<Thread>,
    /// The thread whose turn it is; `None` once the run was stopped, so no
    /// thread gets another.
    holder: Option<usize>,
    policy: Policy,
    /// Moves after which a held lock may be free.
    progress: u64,
    steps: u64,
    limit: u64,
    /// The hash of the threads picked so far, which tells two orders apart.
    order: rustc_hash::FxHasher,
    /// Why the run failed, the first cause.
    failure: Option<String>,
    /// No thread gets another turn.
    is_over: bool,
}

impl State {
    fn admit(&mut self, name: &str) -> usize {
        self.tasks.push(Thread {
            name: name.to_owned(),
            status: Status::Ready,
            is_unwinding: false,
            is_joined: false,
            turn: Arc::new(Condvar::new()),
        });
        self.policy.admit();
        self.tasks.len() - 1
    }

    fn end(&mut self, id: usize) {
        self.progress += 1;
        self.tasks[id].status = Status::Ended;
        for other in &mut self.tasks {
            if other.status == Status::Joins(id) {
                other.status = Status::Ready;
            }
        }
    }

    /// Pick the thread that goes on; `None` when none can.
    fn pick(&mut self) -> Option<usize> {
        let able: smallvec::SmallVec<[usize; 8]> = (0..self.tasks.len())
            .filter(|&id| match self.tasks[id].status {
                Status::Ready => true,
                Status::Contends { seen } => seen < self.progress,
                Status::Waits(_) | Status::Joins(_) | Status::Ended => false,
            })
            .collect();
        let next = self.policy.pick(&able, self.holder)?;
        next.hash(&mut self.order);
        self.holder = Some(next);
        Some(next)
    }

    /// The failure of a thread that ended by a panic nobody joined it for.
    fn unheard_panic(&self) -> Option<String> {
        self.tasks
            .iter()
            .find(|task| task.status == Status::Ended && task.is_unwinding && !task.is_joined)
            .map(|task| format!("`{}` panicked, and no thread joined it", task.name))
    }

    /// Each thread with what it does, for a failure's text.
    fn describe(&self) -> String {
        let mut text = String::new();
        for (id, task) in self.tasks.iter().enumerate() {
            let what = match task.status {
                Status::Ready => "can go on".to_owned(),
                Status::Contends { .. } => "waits for a held lock".to_owned(),
                Status::Waits(_) => "waits for a notification".to_owned(),
                Status::Joins(other) => format!("waits for `{}` to end", self.tasks[other].name),
                Status::Ended => "ended".to_owned(),
            };
            let separator = if id == 0 { "" } else { ", " };
            let unwinding = match (task.is_unwinding, task.status) {
                (true, Status::Ended) => " by a panic",
                (true, _) => " while a panic unwinds it",
                (false, _) => "",
            };
            let _written = write!(text, "{separator}`{}` {what}{unwinding}", task.name);
        }
        text
    }
}

/// One explored run of a scenario.
pub(crate) struct Run {
    state: Mutex<State>,
    over: Condvar,
}

/// How a run ended: the hash of its order, or why it failed.
pub(crate) type Ended = Result<u64, String>;

impl Run {
    /// Run `scenario` as the first thread of a run whose order `seed` gives.
    ///
    /// The threads of a failed run that did not end stay parked: resuming them
    /// would run code whose state the failure left half made.
    pub(crate) fn explore(
        seed: u64,
        limit: u64,
        patience: Duration,
        scenario: impl FnOnce() + Send + 'static,
    ) -> Ended {
        let run = Arc::new(Self {
            state: Mutex::new(State {
                tasks: Vec::new(),
                holder: Some(0),
                policy: Policy::of(seed),
                progress: 1,
                steps: 0,
                limit,
                order: rustc_hash::FxHasher::default(),
                failure: None,
                is_over: false,
            }),
            over: Condvar::new(),
        });
        let id = run.state.lock().admit("scenario");
        let task = Task {
            run: Arc::clone(&run),
            id,
        };
        std::thread::Builder::new()
            .name("scenario".to_owned())
            .spawn(move || {
                let turns = task.begin();
                if let Err(caught) = crate::panic::catch(scenario) {
                    let text = caught.text().unwrap_or("a payload without text");
                    let what = match caught.location() {
                        Some(at) => format!("panicked at {at}: {text}"),
                        None => format!("panicked: {text}"),
                    };
                    turns.0.run.state.lock().failure.get_or_insert(what);
                }
                drop(turns);
            })
            .map_err(|refused| format!("the scenario's thread did not start: {refused}"))?;

        let deadline = Instant::now() + patience;
        let mut state = run.state.lock();
        while !state.is_over {
            if run.over.wait_until(&mut state, deadline).timed_out() && !state.is_over {
                let threads = state.describe();
                return Err(format!(
                    "a thread blocked on what is not `flui_foundation::sync`: {threads}"
                ));
            }
        }
        match state.failure.take() {
            Some(what) => Err(what),
            None => Ok(state.order.finish()),
        }
    }

    /// End the run with `what`: nobody gets a turn from now on, the caller
    /// included.
    fn stop(&self, mut state: MutexGuard<'_, State>, what: String) -> ! {
        state.holder = None;
        state.failure.get_or_insert(what);
        state.is_over = true;
        self.over.notify_one();
        drop(state);
        loop {
            std::thread::park();
        }
    }
}

/// Who goes on, decided by the run's seed alone.
struct Policy {
    random: u64,
    kind: Kind,
}

enum Kind {
    /// Every thread that can go on is as likely as another.
    Even,
    /// The thread that ran goes on, but for one step of `1 << rarity`: each gets
    /// several operations done at once, a few or a hundred.
    Sticky { rarity: u32 },
    /// The thread of the highest rank goes on, and now and then the running
    /// one becomes the lowest: few switches, each at an arbitrary place, which
    /// finds what an even choice hits rarely (Burckhardt et al., "A Randomized
    /// Scheduler with Probabilistic Guarantees of Finding Bugs", 2010).
    Ranked {
        ranks: Vec<i64>,
        lowest: i64,
        /// One step of `1 << rarity` demotes the running thread.
        rarity: u32,
    },
}

impl Policy {
    fn of(seed: u64) -> Self {
        let mut policy = Self {
            random: seed,
            kind: Kind::Even,
        };
        let rarity = u32::try_from(policy.next() % 7).unwrap_or(0);
        policy.kind = match seed % 3 {
            0 => Kind::Even,
            1 => Kind::Sticky { rarity: 1 + rarity },
            _ => Kind::Ranked {
                ranks: Vec::new(),
                lowest: 0,
                rarity: 4 + rarity,
            },
        };
        policy
    }

    /// The next number of SplitMix64.
    fn next(&mut self) -> u64 {
        self.random = self.random.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.random;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ (mixed >> 31)
    }

    fn admit(&mut self) {
        let drawn = i64::from(u32::try_from(self.next() >> 32).unwrap_or(u32::MAX));
        if let Kind::Ranked { ranks, .. } = &mut self.kind {
            ranks.push(drawn);
        }
    }

    fn stepped(&mut self, id: usize) {
        if let Kind::Ranked { rarity, .. } = self.kind
            && self.next().is_multiple_of(1 << rarity)
        {
            self.demote(id);
        }
    }

    fn demote(&mut self, id: usize) {
        if let Kind::Ranked { ranks, lowest, .. } = &mut self.kind {
            *lowest -= 1;
            ranks[id] = *lowest;
        }
    }

    fn pick(&mut self, able: &[usize], running: Option<usize>) -> Option<usize> {
        if able.is_empty() {
            return None;
        }
        if let Kind::Ranked { ranks, .. } = &self.kind {
            return able.iter().copied().max_by_key(|&id| ranks[id]);
        }
        let drawn = self.next();
        if let Kind::Sticky { rarity } = self.kind
            && !drawn.is_multiple_of(1 << rarity)
            && let Some(running) = running
            && able.contains(&running)
        {
            return Some(running);
        }
        let place = (drawn >> 32) % (able.len() as u64);
        usize::try_from(place)
            .ok()
            .and_then(|place| able.get(place))
            .copied()
    }
}

impl std::fmt::Debug for Task {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Task").field(&self.id).finish()
    }
}
