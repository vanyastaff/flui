//! What a window method may reach of the lease it was asked through (ADR-0421 §3).
//!
//! A row of the protocol's table names the one kind of hold its calls play through, set or make.
//! Its handler is given a [`LeaseHold`] of that kind, and the operations of a kind are written for that
//! kind alone: the handler of `perf.start` cannot add a subscription, and that of a row that leaves
//! nothing, given a [`LeaseHold`] of [`Nothing`], has none. The dispatch alone makes one, and names the kind
//! from the row's own words, so a handler that asks for another does not compile.
//!
//! The lease's table is let go before each operation returns, so what a handler drops or wakes
//! afterwards runs under no borrow of it.

use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::Arc;

use flui_protocol::clock::{ClockRequest, ClockState};
use flui_protocol::error::HandleKind;
use flui_protocol::events::{EventFilter, SubscriptionNumber};
use flui_protocol::record::RecordingNumber;
use flui_view::__runtime::{LeaseId, LeaseLines};

use super::super::UiRuntime;
use super::super::agent::AgentError;
use super::super::agent_events::{MAX_SUBSCRIPTIONS, Subscriber};
use super::super::agent_perf::{PerfSpan, WindowTimeLine};
use super::super::agent_record::RecordingHold;
use super::super::agent_serve::Dispatching;
use super::super::preferences::RootChange;
use super::{Leases, MAX_LEASE_RECORDINGS, MAX_LEASE_SUBSCRIPTIONS, ObserverHolds};
use crate::presentation::PresentationState;
use crate::presentation::emulated::EmulatedPreferences;
use crate::semantics_host::SemanticsHandle;

/// The kinds of hold as types, one for each [`Hold`](flui_protocol::method::Hold), and
/// [`Nothing`].
macro_rules! kinds {
    ($($(#[$meta:meta])* $kind:ident),+ $(,)?) => {$(
        $(#[$meta])*
        pub(in crate::ui_runtime) enum $kind {}
        impl Kind for $kind {}
    )+};
}

/// A kind of hold, or none.
pub(in crate::ui_runtime) trait Kind {}

kinds! {
    /// Of a row that leaves nothing.
    Nothing,
    /// Contacts down, keys pressed, the gesture under way, and the input queued for them.
    Input,
    /// A rate of the animation clock other than the presentation's own.
    Clock,
    /// A perf span.
    Span,
    /// A recording's tap.
    Recording,
    /// An event subscription.
    Subscription,
    /// The build status the window draws.
    Overlay,
    /// The window's dialogs, answered in the system's place.
    Dialog,
    /// The window's preferences, set in its host's place.
    Emulation,
}

/// The hold of kind `K` of the lease a call was asked through, and no other of it.
pub(in crate::ui_runtime) struct LeaseHold<'a, K> {
    state: &'a PresentationState,
    lease: LeaseId,
    kind: PhantomData<K>,
}

/// A lease whose held input a call plays through: what an injection and a release of input are
/// queued with. Only a [`LeaseHold`] of [`Input`] gives one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::ui_runtime) struct InputThrough(LeaseId);

impl InputThrough {
    /// The lease that holds what the input presses.
    pub(in crate::ui_runtime) const fn lease(self) -> LeaseId {
        self.0
    }
}

impl<'a, K: Kind> LeaseHold<'a, K> {
    /// The hold of kind `K` of `lease` in `state`'s window, for the dispatch of a row that names
    /// that kind.
    pub(in crate::ui_runtime) const fn of(
        _: &Dispatching,
        state: &'a PresentationState,
        lease: LeaseId,
    ) -> Self {
        Self {
            state,
            lease,
            kind: PhantomData,
        }
    }

    /// Runs `body` over the window's table.
    fn table<R>(
        &self,
        body: impl FnOnce(&mut Leases) -> Result<R, AgentError>,
    ) -> Result<R, AgentError> {
        UiRuntime::with_leases(self.state, body).unwrap_or(Err(AgentError::PresentationGone))
    }

    /// Runs `body` over what the lease holds as an observer would.
    fn observed<R>(
        &self,
        body: impl FnOnce(&mut ObserverHolds) -> Result<R, AgentError>,
    ) -> Result<R, AgentError> {
        let lease = self.lease;
        self.table(|leases| {
            let (holds, _) = leases.observed_mut(lease).ok_or(AgentError::LeaseEnded)?;
            body(holds)
        })
    }
}

impl LeaseHold<'_, Input> {
    /// What the call's input is queued with.
    pub(in crate::ui_runtime) const fn through(&self) -> InputThrough {
        InputThrough(self.lease)
    }
}

