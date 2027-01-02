//! A window's leases (ADR-0421 §1, §2): the one record of what each development client holds in
//! the window, kept on the owner thread.
//!
//! A lease is asked for with `AgentWindow::lease` and admitted only by being delivered
//! ([`UiRuntime::open_lease`]): a lease whose asker went is taken out again in the same turn,
//! with no end queued. A window admits one driver lease and at most [`MAX_WINDOW_OBSERVERS`]
//! observers' leases, and a runtime at most [`MAX_RUNTIME_OBSERVERS`] observers' leases; whether
//! the driver's seat is free is read from the table, in the order the inbox gives.
//!
//! What a lease holds is read by the window, never restored: the clock runs at the driver
//! lease's rate while it holds one ([`DriverHolds::clock`]), and the build status drawn is the
//! window's one report, cleared by the end of the lease that set it ([`Leases::overlay`]). A
//! lease's end is a command sent with a place of its own outside the inbox's bound
//! ([`EndPlace`]), so it always has room, follows every call the lease sent and precedes every
//! command sent after it. The owner takes the lease out of the table first, then releases what it
//! held, each item contained, in the order [`release_lease`] states.
//!
//! Held input, its queued injections and the acts held for actionability stay in the window's
//! [`AgentInput`](super::AgentInput) and [`HeldActs`](super::HeldActs), keyed by the driver
//! lease that injected them: a window has one driver lease, so they have one holder, and the
//! release names them beside the fields of [`DriverHolds`].

pub(super) mod hold;

use std::num::{NonZeroU32, NonZeroU64};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use flui_animation::PlaybackRate;
use flui_foundation::IdMint;
use flui_foundation::PresentationId;
use flui_foundation::panic::{FirstPanic, catch, discard_payload, drop_contained};
use flui_protocol::emulation::EmulatedPreferences;
use flui_protocol::session::{ClientRole, WindowHolds};
use flui_protocol::tree::WindowId;
use flui_view::__runtime::{LeaseEnd, LeaseId, LeaseLines, Reply};
use flui_view::dev_agent::WindowLease;

pub(super) use hold::{InputThrough, Kind, LeaseHold};

use super::UiRuntime;
use super::agent::{AgentError, window_of};
use super::agent_events::Subscriber;
use super::agent_input::HeldInput;
use super::agent_perf::PerfSpan;
use super::agent_record::RecordingHold;
use super::commands::{UiCommand, UiCommandSender};
use super::{PendingActRead, PendingLayerRead, deliver_each};
use crate::presentation::{PresentationState, emulated};

/// The most observers' leases one window admits beside its driver's.
pub(crate) const MAX_WINDOW_OBSERVERS: usize = 7;

/// The most observers' leases one runtime admits over all its windows.
pub(crate) const MAX_RUNTIME_OBSERVERS: usize = 32;

/// The most recordings one lease holds.
pub(crate) const MAX_LEASE_RECORDINGS: usize = 4;

/// The most of a runtime's recordings observers' leases hold, so a driver's start finds a place.
pub(crate) const MAX_OBSERVER_RECORDINGS: usize = 6;

/// The most subscriptions one lease holds.
pub(crate) const MAX_LEASE_SUBSCRIPTIONS: usize = 16;

/// The most leases one runtime keeps an end's place for over all its windows: a lease is
/// admitted only while fewer are kept, and its place is kept until the owner takes its end or
/// spends the place unsent. The inbox is a channel of its capacity and this many places, so an
/// end always has room and a command's send allocates nothing.
pub(crate) const MAX_RUNTIME_LEASES: usize = 256;

/// The place a lease keeps for its end, outside the inbox's capacity, counted among the
/// runtime's [`MAX_RUNTIME_LEASES`] places until the owner takes the end or spends the place
/// unsent. The first of the lease's end ([`take`](Self::take)) and the owner's
/// [`spend`](Self::spend) (a close, a lease refused or undelivered, the place's drop) gets it;
/// every later one gets nothing.
#[derive(Debug)]
pub(crate) struct EndPlace {
    spent: AtomicBool,
    /// The runtime's count of the places kept, shared with its inbox.
    kept: Arc<AtomicUsize>,
}

