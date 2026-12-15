//! Synthetic input an agent injects (`input.inject`, `input.release_actions`, and the gestures it answers
//! on the synthetic path; ADR-0288 §9, ADR-0400 §2): the action sequence lowered once by
//! [`crate::input_lowering`] into the events the window takes, played at frame boundaries through
//! the entry native input takes ([`UiRuntime::handle_input_on`]), and what the window's driver
//! lease holds.
//!
//! An injection plays the plan's ticks in order, on the plan's timeline: a tick starts at a frame
//! boundary, each of its inputs goes out at the first boundary at or past its offset in the tick
//! (stamped with the instant the plan gives it), and the tick lasts until its end. The next tick
//! starts at the first boundary at or past that end, unless the ending tick started or delivered an
//! input at that boundary: each tick has a boundary of its own, a boundary delivers the inputs of
//! one tick, and so a release follows a move by a frame at least. The answer waits for the frame
//! after the last tick, so `ran` means the window has presented what the input did. A window runs
//! one injection at a time, in the order they came.
//!
//! What an injection leaves held (a contact down, a button or a key pressed) is a hold of the
//! window's driver lease ([`flui_view::dev_agent::WindowLease`], ADR-0421) and stays held across
//! injections, as the platform's input would. The scroll or trackpad gesture it leaves under way
//! (a trackpad gesture begun, the scroll gesture a wheel opened with a phase and has not closed)
//! is the agent's device's, one for the window, which carries one at a time ([`AgentDevice`],
//! ADR-0410). `input.release_actions`, or the lease going, lets go: the gesture under way is
//! taken back when a source of this lease began it or when the release cancels a contact
//! (a pointer's cancel withdraws the device's streams in the window), cancelled in each stream
//! the window was told of (a trackpad's pan-zoom and its phased scroll, a wheel's scroll
//! gesture); then contacts are cancelled, never lifted (a lift could click), then keys come up,
//! the latest first.
//!
//! An act's input is a gesture whole, which presses and lets go of what it presses: when it stops
//! before its last tick (its act's promise ran out, or a tick could not be delivered), what it
//! pressed and still holds is let go at once: a contact it put down is cancelled as above, a button
//! it pressed on a contact the lease already held down is released with the contact left down, and
//! its keys come up. What the lease held before it started stays held, button by button, but for
//! the scroll or trackpad gesture under way when a contact is cancelled: a pointer's cancel
//! withdraws the device's streams in the window, so the gesture is taken back ahead of it. So the
//! lease's next gesture through the same source presses again, as it would on a fresh lease. A
//! key the lease held as an act's input started is the earlier step's: the act neither presses
//! nor releases it, so a chord naming a key an earlier injection left down sends no second press
//! (ADR-0400 §2). `input.inject` composes no gesture: what it leaves held, stopped or not, stays
//! with its lease, and pressing a key it holds repeats it.

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use flui_foundation::panic::FirstPanic;
use flui_interaction::ids::InputSurface;
use flui_platform::input::keyboard::{Code, Key, KeyEvent, KeyState};
use flui_platform::input::pointer::{
    ButtonChange, CancelReason, PointerButton, PointerButtons, PointerCancel, PointerEvent,
    PointerRelease,
};
use flui_platform::{EventTime, PlatformInput};
use flui_protocol::{
    act::ActOutcome, act::Effect, act::EffectKind, act::JournalSpan, input::ActionSequence,
    input::InputPath, input::PointerDevice, input::Released, session::WindowHolds,
    snapshot::Snapshot, tree::ElementRef,
};
use flui_semantics::TreeSnapshot;
use flui_view::__runtime::LeaseId;
use web_time::Instant;

use super::UiRuntime;
use super::agent::{AgentError, ReadingOwed, ReplySender, send_reply};
use super::agent_held::Pass;
use super::input::InputOrigin;
use crate::input_lowering::{
    self, AgentDevice, Held, Input, Script, Source, Step, Tick, modifiers_of, sample,
};
use crate::presentation::PresentationState;

/// The most injections and releases a window keeps queued; past it, a new one answers `busy`.
const MAX_QUEUED: usize = 64;

/// The most planned inputs the injections a window keeps queued hold together, a move's steps
/// each counted; past it, a new one answers `busy`. Twice what one plan holds
/// ([`flui_protocol::input::MAX_INPUTS`]), so a whole plan queues behind another.
const MAX_QUEUED_INPUTS: usize = 2 * flui_protocol::input::MAX_INPUTS;

/// `sequence` lowered ([`input_lowering::lower`]) into the input this window takes, refused as
/// the agent answers a refusal.
///
/// # Errors
///
/// `invalid_argument` for a sequence the plan refuses (its bounds and ranges, named in the
/// message) or whose keys or composition the window cannot deliver as asked; `not_supported` for
/// a source or an input this build does not know.
pub(super) fn lower(sequence: &ActionSequence) -> Result<Script, AgentError> {
    input_lowering::lower(sequence).map_err(AgentError::from)
}

/// The pointer devices `input.inject` delivers, as the agent's hello lists them: each one
/// [`input_lowering::pointer_kind`] maps.
pub(crate) fn injected_pointers() -> Vec<PointerDevice> {
    PointerDevice::ALL
        .iter()
        .copied()
        .filter(|device| input_lowering::pointer_kind(*device).is_ok())
        .collect()
}