impl LeaseHold<'_, Clock> {
    /// Applies `request` to the window's animation clock, a rate other than the presentation's own
    /// becoming the lease's hold: where the clock stands, and whether a frame is owed for it.
    pub(in crate::ui_runtime) fn apply(
        &self,
        request: ClockRequest,
    ) -> Result<(ClockState, bool), AgentError> {
        let applied =
            self.state
                .apply_motion(request)
                .map_err(|_| AgentError::InvalidArgument {
                    reason: "motion rate must be finite and non-negative",
                })?;
        let rate = self.state.leased_motion_rate();
        let lease = self.lease;
        UiRuntime::with_leases(self.state, |leases| {
            if let Some(holds) = leases.driver_mut(lease) {
                holds.clock = rate;
            }
        });
        Ok(applied)
    }
}

impl LeaseHold<'_, Dialog> {
    /// The lease answers the window's dialogs, or no more.
    pub(in crate::ui_runtime) fn answer_dialogs(&self, by_lease: bool) -> Result<(), AgentError> {
        let lease = self.lease;
        self.table(|leases| {
            let holds = leases.driver_mut(lease).ok_or(AgentError::LeaseEnded)?;
            holds.dialogs = by_lease;
            Ok(())
        })
    }
}

impl LeaseHold<'_, Emulation> {
    /// The window's preferences are `emulated` in its host's place, or its host's again for the
    /// empty set: what the root is to be told, once the call's answer is made.
    pub(in crate::ui_runtime) fn emulate(
        &self,
        runtime: &UiRuntime,
        emulated: EmulatedPreferences,
    ) -> Result<RootChange, AgentError> {
        let lease = self.lease;
        self.table(|leases| {
            let holds = leases.driver_mut(lease).ok_or(AgentError::LeaseEnded)?;
            holds.emulation = !emulated.is_empty();
            Ok(())
        })?;
        Ok(runtime.emulate(self.state, emulated))
    }
}

impl LeaseHold<'_, Span> {
    /// The lease holds the span `begin` starts, which runs only when the lease holds none.
    /// `begin` runs while the table is borrowed: it reads no lease.
    pub(in crate::ui_runtime) fn start(
        &self,
        begin: impl FnOnce() -> Result<PerfSpan, AgentError>,
    ) -> Result<(), AgentError> {
        self.observed(|holds| {
            if holds.span.is_some() {
                return Err(AgentError::InvalidArgument {
                    reason: "this lease's perf span already runs on this window; its perf.stop ends it",
                });
            }
            holds.span = Some(begin()?);
            Ok(())
        })
    }

    /// The lease's span, taken from it.
    pub(in crate::ui_runtime) fn take(&self) -> Result<PerfSpan, AgentError> {
        self.observed(|holds| {
            holds.span.take().ok_or(AgentError::InvalidArgument {
                reason: "this lease has no perf span on this window; perf.start begins one",
            })
        })
    }
}

impl LeaseHold<'_, Span> {
    /// The time line the lease's span asked for.
    pub(in crate::ui_runtime) fn time_line(&self) -> Result<Rc<WindowTimeLine>, AgentError> {
        self.observed(|holds| {
            let span = holds.span.as_ref().ok_or(AgentError::InvalidArgument {
                reason: "this lease has no perf span on this window; perf.start begins one",
            })?;
            span.time_line.clone().ok_or(AgentError::InvalidArgument {
                reason: "this lease's perf span asked for no time line; perf.start with timeline begins one that has it",
            })
        })
    }
}

