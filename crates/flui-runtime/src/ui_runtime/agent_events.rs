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

use std::collections::VecDeque;
use std::sync::Arc;

use flui_foundation::MonotonicClock as _;
use flui_protocol::act::JournalSpan;
use flui_protocol::error::HandleKind;
use flui_protocol::events::{
    Event, EventFilter, EventName, FrameEvent, FrameWork, SemanticsEvent, SubscribeParams,
    Subscription, SubscriptionNumber, WindowEvent,
};
use flui_protocol::method;
use flui_protocol::session::Empty;
use flui_protocol::trail::{TrailEntryId, TrailSpan};
use flui_protocol::tree::WindowId;
use flui_scheduler::FramePhaseDurations;
use flui_view::__runtime::LeaseLines;
use web_time::{Duration, Instant};

use super::UiRuntime;
use super::agent::AgentError;
use super::agent_lease::MAX_LEASE_SUBSCRIPTIONS;
use super::agent_serve::{Answer, Serve, ServeContext};
use crate::presentation::{PresentationState, RECENT_SHOWN_CAP};
use crate::semantics_host::SemanticsHandle;

/// The most subscriptions one window holds over all its leases. A subscription past it is
/// refused with [`AgentError::TooManySubscriptions`].
pub(crate) const MAX_SUBSCRIPTIONS: usize = 64;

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

/// How far a presentation has reported its tree and what led to its frames. Owner thread only.
#[derive(Default)]
pub(crate) struct EventHub {
    /// The last tree revision a `window.snapshot_changed` event named.
    revision: Option<flui_protocol::tree::TreeRevision>,
    shown: ShownCuts,
    /// The first entry of the input journal that the window holds for a frame to be shown; an old
    /// one while it holds none.
    held_from: Option<u64>,
}

/// How much of what led to frames the ones that were shown hold.
#[derive(Default)]
struct ShownCuts {
    /// What the frames before `recent` hold.
    before: FrameCut,
    /// The numbers of the last frames that were shown and their cuts. One of them may turn out to
    /// have been lost, and what led to it then waits for the next one.
    recent: VecDeque<(u64, FrameCut)>,
}

impl ShownCuts {
    /// Up to where what ran is in a frame that was shown.
    fn cut(&self) -> FrameCut {
        let recent = self.recent.iter().map(|&(_, cut)| cut);
        recent.fold(self.before, FrameCut::max)
    }

    /// Frame `number` was shown.
    fn add(&mut self, number: u64, cut: FrameCut) {
        if self.recent.len() == RECENT_SHOWN_CAP
            && let Some((_, oldest)) = self.recent.pop_front()
        {
            self.before = self.before.max(oldest);
        }
        self.recent.push_back((number, cut));
    }

    /// Frame `number` was not shown after all.
    fn take_back(&mut self, number: u64) {
        self.recent.retain(|&(shown, _)| shown != number);
    }
}

/// How far the window's input journal and the application's trail had come when a frame was
/// painted, by the numbers of their last entries: what ran up to there is in the frame or in one
/// before it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct FrameCut {
    input: u64,
    trail: u64,
}

impl FrameCut {
    /// The later of the two in each: a sink may settle a frame after a later one.
    fn max(self, other: Self) -> Self {
        Self {
            input: self.input.max(other.input),
            trail: self.trail.max(other.trail),
        }
    }

    /// The entries of the input journal after `shown`.
    fn inputs_since(self, shown: Self) -> Option<JournalSpan> {
        (self.input > shown.input).then(|| JournalSpan {
            from: shown.input + 1,
            to: self.input,
        })
    }

    /// The entries of the trail after `shown`.
    fn trail_since(self, shown: Self) -> Option<TrailSpan> {
        TrailSpan::new(
            TrailEntryId::from_u64(shown.trail),
            TrailEntryId::from_u64(self.trail)?,
        )
    }
}

/// What a frame came to, for the agents that are told of it once its sink has answered.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SettledFrame {
    /// The span and the phases of its build, layout and paint, once it had them.
    pub(super) segment: Option<(Instant, Instant, FramePhaseDurations)>,
    /// When the sink answered.
    pub(super) submit_at: Instant,
    pub(super) cut: FrameCut,
}