/// What a window's driver lease holds, and the injections and releases it is running.
#[derive(Default)]
pub(crate) struct AgentInput {
    leases: BTreeMap<LeaseId, Held>,
    /// Run in order, the front one at each frame boundary.
    jobs: VecDeque<Job>,
    /// The agent's one device in the window, which its leases share: the pointer ids it has
    /// handed out, and the scroll or trackpad gesture it has under way.
    device: AgentDevice,
    /// How many injections the window has queued: the next one's id.
    injections: u64,
    /// How many frame boundaries the window's work has seen, the current one included.
    boundaries: u64,
    /// The asks of what a lease holds (`session.holds`) that wait for the lease's input work,
    /// in the order they came. See [`HoldsAsk`].
    asks: Vec<HoldsAsk>,
}

/// An ask of what a lease holds (`session.holds`, ADR-0421 §6), answered once the lease has no
/// job queued or playing here and no act held in the window ([`UiRuntime::answer_holds_asks`]):
/// the answer follows what every call the lease sent before it did, not only that the calls
/// arrived. Its conversation sends nothing after it until it is answered or its deadline passes,
/// so the work it waits for is the work queued before it, and an act it waited for that turns
/// actionable queues its input before the act is let go.
pub(crate) struct HoldsAsk {
    lease: LeaseId,
    reply: ReplySender<WindowHolds>,
}

impl HoldsAsk {
    /// An ask of what `lease` holds, answered at `reply`.
    pub(super) fn new(lease: LeaseId, reply: ReplySender<WindowHolds>) -> Self {
        Self { lease, reply }
    }

    /// The lease it asks of.
    pub(super) fn lease(&self) -> LeaseId {
        self.lease
    }

    /// Answer it `answer`; a failure is turned into the protocol's error for its window.
    pub(super) fn answer(self, answer: Result<WindowHolds, AgentError>) {
        send_reply(&self.reply, None, answer);
    }
}

/// Whether `input` presses or releases a key `kept` holds: a key the lease held as an act's
/// input started is the earlier step's, so the act neither presses nor releases it.
fn is_kept_key(input: &Input, kept: Option<&HeldMark>) -> bool {
    matches!(input, Input::Key { key, .. } if kept.is_some_and(|kept| kept.keys.contains(key)))
}

/// What only a lease does with the input it holds: let go of it all, mark it as an act starts,
/// and let go of what the act pressed since.
impl Held {
    /// Let go of everything held, stamped `time`: the scroll or trackpad gesture `device` has
    /// under way taken back, then each contact cancelled, the latest first, then each key up,
    /// the latest first. The input, and how many contacts, gestures and keys it let go.
    ///
    /// The gesture is taken back when a source of this lease began it, and whoever began it
    /// when a contact is cancelled here, since that cancel withdraws it in the window; only one
    /// this lease began is counted.
    fn let_go(self, device: &mut AgentDevice, time: EventTime) -> (Vec<PlatformInput>, Released) {
        let mut batch = Vec::new();
        let mut released = Released::default();
        let own = device.gesture_is_of(&self);
        let cancels = self
            .pointers
            .iter()
            .any(|contact| contact.buttons != PointerButtons::NONE);
        if own || cancels {
            device.take_back(time, &mut batch);
        }
        released.gestures = u32::from(own);
        for contact in self.pointers.iter().rev() {
            if contact.buttons != PointerButtons::NONE {
                batch.push(PlatformInput::Pointer(PointerEvent::Cancel(
                    PointerCancel::new(contact.info(), time, CancelReason::Platform),
                )));
                released.pointers = released.pointers.saturating_add(1);
            }
        }
        let mut keys = self.keys;
        while let Some(key) = keys.pop() {
            batch.push(PlatformInput::Keyboard(
                KeyEvent::new(KeyState::Up, key, Code::Unidentified, time)
                    .with_modifiers(modifiers_of(&keys)),
            ));
            released.keys = released.keys.saturating_add(1);
        }
        (batch, released)
    }

    /// What it holds now of an act's input with `sources`, taken as that input starts: the
    /// buttons each contact of those sources holds, and the keys held. An act's input is a
    /// gesture the agent composes of pointers and keys, so no trackpad gesture is its own.
    fn mark(&self, sources: &[Source]) -> HeldMark {
        HeldMark {
            pressed: self
                .pointers
                .iter()
                .filter(|contact| {
                    contact.buttons != PointerButtons::NONE
                        && sources.iter().any(|source| source.name == contact.source)
                })
                .map(|contact| (contact.source.clone(), contact.buttons))
                .collect::<Vec<(String, PointerButtons)>>(),
            keys: self.keys.clone(),
        }
    }