/// The right to send one `AgentLeaseEnd`. Not `Clone`.
#[derive(Debug)]
pub(crate) struct EndPermit(pub(super) ());

impl EndPlace {
    /// A place kept in `kept`, which counts it already.
    pub(super) fn kept_in(kept: Arc<AtomicUsize>) -> Self {
        Self {
            spent: AtomicBool::new(false),
            kept,
        }
    }

    /// The place, the first time it is asked for: the owner gives it back when it takes the end.
    pub(crate) fn take(&self) -> Option<EndPermit> {
        (!self.spent.swap(true, Ordering::AcqRel)).then_some(EndPermit(()))
    }

    /// Spend the place without sending an end, giving it back: the owner's, for a lease it
    /// closed or could not deliver. A place taken for an end already is given back when the
    /// owner takes that end.
    pub(crate) fn spend(&self) {
        if !self.spent.swap(true, Ordering::AcqRel) {
            self.kept.fetch_sub(1, Ordering::AcqRel);
        }
    }

    fn is_spent(&self) -> bool {
        self.spent.load(Ordering::Acquire)
    }
}

/// A place dropped unspent, by a lease refused or undelivered on a path that did not spend it,
/// is given back rather than kept for an end nobody can send.
impl Drop for EndPlace {
    fn drop(&mut self) {
        self.spend();
    }
}

/// The runtime's end of one [`WindowLease`], which the lease's holder owns.
struct HeldEnd {
    place: Arc<EndPlace>,
    sender: UiCommandSender,
    presentation: PresentationId,
    lease: LeaseId,
}

impl LeaseEnd for HeldEnd {
    fn is_ended(&self) -> bool {
        self.place.is_spent()
    }

    fn end(self: Box<Self>) {
        let Self {
            place,
            sender,
            presentation,
            lease,
        } = *self;
        let Some(permit) = place.take() else {
            // The window's close ended it already.
            drop_contained(sender);
            return;
        };
        let command = UiCommand::AgentLeaseEnd {
            presentation_id: presentation,
            lease,
        };
        // A runtime that dropped answers `OwnerGone`: it holds nothing any more, and the command
        // carries nothing of the application's to destroy.
        if sender.send_end(permit, command).is_ok() {
            // The agent's transport never fails the code that woke it (ADR-0288 §3): a wake that
            // unwinds is traced and its payload discarded, and its ticket stays in the inbox's
            // wake debt, so the next ingress delivers it.
            if let Err(caught) = catch(|| sender.wake_owner()) {
                let payload = caught.into_payload();
                let _ = catch(|| {
                    tracing::error!(
                        panic = flui_foundation::panic::payload_text(&*payload),
                        "the wake after a development agent's lease end panicked; the end is queued"
                    );
                });
                discard_payload(payload);
            }
        }
        // The sender may be the last owner of the host's wake, whose destructor is the host's
        // code, and the lease may end while its holder's thread unwinds.
        drop_contained(sender);
    }

    fn withdraw(self: Box<Self>) {
        self.place.spend();
        drop_contained(self);
    }
}

/// One lease in a window's table: its id, its end place, its stream and what it holds.
pub(crate) struct Lease<H> {
    pub(super) id: LeaseId,
    end: Arc<EndPlace>,
    pub(super) lines: Arc<LeaseLines>,
    pub(super) holds: H,
}

/// What a lease that only observes can hold. It has no field for input or a clock rate: an
/// observer cannot hold either.
#[derive(Default)]
pub(crate) struct ObserverHolds {
    /// Its perf span, sampled at each frame until `perf.stop` or the lease's end.
    pub(super) span: Option<PerfSpan>,
    /// Its recordings, each with the summary its tap counts as it writes a row.
    pub(super) recordings: Vec<RecordingHold>,
    /// Its event subscriptions to the window.
    pub(super) subscriptions: Vec<Subscriber>,
}

/// What the window's one driver lease can hold: what an observer can, and a clock rate. Its
/// held input is the window's [`AgentInput`](super::AgentInput)'s, keyed by the lease.
#[derive(Default)]
pub(crate) struct DriverHolds {
    pub(super) observed: ObserverHolds,
    /// A rate of the animation clock other than the presentation's own, which the window runs
    /// at while the lease holds it.
    pub(super) clock: Option<PlaybackRate>,
    /// Whether it answers the window's dialogs in the system's place (ADR-0558 §2).
    pub(super) dialogs: bool,
    /// Whether it set the preferences the window emulates (ADR-0605); the window keeps which.
    pub(super) emulation: bool,
}

