//! Announcements: messages spoken to the user without a node of the author's
//! own (ADR-0204 §4).
//!
//! AccessKit has no announcement API, so a presentation keeps two synthetic
//! live-region nodes, polite and assertive, as the last children of its root,
//! and an announcement is a change of one node's value. [`Announcements`] is
//! the presentation's queue and the identities of those nodes; it outlives
//! any one [`SemanticsOwner`](crate::SemanticsOwner), which accessibility
//! enable and disable replace. [`Announcer`] is the handle application code
//! holds.
//!
//! An accepted message is queued before the frame is requested, and leaves
//! the queue once an update carrying it is delivered, or when the full queue
//! drops it for a later one ([`Announcer::MAX_PENDING`]): a failed delivery,
//! or a frame request that does not lead to a frame, leaves it for the next
//! one.

use flui_foundation::sync::{CrossThreadMutex, CrossThreadMutexGuard};
use std::collections::VecDeque;
use std::sync::{Arc, Weak};

use flui_protocol::{events::AnnouncementJournal, tree::TreeRevision};

use crate::identity::AccessibilityNodeId;
use crate::regions::SemanticsRegionId;
use crate::role::Urgency;

/// Appended to a repeated message so the node's value changes and the
/// adapter announces it again: a zero-width space, which no screen reader
/// speaks.
const REPEAT_MARK: char = '\u{200B}';

/// What one urgency's node shows and what waits to replace it.
#[derive(Debug, Default)]
struct Channel {
    /// Accepted, undelivered messages, oldest first, each with the number it
    /// was accepted under: at most [`Announcer::MAX_PENDING`], the oldest
    /// dropped to make room.
    pending: VecDeque<(u64, Arc<str>)>,
    /// The number the next accepted message takes.
    next_seq: u64,
    /// The value the node was last delivered with.
    shown: String,
}

impl Channel {
    /// Accepts `message`, dropping the oldest pending one when the channel
    /// is full ([`Announcer::MAX_PENDING`]); `true` when one was dropped.
    fn push(&mut self, message: &str) -> bool {
        let full = self.pending.len() == Announcer::MAX_PENDING;
        if full {
            self.pending.pop_front();
        }
        // A `u64` taken one per accepted message does not reach its end.
        self.pending.push_back((self.next_seq, Arc::from(message)));
        self.next_seq += 1;
        full
    }

    /// The value the node shows once the pending messages, and `extra` after
    /// them, are delivered: one line per message, marked when it repeats what
    /// the node shows.
    fn next_value(&self, extra: Option<&str>) -> Option<String> {
        if self.pending.is_empty() && extra.is_none() {
            return None;
        }
        let mut joined = self
            .pending
            .iter()
            .map(|(_, message)| &**message)
            .chain(extra)
            .collect::<Vec<&str>>()
            .join("\n");
        // A message may end in the mark itself; trimmed, the value alternates
        // against what the node shows for every message, so it always changes.
        joined.truncate(joined.trim_end_matches(REPEAT_MARK).len());
        let shown = self.shown.trim_end_matches(REPEAT_MARK);
        Some(if joined == shown && !self.shown.ends_with(REPEAT_MARK) {
            let mut marked = joined;
            marked.push(REPEAT_MARK);
            marked
        } else {
            joined
        })
    }
}

/// How many delivered announcements the journal holds for an agent.
const JOURNAL_CAPACITY: usize = 256;

/// The announcements delivered so far, for an agent to read
/// (`window.announcements`): assistive technology hears the node values,
/// an agent reads the messages.
#[derive(Debug, Default)]
struct Journal {
    entries: VecDeque<flui_protocol::events::Announcement>,
    /// The sequence number the last delivered announcement took.
    last_seq: u64,
}

impl Journal {
    fn record(&mut self, urgency: Urgency, message: String, revision: TreeRevision) {
        self.last_seq = self.last_seq.saturating_add(1);
        if self.entries.len() == JOURNAL_CAPACITY {
            self.entries.pop_front();
        }
        self.entries
            .push_back(flui_protocol::events::Announcement::new(
                self.last_seq,
                match urgency {
                    Urgency::Polite => flui_protocol::events::AnnouncementUrgency::Polite,
                    Urgency::Assertive => flui_protocol::events::AnnouncementUrgency::Assertive,
                },
                message,
                revision,
            ));
    }

