//! The events an agent streams from a window (ADR-0238 §2, R19).
//!
//! A subscription is registered on its presentation by the owner and filled by it: a frame the
//! window presented or skipped, an input it was delivered, a tree it published at a new
//! revision, its close. Each subscriber has a bounded queue, so a reader that falls behind costs
//! the window nothing but its own events: the ones that do not fit are counted, and the next
//! event that fits is preceded by a `gap` saying how many were missed. The same events feed the
//! waits parked on the window, so a wait on an event and a subscription to it see the same
//! stream.
//!
//! An `input` event goes out as the window's input journal takes the entry (`agent_journal`).
//! Announcement events are accepted as filters and not emitted yet: the announcement fan-out is
//! what they come from.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use flui_foundation::PresentationId;
use flui_foundation::sync::{CrossThreadCondvar, CrossThreadMutex, WaitEnd};
use flui_protocol::{
    events::Event, events::EventFilter, events::EventKind, events::FrameEvent, events::GapEvent,
    events::SemanticsEvent, events::WindowEvent, tree::WindowId,
};
use flui_view::__runtime::{EventSource, Reply, WakeSlot};
use flui_view::dev_agent::AgentEvents;

use super::agent::{AgentError, ReplySender, send_reply};
use super::{DrainReport, UiRuntime};
use crate::presentation::PresentationState;
use crate::semantics_host::SemanticsHandle;

/// The most live subscriptions one presentation admits. A subscription past it is refused with
/// [`AgentError::TooManySubscriptions`]; one whose stream was dropped no longer counts.
pub(crate) const MAX_SUBSCRIPTIONS: usize = 64;

/// The most events one subscriber's queue holds before it counts the rest as missed.
const QUEUE_EVENTS: usize = 256;

/// How long one wait parks when the caller's timeout overflows `Instant`: the wait then has no
/// deadline and repeats until an event arrives or the stream ends.
pub(super) const UNBOUNDED_WAIT_SLICE: Duration = Duration::from_hours(1);

#[derive(Default)]
struct QueueState {
    events: VecDeque<Event>,
    /// Events that did not fit since the last `gap` was queued.
    missed: u64,
    /// The window closed: nothing is queued after what is there.
    ended: bool,
}

/// One subscriber's queue, shared by its stream and the presentation's hub. The hub's clone is
/// the only one left once the stream is dropped, which is how a dropped subscription is seen.
#[derive(Default)]
struct Queue {
    state: CrossThreadMutex<QueueState>,
    arrived: CrossThreadCondvar,
    /// The reader's waker, woken by the hub's caller once the hub is let go.
    wake: WakeSlot,
}

impl Queue {
    /// Queue `event`; whether the reader is to be woken.
    #[must_use]
    fn push(&self, event: Event) -> bool {
        let mut state = self.state.lock();
        if state.ended {
            return false;
        }
        if state.events.len() >= QUEUE_EVENTS {
            state.missed = state.missed.saturating_add(1);
            return false;
        }
        if state.missed > 0 {
            let missed = std::mem::take(&mut state.missed);
            state.events.push_back(Event::Gap(GapEvent::new(missed)));
            if state.events.len() >= QUEUE_EVENTS {
                // The gap took the last place: this event is missed too, and the next gap says so.
                state.missed = 1;
                drop(state);
                self.arrived.notify_all();
                return true;
            }
        }
        state.events.push_back(event);
        drop(state);
        self.arrived.notify_all();
        true
    }

    /// The window closed. A gap still owed, and the event that says so, are queued past the
    /// bound: the stream never ends shorter than it says, and a reader that fell behind still
    /// sees the window close.
    fn end(&self, last: Option<Event>) {
        let mut state = self.state.lock();
        if state.missed > 0 {
            let missed = std::mem::take(&mut state.missed);
            state.events.push_back(Event::Gap(GapEvent::new(missed)));
        }
        state.events.extend(last);
        state.ended = true;
        drop(state);
        self.arrived.notify_all();
    }
}

/// Wakes each queue's reader. Called once the hub is let go: a waker is the
/// reader's code.
fn wake_readers(queues: Vec<Arc<Queue>>) {
    for queue in queues {
        queue.wake.wake();
    }
}

/// The readers a publish queued an event for, whose wakers have not run yet, and the
/// subscriptions it found dropped, not destroyed yet: a waker and its destructor are a reader's
/// code, run once the hub is let go. Each waker runs contained ([`WakeSlot::wake`]) and each
/// retired subscription is destroyed contained, so neither unwinds into the caller.
#[must_use = "a reader whose waker never runs sees the event only at its next poll"]
pub(crate) struct ReaderWakes {
    woken: Vec<Arc<Queue>>,
    retired: Vec<Subscriber>,
}

impl ReaderWakes {
    /// Runs the readers' wakers, then destroys the retired subscriptions.
    pub(crate) fn wake(self) {
        wake_readers(self.woken);
        retire(self.retired);
    }
}