/// A lease taken out of its table, to be released.
enum ReleasedLease {
    Driver(Lease<DriverHolds>),
    Observer(Lease<ObserverHolds>),
}

/// A window's leases: the one record of who holds what in it. Owner thread only.
#[derive(Default)]
pub(crate) struct Leases {
    driver: Option<Lease<DriverHolds>>,
    observers: Vec<Lease<ObserverHolds>>,
    /// The lease whose report set the build status the window draws: a report sets it whichever
    /// lease set it before, and the end of the lease that set it clears it.
    overlay: Option<LeaseId>,
    /// The leases' ids, never reused within the window.
    ids: IdMint<NonZeroU64>,
    /// The numbers of the window's recordings and subscriptions, below 2^32 so a JSON reader
    /// that holds a double reads them exactly.
    numbers: IdMint<NonZeroU32>,
}

impl Leases {
    /// The role of lease `id`, while it is in the table.
    pub(super) fn role_of(&self, id: LeaseId) -> Option<ClientRole> {
        if self.driver.as_ref().is_some_and(|lease| lease.id == id) {
            return Some(ClientRole::Driver);
        }
        self.observers
            .iter()
            .any(|lease| lease.id == id)
            .then_some(ClientRole::Observer)
    }

    /// What lease `id` holds as an observer would, and its stream.
    fn observed_mut(&mut self, id: LeaseId) -> Option<(&mut ObserverHolds, &Arc<LeaseLines>)> {
        if let Some(lease) = self.driver.as_mut().filter(|lease| lease.id == id) {
            return Some((&mut lease.holds.observed, &lease.lines));
        }
        self.observers
            .iter_mut()
            .find(|lease| lease.id == id)
            .map(|lease| (&mut lease.holds, &lease.lines))
    }

    /// What the driver lease `id` holds, while it is the window's driver lease.
    fn driver_mut(&mut self, id: LeaseId) -> Option<&mut DriverHolds> {
        self.driver
            .as_mut()
            .filter(|lease| lease.id == id)
            .map(|lease| &mut lease.holds)
    }

    /// Whether the driver lease answers the window's dialogs.
    pub(super) fn answers_dialogs(&self) -> bool {
        (self.driver.as_ref()).is_some_and(|lease| lease.holds.dialogs)
    }

    /// What every lease holds as an observer would, with its stream.
    pub(super) fn each_observed(&self) -> impl Iterator<Item = (&ObserverHolds, &Arc<LeaseLines>)> {
        self.driver
            .iter()
            .map(|lease| (&lease.holds.observed, &lease.lines))
            .chain(
                self.observers
                    .iter()
                    .map(|lease| (&lease.holds, &lease.lines)),
            )
    }

    /// The recordings of lease `id`; none once it is out of the table.
    pub(super) fn recordings_of(&self, id: LeaseId) -> &[RecordingHold] {
        (self.driver.iter().filter(|lease| lease.id == id))
            .map(|lease| &lease.holds.observed)
            .chain((self.observers.iter().filter(|lease| lease.id == id)).map(|lease| &lease.holds))
            .next()
            .map_or(&[], |holds| &holds.recordings)
    }

    /// The perf span of every lease that holds one, to take the frame that has passed.
    pub(super) fn spans_mut(&mut self) -> impl Iterator<Item = &mut PerfSpan> {
        self.driver
            .iter_mut()
            .map(|lease| &mut lease.holds.observed)
            .chain(self.observers.iter_mut().map(|lease| &mut lease.holds))
            .filter_map(|holds| holds.span.as_mut())
    }

    /// What each observer's lease holds.
    pub(super) fn each_observer(&self) -> impl Iterator<Item = &ObserverHolds> {
        self.observers.iter().map(|lease| &lease.holds)
    }

    /// How many observers' leases the window holds.
    pub(super) fn observers(&self) -> usize {
        self.observers.len()
    }

