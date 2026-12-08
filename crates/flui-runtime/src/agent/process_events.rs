//! The events of the application rather than of a window (the `app.reloaded` event, ADR-0393 §5): one
//! bounded log the service keeps, read by every subscription that selects them through a cursor
//! of its own.
//!
//! The log holds the last [`HELD`] events. A subscription reads from the event after the last one
//! it took; one that fell behind past the log's start reads an `events.gap` counting the events it missed,
//! then the oldest one held, as a window's stream does. Locked only to push, or to clone one event
//! out: nothing that is not this module's runs under the lock.

use std::collections::VecDeque;

use flui_foundation::sync::CrossThreadMutex;
use flui_protocol::events::{Event, GapEvent};

/// The most events the log holds; the oldest goes when another is pushed past it.
pub(super) const HELD: usize = 256;

#[derive(Default)]
pub(super) struct ProcessEvents {
    inner: CrossThreadMutex<Log>,
}

/// Events are numbered from 0 in the order they were pushed; `events` holds `first..end`.
#[derive(Default)]
struct Log {
    events: VecDeque<Event>,
    /// The number of `events[0]`.
    first: u64,
    /// The number the next event pushed takes.
    end: u64,
}

/// Where one subscription reads the log: the number of the next event it takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Cursor(u64);

impl ProcessEvents {
    /// Hold `event` for every subscription made before now.
    pub(super) fn push(&self, event: Event) {
        let mut log = self.inner.lock();
        let dropped = if log.events.len() >= HELD {
            log.first = log.first.saturating_add(1);
            log.events.pop_front()
        } else {
            None
        };
        log.events.push_back(event);
        log.end = log.end.saturating_add(1);
        drop(log);
        drop(dropped);
    }

    /// A cursor that reads the events pushed from now on.
    pub(super) fn cursor(&self) -> Cursor {
        Cursor(self.inner.lock().end)
    }

    /// Whether `cursor` has an event to read: one pushed since, or a gap.
    pub(super) fn pending(&self, cursor: Cursor) -> bool {
        cursor.0 < self.inner.lock().end
    }

    /// The next event at `cursor`, which moves past it: an `events.gap` first when the events it had not
    /// read went out of the log; `None` when it read every event pushed.
    pub(super) fn next(&self, cursor: &mut Cursor) -> Option<Event> {
        let log = self.inner.lock();
        if cursor.0 < log.first {
            let missed = log.first - cursor.0;
            cursor.0 = log.first;
            return Some(Event::EventsGap(GapEvent::new(missed)));
        }
        let at = usize::try_from(cursor.0 - log.first).ok()?;
        let event = log.events.get(at)?.clone();
        cursor.0 = cursor.0.saturating_add(1);
        Some(event)
    }
}