    /// Let go of what was pressed since `before` was taken, stamped `time`, as [`Self::let_go`]
    /// does, the latest first: each contact of `sources` that went down since is cancelled, and a
    /// contact `before` held down keeps the buttons it held, each button pressed on it since
    /// released by a button change (the contact stays down, so nothing lifts it); then each key
    /// pressed since goes up. What `before` held stays held, but for the scroll or trackpad
    /// gesture `device` has under way when a contact is cancelled whole, which is taken back
    /// ahead of the cancel that withdraws it in the window.
    fn let_go_since(
        &mut self,
        device: &mut AgentDevice,
        before: &HeldMark,
        sources: &[Source],
        time: EventTime,
    ) -> Vec<PlatformInput> {
        let mut batch = Vec::new();
        // Whether a contact was cancelled whole.
        let mut cancelled = false;
        for contact in self.pointers.iter_mut().rev() {
            let ours = sources.iter().any(|source| source.name == contact.source);
            if !ours || contact.buttons == PointerButtons::NONE {
                continue;
            }
            let held = before
                .pressed
                .iter()
                .find(|(source, _)| *source == contact.source)
                .map_or(PointerButtons::NONE, |(_, buttons)| *buttons);
            let at = contact.at.map(|at| sample(time, at, None));
            match at {
                Some(Ok(at)) if held != PointerButtons::NONE => {
                    let pressed: Vec<PointerButton> = contact
                        .buttons
                        .iter()
                        .filter(|button| !held.contains(*button))
                        .collect::<Vec<PointerButton>>();
                    for button in pressed.into_iter().rev() {
                        let release =
                            PointerRelease::new(contact.info(), button, contact.buttons, at)
                                .with_modifiers(modifiers_of(&self.keys));
                        contact.buttons = contact.buttons.without(button);
                        batch.push(PlatformInput::Pointer(PointerEvent::ButtonChange(
                            ButtonChange::Released(release),
                        )));
                    }
                }
                // Down since, or (never, for a contact a button holds down) at no point the
                // window takes: cancelled whole.
                _ => {
                    cancelled = true;
                    contact.buttons = PointerButtons::NONE;
                    batch.push(PlatformInput::Pointer(PointerEvent::Cancel(
                        PointerCancel::new(contact.info(), time, CancelReason::Platform),
                    )));
                }
            }
        }
        if cancelled {
            // A pointer of the device was cancelled: the gesture the device has under way is
            // taken back ahead of it, as a pointer's own cancel does ([`Held::step`]).
            let mut ahead = Vec::new();
            device.take_back(time, &mut ahead);
            ahead.append(&mut batch);
            batch = ahead;
        }
        let mut at = self.keys.len();
        while at > 0 {
            at -= 1;
            if before.keys.contains(&self.keys[at]) {
                continue;
            }
            let key = self.keys.remove(at);
            batch.push(PlatformInput::Keyboard(
                KeyEvent::new(KeyState::Up, key, Code::Unidentified, time)
                    .with_modifiers(modifiers_of(&self.keys)),
            ));
        }
        batch
    }
}

/// What a lease held as an act's input started: the buttons each contact of that input's sources
/// held, by source, and the keys held. See [`Held::let_go_since`].
struct HeldMark {
    pressed: Vec<(String, PointerButtons)>,
    keys: Vec<Key>,
}

enum Job {
    Inject(Box<Injection>),
    Release {
        lease: LeaseId,
        reply: ReplySender<Released>,
    },
}

impl Job {
    fn lease(&self) -> LeaseId {
        match self {
            Self::Inject(injection) => injection.lease,
            Self::Release { lease, .. } => *lease,
        }
    }
}

/// One injection the window is playing: an `input.inject`, or a gesture's input.
struct Injection {
    /// Which of the window's injections it is.
    id: u64,
    lease: LeaseId,
    script: Script,
    /// The tick under way, while its inputs and its time last.
    current: Option<Running>,
    /// How many ticks it had.
    total: usize,
    /// The element a gesture aimed at, which its answer names.
    element: Option<ElementRef>,
    snapshot: Snapshot,
    before: Option<TreeSnapshot>,
    reply: ReplySender<ActOutcome>,
    /// The window's journal entries its ticks so far made.
    observed: Option<JournalSpan>,
    /// The deadline of the act that queued it, and how long its script takes to play
    /// ([`Script::plays_within`]); `None` for `input.inject`. See [`Injection::expiry`].
    deadline: Option<(Instant, Duration)>,
    /// What its lease held as its first tick started, for an act's input: what it let go of if it
    /// stops before its last tick ([`Held::let_go_since`]). `None` before it starts, and always
    /// for `input.inject`.
    held_before: Option<HeldMark>,
    /// Whether an event of it reached the window: a tick that stops part of the way has sent the
    /// inputs ahead of the one that stopped it, so the ticks that went out in full do not say
    /// alone whether the window saw anything of it.
    sent: bool,
}

impl Injection {
    /// Whether one of its ticks has started.
    fn started(&self) -> bool {
        self.current.is_some() || self.script.len() != self.total
    }

    /// The ticks that went out in full.
    fn played(&self) -> usize {
        self.total
            .saturating_sub(self.script.len())
            .saturating_sub(usize::from(self.current.is_some()))
    }

    /// The answer it gets when `failure` stops it before its last tick: the failure alone when
    /// nothing of it went out, and otherwise the failure with how many of its ticks went out in
    /// full, none included: the tick that stopped may have sent inputs ahead of the one that
    /// stopped it.
    fn stopped_by(&self, failure: AgentError) -> AgentError {
        let played = self.played();
        if played == 0 && !self.sent {
            return failure;
        }
        AgentError::InputPartial {
            failure: Box::new(failure),
            played: u32::try_from(played).unwrap_or(u32::MAX),
            total: u32::try_from(self.total).unwrap_or(u32::MAX),
        }
    }

    /// The answer an act's input gets at `now` if its act's promise has run out (ADR-0288 §4):
    /// none of its ticks started by the act's deadline, or, under way by then, it has not ended
    /// within its play time past it. `None` while it may still play, and always for input whose
    /// asker bounds its own reply (`input.inject`).
    fn expiry(&self, now: Instant) -> Option<AgentError> {
        let (deadline, plays) = self.deadline?;
        if !self.started() {
            return (now >= deadline).then_some(AgentError::InputTimedOut);
        }
        let ends_by = deadline.checked_add(plays).unwrap_or(deadline);
        if now < ends_by {
            return None;
        }
        Some(self.stopped_by(AgentError::InputTimedOut))
    }