    fn read(&self, since: Option<u64>, max_entries: Option<u32>) -> AnnouncementJournal {
        let since = since.unwrap_or(0);
        let first_held = self
            .entries
            .front()
            .map_or(self.last_seq + 1, |entry| entry.seq);
        let dropped = first_held.saturating_sub(since.saturating_add(1));
        let max = max_entries.map_or(usize::MAX, |max| usize::try_from(max).unwrap_or(usize::MAX));
        AnnouncementJournal::new(
            self.entries
                .iter()
                .filter(|entry| entry.seq > since)
                .take(max)
                .cloned()
                .collect(),
            dropped,
        )
    }
}
#[derive(Debug, Default)]
struct Queue {
    /// Whether an owner publishes: with no assistive technology listening a
    /// message has no one to reach, and is not kept for a later one.
    listening: bool,
    polite: Channel,
    assertive: Channel,
    journal: Journal,
}

impl Queue {
    fn channel(&mut self, urgency: Urgency) -> &mut Channel {
        match urgency {
            Urgency::Assertive => &mut self.assertive,
            Urgency::Polite => &mut self.polite,
        }
    }
}

/// The node values one publication carries and the messages they consumed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PreparedAnnouncements {
    /// The polite node's value.
    pub(crate) polite: String,
    /// The assertive node's value.
    pub(crate) assertive: String,
    /// Per urgency, polite first: the messages the value carries, which are
    /// journaled once it is delivered, and the number below which every
    /// accepted message is in it. A message the full queue dropped while the
    /// update was out was still spoken, so it is journaled from here.
    consumed_announcements: [ConsumedAnnouncements; 2],
    /// A polite message this publication alone carries, after the queued
    /// ones: it is journaled once delivered and never queued, so an attempt
    /// that fails leaves nothing to speak on the next one.
    transient: Option<String>,
}

/// One urgency's share of a [`PreparedAnnouncements`].
#[derive(Debug, Clone, PartialEq, Eq)]
struct ConsumedAnnouncements {
    messages: Vec<Arc<str>>,
    below: u64,
}

impl ConsumedAnnouncements {
    fn of(channel: &Channel) -> Self {
        Self {
            messages: channel
                .pending
                .iter()
                .map(|(_, message)| Arc::clone(message))
                .collect(),
            below: channel.next_seq,
        }
    }
}

/// A presentation's announcement queue and the identities of its two
/// announcer nodes.
///
/// Cloning shares the queue. The pipeline that owns a presentation's
/// semantics keeps one and installs a clone in each
/// [`SemanticsOwner`](crate::SemanticsOwner) it creates
/// ([`SemanticsOwner::set_announcements`](crate::SemanticsOwner::set_announcements)).
#[derive(Debug, Clone)]
pub struct Announcements {
    /// Locked because an [`Announcer`] is a `handle` (ADR-0323 §2): it
    /// queues from whichever thread holds it, while the owner thread
    /// prepares and commits.
    queue: Arc<CrossThreadMutex<Queue>>,
    polite: AccessibilityNodeId,
    assertive: AccessibilityNodeId,
}

impl Announcements {
    /// A queue whose nodes publish under `polite` and `assertive`, two
    /// identities from the presentation's
    /// [`SemanticsIdentitySource`](crate::SemanticsIdentitySource).
    #[must_use]
    pub fn new(polite: SemanticsRegionId, assertive: SemanticsRegionId) -> Self {
        Self {
            queue: Arc::default(),
            polite: polite.accessibility_id(),
            assertive: assertive.accessibility_id(),
        }
    }

    /// A handle that queues messages and then calls `request_frame`, so an
    /// idle presentation produces the frame that publishes them.
    #[must_use]
    pub fn announcer(&self, request_frame: Arc<dyn Fn() + Send + Sync>) -> Announcer {
        Announcer {
            queue: Arc::downgrade(&self.queue),
            request_frame,
        }
    }

