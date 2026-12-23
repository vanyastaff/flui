//! How much of another application's content a host reads at once. It lives
//! beside the table because the owner thread, which names no feature, opens
//! an intent's documents, and the drag feature reads a drop's.

/// The most reads of another application's data a host runs at once, each on a
/// thread of its own: the bytes of a dropped URI and the workers that open an
/// intent's documents on Android, and the representations of a drop on
/// Windows. The application can hold a read for as long as it likes and ignore
/// its cancellation, so more threads would only be more held; the reads past
/// them wait for one to come back.
#[cfg(any(windows, target_os = "android", test))]
pub(crate) const MAX_PROVIDER_READS: usize = 4;
