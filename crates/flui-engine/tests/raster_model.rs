//! The raster executor beside a model of what it promises.
//!
//! A case is a list of what a window's owner sends and what the backend
//! answers. The executor runs it on its own thread, in several orders of the
//! two threads, and the model follows from outside: it holds every state the
//! executor may be in ([`Followed`]), lets each take the steps the owner cannot
//! see, and drops those that contradict what the owner reads. When none is
//! left, the executor did what the model does not allow.
//!
//! The scenarios of `raster_schedules` each name a race and say what must come
//! of it. This one names none, so it meets the commands beside each other that
//! nobody thought to write down. `proptest` cuts a failing case down to the
//! commands it needs.
//!
//! One window, no lost device, no tracks and no textures. A window hidden and
//! shown again is one the owner cannot tell from one whose hiding the thread
//! never saw, so what the thread owes for it is held by `executor` alone.

use std::{collections::VecDeque, sync::Arc};

use flui_engine::{
    Error, PendingSurface, SurfaceFactory,
    executor::{
        FrameStatus, PresentOutcome, RasterCommand, RasterOutcome, RasterSendError, SendOutcome,
        SlotChange, SlotFailure, SlotPhase, SlotSize, SlotStatus, SlotVisibility,
    },
    surface::SurfaceState,
    testing::{FakeDisplay, FakeWindow, ScriptedAnswer, SlotCall, noop_surface_factory},
};
use flui_foundation::{
    SurfaceGeneration,
    geometry::DeviceSize,
    testing::{
        goals::{Goal, Goals},
        schedules::Schedules,
    },
};
use flui_layer::DamageRegion;
use proptest::{collection::vec, prelude::*};

use super::raster_schedules::{NEVER_UP, Owner};
use super::raster_thread::{epoch, frame};

/// How many cases a run tries, and in how many orders of the threads each.
const CASES: u32 = 512;
const ORDERS: u64 = 4;

/// The most states the model may leave open: past it a case is followed for longer than an order
/// may take, and fails as a thread that blocked.
const MOST_STATES: usize = 1000;

/// The settlements a slot of a raster thread holds before its next frame waits.
const RING: usize = 2;

/// What the owner does next.
#[derive(Clone, Copy, Debug)]
enum Act {
    /// Send a frame, stamped with the newest generation the owner knows.
    Draw,
    /// Send a size of this many pixels a side.
    Size(i32),
    Show(bool),
    Release,
    Restore,
    /// Wait for the executor's next wake, if it owes one.
    Await,
    /// Read the settlements and the failure.
    Drain,
    /// Read the record, and the generation to stamp frames with.
    Look,
    Detach,
}

/// What a scripted call of the backend answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    Done,
    /// A render that found nothing to paint.
    NoDamage,
    /// A render whose surface was lost.
    Lost,
    /// A render that needs a new surface.
    Dropped,
    /// Refused for now.
    Refused,
    /// Refused as past the device's limit, at the size the slot was sent last
    /// but not told of here: [`Answer::scripted`] names the size.
    OverLimit(i32),
    Panics,
}

impl Answer {
    fn scripted(self) -> ScriptedAnswer {
        match self {
            Self::Done => ScriptedAnswer::Answer(PresentOutcome::Presented),
            Self::NoDamage => ScriptedAnswer::Answer(PresentOutcome::NoDamage),
            Self::Lost => ScriptedAnswer::Fail(Error::SurfaceLost),
            Self::Dropped => ScriptedAnswer::Fail(Error::SurfaceReplacementNeeded),
            Self::Refused => ScriptedAnswer::Fail(Error::IncompatibleSurface),
            Self::OverLimit(side) => {
                let side = side.unsigned_abs();
                ScriptedAnswer::Fail(Error::InvalidTargetSize {
                    width: side,
                    height: side,
                })
            }
            Self::Panics => ScriptedAnswer::Panic,
        }
    }
}

/// What the owner does and what the backend answers it.
#[derive(Clone, Debug)]
struct Case {
    acts: Vec<Act>,
    renders: Vec<Answer>,
    resizes: Vec<Answer>,
    restores: Vec<Answer>,
    releases: Vec<Answer>,
    /// Stop the executor right after the last act instead of waiting for what
    /// it owes.
    stops_at_once: bool,
}

