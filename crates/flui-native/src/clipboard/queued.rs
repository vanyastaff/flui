//! The bytes of the writes a clipboard's queue holds, counted so that the
//! queue stays bounded: Win32 and the Apple hosts hand each write to a
//! thread of their own, and an application that copies faster than the
//! system takes the copies would otherwise pile them up in memory.

#![forbid(unsafe_code)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_platform::ClipboardWrite;

/// The most bytes of writes a queue holds at once, besides a write that
/// comes to an empty queue, which is taken whatever its size: no host keeps
/// a size limit of its own on a write. Past it a write is refused
/// [`ClipboardError::Unavailable`](flui_platform::ClipboardError::Unavailable),
/// which a retry once the queue drains can fix.
pub(crate) const MAX_QUEUED_BYTES: usize = crate::host::MAX_TEXT;

/// The bytes of the writes in one queue. A clone counts into the same total.
#[derive(Clone, Debug, Default)]
pub(crate) struct QueuedBytes(Arc<AtomicUsize>);

impl QueuedBytes {
    /// Count the bytes of `write`, every format it carries included, until
    /// the reservation drops; `None` past [`MAX_QUEUED_BYTES`].
    pub(crate) fn reserve(&self, write: &ClipboardWrite) -> Option<Reservation> {
        let bytes = write
            .payloads()
            .iter()
            .map(|payload| usize::try_from(payload.byte_len()).unwrap_or(usize::MAX))
            .fold(write.as_text().len(), usize::saturating_add);
        self.reserve_bytes(bytes)
    }

    fn reserve_bytes(&self, bytes: usize) -> Option<Reservation> {
        self.0
            .try_update(Ordering::AcqRel, Ordering::Acquire, |held| {
                if held == 0 {
                    return Some(bytes);
                }
                held.checked_add(bytes)
                    .filter(|total| *total <= MAX_QUEUED_BYTES)
            })
            .ok()?;
        Some(Reservation {
            queued: self.clone(),
            bytes,
        })
    }

    /// The bytes counted now.
    #[cfg(test)]
    pub(crate) fn held(&self) -> usize {
        self.0.load(Ordering::Acquire)
    }
}

/// The bytes of one queued write, counted in its queue's total until it
/// drops.
#[derive(Debug)]
pub(crate) struct Reservation {
    queued: QueuedBytes,
    bytes: usize,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.queued.0.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A queue holds writes up to its byte bound, besides a lone write of
    /// any size; past it a write is refused, and a write that left gives its
    /// bytes back.
    #[test]
    fn a_queue_holds_writes_up_to_its_byte_bound() {
        let queued = QueuedBytes::default();
        let lone = queued
            .reserve_bytes(MAX_QUEUED_BYTES * 2)
            .expect("a lone write");
        assert!(queued.reserve_bytes(1).is_none(), "past the bound");
        drop(lone);
        let half = queued.reserve_bytes(MAX_QUEUED_BYTES / 2).expect("half");
        let rest = queued
            .reserve_bytes(MAX_QUEUED_BYTES - MAX_QUEUED_BYTES / 2)
            .expect("up to the bound");
        assert!(queued.reserve_bytes(1).is_none(), "past the bound");
        drop(half);
        assert!(queued.reserve_bytes(1).is_some(), "bytes given back");
        drop(rest);
        assert_eq!(queued.held(), 0);
    }

    /// A write counts its text and every payload beside it.
    #[test]
    fn a_write_counts_every_format_it_carries() {
        use flui_platform::transfer::data::TransferPayload;
        let queued = QueuedBytes::default();
        let write = ClipboardWrite::text("four").with(TransferPayload::Html("<b>".to_owned()));
        let _reserved = queued.reserve(&write).expect("a lone write");
        assert_eq!(queued.held(), 7);
    }
}