    /// Whether an owner publishes these announcements. While no one listens,
    /// [`Announcer::announce`] accepts and drops messages, and pending ones
    /// are dropped: a screen reader that connects later is not read a backlog.
    pub fn set_listening(&self, listening: bool) {
        let mut queue = self.lock();
        queue.listening = listening;
        if !listening {
            queue.polite.pending.clear();
            queue.assertive.pending.clear();
        }
    }

    /// The identity of the node an announcement of `urgency` is written to.
    #[must_use]
    pub fn node_id(&self, urgency: Urgency) -> AccessibilityNodeId {
        match urgency {
            Urgency::Assertive => self.assertive,
            Urgency::Polite => self.polite,
        }
    }

    /// Whether a message waits for delivery.
    pub(crate) fn has_pending(&self) -> bool {
        let queue = self.lock();
        !(queue.polite.pending.is_empty() && queue.assertive.pending.is_empty())
    }

    /// The values the next publication carries, with `transient` spoken
    /// politely after the queued messages by this publication only, unless it
    /// is longer than [`Announcer::MAX_MESSAGE_BYTES`]. Nothing
    /// leaves the queue until [`Self::commit`].
    pub(crate) fn prepare(&self, transient: Option<&str>) -> PreparedAnnouncements {
        let queue = self.lock();
        // The bound `Announcer::announce` refuses past holds here too, so a
        // route name an application wrote is not spoken past it.
        let transient = transient.filter(|message| {
            queue.listening && !message.is_empty() && message.len() <= Announcer::MAX_MESSAGE_BYTES
        });
        PreparedAnnouncements {
            polite: queue
                .polite
                .next_value(transient)
                .unwrap_or_else(|| queue.polite.shown.clone()),
            assertive: queue
                .assertive
                .next_value(None)
                .unwrap_or_else(|| queue.assertive.shown.clone()),
            consumed_announcements: [
                ConsumedAnnouncements::of(&queue.polite),
                ConsumedAnnouncements::of(&queue.assertive),
            ],
            transient: transient.map(str::to_owned),
        }
    }

    /// Records `delivered` as what the nodes show and removes the messages
    /// it consumed, journaling them as delivered with `revision`. A message
    /// accepted after [`Self::prepare`] stays, whatever the queue dropped
    /// meanwhile.
    pub(crate) fn commit(&self, delivered: &PreparedAnnouncements, revision: TreeRevision) {
        let mut queue = self.lock();
        let Queue {
            polite,
            assertive,
            journal,
            ..
        } = &mut *queue;
        for (urgency, channel, value, consumed_announcements) in [
            (
                Urgency::Polite,
                polite,
                &delivered.polite,
                &delivered.consumed_announcements[0],
            ),
            (
                Urgency::Assertive,
                assertive,
                &delivered.assertive,
                &delivered.consumed_announcements[1],
            ),
        ] {
            while channel
                .pending
                .front()
                .is_some_and(|(seq, _)| *seq < consumed_announcements.below)
            {
                channel.pending.pop_front();
            }
            for message in &consumed_announcements.messages {
                journal.record(urgency, message.to_string(), revision);
            }
            channel.shown.clone_from(value);
        }
        if let Some(message) = &delivered.transient {
            journal.record(Urgency::Polite, message.clone(), revision);
        }
    }

    /// The delivered announcements after `since`, at most `max_entries`, as
    /// `window.announcements` answers: the journal outlives each owner,
    /// keeps the last 256 and counts what it no longer holds.
    #[must_use]
    pub fn journal(&self, since: Option<u64>, max_entries: Option<u32>) -> AnnouncementJournal {
        self.lock().journal.read(since, max_entries)
    }

    fn lock(&self) -> CrossThreadMutexGuard<'_, Queue> {
        lock(&self.queue)
    }
}

/// The queue's lock. No user code runs under it.
fn lock(queue: &CrossThreadMutex<Queue>) -> CrossThreadMutexGuard<'_, Queue> {
    queue.lock()
}

/// What [`enqueue`] did with a message.
enum EnqueueOutcome {
    /// No one listens, so nothing was queued and no frame is owed.
    NotListening,
    /// Queued, or empty and not spoken; `dropped` when the full queue let
    /// its oldest message go to make room.
    Queued { dropped: bool },
}