    /// The next number of a recording or a subscription in the window.
    fn next_number(&self) -> Option<NonZeroU32> {
        self.numbers.next().ok()
    }

    /// What lease `id`'s record holds in `window`, every kind of [`DriverHolds`] and
    /// [`ObserverHolds`] named, and whether its report set the build status drawn; `None` once
    /// the lease is out of the table. Its held input is the window's input's, added by the
    /// caller.
    fn record_of(
        &self,
        id: LeaseId,
        window: WindowId,
        emulated: Option<EmulatedPreferences>,
    ) -> Option<WindowHolds> {
        let (observed, clock, dialogs, emulation) =
            if let Some(lease) = self.driver.as_ref().filter(|lease| lease.id == id) {
                let DriverHolds {
                    observed,
                    clock,
                    dialogs,
                    emulation,
                } = &lease.holds;
                (observed, *clock, *dialogs, *emulation)
            } else {
                let lease = self.observers.iter().find(|lease| lease.id == id)?;
                (&lease.holds, None, false, false)
            };
        let ObserverHolds {
            span,
            recordings,
            subscriptions,
        } = observed;
        let mut holds = WindowHolds::new(window);
        holds.clock_rate = clock.map(PlaybackRate::get);
        holds.span = span.is_some();
        holds.recordings = recordings.iter().map(RecordingHold::number).collect();
        holds.subscriptions = subscriptions.iter().map(Subscriber::number).collect();
        holds.build_status = self.overlay == Some(id);
        holds.dialogs = dialogs;
        holds.emulated = emulated.filter(|_| emulation);
        Some(holds)
    }

    /// Lease `id`, taken out of the table.
    fn take(&mut self, id: LeaseId) -> Option<ReleasedLease> {
        if self.driver.as_ref().is_some_and(|lease| lease.id == id) {
            return self.driver.take().map(ReleasedLease::Driver);
        }
        let at = self.observers.iter().position(|lease| lease.id == id)?;
        Some(ReleasedLease::Observer(self.observers.remove(at)))
    }

    /// Every lease, taken out of the table.
    fn take_all(&mut self) -> Vec<ReleasedLease> {
        self.driver
            .take()
            .map(ReleasedLease::Driver)
            .into_iter()
            .chain(self.observers.drain(..).map(ReleasedLease::Observer))
            .collect()
    }

    /// The window's next recording or subscription number is `last + 1`.
    #[cfg(test)]
    pub(super) fn number_after(&mut self, last: u64) {
        self.numbers = IdMint::starting_after(last);
    }

    /// Whether the table holds no lease and no lease's build status.
    #[cfg(test)]
    pub(super) fn is_vacant(&self) -> bool {
        self.driver.is_none() && self.observers.is_empty() && self.overlay.is_none()
    }

    /// Whether the end of lease `id` clears the build status: it set the report drawn.
    fn clears_overlay(&mut self, id: LeaseId) -> bool {
        let set = self.overlay == Some(id);
        if set {
            self.overlay = None;
        }
        set
    }
}

impl ReleasedLease {
    fn id(&self) -> LeaseId {
        match self {
            Self::Driver(lease) => lease.id,
            Self::Observer(lease) => lease.id,
        }
    }
}

/// A lease taken out of its table: what lets its input go. Only the end of a lease makes one.
pub(super) struct EndedLease(LeaseId);

impl EndedLease {
    pub(super) const fn id(&self) -> LeaseId {
        self.0
    }
}

/// How a lease came to end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ending {
    /// Its holder ended it: nobody reads its recordings' rows any more.
    Holder,
    /// The window closed: its readers may still be alive, and are answered.
    Close,
}

impl UiRuntime {
    /// The leases' table of `state`, run with `body`; `None` when no window of it was vended.
    pub(super) fn with_leases<R>(
        state: &PresentationState,
        body: impl FnOnce(&mut Leases) -> R,
    ) -> Option<R> {
        let slot = state.dev_agent.borrow();
        let slot = slot.as_ref()?;
        let mut leases = slot.leases.borrow_mut();
        Some(body(&mut leases))
    }

    /// How many observers' leases the runtime holds over all its windows.
    fn observer_leases(&self) -> usize {
        self.presentations
            .iter()
            .filter_map(|state| Self::with_leases(state, |leases| leases.observers()))
            .sum()
    }