impl SettledFrame {
    /// What the frame took, as `presentation`'s clock and display measure it.
    fn work(&self, presentation: &PresentationState) -> Option<FrameWork> {
        let (began, ended, phases) = self.segment?;
        let mut work = FrameWork::new(
            clock_us(began, presentation),
            us(ended.saturating_duration_since(began)),
        );
        work.build_us = us(phases.build);
        work.layout_us = us(phases.layout);
        work.paint_us = us(phases.paint);
        work.period_us = presentation.pace.interval().map(us);
        Some(work)
    }
}

/// `span` in microseconds.
fn us(span: Duration) -> u64 {
    u64::try_from(span.as_micros()).unwrap_or(u64::MAX)
}

/// `at` in microseconds of the clock that `presentation`'s input is told on.
fn clock_us(at: Instant, presentation: &PresentationState) -> u64 {
    us(at.saturating_duration_since(presentation.clock().source().epoch()))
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
    /// as having reported the tree already published. After collection stopped the tree may be a
    /// new owner's whose revisions start again. A subscription still listening was told of every
    /// tree since it registered, so its hub is kept.
    pub(crate) fn begin_agent_events(&self) {
        if self.has_subscribers() {
            return;
        }
        let revision = self.published_revision();
        self.agent_events.borrow_mut().revision = revision;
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

    /// The window is first handed to an agent: what ran before led to frames nobody is told of.
    pub(super) fn begin_frame_cuts(&self) {
        self.agent_events.borrow_mut().shown = ShownCuts {
            before: self.frame_cut(),
            recent: VecDeque::new(),
        };
    }

    /// How far the window's input journal and the application's trail have come. Input the window
    /// holds has reached no code yet, so it ends before the first of it.
    pub(super) fn frame_cut(&self) -> FrameCut {
        let holds_input = !self.held_pointer_input().borrow().is_empty();
        let held_from = self.agent_events.borrow().held_from;
        let agent = self.dev_agent.borrow();
        agent.as_ref().map_or_default(|agent| FrameCut {
            input: match held_from {
                Some(held) if holds_input => held.saturating_sub(1),
                _ => agent.journal.last_seq(),
            },
            trail: agent.trail.trail().last_seq(),
        })
    }

    /// The window holds the input that was journalled last, and held none before it.
    pub(super) fn note_held_input(&self) {
        let last = (self.dev_agent.borrow().as_ref()).map(|agent| agent.journal.last_seq());
        self.agent_events.borrow_mut().held_from = last;
    }

    /// The window presented a frame, or skipped one, and counted it: that is told with the
    /// frame's number. A sink that queues its frames gives the verdict after the frame's turn, and
    /// no turn may follow it, so this waits for none.
    ///
    /// `settled` is the frame's own account; a frame that changed nothing and was lost after it
    /// has none. It names what led to it from the last frame that presented: the one that shows
    /// what a skipped frame did not is told of all that led to both.
    pub(crate) fn emit_frame_event(&self, presented: bool, settled: Option<&SettledFrame>) {
        let number = self.last_frame_number();
        let mut told = FrameEvent::new(self.agent_window(), number, presented);
        if let Some(settled) = settled {
            told.time_us = Some(clock_us(settled.submit_at, self));
            told.work = settled.work(self);
            let mut hub = self.agent_events.borrow_mut();
            let shown = hub.shown.cut();
            told.inputs = settled.cut.inputs_since(shown);
            told.trail = settled.cut.trail_since(shown);
            if presented {
                hub.shown.add(number, settled.cut);
            }
        }
        self.emit_agent_event(Event::WindowFrame(told));
    }

    /// Frame `number`, which was told as presented, was lost: it is told again as one that was not,
    /// and what led to it is the next one's.
    pub(crate) fn emit_lost_frame(&self, number: u64) {
        self.agent_events.borrow_mut().shown.take_back(number);
        let told = FrameEvent::new(self.agent_window(), number, false);
        self.emit_agent_event(Event::WindowFrame(told));
    }

    /// Emits the revision of the tree a frame published, when it changed.
    pub(crate) fn publish_tree_revision(&self) {
        if let Some(revision) = self.published_revision() {
            let changed = {
                let mut hub = self.agent_events.borrow_mut();
                hub.revision.replace(revision) != Some(revision)
            };
            if changed {
                self.emit_agent_event(Event::WindowSnapshotChanged(SemanticsEvent::new(
                    self.agent_window(),
                    revision,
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
    /// Emits the tree the frame the owner just ran published, in every presentation.
    pub(crate) fn publish_tree_revisions(&self) {
        for presentation in self.presentations.iter() {
            presentation.publish_tree_revision();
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