/// A lifecycle command on its way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Queued {
    Attach,
    Release,
    Restore(SurfaceGeneration),
    Detach,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Sent {
    n: u64,
    generation: SurfaceGeneration,
}

/// A failure the record holds, as far as the owner treats them apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failed {
    Refused,
    Panicked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Settled {
    n: u64,
    status: FrameStatus,
    panicked: bool,
}

/// A call to the backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Call {
    Attach,
    Resize(DeviceSize),
    Render { in_full: bool },
    Release,
    Restore,
    Detach,
}

/// Where the thread stands in its turn.
#[derive(Clone, Debug, PartialEq, Eq)]
enum At {
    /// Taking lifecycle commands.
    Commands,
    /// It found their queue empty.
    Emptied,
    /// It took a size or a frame, called the backend, and has not written what
    /// came of it into the record.
    Drawn(TurnRecord),
    Stopped,
}

/// What a turn is to write into the record.
#[derive(Clone, Debug, PartialEq, Eq)]
struct TurnRecord {
    /// The size the backend answered, and the generation the size came with.
    size: Option<(SlotSize, SurfaceGeneration)>,
    frame: Option<(u64, FrameStatus)>,
    loss: Answer,
    failure: Option<Failed>,
}

/// One state the executor may be in.
#[derive(Clone, Debug, PartialEq, Eq)]
struct State {
    at: At,
    queue: VecDeque<Queued>,
    // The record.
    phase: SlotPhase,
    waiting: Option<Sent>,
    is_shown_next: Option<bool>,
    in_flight: u32,
    pending_releases: u32,
    pending_restores: u32,
    generation: SurfaceGeneration,
    surface: SurfaceState,
    size: SlotSize,
    settled: Vec<Settled>,
    failure: Option<Failed>,
    is_marked: bool,
    // What only the thread knows.
    applied: SurfaceGeneration,
    is_shown: bool,
    owes_full: bool,
    // What it asked the backend; an answer is read by how many came before.
    calls: Vec<Call>,
}

impl State {
    fn attaching(generation: SurfaceGeneration, size: DeviceSize) -> Self {
        Self {
            at: At::Commands,
            queue: VecDeque::from([Queued::Attach]),
            phase: SlotPhase::Attaching,
            waiting: None,
            is_shown_next: None,
            in_flight: 0,
            pending_releases: 0,
            pending_restores: 0,
            generation,
            surface: SurfaceState::Attached,
            size: SlotSize::Applied(size),
            settled: Vec::new(),
            failure: None,
            is_marked: false,
            applied: generation,
            is_shown: true,
            owes_full: true,
            calls: Vec::new(),
        }
    }

    /// The thread's next step nobody outside sees, if it has one.
    fn next(mut self, case: &Case) -> Option<Self> {
        match std::mem::replace(&mut self.at, At::Commands) {
            At::Commands => match self.queue.pop_front() {
                Some(command) => self.obey(command, case),
                None if self.phase == SlotPhase::Attached => self.at = At::Emptied,
                None => return None,
            },
            At::Emptied => self.turn(case),
            At::Drawn(turn_record) => self.record(turn_record),
            At::Stopped => return None,
        }
        Some(self)
    }

    fn obey(&mut self, command: Queued, case: &Case) {
        match command {
            Queued::Attach => {
                self.calls.push(Call::Attach);
                self.phase = SlotPhase::Attached;
            }
            Queued::Release => {
                let answer = self.ask(Call::Release, &case.releases);
                self.owes_full = true;
                self.pending_releases -= 1;
                if answer == Answer::Panics {
                    self.fail(Failed::Panicked);
                }
            }
            Queued::Restore(generation) => self.restore(generation, case),
            Queued::Detach => self.take_down(None),
        }
    }

    fn restore(&mut self, generation: SurfaceGeneration, case: &Case) {
        let answer = self.ask(Call::Restore, &case.restores);
        self.owes_full = true;
        self.pending_restores -= 1;
        // A restore sent after this one speaks for the surface, and so does a
        // release: the owner wants none until it restores one.
        if self.pending_restores == 0 {
            if self.surface != SurfaceState::Released {
                self.surface = match answer {
                    Answer::Refused => SurfaceState::Rejected,
                    Answer::Panics => SurfaceState::NeedsRestore,
                    _ => SurfaceState::Attached,
                };
            }
            if let Answer::OverLimit(side) = answer
                && self.size == SlotSize::Applied(square(side))
            {
                self.size = SlotSize::Refused(square(side));
            }
        }
        // Frames are drawn for the newest generation alone, and only at a size
        // the backend took.
        if self.generation == generation && self.size.is_settled() {
            self.applied = generation;
        }
        match answer {
            Answer::Panics => self.fail(Failed::Panicked),
            Answer::Refused | Answer::OverLimit(_) => self.fail(Failed::Refused),
            _ => {}
        }
    }