/// Destroys subscriptions the hub let go, each contained: the last copy of a queue holds its
/// reader's waker, whose destructor is the reader's code. Call it with the hub released.
fn retire(subscribers: Vec<Subscriber>) {
    for subscriber in subscribers {
        flui_foundation::panic::drop_contained(subscriber);
    }
}

/// The reading half of a subscription: what a window's `subscribe` answers with. Dropping
/// it ends the subscription.
pub struct EventStream {
    queue: Arc<Queue>,
}

impl EventStream {
    /// The next event, if one is queued.
    pub fn try_next(&mut self) -> Option<Event> {
        self.queue.state.lock().events.pop_front()
    }

    /// The next event, waiting up to `timeout` for one; `None` if none came by then, and once
    /// the stream has ended. Never call this on the UI runtime's owner thread: the owner fills
    /// the queue only at its frame boundaries.
    pub fn recv_timeout(&mut self, timeout: Duration) -> Option<Event> {
        let deadline = Instant::now().checked_add(timeout);
        let mut state = self.queue.state.lock();
        loop {
            if let Some(event) = state.events.pop_front() {
                return Some(event);
            }
            if state.ended {
                return None;
            }
            match deadline {
                Some(deadline) => {
                    if self.queue.arrived.wait_until(&mut state, deadline) == WaitEnd::TimedOut {
                        return state.events.pop_front();
                    }
                }
                None => {
                    let _ = self
                        .queue
                        .arrived
                        .wait_until(&mut state, Instant::now() + UNBOUNDED_WAIT_SLICE);
                }
            }
        }
    }

    /// Whether the stream has ended and every event it queued was taken.
    #[must_use]
    pub fn is_finished(&self) -> bool {
        let state = self.queue.state.lock();
        state.ended && state.events.is_empty()
    }
}

impl std::fmt::Debug for EventStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventStream").finish_non_exhaustive()
    }
}

impl EventSource for EventStream {
    fn try_next(&mut self) -> Option<Event> {
        Self::try_next(self)
    }

    fn recv_timeout(&mut self, timeout: Duration) -> Option<Event> {
        Self::recv_timeout(self, timeout)
    }

    fn is_finished(&self) -> bool {
        Self::is_finished(self)
    }

    fn register(&mut self, waker: &std::task::Waker) {
        self.queue.wake.register(waker);
    }
}

struct Subscriber {
    filters: Vec<EventFilter>,
    queue: Arc<Queue>,
    /// Keeps the window collecting semantics while a subscription to `semantics` events lives,
    /// whoever else holds an agent.
    _semantics: Option<SemanticsHandle>,
}

impl Subscriber {
    fn selects(&self, window: WindowId, event: &Event) -> bool {
        let kind = event.kind();
        self.filters
            .iter()
            .any(|filter| filter.kind == kind && filter.window.is_none_or(|w| w == window))
    }
}

/// What a presentation keeps to emit its events: its subscribers, and how far it has reported.
/// Owner thread only.
#[derive(Default)]
pub(crate) struct EventHub {
    subscribers: Vec<Subscriber>,
    /// The last tree revision a `semantics` event named.
    revision: Option<flui_protocol::tree::TreeRevision>,
    /// Frames presented and frames skipped that `frame` events already named.
    frames: (u64, u64),
}

impl EventHub {
    /// Forgets the subscribers whose stream was dropped and hands them back: the last copy of
    /// a queue holds its reader's waker, whose destructor is the reader's code, so the caller
    /// destroys them once the hub is let go.
    #[must_use]
    fn prune(&mut self) -> Vec<Subscriber> {
        self.subscribers
            .extract_if(.., |subscriber| Arc::strong_count(&subscriber.queue) <= 1)
            .collect::<Vec<Subscriber>>()
    }

    fn subscribe(
        &mut self,
        filters: Vec<EventFilter>,
        semantics: Option<SemanticsHandle>,
    ) -> Result<EventStream, AgentError> {
        if filters.is_empty() {
            return Err(AgentError::InvalidArgument {
                reason: "a subscription names at least one event",
            });
        }
        if self.subscribers.len() >= MAX_SUBSCRIPTIONS {
            return Err(AgentError::TooManySubscriptions);
        }
        let queue = Arc::new(Queue::default());
        self.subscribers.push(Subscriber {
            filters,
            queue: Arc::clone(&queue),
            _semantics: semantics,
        });
        Ok(EventStream { queue })
    }

    /// Queues `event` for the streams that select it; the readers to wake and the dropped
    /// subscriptions to destroy, once the hub is let go.
    fn publish(&mut self, window: WindowId, event: &Event) -> ReaderWakes {
        let retired = self.prune();
        let mut woken = Vec::new();
        for subscriber in &self.subscribers {
            if subscriber.selects(window, event) && subscriber.queue.push(event.clone()) {
                woken.push(Arc::clone(&subscriber.queue));
            }
        }
        ReaderWakes { woken, retired }
    }

    /// Ends every stream; `last` goes to the ones that select it, past their bound. The
    /// queues whose readers are to be woken, once the hub is let go.
    #[must_use]
    fn end(&mut self, window: WindowId, last: &Event) -> Vec<Arc<Queue>> {
        let mut woken = Vec::with_capacity(self.subscribers.len());
        for subscriber in self.subscribers.drain(..) {
            let last = subscriber.selects(window, last).then(|| last.clone());
            subscriber.queue.end(last);
            woken.push(subscriber.queue);
        }
        woken
    }
}

