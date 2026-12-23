//! How much a host carries to and from another application, and for how long:
//! what a clipboard's reader or writer, a drop's data and an opened document's
//! bytes have in common, whatever the OS moves them by.
//!
//! The other application decides when its side of a transfer moves, and can
//! hang, ask faster than it reads or ignore a cancellation. So each user of
//! these bounds (a clipboard, a drag's target, its source, the documents of an
//! intent) counts its own transfers against them, and one held to its bound
//! leaves the others theirs. They live beside the table because the owner
//! thread, which names no feature, opens an intent's documents.

use std::time::Duration;

/// How long a transfer waits for the other application: for the whole of what
/// one pipe or one read carries, or for the next step where the protocol has
/// steps (a chunk of an X11 `INCR` transfer).
pub(crate) const TRANSFER_TIMEOUT: Duration = Duration::from_secs(5);

/// The most transfers one user of the bounds runs at once. Most hold a thread
/// until the other application moves or the timeout passes, so more would only
/// be more held: a read past them waits for one to come back, and an answer to
/// another application is refused.
pub(crate) const MAX_TRANSFERS: usize = 4;

/// The most reads that wait for one of the [`MAX_TRANSFERS`]; one more is
/// refused as busy. A read whose request was dropped gives its place in the
/// wait back when the next is asked for.
pub(crate) const MAX_WAITING_TRANSFERS: usize = 64;

/// The most bytes one X11 request carries of an answer: a larger one goes
/// `INCR`, in chunks of this size, though the server would take it whole, so no
/// one request holds the server for long.
#[cfg(x11_host)]
pub(crate) const MAX_CHUNK: usize = 256 * 1024;