    /// It stops before its last tick: what an act's input pressed through `held` and still holds is
    /// let go, stamped `time`; nothing for `input.inject`, whose held input stays with its lease.
    fn let_go_pressed(
        &self,
        held: &mut Held,
        device: &mut AgentDevice,
        time: EventTime,
    ) -> Vec<PlatformInput> {
        self.held_before
            .as_ref()
            .map_or_default(|before| held.let_go_since(device, before, self.script.sources(), time))
    }

    /// The instant [`Self::expiry`] next answers it at.
    fn expires_at(&self) -> Option<Instant> {
        let (deadline, plays) = self.deadline?;
        Some(if self.started() {
            deadline.checked_add(plays).unwrap_or(deadline)
        } else {
            deadline
        })
    }
}

/// A tick whose inputs or time are still running.
struct Running {
    started: Instant,
    /// The frame boundary it started at.
    boundary: u64,
    lasts: Duration,
    /// Its inputs not yet out.
    steps: VecDeque<Step>,
}

/// Which of a window's injections one is, as [`UiRuntime::queue_injection`] queued it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct InjectionId(u64);

/// What an injection of a script is asked with.
pub(super) struct Injecting {
    /// The lease it goes through.
    pub(super) lease: LeaseId,
    /// Its input.
    pub(super) script: Script,
    /// The element a gesture aimed at, which the answer names.
    pub(super) element: Option<ElementRef>,
    /// The reading the answer carries.
    pub(super) snapshot: Snapshot,
    /// The tree the input starts on, for a delta.
    pub(super) before: Option<TreeSnapshot>,
    /// The deadline of the act that queues it, on the presentation's clock; `None` for
    /// `input.inject`, whose asker bounds its own reply. See [`UiRuntime::expire_act_input`].
    pub(super) deadline: Option<Instant>,
}

impl AgentInput {
    /// Queue `injecting`.
    ///
    /// # Errors
    ///
    /// `busy`, with the reply back, when the window already has [`MAX_QUEUED`] jobs, or its
    /// queued injections and this one would hold more than [`MAX_QUEUED_INPUTS`] inputs.
    fn inject(
        &mut self,
        injecting: Injecting,
        reply: ReplySender<ActOutcome>,
    ) -> Result<InjectionId, ReplySender<ActOutcome>> {
        let queued_inputs = self
            .jobs
            .iter()
            .map(|job| match job {
                Job::Inject(injection) => injection.script.inputs(),
                Job::Release { .. } => 0,
            })
            .fold(injecting.script.inputs(), usize::saturating_add);
        if self.jobs.len() >= MAX_QUEUED || queued_inputs > MAX_QUEUED_INPUTS {
            return Err(reply);
        }
        let Injecting {
            lease,
            script,
            element,
            snapshot,
            before,
            deadline,
        } = injecting;
        let total = script.len();
        let deadline = deadline.map(|deadline| (deadline, script.plays_within()));
        self.injections = self
            .injections
            .checked_add(1)
            .expect("BUG: a window queues fewer than 2^64 injections");
        self.jobs.push_back(Job::Inject(Box::new(Injection {
            id: self.injections,
            lease,
            script,
            current: None,
            total,
            element,
            snapshot,
            before,
            reply,
            observed: None,
            deadline,
            held_before: None,
            sent: false,
        })));
        Ok(InjectionId(self.injections))
    }

    /// Take off the queue every act's input whose promise ran out by `now`
    /// ([`Injection::expiry`]), each with the answer it gets, and the input that lets go of what
    /// one under way pressed and still holds, stamped `time` ([`Injection::let_go_pressed`]):
    /// nothing else of any of them goes out after this.
    fn expire(
        &mut self,
        now: Instant,
        time: EventTime,
    ) -> (
        Vec<PlatformInput>,
        Vec<(ReplySender<ActOutcome>, AgentError)>,
    ) {
        let mut batch = Vec::new();
        let mut expired = Vec::new();
        let mut at = 0;
        while at < self.jobs.len() {
            let answer = match &self.jobs[at] {
                Job::Inject(injection) => injection.expiry(now),
                Job::Release { .. } => None,
            };
            let Some(answer) = answer else {
                at += 1;
                continue;
            };
            let Some(Job::Inject(injection)) = self.jobs.remove(at) else {
                unreachable!("BUG: the job just read is an injection");
            };
            if let Some(held) = self.leases.get_mut(&injection.lease) {
                batch.extend(injection.let_go_pressed(held, &mut self.device, time));
            }
            expired.push((injection.reply, answer));
        }
        (batch, expired)
    }

    /// The earliest instant an act's queued input is answered at if it has not played by then.
    fn next_deadline(&self) -> Option<Instant> {
        self.jobs
            .iter()
            .filter_map(|job| match job {
                Job::Inject(injection) => injection.expires_at(),
                Job::Release { .. } => None,
            })
            .min()
    }

    /// Take injection `id` off the queue if none of its ticks has started, to be dropped unsent
    /// once the queue is let go: nothing of it goes out. An injection already under way, or
    /// gone, stays as it is.
    fn withdraw(&mut self, id: InjectionId) -> Option<Job> {
        let at = self.jobs.iter().position(|job| match job {
            Job::Inject(injection) => {
                injection.id == id.0
                    && injection.current.is_none()
                    && injection.script.len() == injection.total
            }
            Job::Release { .. } => false,
        })?;
        self.jobs.remove(at)
    }

    /// Queue `input.release_actions` through `lease`, behind the work already queued.
    ///
    /// # Errors
    ///
    /// The reply back when the window already has [`MAX_QUEUED`] jobs.
    pub(super) fn release(
        &mut self,
        lease: LeaseId,
        reply: ReplySender<Released>,
    ) -> Result<(), ReplySender<Released>> {
        if self.jobs.len() >= MAX_QUEUED {
            return Err(reply);
        }
        self.jobs.push_back(Job::Release { lease, reply });
        Ok(())
    }