impl PresentationState {
    fn agent_window(&self) -> WindowId {
        WindowId::from_u64(self.id().as_u64())
            .expect("BUG: a presentation id packs a non-zero generation")
    }

    /// Emits `event` to the window's subscribers and notes it for the waits parked on it.
    pub(crate) fn emit_agent_event(&self, event: Event) {
        self.publish_agent_event(&event).wake();
    }

    /// Queues `event` for the window's subscribers and notes it for the waits parked on it,
    /// leaving the readers' wakers to the caller: a sampling report's readers are woken as the
    /// report is delivered, after the pass and the owner checkout.
    pub(crate) fn publish_agent_event(&self, event: &Event) -> ReaderWakes {
        for wait in self.agent_waits.borrow_mut().iter_mut() {
            wait.note_event(event.kind());
        }
        let window = self.agent_window();
        self.agent_events.borrow_mut().publish(window, event)
    }

    /// A window vend starts semantics collection: with no subscriber listening, the hub counts
    /// as having reported the frames already presented or skipped and the tree already published.
    /// No frame reported to an agent before the presentation's first vend (ADR-0402), and after
    /// collection stopped the tree may be a new owner's whose revisions start again. A subscriber
    /// still listening was reported every frame since it registered, so its hub is kept.
    pub(crate) fn begin_agent_events(&self) {
        let frames = (self.frames_rendered(), self.frames_dropped());
        let revision = self.published_revision();
        let retired = {
            let mut hub = self.agent_events.borrow_mut();
            let retired = hub.prune();
            if hub.subscribers.is_empty() {
                hub.frames = frames;
                hub.revision = revision;
            }
            retired
        };
        retire(retired);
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
        // A dropped stream stops holding the window collecting semantics from here.
        let retired = self.agent_events.borrow_mut().prune();
        retire(retired);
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
            for _ in 0..count.min(QUEUE_EVENTS as u64) {
                number += 1;
                self.emit_agent_event(Event::Frame(FrameEvent::new(window, number, presented)));
            }
        }
        if let Some(revision) = self.published_revision() {
            let changed = {
                let mut hub = self.agent_events.borrow_mut();
                hub.revision.replace(revision) != Some(revision)
            };
            if changed {
                self.emit_agent_event(Event::Semantics(SemanticsEvent::new(window, revision)));
            }
        }
    }

    /// The window closes: its last event says so, and every stream ends after it.
    pub(crate) fn end_agent_events(&self) {
        let window = self.agent_window();
        let closed = Event::Window(WindowEvent::new(window, false));
        for wait in self.agent_waits.borrow_mut().iter_mut() {
            wait.note_event(closed.kind());
        }
        let woken = self.agent_events.borrow_mut().end(window, &closed);
        wake_readers(woken);
    }
}

impl UiRuntime {
    /// A subscription the drain took for `presentation`: answered `gone` when the presentation
    /// closed after it was sent, registered otherwise.
    pub(super) fn serve_subscription(
        &self,
        presentation: PresentationId,
        filters: Vec<EventFilter>,
        reply: Reply<AgentEvents>,
        report: &mut DrainReport,
    ) {
        let window = super::agent::window_of(presentation);
        let Some(state) = self.presentations.get(presentation) else {
            reply.send(Err(AgentError::PresentationGone.into_error(window)));
            report.dropped_stale += 1;
            return;
        };
        let reply = ReplySender::new(reply, window, super::agent::issued_of(state), |_, _| {});
        self.subscribe_agent_events(state, filters, &reply);
        report.invoked += 1;
    }

    /// The owner half of `AgentWindow::subscribe`: registers the subscription and answers with
    /// its stream.
    pub(super) fn subscribe_agent_events(
        &self,
        state: &PresentationState,
        filters: Vec<EventFilter>,
        reply: &ReplySender<AgentEvents>,
    ) {
        let semantics = filters
            .iter()
            .any(|filter| filter.kind == EventKind::Semantics)
            .then(|| state.semantics_host().ensure_semantics());
        let wants_tree = semantics.is_some();
        // Dropped streams free their slots before the bound is checked.
        let retired = state.agent_events.borrow_mut().prune();
        retire(retired);
        let result = state
            .agent_events
            .borrow_mut()
            .subscribe(filters, semantics);
        let subscribed = wants_tree && result.is_ok();
        // Answered first: the redraw below reaches the platform's wake, which is user code.
        send_reply(reply, None, result.map(flui_view::__runtime::agent_events));
        if subscribed {
            // Collection starts at the next frame: ask for one, as vending an agent does.
            self.request_redraw_for(state);
        }
    }

    /// Emits what the frame the owner just ran left to report, in every presentation.
    pub(crate) fn publish_agent_events(&self) {
        for presentation in self.presentations.iter() {
            presentation.publish_frame_events();
        }
    }
}