    /// Take what the record holds and call the backend for it.
    fn turn(&mut self, case: &Case) {
        // What waits behind a restore on its way is for the surface it brings.
        let is_restoring = self.pending_restores > 0;
        let sent = if is_restoring || self.settled.len() >= RING {
            None
        } else {
            self.waiting.take()
        };
        let mut failure = None;
        let mut size = None;
        if let Some(is_shown) = self.is_shown_next.take() {
            self.owes_full |= is_shown && !self.is_shown;
            self.is_shown = is_shown;
        }
        if let SlotSize::Pending(asked) = self.size
            && !is_restoring
        {
            let answer = self.ask(Call::Resize(asked), &case.resizes);
            match answer {
                Answer::Panics => failure = Some(Failed::Panicked),
                Answer::Refused => failure = Some(Failed::Refused),
                Answer::OverLimit(side) => {
                    failure = Some(Failed::Refused);
                    if square(side) == asked {
                        size = Some((SlotSize::Refused(asked), self.generation));
                    }
                }
                _ => {
                    self.applied = self.generation;
                    self.owes_full = true;
                    size = Some((SlotSize::Applied(asked), self.generation));
                }
            }
        }
        let mut loss = Answer::Done;
        let frame = sent.map(|sent| {
            let status = if !self.is_shown {
                self.owes_full = true;
                FrameStatus::NotShown
            } else if sent.generation != self.applied {
                self.owes_full = true;
                FrameStatus::SurfaceStale
            } else {
                let in_full = self.owes_full;
                loss = self.ask(Call::Render { in_full }, &case.renders);
                self.owes_full = match loss {
                    Answer::Done => false,
                    Answer::NoDamage => in_full,
                    _ => true,
                };
                match loss {
                    Answer::Done => FrameStatus::Presented,
                    Answer::NoDamage => FrameStatus::NoPresent,
                    Answer::Lost => FrameStatus::SurfaceStale,
                    Answer::Dropped => FrameStatus::NotShown,
                    Answer::Panics => {
                        failure = Some(Failed::Panicked);
                        FrameStatus::Retry
                    }
                    Answer::Refused | Answer::OverLimit(_) => FrameStatus::Failed,
                }
            };
            (sent.n, status)
        });
        if frame.is_some() || size.is_some() || failure.is_some() {
            self.at = At::Drawn(TurnRecord {
                size,
                frame,
                loss,
                failure,
            });
        }
    }

    fn record(&mut self, turn_record: TurnRecord) {
        // An answer to a size counts while no newer generation was sent.
        if let Some((size, generation)) = turn_record.size
            && generation == self.generation
        {
            self.size = size;
        }
        if matches!(turn_record.loss, Answer::Lost | Answer::Dropped) {
            self.generation = self.generation.next();
            if self.size.is_settled() {
                self.applied = self.generation;
            }
        }
        if turn_record.loss == Answer::Dropped
            && !matches!(
                self.surface,
                SurfaceState::Released | SurfaceState::Restoring
            )
        {
            self.surface = SurfaceState::NeedsRestore;
        }
        if let Some(failure) = turn_record.failure {
            self.fail(failure);
        }
        if let Some((n, status)) = turn_record.frame {
            self.settle(n, status);
        }
    }

    /// Hold a failure: the first, or the first panic in place of a refusal.
    fn fail(&mut self, failure: Failed) {
        self.is_marked |= failure == Failed::Panicked;
        if self.failure.is_none() || failure == Failed::Panicked {
            self.failure = Some(failure);
        }
    }

    fn settle(&mut self, n: u64, status: FrameStatus) {
        self.in_flight -= 1;
        self.settled.push(Settled {
            n,
            status,
            panicked: std::mem::take(&mut self.is_marked),
        });
    }