/// Queues `message`.
fn enqueue(queue: &CrossThreadMutex<Queue>, message: &str, urgency: Urgency) -> EnqueueOutcome {
    let mut queue = lock(queue);
    if !queue.listening {
        return EnqueueOutcome::NotListening;
    }
    let dropped = !message.is_empty() && queue.channel(urgency).push(message);
    EnqueueOutcome::Queued { dropped }
}

/// Speaks a message to the user through assistive technology, without a
/// visible change.
///
/// Acquire it from `LifecycleContext::announcer` in a lifecycle hook and keep
/// it; it is `Send`, so a completion on another thread can announce. A
/// declarative live region (`Semantics::live_region`) is the primary way to
/// make a change heard; announce what has no node of its own, such as
/// "Message sent".
#[derive(Clone)]
pub struct Announcer {
    queue: Weak<CrossThreadMutex<Queue>>,
    request_frame: Arc<dyn Fn() + Send + Sync>,
}

// A completion on another thread announces through a clone: the queue's lock
// exists for that, so the handle staying `Send + Sync` is held here.
const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Announcer>();
};

/// Why an announcement was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AnnounceError {
    /// The presentation the announcer belongs to has closed.
    #[error("the presentation that would announce has closed")]
    PresentationClosed,
    /// The message is longer than [`Announcer::MAX_MESSAGE_BYTES`].
    #[error(
        "an announcement of {bytes} bytes is longer than the {max} an announcer accepts",
        max = Announcer::MAX_MESSAGE_BYTES
    )]
    #[non_exhaustive]
    MessageTooLong {
        /// The message's length in bytes.
        bytes: usize,
    },
}

impl Announcer {
    /// The longest message, in UTF-8 bytes, that [`Self::announce`] accepts:
    /// several hundred words, past what a screen reader user hears out, so a
    /// longer one is a mistake the author is told of rather than a backlog.
    pub const MAX_MESSAGE_BYTES: usize = 4096;

    /// How many messages of one urgency wait for a frame. Past it the oldest
    /// is dropped, with a `debug` event: the waiting messages are spoken as
    /// one value when the next frame publishes them, and the latest are the
    /// ones still current then.
    pub const MAX_PENDING: usize = 16;

    /// Queues `message` for the next frame and requests that frame.
    ///
    /// Messages of one frame are spoken together, one per line; a message
    /// equal to the last one is still spoken. While no assistive technology
    /// listens the message is accepted and dropped. An empty message is
    /// accepted and not spoken. At most [`Self::MAX_PENDING`] messages of one
    /// urgency wait: one more drops the oldest that waits.
    ///
    /// # Errors
    /// [`AnnounceError::PresentationClosed`] once the presentation is gone;
    /// [`AnnounceError::MessageTooLong`] for a message longer than
    /// [`Self::MAX_MESSAGE_BYTES`], which is not queued.
    pub fn announce(
        &self,
        message: impl AsRef<str>,
        urgency: Urgency,
    ) -> Result<(), AnnounceError> {
        let message = message.as_ref();
        let queue = self
            .queue
            .upgrade()
            .ok_or(AnnounceError::PresentationClosed)?;
        if message.len() > Self::MAX_MESSAGE_BYTES {
            return Err(AnnounceError::MessageTooLong {
                bytes: message.len(),
            });
        }
        // Queued first, so a frame that runs before the request returns
        // still finds the message.
        let EnqueueOutcome::Queued { dropped } = enqueue(&queue, message, urgency) else {
            return Ok(());
        };
        drop(queue);
        // After the lock is let go: a subscriber is the application's code.
        if dropped {
            tracing::debug!(
                target: "flui_semantics::announce",
                ?urgency,
                max_pending = Self::MAX_PENDING,
                "the announcement queue was full; its oldest message was dropped"
            );
        }
        (self.request_frame)();
        Ok(())
    }
}

impl std::fmt::Debug for Announcer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Announcer")
            .field("open", &(self.queue.strong_count() > 0))
            .finish_non_exhaustive()
    }
}
