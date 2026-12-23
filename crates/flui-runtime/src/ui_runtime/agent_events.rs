//! The events an agent streams from a window (ADR-0238 §2, ADR-0421 §1).
//!
//! A subscription is a hold of the lease that `events.subscribe` was asked through: its filters
//! sit in the lease's [`ObserverHolds`](super::agent_lease::ObserverHolds), and the events they
//! select go to the lease's one stream, beside its recordings' rows. The owner fills the stream:
//! a frame the window presented or skipped, an input it was delivered, a tree it published at a
//! new revision, its close. The stream is bounded, so a reader that falls behind costs the window
//! nothing but its own lines: the ones that do not fit are counted, and the next line that fits
//! is preceded by an `events.gap` saying how many were missed. The same events feed the waits
//! parked on the window, so a wait on an event and a subscription to it see the same stream.
//!
//! A subscription ends with `events.unsubscribe` or with its lease. A window that closes ends
//! every lease's stream with `window.closed` for the subscriptions that select it, past the
//! bound.
//!
//! An `input.entry_added` event goes out as the window's input journal takes the entry (`agent_journal`).
//! Announcement events are accepted as filters and not emitted yet: the announcement fan-out is
//! what they come from. `app.reloaded` is the application's, not a window's: a conversation
//! subscribes to it on its own cursor, and a lease refuses it.

use std::sync::Arc;

use flui_protocol::error::HandleKind;
use flui_protocol::events::{
    Event, EventFilter, EventName, FrameEvent, SemanticsEvent, SubscribeParams, Subscription,
    SubscriptionNumber, WindowEvent,
};
use flui_protocol::method;
use flui_protocol::session::Empty;
use flui_protocol::tree::WindowId;
use flui_view::__runtime::LeaseLines;

use super::UiRuntime;
use super::agent::AgentError;
use super::agent_lease::MAX_LEASE_SUBSCRIPTIONS;
use super::agent_serve::{Answer, Serve, ServeContext};
use crate::presentation::PresentationState;
use crate::semantics_host::SemanticsHandle;

/// The most subscriptions one window holds over all its leases. A subscription past it is
/// refused with [`AgentError::TooManySubscriptions`].
pub(crate) const MAX_SUBSCRIPTIONS: usize = 64;

/// The most frame events one frame report queues for each kind: a stream holds no more.
const FRAME_EVENTS: u64 = LeaseLines::CAPACITY as u64;

/// The streams a publish queued a line on, whose readers' wakers have not run yet: a waker is a
/// reader's code, run once the lease table is let go. Each runs contained
/// ([`LeaseLines::wake`]), so none unwinds into the caller.
#[must_use = "a reader whose waker never runs sees the event only at its next poll"]
pub(crate) struct ReaderWakes {
    woken: Vec<Arc<LeaseLines>>,
}

impl ReaderWakes {
    /// Runs the readers' wakers.
    pub(crate) fn wake(self) {
        for lines in self.woken {
            lines.wake();
        }
    }
}

/// One subscription: a hold of one lease, numbered in its window.
pub(crate) struct Subscriber {
    number: SubscriptionNumber,
    filters: Vec<EventFilter>,
    /// Keeps the window collecting semantics while a subscription to `window.snapshot_changed`
    /// events lives, whoever else holds an agent.
    _semantics: Option<SemanticsHandle>,
}

impl Subscriber {
    /// The subscription's number in its window.
    pub(super) fn number(&self) -> SubscriptionNumber {
        self.number
    }

    /// Whether the subscription selects `event`, an event of its own window.
    pub(super) fn selects_event(&self, event: &Event) -> bool {
        let kind = event.name();
        self.filters.iter().any(|filter| filter.event == kind)
    }
}

/// The last event of a window's streams: it closed.
pub(super) fn closed_event(state: &PresentationState) -> Event {
    Event::WindowClosed(WindowEvent::new(state.agent_window()))
}

/// How far a presentation has reported its frames and its tree. Owner thread only.
#[derive(Default)]
pub(crate) struct EventHub {
    /// The last tree revision a `window.snapshot_changed` event named.
    revision: Option<flui_protocol::tree::TreeRevision>,
    /// Frames presented and frames skipped that `window.frame` events already named.
    frames: (u64, u64),
}