    /// Admit a lease in `role` on `presentation` and deliver it through `reply`; a lease whose
    /// asker went is taken out again in this turn, with no end queued (ADR-0421 §2).
    pub(super) fn open_lease(
        &self,
        presentation: PresentationId,
        role: ClientRole,
        reply: Reply<WindowLease>,
    ) -> FirstPanic {
        let window = window_of(presentation);
        let mut first = FirstPanic::new();
        let admitted = self.admit_lease(presentation, role);
        let (lease, id) = match admitted {
            Ok(admitted) => admitted,
            Err(error) => {
                // The asker's waker is user code.
                first.contain(|| drop(reply.deliver(Err(error.into_error(window)))));
                return first;
            }
        };
        first.contain(|| {
            if let Err(Ok(undelivered)) = reply.deliver(Ok(lease)) {
                // Nobody took it: the lease was never admitted.
                if let Some(state) = self.presentations.get(presentation) {
                    drop(Self::with_leases(state, |leases| leases.take(id)));
                }
                flui_view::__runtime::withdraw_lease(undelivered);
            }
        });
        first
    }
    /// The lease admitted in `role` on `presentation`, put in its table, or why it is refused.
    fn admit_lease(
        &self,
        presentation: PresentationId,
        role: ClientRole,
    ) -> Result<(WindowLease, LeaseId), AgentError> {
        let state = self
            .presentations
            .get(presentation)
            .ok_or(AgentError::PresentationGone)?;
        if !role.is_driver() && self.observer_leases() >= MAX_RUNTIME_OBSERVERS {
            return Err(AgentError::TooManyLeases);
        }
        let slot = state.dev_agent.borrow();
        let slot = slot.as_ref().ok_or(AgentError::PresentationGone)?;
        let mut leases = slot.leases.borrow_mut();
        match role {
            ClientRole::Driver if leases.driver.is_some() => {
                return Err(AgentError::DriverSeatTaken);
            }
            ClientRole::Driver => {}
            _ if leases.observers.len() >= MAX_WINDOW_OBSERVERS => {
                return Err(AgentError::TooManyLeases);
            }
            _ => {}
        }
        // The end's place is kept last of the checks, so a refusal keeps none, and the id is
        // minted once nothing refuses the lease, so a refusal spends none.
        let end = slot
            .sender()
            .keep_end_place()
            .ok_or(AgentError::RuntimeLeasesFull)?;
        let Ok(id) = leases.ids.next().map(LeaseId::new) else {
            end.spend();
            return Err(AgentError::NumbersSpent { kind: "lease" });
        };
        let end = Arc::new(end);
        let lines = Arc::new(LeaseLines::default());
        let held_end = Box::new(HeldEnd {
            place: Arc::clone(&end),
            sender: slot.sender().clone(),
            presentation,
            lease: id,
        });
        let lease = flui_view::__runtime::window_lease(
            window_of(presentation),
            id,
            role,
            slot.port(),
            held_end,
            Arc::clone(&lines),
        );
        if role.is_driver() {
            leases.driver = Some(Lease {
                id,
                end,
                lines,
                holds: DriverHolds::default(),
            });
        } else {
            leases.observers.push(Lease {
                id,
                end,
                lines,
                holds: ObserverHolds::default(),
            });
        }
        Ok((lease, id))
    }

    /// What lease `lease` of `presentation` holds (`session.holds`, ADR-0421 §6): its record in
    /// the table, the input it holds in the window now, and whether input of its earlier calls
    /// is still to play there (a job queued or playing, or an act held). `None` once the lease is
    /// out of the table (its end or the window's close took it). Reads only; no code outside the
    /// runtime runs.
    pub(super) fn lease_holds(
        &self,
        presentation: PresentationId,
        lease: LeaseId,
    ) -> Option<WindowHolds> {
        let state = self.presentations.get(presentation)?;
        let window = window_of(presentation);
        let emulated = super::agent_emulation::emulated_wire(state);
        let mut holds =
            Self::with_leases(state, |leases| leases.record_of(lease, window, emulated))
                .flatten()?;
        let (held, queued) = {
            let input = state.agent_input.borrow();
            (input.held_by(lease), input.has_work_of(lease))
        };
        let HeldInput {
            pointers,
            keys,
            gesture,
        } = held;
        holds.pointers = pointers;
        holds.keys = keys;
        holds.gesture = gesture;
        holds.input_queued = queued || state.agent_acts.borrow().holds_for(lease);
        Some(holds)
    }