    /// The slot goes, its waiting frame settled with `status` or, at a detach,
    /// gone with it.
    fn take_down(&mut self, status: Option<FrameStatus>) {
        if self.phase == SlotPhase::Attached {
            self.calls.push(Call::Detach);
        }
        if let Some(sent) = self.waiting.take()
            && let Some(status) = status
        {
            self.settle(sent.n, status);
        }
        self.phase = SlotPhase::Detached;
        self.in_flight = 0;
    }

    /// The executor stops here, if it may.
    fn stop(mut self) -> Option<Self> {
        if matches!(self.at, At::Drawn(_)) {
            return None;
        }
        self.at = At::Stopped;
        if self.queue.contains(&Queued::Detach) && !self.queue.contains(&Queued::Attach) {
            self.take_down(None);
        } else if self.phase != SlotPhase::Detached {
            self.take_down(Some(FrameStatus::Failed));
        }
        self.queue.clear();
        Some(self)
    }

    /// Note a call, and read its scripted answer.
    fn ask(&mut self, call: Call, script: &[Answer]) -> Answer {
        let is_alike =
            |made: &&Call| std::mem::discriminant(*made) == std::mem::discriminant(&call);
        let made = self.calls.iter().filter(is_alike).count();
        self.calls.push(call);
        script.get(made).copied().unwrap_or(Answer::Done)
    }

    /// Whether the thread may stand here when the backend was asked `made`. A turn takes the size
    /// and the frame out of the record before it calls for them, so its calls may be yet to come.
    fn is_asked_by(&self, made: &[Call]) -> bool {
        made.starts_with(&self.calls)
            || matches!(self.at, At::Drawn(_)) && self.calls.starts_with(made)
    }

    fn is_read_as(&self, record: &SlotStatus) -> bool {
        self.phase == record.phase
            && self.in_flight == record.in_flight
            && self.pending_releases == record.pending_releases
            && self.settled.len() == record.undrained
            && self.generation == record.required_generation
            && self.surface == record.surface.state
            && self.size == record.surface.size
    }
}

fn square(side: i32) -> DeviceSize {
    DeviceSize::new(side, side)
}

/// Every state the executor may be in, by what its owner did and read.
struct Followed<'a> {
    case: &'a Case,
    states: Vec<State>,
}

impl Followed<'_> {
    /// The states from which `sees` answers one, once the thread took any
    /// number of steps: what the owner does or reads now, of the states it may
    /// do or read it in.
    ///
    /// `made` is what the backend was asked by now. A state that asked for anything else is not the
    /// executor's, and dropping it as it is met keeps the states few: each size or restore sent
    /// behind another otherwise doubles the orders in which the thread may have taken them.
    #[track_caller]
    fn sees(
        &mut self,
        made: &[Call],
        what: &dyn std::fmt::Debug,
        sees: impl Fn(State) -> Option<State>,
    ) {
        let mut reached = std::mem::take(&mut self.states);
        let mut at = 0;
        while let Some(state) = reached.get(at) {
            if let Some(next) = state.clone().next(self.case)
                && next.is_asked_by(made)
                && !reached.contains(&next)
            {
                reached.push(next);
            }
            at += 1;
        }
        for state in &reached {
            if let Some(after) = sees(state.clone())
                && !self.states.contains(&after)
            {
                self.states.push(after);
            }
        }
        assert!(
            !self.states.is_empty(),
            "the model allows no such thing as {what:?}; it may be in one of {reached:#?}"
        );
        assert!(
            self.states.len() <= MOST_STATES,
            "{} states are left after {what:?}: the model tells too few of them apart",
            self.states.len()
        );
    }
}

/// The states the cases have to come to between them.
#[derive(Clone)]
struct Reached {
    held_back: Goal,
    crowded: Goal,
    in_part: Goal,
    repainted: Goal,
    dropped: Goal,
    unsure: Goal,
    marked: Goal,
    stopped_short: Goal,
    detached_short: Goal,
}

/// The owner's side of a run.
struct Run<'a> {
    owner: Owner,
    window: super::raster_schedules::Window,
    model: Followed<'a>,
    surfaces: SurfaceFactory,
    drawn: u64,
    is_detached: bool,
    reached: &'a Reached,
}