    /// Whether `lease` has a job queued or playing.
    pub(super) fn has_work_of(&self, lease: LeaseId) -> bool {
        self.jobs.iter().any(|job| job.lease() == lease)
    }

    /// Keep `ask` until its lease's work is done; the asks nobody awaits any more are let go
    /// first.
    ///
    /// # Errors
    ///
    /// The ask back when the window already keeps [`MAX_QUEUED`] of them.
    pub(super) fn ask_holds(&mut self, ask: HoldsAsk) -> Result<(), HoldsAsk> {
        self.asks.retain(|ask| ask.reply.is_awaited());
        if self.asks.len() >= MAX_QUEUED {
            return Err(ask);
        }
        self.asks.push(ask);
        Ok(())
    }

    /// The asks whose lease has no job here and of which `holds_acts` says it holds no act, in
    /// the order they came, taken out to be answered; the asks nobody awaits any more are let
    /// go.
    pub(super) fn take_answerable(
        &mut self,
        holds_acts: impl Fn(LeaseId) -> bool,
    ) -> Vec<HoldsAsk> {
        let (ready, waiting): (Vec<HoldsAsk>, Vec<HoldsAsk>) = std::mem::take(&mut self.asks)
            .into_iter()
            .filter(|ask| ask.reply.is_awaited())
            .partition(|ask| !self.has_work_of(ask.lease) && !holds_acts(ask.lease));
        self.asks = waiting;
        ready
    }

    /// Whether any lease holds input here (an entry is kept from its first press until its end)
    /// or has work queued.
    #[cfg(test)]
    pub(super) fn holds_any(&self) -> bool {
        !self.jobs.is_empty() || !self.leases.is_empty() || !self.asks.is_empty()
    }

    /// The window closed: every queued job and ask, to be answered that it is gone.
    pub(crate) fn abandon(&mut self) -> Vec<Abandoned> {
        self.leases.clear();
        let asks = std::mem::take(&mut self.asks);
        self.jobs
            .drain(..)
            .map(Abandoned::from)
            .chain(asks.into_iter().map(Abandoned::Holds))
            .collect()
    }

    /// The journal entries in `span` came of injection `id`'s tick, if it is still under way.
    fn observe(&mut self, id: u64, span: Option<JournalSpan>) {
        if let Some(Job::Inject(injection)) = self.jobs.front_mut()
            && injection.id == id
        {
            injection.observed = widen(injection.observed, span);
        }
    }

    /// A frame boundary begins: the number it has among the boundaries the window's work saw.
    fn begin_boundary(&mut self) -> u64 {
        self.boundaries = self.boundaries.saturating_add(1);
        self.boundaries
    }

    /// The next step of the window's work at frame boundary `boundary`, at `now`; an input is
    /// stamped with the instant `stamp` gives the moment the plan puts it at.
    fn turn(&mut self, boundary: u64, now: Instant, stamp: &dyn Fn(Instant) -> EventTime) -> Turn {
        let Self {
            leases,
            jobs,
            device,
            ..
        } = self;
        let Some(front) = jobs.front_mut() else {
            return Turn::Idle;
        };
        let injection = match front {
            Job::Inject(injection) => injection,
            Job::Release { lease, .. } => {
                let lease = *lease;
                let Some(Job::Release { reply, .. }) = jobs.pop_front() else {
                    unreachable!("BUG: the front job is a release");
                };
                let (batch, released) = leases
                    .remove(&lease)
                    .map_or_else(Default::default, |held| held.let_go(device, stamp(now)));
                return Turn::Released(batch, released, reply);
            }
        };
        let held = leases.entry(injection.lease).or_default();
        // An act's input starts at its first turn: what the lease holds then is not its own.
        if injection.deadline.is_some() && injection.held_before.is_none() {
            injection.held_before = Some(held.mark(injection.script.sources()));
        }
        let mut batch = Vec::new();
        // Whether this boundary delivered an input of the running tick: a boundary delivers the
        // inputs of one tick at most, so the next tick waits for the next boundary.
        let mut delivered = false;
        loop {
            if let Some(running) = &mut injection.current {
                let elapsed = now.saturating_duration_since(running.started);
                while let Some(step) = running.steps.pop_front_if(|step| step.after <= elapsed) {
                    delivered = true;
                    let time = stamp(
                        running
                            .started
                            .checked_add(step.after)
                            .unwrap_or(running.started),
                    );
                    if is_kept_key(&step.input, injection.held_before.as_ref()) {
                        continue;
                    }
                    let made = batch.len();
                    if let Err(error) = held.step(
                        device,
                        injection.script.sources(),
                        step.input,
                        time,
                        &mut batch,
                    ) {
                        batch.extend(injection.let_go_pressed(held, &mut self.device, time));
                        return Self::failed(jobs, batch, AgentError::from(error));
                    }
                    injection.sent |= batch.len() > made;
                }
                if !running.steps.is_empty() || elapsed < running.lasts {
                    return Turn::Sent(batch, injection.id);
                }
                let started_here = running.boundary == boundary;
                injection.current = None;
                if started_here || delivered {
                    // Each tick has a boundary of its own, and a boundary delivers the inputs
                    // of one tick: the next starts at the next one.
                    break;
                }
            }
            let Some(Tick { steps, lasts }) = injection.script.pop_tick() else {
                break;
            };
            injection.current = Some(Running {
                started: now,
                boundary,
                lasts,
                steps: VecDeque::from(steps),
            });
        }
        if !injection.script.is_empty() {
            return Turn::Sent(batch, injection.id);
        }
        let Some(Job::Inject(injection)) = jobs.pop_front() else {
            unreachable!("BUG: the front job is an injection");
        };
        Turn::Played(batch, injection)
    }