    /// End lease `lease` of `presentation`: it is taken out of the table, then everything it
    /// held is released in this owner turn. An end whose window closed first finds nothing.
    pub(super) fn end_lease(&self, presentation: PresentationId, lease: LeaseId) -> FirstPanic {
        let Some(state) = self.presentations.get(presentation) else {
            // The close ended it, and released what it held.
            return FirstPanic::new();
        };
        let Some(Some(released_lease)) = Self::with_leases(state, |leases| leases.take(lease))
        else {
            return FirstPanic::new();
        };
        release_lease(Some(self), state, released_lease, Ending::Holder)
    }

    /// `state` closes: every lease in it ends, before the jobs parked on the window are answered
    /// `gone`, so a reader finds each stream's last lines ahead of those answers. The leases are
    /// taken out of the table and their end places spent, so each reads ended and a later end
    /// sends nothing; each recording is offered the rows admitted for it and ends with its `end`
    /// row, each stream that selects it gets `window.closed`, and the stream ends. No code of the
    /// application runs here: the recordings' taps are the runtime's, and the application's taps
    /// are offered the same rows at their next pass.
    pub(super) fn end_leases_of(state: &PresentationState) -> FirstPanic {
        let released_leases = Self::with_leases(state, Leases::take_all).unwrap_or_default();
        let mut first = FirstPanic::new();
        for lease in released_leases {
            first.absorb(release_lease(None, state, lease, Ending::Close));
        }
        first
    }
}

/// Release what `released_lease` held, out of its table already, each item under one
/// [`FirstPanic`]: a handler of the app that panics on one keeps nothing else held, and the first
/// panic is returned after the last release.
///
/// The table is committed before any code it does not own runs (ADR-0287): the lease is out of
/// it, and on a holder's end the window's clock runs at its own rate again, the preferences are the
/// host's in place of the ones the lease emulated and the build status it set is cleared, before
/// anything else. Then, on a holder's end: a driver's held
/// input is let go, the latest press first, and the gesture under way, with its queued
/// injections and the acts asked through it answered `gone`; every request still parked through
/// the lease (a wait, a layer read) is answered `gone`, and a reading an action of it owes is
/// answered without it; a dialog the lease was to answer is shown by the system; the root's host
/// hears of the preferences. Then the span; each
/// recording, which on a close is offered its rows and
/// ends with its `end` row and on a holder's end goes with none, its reader gone with the holder;
/// on a close `window.closed` in a stream that selects it; each subscription; the stream's end
/// and its reader's wake; the frame demand the restored rate or the cleared status needs.
///
/// `runtime` is `None` on a close, whose window takes no input and draws nothing more: an emulation is
/// taken away with nobody told, and the close answers the jobs parked on it `gone` after the leases end.
fn release_lease(
    runtime: Option<&UiRuntime>,
    state: &PresentationState,
    released_lease: ReleasedLease,
    ending: Ending,
) -> FirstPanic {
    let id = released_lease.id();
    let clears_overlay =
        UiRuntime::with_leases(state, |leases| leases.clears_overlay(id)).unwrap_or(false);
    let (end, lines, observed, clock, dialogs, emulation) = match released_lease {
        ReleasedLease::Driver(Lease {
            id: _,
            end,
            lines,
            holds:
                DriverHolds {
                    observed,
                    clock,
                    dialogs,
                    emulation,
                },
        }) => (end, lines, observed, Some(clock), dialogs, emulation),
        ReleasedLease::Observer(Lease {
            id: _,
            end,
            lines,
            holds,
        }) => (end, lines, holds, None, false, false),
    };
    if ending == Ending::Close {
        // The holder may still send its end: it finds the place spent and sends nothing.
        end.spend();
    }
    let ObserverHolds {
        span,
        recordings,
        subscriptions,
    } = observed;
    let mut first = FirstPanic::new();
    let mut redraw = false;
    let mut root = None;
    if let Some(runtime) = runtime {
        if let Some(Some(_rate)) = clock {
            redraw |= state.restore_own_motion_rate();
        }
        if emulation {
            root = Some(runtime.emulate(state, emulated::EmulatedPreferences::default()));
            state.mark_redraw_pending();
            redraw = true;
        }
        if clears_overlay {
            redraw |= state.build_banner.clear();
        }
        if clock.is_some() {
            first.absorb(runtime.release_lease_input(state, &EndedLease(id)));
        }
        first.absorb(answer_parked(state, id));
        if dialogs {
            // The person answers what the client left: a provider, the application's or the system's, runs.
            first.contain(|| runtime.hand_dialog_to_system(state));
        }
    }
    if let Some(root) = root {
        first.contain(|| root.notify());
    } else if emulation {
        // The window closes: it reads its host again and draws nothing of it.
        state
            .emulation
            .set(emulated::EmulatedPreferences::default());
    }
    let had_time_line = span
        .as_ref()
        .is_some_and(super::agent_perf::PerfSpan::has_time_line);
    first.retire(span);
    if let Some(runtime) = runtime
        && had_time_line
    {
        first.contain(|| runtime.sync_time_line(state, state.times_frames()));
    }
    for recording in recordings {
        match ending {
            Ending::Close => first.contain(|| {
                recording.end();
            }),
            // Its reader went with the holder: no `end` row.
            Ending::Holder => first.contain(|| drop(recording)),
        };
    }
    if ending == Ending::Close {
        let closed = super::agent_events::closed_event(state);
        if subscriptions
            .iter()
            .any(|subscriber| subscriber.selects_event(&closed))
        {
            lines.push_last(closed);
        }
    }
    for subscriber in subscriptions {
        first.retire(subscriber);
    }
    lines.end();
    lines.wake();
    // The last copy of the stream may hold its reader's waker, whose destructor is the reader's
    // code: destroyed contained, as the waker is run.
    flui_foundation::panic::drop_contained(lines);
    if let Some(runtime) = runtime
        && redraw
    {
        // An app a lease left at rate 0 runs again without anyone pumping it.
        state.clock().mark_demand(flui_scheduler::DemandKind::Host);
        first.contain(|| runtime.request_redraw_for(state));
    }
    first
}