impl<'a> Run<'a> {
    fn start(case: &'a Case, reached: &'a Reached) -> Self {
        let owner = Owner::start(None);
        for answer in &case.renders {
            owner.backend.script_render(answer.scripted());
        }
        for answer in &case.resizes {
            owner.backend.script_resize(answer.scripted());
        }
        for answer in &case.restores {
            owner.backend.script_restore(answer.scripted());
        }
        for answer in &case.releases {
            owner.backend.script_release(answer.scripted());
        }
        let window = owner.open(1);
        let model = Followed {
            case,
            states: vec![State::attaching(window.at.generation, square(8))],
        };
        Self {
            owner,
            window,
            model,
            surfaces: noop_surface_factory(Arc::new(FakeDisplay)),
            drawn: 0,
            is_detached: false,
            reached,
        }
    }

    fn act(&mut self, act: Act) {
        match act {
            Act::Drain => return self.drain(),
            Act::Look => return self.look(),
            Act::Await => return self.wait(),
            _ => {}
        }
        let command = self.command(act);
        let answer = self.owner.sender.send(command);
        if self.is_detached {
            assert!(
                matches!(answer, Err(RasterSendError::StaleSlot(_))),
                "a detached slot takes nothing: {act:?} answered {answer:?}"
            );
            return;
        }
        let receipt = answer.unwrap_or_else(|refused| panic!("{act:?}: {refused:?}"));
        if let SendOutcome::Configured(generation) = receipt {
            self.window.at.generation = generation;
        }
        let sent = Sent {
            n: self.drawn,
            generation: self.window.at.generation,
        };
        let calls = self.calls();
        self.model.sees(&calls, &(act, receipt), |state| {
            after(state, act, sent, receipt)
        });
        self.is_detached = matches!(act, Act::Detach);
    }

    fn command(&mut self, act: Act) -> RasterCommand {
        let slot = self.window.at.slot;
        let change = |change| RasterCommand::Configure { slot, change };
        match act {
            Act::Draw => {
                self.drawn += 1;
                frame(self.window.at, self.drawn)
            }
            Act::Size(side) => change(SlotChange::Size(square(side))),
            Act::Show(true) => change(SlotChange::Visibility(SlotVisibility::Shown)),
            Act::Show(false) => change(SlotChange::Visibility(SlotVisibility::Hidden)),
            Act::Release => RasterCommand::Release { slot },
            Act::Restore => RasterCommand::Restore {
                slot,
                surface: self.surface(),
            },
            Act::Detach => RasterCommand::Detach { slot },
            Act::Drain | Act::Look | Act::Await => {
                unreachable!("BUG: the owner sends nothing to read")
            }
        }
    }

    fn surface(&self) -> PendingSurface {
        self.surfaces
            .create(Arc::new(FakeWindow::new(7)))
            .expect("the no-op backend makes a surface for any window")
    }

    fn drain(&mut self) {
        let mut outcomes = Vec::new();
        let slot = self.window.at.slot;
        let failure = (self.owner.sender).drain_outcomes_and_failure(slot, &mut outcomes);
        let failure = failure.map(|failure| match failure {
            SlotFailure::Panicked(_) => Failed::Panicked,
            _ => Failed::Refused,
        });
        let settled: Vec<_> = outcomes
            .iter()
            .map(|outcome: &RasterOutcome| Settled {
                n: (1..=self.drawn)
                    .find(|n| epoch(*n) == outcome.epoch)
                    .expect("a settled frame was sent"),
                status: outcome.status,
                panicked: outcome.panicked,
            })
            .collect();
        (self.reached.marked).reach_if(settled.iter().any(|frame| frame.panicked));
        let calls = self.calls();
        self.model.sees(&calls, &(&settled, failure), |mut state| {
            let is_read = state.settled == settled && state.failure == failure;
            is_read.then(|| {
                state.settled.clear();
                state.failure = None;
                state.is_marked = false;
                state
            })
        });
    }

    fn look(&mut self) {
        let record = self.record();
        let calls = self.calls();
        self.model.sees(&calls, &record, |state| {
            state.is_read_as(&record).then_some(state)
        });
        self.window.at.generation = record.required_generation;
        (self.reached.unsure).reach_if(self.model.states.len() > 1);
        let waits = |state: &State| state.waiting.is_some() && state.pending_restores > 0;
        (self.reached.held_back).reach_if(self.model.states.iter().all(waits));
        (self.reached.crowded).reach_if(record.undrained == RING && record.in_flight > 0);
        (self.reached.dropped).reach_if(record.surface.state == SurfaceState::NeedsRestore);
    }

