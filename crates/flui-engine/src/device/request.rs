//! Device request, health, and snapshot types shared between the device
//! worker, timestamps, and the raster executor (ADR-0305 §8, ADR-0458 §3 M3).

use std::{num::NonZeroU64, sync::Arc};

use web_time::Instant;

/// The identity of one device request an executor started.
///
/// Minted by the executor, once per request, and never reissued: a backend
/// installs the answer to the ticket the executor names and drops any other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeviceRequestId(NonZeroU64);

impl DeviceRequestId {
    pub(crate) const fn new(raw: NonZeroU64) -> Self {
        Self(raw)
    }
}

impl std::fmt::Display for DeviceRequestId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// What a backend calls, from whichever thread answers a device request,
/// once the answer can be installed: it schedules the executor's next turn
/// (the owner's frame inline, the raster thread's doorbell threaded).
///
/// It only schedules, so the caller holds nothing it needs back. A wake that
/// panics is contained, its text logged on `flui.gpu` and its payload
/// discarded, since the thread that answered has nobody to hand it to.
#[derive(Clone)]
pub struct DeviceWaker(Arc<dyn Fn() + Send + Sync>);

impl DeviceWaker {
    pub(crate) fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self(wake)
    }

    /// Schedule the executor's turn that installs the answer.
    pub fn wake(&self) {
        let mut caught = flui_foundation::panic::FirstPanic::new();
        let _woken = caught.contain(|| (self.0)());
        if let Some(payload) = caught.into_payload() {
            // Nobody on this thread can take it: its text is logged, so the
            // wake that never came is told, once the payload is discarded,
            // since a subscriber is user code too.
            let text = flui_foundation::panic::payload_text(&*payload)
                .unwrap_or("non-text payload")
                .to_owned();
            flui_foundation::panic::discard_payload(payload);
            tracing::error!(
                target: "flui.gpu",
                panic = %text,
                "the wake of an answered device request panicked",
            );
        }
    }
}

impl std::fmt::Debug for DeviceWaker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceWaker").finish_non_exhaustive()
    }
}

/// Where the context's device stands, as the owner reads it in
/// `RasterSender::device`.
///
/// While the device is lost every frame settles `FrameStatus::DeviceLost`.
///
/// # Examples
///
/// ```
/// use flui_engine::device::DeviceHealth;
///
/// assert!(!DeviceHealth::Healthy.is_lost());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum DeviceHealth {
    /// The device renders.
    #[default]
    Healthy,
    /// The device was lost and the executor rebuilds it on a backoff:
    /// `attempts` rebuilds failed in a row so far, none when the loss was
    /// just seen.
    Rebuilding {
        /// Consecutive failed rebuilds.
        attempts: u32,
    },
    /// The rebuild was given up after `attempts` consecutive failures. The
    /// device stays lost until the owner probes again and sends the device
    /// in a `RasterCommand::RetryDevice`.
    GivenUp {
        /// Consecutive failed rebuilds when the rebuild was given up.
        attempts: u32,
    },
}

impl DeviceHealth {
    /// Whether the device is lost: rebuilding or given up.
    #[must_use]
    pub const fn is_lost(self) -> bool {
        match self {
            Self::Healthy => false,
            Self::Rebuilding { .. } | Self::GivenUp { .. } => true,
        }
    }
}

/// The `RetryDevice` commands an executor served (ADR-0305 §8), as its owner
/// reads them in one read: a retry the owner sent past `served` is still on
/// its way, and one served without the device it carried being adopted
/// (its adoption panicked) left the device given up.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct DeviceRetryStats {
    /// Every retry served, adopted or not.
    pub served: u64,
    /// The retries served whose device was not adopted.
    pub unadopted: u64,
}

/// How many times an executor let go of the painter its slots share and the
/// recordings its owners count on with it: a device rebuilt, or a render that
/// panicked and failed its frame (ADR-0305 §7). A frame drawn again without
/// what panicked is shown by a new painter and not counted, since it costs no
/// other window a repaint (ADR-0540 §5). An owner that reads another count
/// than the one it read before its window's last frame owes that window a full
/// repaint: the recordings and caches the window's last scene was drawn from
/// are gone, so a version held for a retry is not republished (ADR-0304 §7).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PainterEpoch(u64);

impl PainterEpoch {
    /// Total number of painter resets recorded so far.
    #[must_use]
    pub const fn count(self) -> u64 {
        self.0
    }

    /// The count after one more reset. It saturates rather than wraps, at a
    /// count no executor reaches.
    #[must_use]
    pub(crate) fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

impl std::fmt::Display for PainterEpoch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// The context's device as the executor last published it, read under one lock
/// by `RasterSender::device`. The executor writes `health`, `retry_at` and
/// `retries` together, so those three are of one turn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct DeviceSnapshot {
    /// Where the device stands.
    pub health: DeviceHealth,
    /// When the executor must next turn for the lost device: the owner runs
    /// a turn then. That is the next rebuild, or the deadline of the request
    /// under way, whose answer wakes the owner sooner. `None` while the
    /// device renders or its rebuild is given up.
    pub retry_at: Option<Instant>,
    /// The `RetryDevice` commands the executor has served (ADR-0305 §8). A
    /// retry counted here is one whose adoption `health` already shows.
    pub retries: DeviceRetryStats,
    /// How many times the executor let its painter go and counted it
    /// ([`PainterEpoch`]; ADR-0305 §7, §8). A window whose last frame was drawn
    /// before the count moved repaints in full. It moves when the painter is let
    /// go, which is before the turn publishes the health that reset left.
    pub painter_epoch: PainterEpoch,
}