/// Answer every request asked through `lease` that `state` still parks: a wait and a layer read
/// `gone`, and a reading an action owes without the reading, since the action ran. Every one is
/// taken off the window before the first answer's delivery, user code, runs; each delivery is
/// contained, and the first panic is returned after the last.
///
/// The tree the window keeps for its readers goes too: an idle window publishes nothing that would
/// drop it, and another lease's next read builds one.
fn answer_parked(state: &PresentationState, lease: LeaseId) -> FirstPanic {
    let waits = super::agent_wait::take_waits_of(state, lease);
    let readings = UiRuntime::take_act_reads_of(state, lease);
    let layers = state.take_agent_layer_reads_of(lease);
    state.pipeline().with(|pipeline| {
        if let Some(owner) = pipeline.semantics_owner() {
            owner.release_agent_tree();
        }
    });
    let mut first = deliver_each(waits, super::agent_wait::PendingWait::lease_ended);
    first.absorb(deliver_each(readings, |read: PendingActRead| {
        read.abandon(state);
    }));
    first.absorb(deliver_each(layers, PendingLayerRead::lease_ended));
    first
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first take of an end place gets it and every later one finds it spent; spending a
    /// place taken already gives nothing back, since the owner does when it takes the end.
    #[test]
    fn an_end_place_is_taken_once() {
        let kept = Arc::new(AtomicUsize::new(2));
        let place = EndPlace::kept_in(Arc::clone(&kept));
        assert!(!place.is_spent());
        assert!(place.take().is_some());
        assert!(place.is_spent());
        assert!(place.take().is_none());
        place.spend();
        assert_eq!(
            kept.load(Ordering::Acquire),
            2,
            "the end's taker gives it back"
        );
        let unsent = EndPlace::kept_in(Arc::clone(&kept));
        unsent.spend();
        unsent.spend();
        assert_eq!(
            kept.load(Ordering::Acquire),
            1,
            "a place spent unsent is given back once"
        );
    }
}