    /// Wait until the executor wakes the owner, unless nothing it does without
    /// the owner would.
    fn wait(&self) {
        let record = self.record();
        if !self.is_detached && record.in_flight > 0 && record.undrained < RING {
            self.owner.woken.take();
        }
    }

    fn record(&self) -> SlotStatus {
        (self.owner.sender)
            .slot_status(self.window.at.slot)
            .expect("the owner holds the slot until it mints another")
    }

    /// What the backend was asked so far.
    fn calls(&self) -> Vec<Call> {
        (self.owner.backend.calls().iter())
            .filter_map(called)
            .collect()
    }

    /// Read until the executor owes nothing, woken by it alone.
    fn finish(&mut self) {
        loop {
            self.look();
            let is_owed = !self.is_detached && self.record().in_flight > 0;
            self.drain();
            if !is_owed {
                return;
            }
            self.owner.woken.take();
        }
    }

    fn stop(mut self) {
        let owed = self.record().in_flight > 0;
        (self.reached.stopped_short).reach_if(owed && !self.is_detached);
        (self.reached.detached_short).reach_if(owed && self.is_detached);
        assert_eq!(self.owner.handle.shutdown(NEVER_UP), Ok(()));
        let calls = self.calls();
        self.model.sees(&calls, &"a stop", State::stop);
        self.look();
        self.drain();
        (self.reached.in_part).reach_if(calls.contains(&Call::Render { in_full: false }));
        self.reached.repainted.reach_if(
            (calls.iter().position(|call| *call == Call::Release))
                .is_some_and(|at| calls[at..].contains(&Call::Render { in_full: true })),
        );
        self.model.sees(&calls, &calls, |state| {
            (state.calls == calls).then_some(state)
        });
    }
}

/// `state` once the owner sent `act`, if it answers with `receipt`.
fn after(mut state: State, act: Act, sent: Sent, receipt: SendOutcome) -> Option<State> {
    let expected = match act {
        Act::Draw => {
            if let Some(replaced) = state.waiting.replace(sent) {
                SendOutcome::Replaced(epoch(replaced.n))
            } else {
                state.in_flight += 1;
                SendOutcome::Accepted
            }
        }
        Act::Size(side) => {
            state.size = SlotSize::Pending(square(side));
            state.generation = state.generation.next();
            SendOutcome::Configured(state.generation)
        }
        Act::Show(is_shown) => {
            state.is_shown_next = Some(is_shown);
            SendOutcome::Accepted
        }
        Act::Release => {
            state.surface = SurfaceState::Released;
            state.pending_releases += 1;
            state.queue.push_back(Queued::Release);
            SendOutcome::Accepted
        }
        Act::Restore => {
            state.surface = SurfaceState::Restoring;
            state.pending_restores += 1;
            state.generation = state.generation.next();
            state.queue.push_back(Queued::Restore(state.generation));
            SendOutcome::Configured(state.generation)
        }
        Act::Detach => {
            state.queue.push_back(Queued::Detach);
            SendOutcome::Accepted
        }
        Act::Drain | Act::Look | Act::Await => unreachable!("BUG: the owner sends nothing to read"),
    };
    (expected == receipt).then_some(state)
}

/// The calls the model speaks of.
fn called(call: &SlotCall) -> Option<Call> {
    Some(match *call {
        SlotCall::Attach(..) => Call::Attach,
        SlotCall::Resize(_, size) => Call::Resize(size),
        SlotCall::Render(_, damage) => Call::Render {
            in_full: matches!(damage, DamageRegion::Full(_)),
        },
        SlotCall::Release(_) => Call::Release,
        SlotCall::Restore(_) => Call::Restore,
        SlotCall::Detach(_) => Call::Detach,
        _ => return None,
    })
}