    /// The front injection stopped at `error` in the tick under way, after making `batch` (with
    /// what an act's input pressed let go at its end): the ticks before it went out in full, and
    /// it is neither in the script nor running any more.
    fn failed(jobs: &mut VecDeque<Job>, batch: Vec<PlatformInput>, error: AgentError) -> Turn {
        let Some(Job::Inject(injection)) = jobs.pop_front() else {
            unreachable!("BUG: the front job is an injection");
        };
        Turn::Failed(batch, injection.stopped_by(error), injection.reply)
    }

    /// The lease went: what it holds is let go, stamped `time`, and its queued work, a
    /// half-played injection included, and its asks of what it holds are taken off the queue to
    /// be answered that the lease was released.
    fn forget(&mut self, lease: LeaseId, time: EventTime) -> (Vec<PlatformInput>, Vec<Abandoned>) {
        let (dropped, kept): (VecDeque<Job>, VecDeque<Job>) = std::mem::take(&mut self.jobs)
            .into_iter()
            .partition(|job| job.lease() == lease);
        self.jobs = kept;
        let (asked, waiting): (Vec<HoldsAsk>, Vec<HoldsAsk>) = std::mem::take(&mut self.asks)
            .into_iter()
            .partition(|ask| ask.lease == lease);
        self.asks = waiting;
        let batch = self
            .leases
            .remove(&lease)
            .map_or_default(|held| held.let_go(&mut self.device, time).0);
        let abandoned = dropped
            .into_iter()
            .map(Abandoned::from)
            .chain(asked.into_iter().map(Abandoned::Holds))
            .collect::<Vec<Abandoned>>();
        (batch, abandoned)
    }

    /// What lease `lease` holds, as `session.holds` names it (ADR-0421 §6): the sources with a
    /// contact down or a button pressed, the earliest down first, which its release cancels; the
    /// keys pressed, the earliest first; and whether a gesture one of its sources began is under
    /// way.
    pub(super) fn held_by(&self, lease: LeaseId) -> HeldInput {
        let Some(held) = self.leases.get(&lease) else {
            return HeldInput::default();
        };
        let Held { pointers, keys } = held;
        HeldInput {
            pointers: pointers
                .iter()
                .filter(|contact| contact.buttons != PointerButtons::NONE)
                .map(|contact| contact.source.clone())
                .collect(),
            keys: keys.iter().map(input_lowering::key_name).collect(),
            gesture: self.device.gesture_is_of(held),
        }
    }
}

/// The input one lease holds in its window, by the names its sequences gave it.
#[derive(Debug, Default)]
pub(super) struct HeldInput {
    /// The sources with a contact down or a button pressed.
    pub(super) pointers: Vec<String>,
    /// The keys pressed.
    pub(super) keys: Vec<String>,
    /// Whether a scroll or trackpad gesture one of its sources began is under way.
    pub(super) gesture: bool,
}

/// A queued job or ask that will not run, to be answered why.
pub(crate) enum Abandoned {
    Inject(ReplySender<ActOutcome>),
    Release(ReplySender<Released>),
    Holds(HoldsAsk),
}

impl From<Job> for Abandoned {
    fn from(job: Job) -> Self {
        match job {
            Job::Inject(injection) => Self::Inject(injection.reply),
            Job::Release { reply, .. } => Self::Release(reply),
        }
    }
}

impl Abandoned {
    /// Answer that the window has gone.
    pub(crate) fn answer(self) {
        self.refuse(|| AgentError::PresentationGone);
    }

    /// Answer that the lease it was asked through was released first.
    fn lease_ended(self) {
        self.refuse(|| AgentError::LeaseEnded);
    }

    fn refuse(self, error: impl FnOnce() -> AgentError) {
        match self {
            Self::Inject(reply) => send_reply(&reply, None, Err(error())),
            Self::Release(reply) => send_reply(&reply, None, Err(error())),
            Self::Holds(ask) => ask.answer(Err(error())),
        }
    }
}

/// What one frame boundary's turn of a window's work came to.
enum Turn {
    /// Nothing is queued.
    Idle,
    /// Input injection `id` sends; the window waits for its next frame boundary.
    Sent(Vec<PlatformInput>, u64),
    /// A release let its lease's input go: send it, answer, and take the next job.
    Released(Vec<PlatformInput>, Released, ReplySender<Released>),
    /// The injection played its last tick: send its input, and answer once a frame has passed.
    Played(Vec<PlatformInput>, Box<Injection>),
    /// The injection cannot go on: send what it made, answer its failure
    /// ([`Injection::stopped_by`]), and take the next job.
    Failed(Vec<PlatformInput>, AgentError, ReplySender<ActOutcome>),
}

impl UiRuntime {
    /// Queue `injecting` in `state`'s window, after asking for the frame whose boundary starts
    /// it: the injection, or `None` when the queue was full and `reply` was answered `busy`.
    ///
    /// The frame is asked for first. Its wake reaches the platform, user code, and one that
    /// panics has queued nothing, so the containment that answers the panic answers what
    /// happened; the wake reads none of the agent's state, and the redraw marks it sets are
    /// durable whichever way it returns.
    pub(super) fn queue_injection(
        &self,
        state: &PresentationState,
        injecting: Injecting,
        reply: ReplySender<ActOutcome>,
    ) -> Option<InjectionId> {
        self.request_redraw_for(state);
        let queued = state.agent_input.borrow_mut().inject(injecting, reply);
        match queued {
            Ok(id) => Some(id),
            Err(reply) => {
                send_reply(&reply, None, Err(AgentError::InputQueueFull));
                None
            }
        }
    }