impl LeaseHold<'_, Recording> {
    /// A number for a recording the lease has room for, and the stream it writes to.
    pub(in crate::ui_runtime) fn admit(
        &self,
    ) -> Result<(RecordingNumber, Arc<LeaseLines>), AgentError> {
        let lease = self.lease;
        self.table(|leases| {
            let (holds, lines) = leases.observed_mut(lease).ok_or(AgentError::LeaseEnded)?;
            if holds.recordings.len() >= MAX_LEASE_RECORDINGS {
                return Err(AgentError::TooManyRecordings);
            }
            let lines = Arc::clone(lines);
            // Minted after every refusal above, so a refusal spends no number.
            let number = leases
                .next_number()
                .ok_or(AgentError::NumbersSpent { kind: "recording" })?;
            Ok((RecordingNumber::new(number), lines))
        })
    }

    /// The lease holds `recording`. One whose lease ended meanwhile is dropped once the table is
    /// let go, and answered so.
    pub(in crate::ui_runtime) fn keep(&self, recording: RecordingHold) -> Result<(), AgentError> {
        let mut recording = Some(recording);
        self.observed(|holds| {
            holds.recordings.extend(recording.take());
            Ok(())
        })
    }

    /// Recording `number`, taken from the lease.
    pub(in crate::ui_runtime) fn take(
        &self,
        number: RecordingNumber,
    ) -> Result<RecordingHold, AgentError> {
        self.observed(|holds| {
            let at = holds
                .recordings
                .iter()
                .position(|hold| hold.number() == number)
                .ok_or(AgentError::UnknownHold {
                    kind: HandleKind::Recording,
                    number: number.get(),
                })?;
            Ok(holds.recordings.remove(at))
        })
    }
}

impl LeaseHold<'_, Subscription> {
    /// The lease holds a subscription to what `filters` select, keeping the window's semantics
    /// alive by `semantics`: its number.
    pub(in crate::ui_runtime) fn add(
        &self,
        filters: Vec<EventFilter>,
        semantics: Option<SemanticsHandle>,
    ) -> Result<SubscriptionNumber, AgentError> {
        let lease = self.lease;
        // What a refusal leaves here is dropped once the table is let go.
        let mut asked = Some((filters, semantics));
        self.table(|leases| {
            let held = leases
                .each_observed()
                .map(|(holds, _)| holds.subscriptions.len())
                .sum::<usize>();
            let (holds, _) = leases.observed_mut(lease).ok_or(AgentError::LeaseEnded)?;
            if held >= MAX_SUBSCRIPTIONS || holds.subscriptions.len() >= MAX_LEASE_SUBSCRIPTIONS {
                return Err(AgentError::TooManySubscriptions);
            }
            // Minted once nothing refuses the request, so a refusal spends no number.
            let number = leases.next_number().ok_or(AgentError::NumbersSpent {
                kind: "subscription",
            })?;
            let number = SubscriptionNumber::new(number);
            let (holds, _) = leases
                .observed_mut(lease)
                .expect("BUG: the lease was found in the table above");
            let (filters, semantics) = asked.take().expect("BUG: the table runs its body once");
            holds
                .subscriptions
                .push(Subscriber::new(number, filters, semantics));
            Ok(number)
        })
    }

    /// Subscription `number`, taken from the lease.
    pub(in crate::ui_runtime) fn take(
        &self,
        number: SubscriptionNumber,
    ) -> Result<Subscriber, AgentError> {
        self.observed(|holds| {
            let at = holds
                .subscriptions
                .iter()
                .position(|subscriber| subscriber.number() == number)
                .ok_or(AgentError::UnknownHold {
                    kind: HandleKind::Subscription,
                    number: number.get(),
                })?;
            Ok(holds.subscriptions.remove(at))
        })
    }
}

impl LeaseHold<'_, Overlay> {
    /// The window draws the build status the lease reported, or none any more: the lease clears
    /// what it shows when it ends (§1).
    pub(in crate::ui_runtime) fn show(&self, is_shown: bool) {
        let lease = is_shown.then_some(self.lease);
        UiRuntime::with_leases(self.state, |leases| leases.overlay = lease);
    }
}