impl PresentationState {
    fn agent_window(&self) -> WindowId {
        WindowId::from_u64(self.id().as_u64())
            .expect("BUG: a presentation id packs a non-zero generation")
    }

    /// Emits `event` to the window's subscriptions and notes it for the waits parked on it.
    pub(crate) fn emit_agent_event(&self, event: Event) {
        self.publish_agent_event(&event).wake();
    }

    /// Queues `event` on the streams of the leases whose subscriptions select it and notes it
    /// for the waits parked on the window, leaving the readers' wakers to the caller: a sampling
    /// report's readers are woken as the report is delivered, after the pass and the owner
    /// checkout.
    pub(crate) fn publish_agent_event(&self, event: &Event) -> ReaderWakes {
        for wait in self.agent_waits.borrow_mut().iter_mut() {
            wait.note_event(event.name());
        }
        let woken = UiRuntime::with_leases(self, |leases| {
            leases
                .each_observed()
                .filter(|(holds, _)| {
                    holds
                        .subscriptions
                        .iter()
                        .any(|subscriber| subscriber.selects_event(event))
                })
                .filter(|(_, lines)| lines.push(event.clone()))
                .map(|(_, lines)| Arc::clone(lines))
                .collect::<Vec<Arc<LeaseLines>>>()
        })
        .unwrap_or_default();
        ReaderWakes { woken }
    }

    /// Whether a lease of the window holds a subscription.
    fn has_subscribers(&self) -> bool {
        UiRuntime::with_leases(self, |leases| {
            leases
                .each_observed()
                .any(|(holds, _)| !holds.subscriptions.is_empty())
        })
        .unwrap_or(false)
    }

    /// A window vend starts semantics collection: with no subscription listening, the hub counts
    /// as having reported the frames already presented or skipped and the tree already published.
    /// No frame reported to an agent before the presentation's first vend (ADR-0402), and after
    /// collection stopped the tree may be a new owner's whose revisions start again. A
    /// subscription still listening was reported every frame since it registered, so its hub is
    /// kept.
    pub(crate) fn begin_agent_events(&self) {
        if self.has_subscribers() {
            return;
        }
        let frames = (self.frames_rendered(), self.frames_dropped());
        let revision = self.published_revision();
        let mut hub = self.agent_events.borrow_mut();
        hub.frames = frames;
        hub.revision = revision;
    }

    /// The tree revision the semantics owner last published; revision 0 is an owner that has
    /// published nothing yet, not a tree to report.
    fn published_revision(&self) -> Option<flui_protocol::tree::TreeRevision> {
        self.pipeline().with(|pipeline| {
            pipeline
                .semantics_owner()
                .map(flui_semantics::SemanticsOwner::revision)
                .filter(|revision| *revision != flui_protocol::tree::TreeRevision::ZERO)
        })
    }

    /// Emits what a frame left to report: the frames presented or skipped since the last report,
    /// and the tree revision when it changed.
    pub(crate) fn publish_frame_events(&self) {
        let window = self.agent_window();
        let (rendered, dropped) = (self.frames_rendered(), self.frames_dropped());
        let (seen_rendered, seen_dropped) = {
            let mut hub = self.agent_events.borrow_mut();
            std::mem::replace(&mut hub.frames, (rendered, dropped))
        };
        let mut number = seen_rendered + seen_dropped;
        for (count, presented) in [
            (rendered.saturating_sub(seen_rendered), true),
            (dropped.saturating_sub(seen_dropped), false),
        ] {
            for _ in 0..count.min(FRAME_EVENTS) {
                number += 1;
                self.emit_agent_event(Event::WindowFrame(FrameEvent::new(
                    window, number, presented,
                )));
            }
        }
        if let Some(revision) = self.published_revision() {
            let changed = {
                let mut hub = self.agent_events.borrow_mut();
                hub.revision.replace(revision) != Some(revision)
            };
            if changed {
                self.emit_agent_event(Event::WindowSnapshotChanged(SemanticsEvent::new(
                    window, revision,
                )));
            }
        }
    }