    /// Queue `input.release_actions` through `lease` in `state`'s window, after asking for the frame
    /// that plays it, as [`Self::queue_injection`] does.
    pub(super) fn queue_release(
        &self,
        state: &PresentationState,
        lease: LeaseId,
        reply: ReplySender<Released>,
    ) {
        self.request_redraw_for(state);
        let queued = state.agent_input.borrow_mut().release(lease, reply);
        if let Err(reply) = queued {
            send_reply(&reply, None, Err(AgentError::InputQueueFull));
        }
    }

    /// Answer `ask` in `state`'s window now when its lease has no input job queued or playing
    /// and no act held there, and otherwise keep it until the last of them is done
    /// ([`Self::answer_holds_asks`]); `busy` when the window keeps as many asks as it may.
    pub(super) fn ask_lease_holds(&self, state: &PresentationState, ask: HoldsAsk) {
        let lease = ask.lease();
        let waits = state.agent_acts.borrow().holds_for(lease)
            || state.agent_input.borrow().has_work_of(lease);
        if !waits {
            let answer = self.lease_holds(state.id(), lease);
            ask.answer(answer.ok_or(AgentError::LeaseEnded));
            return;
        }
        let kept = state.agent_input.borrow_mut().ask_holds(ask);
        if let Err(ask) = kept {
            ask.answer(Err(AgentError::InputQueueFull));
        }
    }

    /// Answer, in every window, each ask of what a lease holds whose lease no longer has an input
    /// job queued or playing or an act held, from the lease's record and the input it holds now.
    /// Each answer wakes its asker, contained, after the window's state is let go; the first panic
    /// continues once every answer is sent.
    pub(super) fn answer_holds_asks(&self) {
        let mut first = FirstPanic::new();
        for state in self.presentations.iter() {
            let ready = {
                let acts = state.agent_acts.borrow();
                state
                    .agent_input
                    .borrow_mut()
                    .take_answerable(|lease| acts.holds_for(lease))
            };
            for ask in ready {
                let answer = self.lease_holds(state.id(), ask.lease());
                first.contain(|| ask.answer(answer.ok_or(AgentError::LeaseEnded)));
            }
        }
        first.resume();
    }

    /// Advance every window's injections at a frame boundary at `now`: a running tick's inputs
    /// due by now go out, a tick that has lasted its time ends, and the next one starts, at most
    /// one per window per boundary; then the asks of what a lease holds whose lease's work is
    /// done are answered. A panic in the app's handler of injected input continues once every
    /// window has had its turn; the first is kept.
    pub(super) fn advance_agent_input(&self, now: Instant) {
        let mut first = FirstPanic::new();
        for state in self.presentations.iter() {
            first.contain(|| self.advance_window_input(state, now));
        }
        // After the boundary's input went on: what could start at it has.
        first.contain(|| self.expire_act_input(Pass::Boundary));
        // After the jobs that ended at this boundary left the queue: an ask of what a lease holds
        // that waited for them reads what they did.
        first.contain(|| self.answer_holds_asks());
        first.resume();
    }

    /// Answer every act's queued input whose act's promise has run out, on each presentation's
    /// clock (ADR-0400 §2), in the windows `pass` answers: none of its ticks started by the act's
    /// deadline (`timeout`, nothing played), or under way then and not ended within its play time
    /// past it (`timeout`, with the ticks played). What one under way pressed and still holds is
    /// let go first, as its input; each answer runs contained, after the queue is let go and that
    /// input went out; the first panic continues once every window's are sent.
    ///
    /// Run at a frame boundary after its input went on, and at an owner turn without a frame
    /// after the acts whose deadline passed were attempted, in a window that draws no frame
    /// ([`super::agent_held::Frameless`]), so the input a last attempt queued on a frame starts on
    /// that frame, and a window that draws no frame answers its acts at their deadline whatever
    /// they queued ([`Self::next_act_input_deadline`] wakes the owner then).
    pub(super) fn expire_act_input(&self, pass: Pass) {
        let time = self.event_time_at(flui_foundation::MonotonicClock::now(&self.clock));
        let mut first = FirstPanic::new();
        for state in self.presentations.iter() {
            if !pass.answers(self, state) {
                continue;
            }
            let now = state.clock().now();
            let (batch, expired) = state.agent_input.borrow_mut().expire(now, time);
            // What an input under way pressed is let go before it is answered, a handler's panic
            // included: the answer says the act is over.
            let mut sent = self.send_agent_input(state, batch);
            for (reply, answer) in expired {
                sent.panic.contain(|| send_reply(&reply, None, Err(answer)));
            }
            first.absorb(sent.panic);
        }
        first.resume();
    }

    /// The earliest instant [`Self::expire_act_input`] answers an act's queued input at, in
    /// `state`'s window, on its clock.
    pub(super) fn next_act_input_deadline(state: &PresentationState) -> Option<Instant> {
        state.agent_input.borrow().next_deadline()
    }