fn cases() -> impl Strategy<Value = Case> {
    let side = || prop_oneof![Just(8), Just(16)];
    let act = prop_oneof![
        6 => Just(Act::Draw),
        2 => side().prop_map(Act::Size),
        2 => any::<bool>().prop_map(Act::Show),
        1 => Just(Act::Release),
        2 => Just(Act::Restore),
        4 => Just(Act::Await),
        1 => Just(Act::Drain),
        2 => Just(Act::Look),
    ];
    let render = prop_oneof![
        6 => Just(Answer::Done),
        1 => Just(Answer::NoDamage),
        1 => Just(Answer::Lost),
        1 => Just(Answer::Dropped),
        1 => Just(Answer::Refused),
        1 => Just(Answer::Panics),
    ];
    let configure = || {
        prop_oneof![
            3 => Just(Answer::Done),
            1 => Just(Answer::Refused),
            1 => side().prop_map(Answer::OverLimit),
            1 => Just(Answer::Panics),
        ]
    };
    (
        vec(act, 1..20),
        vec(render, 0..6),
        vec(configure(), 0..3),
        vec(configure(), 0..3),
        vec(prop_oneof![Just(Answer::Done), Just(Answer::Panics)], 0..3),
        proptest::option::weighted(0.25, 0..20_usize),
        any::<bool>(),
    )
        .prop_map(
            |(mut acts, renders, resizes, restores, releases, detach, stops_at_once)| {
                if let Some(at) = detach {
                    acts.insert(at.min(acts.len()), Act::Detach);
                }
                Case {
                    acts,
                    renders,
                    resizes,
                    restores,
                    releases,
                    stops_at_once,
                }
            },
        )
}

/// What the owner is told, and what the backend is asked, is what the model
/// allows, whatever the owner sends, however the backend answers and in
/// whatever order the threads meet.
///
/// Red-check: each of these fails it with a case of two to eleven acts.
///
/// Take a frame in `InboxBatch::from` while a restore is on its way.
/// ```diff
/// src/executor/turn.rs
/// -        let frame = if !restoring && has_room {
/// +        let frame = if has_room {
/// ```
/// Write an answer over a newer size in `SizeAnswer::commit`.
/// ```diff
/// src/executor/turn.rs
/// -        if state.generation == self.generation {
/// +        if true {
/// ```
/// Owe no full repaint in `RasterExecutor::release`.
/// ```diff
/// src/executor.rs
/// -        held.owe_full(RESET);
///          let mut caught = FirstPanic::new();
/// ```
/// Count the release as answered before its failure is held.
/// ```diff
/// src/executor.rs
///              state.pending_releases = state.pending_releases.saturating_sub(1);
/// +            drop(state);
/// +            let mut state = held.inbox.lock();
///              let extra = failure.and_then(|failure| state.hold_failure(failure));
/// ```
/// Keep the mark of a panic in `RasterSender::drain` past the owner's taking of it.
/// ```diff
/// src/executor/sender.rs
///          let failure = if take {
/// -            state.panicked = false;
/// ```
#[test]
fn the_executor_does_what_its_model_allows() {
    let goals = Goals::new();
    let reached = Reached {
        unsure: goals.must("the owner's reading left several states possible"),
        held_back: goals.must("a frame waited for the surface of a restore"),
        crowded: goals.must("a frame waited for the owner to read the settlements"),
        in_part: goals.must("a frame was painted by its damage alone"),
        dropped: goals.must("the owner read that its surface was dropped"),
        repainted: goals.must("a frame was painted in full after a release"),
        marked: goals.must("a settlement carried the mark of a panic"),
        stopped_short: goals.must("a stop came with frames unanswered"),
        detached_short: goals.must("a stop came with a detach on its way and frames unanswered"),
    };
    // Every command changes what the thread may take next, and nothing is read between them.
    let crowd = Case {
        acts: [Act::Size(8), Act::Restore].repeat(10),
        renders: vec![],
        resizes: vec![Answer::Refused, Answer::Panics],
        restores: vec![Answer::Refused, Answer::Panics],
        releases: vec![],
        stops_at_once: false,
    };
    follow(&crowd, &reached);
    proptest!(ProptestConfig::with_cases(CASES), |(case in cases())| {
        follow(&case, &reached);
    });
}

/// Runs `case` in several orders of the threads, the model beside it.
fn follow(case: &Case, reached: &Reached) {
    let (case, reached) = (case.clone(), reached.clone());
    Schedules::new(ORDERS).run(move || {
        let mut run = Run::start(&case, &reached);
        for act in &case.acts {
            run.act(*act);
        }
        if !case.stops_at_once {
            run.finish();
        }
        run.stop();
    });
}