    /// The window closes: the waits parked on it note its last event. Each lease's stream ends
    /// with it as the lease is released ([`UiRuntime::end_leases_of`]).
    pub(crate) fn end_agent_events(&self) {
        let closed = closed_event(self);
        for wait in self.agent_waits.borrow_mut().iter_mut() {
            wait.note_event(closed.name());
        }
    }
}

impl UiRuntime {
    /// Emits what the frame the owner just ran left to report, in every presentation.
    pub(crate) fn publish_agent_events(&self) {
        for presentation in self.presentations.iter() {
            presentation.publish_frame_events();
        }
    }
}

/// Why `filters` cannot be one subscription of `window`'s lease, if they cannot.
fn refuse_filters(window: WindowId, filters: &[EventFilter]) -> Option<AgentError> {
    if filters.is_empty() {
        return Some(AgentError::InvalidArgument {
            reason: "a subscription names at least one event",
        });
    }
    if filters
        .iter()
        .any(|filter| filter.window.is_some_and(|named| named != window))
    {
        return Some(AgentError::InvalidArgument {
            reason: "a subscription selects the events of the window it is asked of",
        });
    }
    if filters
        .iter()
        .any(|filter| filter.event == EventName::AppReloaded)
    {
        return Some(AgentError::InvalidArgument {
            reason: "app.reloaded is the application's event; a window's subscription cannot select it",
        });
    }
    None
}

impl Serve for method::EventsSubscribe {
    /// Adds a subscription to the call's lease, numbered in the window (module docs).
    fn serve(
        ctx: &mut ServeContext<'_, Subscription>,
        params: SubscribeParams,
    ) -> Answer<Subscription> {
        let window = ctx.window;
        if let Some(refused) = refuse_filters(window, &params.events) {
            return Answer::Now(Err(refused));
        }
        let wants_tree = params
            .events
            .iter()
            .any(|filter| filter.event == EventName::WindowSnapshotChanged);
        let semantics = wants_tree.then(|| ctx.state.semantics_host().ensure_semantics());
        let lease = ctx.lease;
        let subscribed = UiRuntime::with_leases(ctx.state, |leases| {
            let held = leases
                .each_observed()
                .map(|(holds, _)| holds.subscriptions.len())
                .sum::<usize>();
            let Some((holds, _)) = leases.observed_mut(lease) else {
                return Err(AgentError::LeaseEnded);
            };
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
            holds.subscriptions.push(Subscriber {
                number,
                filters: params.events,
                _semantics: semantics,
            });
            Ok(number)
        });
        let result = match subscribed {
            Some(Ok(number)) => Ok(Subscription::new(Some(window), number)),
            Some(Err(error)) => Err(error),
            None => Err(AgentError::PresentationGone),
        };
        if wants_tree && result.is_ok() {
            // Collection starts at the next frame: ask for one once the answer is sent.
            ctx.state
                .clock()
                .mark_demand(flui_scheduler::DemandKind::Host);
            ctx.wake_frame_after();
        }
        Answer::Now(result)
    }
}

impl Serve for method::EventsUnsubscribe {
    /// Ends one subscription of the call's lease; the lease's stream stays open.
    fn serve(ctx: &mut ServeContext<'_, Empty>, params: Subscription) -> Answer<Empty> {
        let lease = ctx.lease;
        let taken = UiRuntime::with_leases(ctx.state, |leases| {
            let Some((holds, _)) = leases.observed_mut(lease) else {
                return Err(AgentError::LeaseEnded);
            };
            let at = holds
                .subscriptions
                .iter()
                .position(|subscriber| subscriber.number == params.subscription)
                .ok_or(AgentError::UnknownHold {
                    kind: HandleKind::Subscription,
                    number: params.subscription.get(),
                })?;
            Ok(holds.subscriptions.remove(at))
        });
        match taken {
            Some(Ok(subscriber)) => {
                // Its semantics handle may stop collection, which runs no code of the app's; it
                // goes once the table is let go.
                drop(subscriber);
                Answer::Now(Ok(Empty::default()))
            }
            Some(Err(error)) => Answer::Now(Err(error)),
            None => Answer::Now(Err(AgentError::PresentationGone)),
        }
    }
}