    fn advance_window_input(&self, state: &PresentationState, now: Instant) {
        let stamp = |instant: Instant| self.event_time_at(instant);
        let boundary = state.agent_input.borrow_mut().begin_boundary();
        loop {
            // Taken with the window's input borrowed; no app code runs until it is let go.
            let turn = state.agent_input.borrow_mut().turn(boundary, now, &stamp);
            match turn {
                Turn::Idle => return,
                Turn::Sent(batch, id) => {
                    // The tick's input left the queue with this turn: it goes out before the
                    // wake that asks for the next boundary, and a wake that panics loses none.
                    let mut sent = self.send_agent_input(state, batch);
                    state.agent_input.borrow_mut().observe(id, sent.observed);
                    sent.panic.contain(|| self.request_redraw_for(state));
                    sent.resume();
                    return;
                }
                Turn::Released(batch, released, reply) => {
                    // Answered after its input went out, a panic in a handler included: the
                    // input was let go.
                    let mut sent = self.send_agent_input(state, batch);
                    sent.panic
                        .contain(|| send_reply(&reply, None, Ok(released)));
                    sent.resume();
                }
                Turn::Played(batch, injection) => {
                    let Injection {
                        lease,
                        element,
                        snapshot,
                        before,
                        reply,
                        observed,
                        deadline,
                        ..
                    } = *injection;
                    let mut sent = self.send_agent_input(state, batch);
                    let mut outcome =
                        ActOutcome::new(InputPath::Synthetic, Effect::new(EffectKind::Ran));
                    outcome.element = element;
                    outcome.observed = widen(observed, sent.observed);
                    // Owed once the input has gone out, a handler's panic included: the answer
                    // waits for the frame after it, which shows what the input did. The window
                    // is still open, since closing one takes the runtime mutably. Parking wakes
                    // the platform, so it runs behind a handler's panic, which stays first. An
                    // act's reading is still owed by the end of the act's promise, the same
                    // instant its input had to end by, whether or not the window draws.
                    let owed = ReadingOwed::new(outcome, snapshot, before);
                    let act_ends = deadline
                        .map(|(deadline, plays)| deadline.checked_add(plays).unwrap_or(deadline));
                    self.park_act_read(state, owed, lease, act_ends, reply, &mut sent.panic);
                    sent.resume();
                    return;
                }
                Turn::Failed(batch, error, reply) => {
                    let mut sent = self.send_agent_input(state, batch);
                    sent.panic.contain(|| send_reply(&reply, None, Err(error)));
                    sent.resume();
                }
            }
        }
    }

    /// Send injected `batch` to `state`'s window, each input contained: a handler that panics
    /// does not keep the rest from going out. What went out made the journal entries it says, and
    /// its first panic continues once the caller has answered for it.
    #[must_use = "the first panic is resumed with `SentInput::resume`"]
    fn send_agent_input(&self, state: &PresentationState, batch: Vec<PlatformInput>) -> SentInput {
        let before = super::agent_journal::last_seq(state);
        let mut first = FirstPanic::new();
        for input in batch {
            first.contain(|| {
                self.handle_input_from(state.id(), InputSurface::Window, input, InputOrigin::Agent);
            });
        }
        let after = super::agent_journal::last_seq(state);
        SentInput {
            observed: (after > before).then(|| JournalSpan {
                from: before.saturating_add(1),
                to: after,
            }),
            panic: first,
        }
    }

    /// Let go what driver lease `lease` held in `state`'s window, the latest press first, and
    /// answer the injections queued and the acts held through it `gone`: its holder has gone.
    /// The first panic of a handler or an answer's wake is returned, after the last answer.
    pub(super) fn release_lease_input(
        &self,
        state: &PresentationState,
        lease: LeaseId,
    ) -> FirstPanic {
        let mut first = FirstPanic::new();
        first.contain(|| self.release_agent_lease(state, lease));
        first
    }

    /// Release what `lease` holds in `state`'s window, and drop the work queued and the acts
    /// held through it: its holder has gone.
    fn release_agent_lease(&self, state: &PresentationState, lease: LeaseId) {
        let time = self.event_time_at(flui_foundation::MonotonicClock::now(&self.clock));
        let (batch, dropped) = state.agent_input.borrow_mut().forget(lease, time);
        let held = state
            .agent_acts
            .borrow_mut()
            .forget(std::slice::from_ref(&lease));
        let mut sent = self.send_agent_input(state, batch);
        // An answer wakes its asker, user code: they go after the input is let go, and before a
        // panic continues.
        sent.panic
            .absorb(super::deliver_each(dropped, Abandoned::lease_ended));
        sent.panic.absorb(super::deliver_each(
            held,
            super::agent_held::HeldAct::lease_ended,
        ));
        sent.resume();
    }
}

/// Take injection `id` off `state`'s queue if none of its ticks has started: whether it was. Its
/// answer is dropped unsent, after the queue is let go.
pub(super) fn withdraw(state: &PresentationState, id: InjectionId) -> bool {
    let withdrawn = state.agent_input.borrow_mut().withdraw(id);
    let was = withdrawn.is_some();
    drop(withdrawn);
    was
}

/// What sending one batch of injected input came to.
struct SentInput {
    /// The window's journal entries it made.
    observed: Option<JournalSpan>,
    /// The first panic of a handler it reached, and of what its caller ran after it.
    panic: FirstPanic,
}

impl SentInput {
    /// Continue the first panic, if a handler panicked.
    fn resume(self) {
        self.panic.resume();
    }
}

/// The span covering both `a` and `b`.
pub(super) fn widen(a: Option<JournalSpan>, b: Option<JournalSpan>) -> Option<JournalSpan> {
    match (a, b) {
        (Some(a), Some(b)) => Some(JournalSpan {
            from: a.from.min(b.from),
            to: a.to.max(b.to),
        }),
        (a, b) => a.or(b),
    }
}
