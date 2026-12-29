//! A counting tree observer over the ADR-0040 observation seam.
//!
//! It reaches the trees only through `flui_sdk::foundation::observe`, with no tree access in
//! its surface. An application installs an [`InspectorCounters`] with `flui-app`'s
//! `AppConfig::dev_tree_observer`, whose factory each UI runtime asks once
//! for its observer, and it tallies mounts, moves, rebuilds (with per-cause
//! counts), and unmounts as the tree mutates. No locks in the public surface.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use flui_sdk::foundation::RebuildReason;
use flui_sdk::foundation::observe::{
    ElementMounted, ElementMoved, ElementRebuilt, ElementUnmounted, TreeObserver,
};

/// Counting/logging [`TreeObserver`].
///
/// A handle to one set of counters: a clone shares them. The runtime's owner
/// thread counts through the clone it installs, and the application reads a
/// [`snapshot`](Self::snapshot) from any thread through another clone. The
/// development hook's factory is `Send + Sync` and hands each runtime
/// `Rc::new(counters.clone())`, since the seam holds its observer in an `Rc`
/// (ADR-0323 §1) and the counters are the part that crosses. Interior state is
/// therefore private atomics; nothing here exposes a lock.
/// Counter updates use `Relaxed` (bare tallies; the observation contract
/// serializes emissions per UI runtime), while the end-of-stream flag is
/// Release/Acquire so a snapshot that observes the stream end also
/// observes every count that preceded it.
#[derive(Debug, Clone, Default)]
pub struct InspectorCounters(Arc<Counts>);

#[derive(Debug, Default)]
struct Counts {
    mounts: AtomicU64,
    unmounts: AtomicU64,
    rebuilds: AtomicU64,
    moves: AtomicU64,
    per_reason: [AtomicU64; RebuildReason::COUNT],
    detached: AtomicBool,
}

impl InspectorCounters {
    /// Fresh counters at zero, the same as `Default`.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Snapshot for display. Each counter is individually monotonic, but
    /// the snapshot reads independent atomics without a lock, so
    /// cross-counter consistency is NOT guaranteed (a snapshot taken
    /// mid-frame may show a mount whose paired rebuild is not yet counted).
    /// Per-counter monotonicity is the only invariant. Clones values out,
    /// returns no guard.
    #[must_use]
    pub fn snapshot(&self) -> InspectorSnapshot {
        // Acquire on the final flag FIRST: it pairs with the Release store
        // in `detached()`, so a snapshot observing `is_final() == true`
        // also observes every count the emitting thread made before the
        // stream ended. Counters themselves stay Relaxed — mid-stream
        // snapshots promise per-counter monotonicity only.
        let detached = self.0.detached.load(Ordering::Acquire);
        let mut per_reason = [0u64; RebuildReason::COUNT];
        for (slot, counter) in per_reason.iter_mut().zip(&self.0.per_reason) {
            *slot = counter.load(Ordering::Relaxed);
        }
        InspectorSnapshot {
            mounts: self.0.mounts.load(Ordering::Relaxed),
            unmounts: self.0.unmounts.load(Ordering::Relaxed),
            rebuilds: self.0.rebuilds.load(Ordering::Relaxed),
            moves: self.0.moves.load(Ordering::Relaxed),
            per_reason,
            detached,
        }
    }
}

impl TreeObserver for InspectorCounters {
    fn element_mounted(&self, event: &ElementMounted) {
        self.0.mounts.fetch_add(1, Ordering::Relaxed);
        tracing::debug!(element = ?event.element, parent = ?event.parent, slot = event.slot, "inspector: mounted");
    }

    fn element_moved(&self, event: &ElementMoved) {
        self.0.moves.fetch_add(1, Ordering::Relaxed);
        tracing::debug!(element = ?event.element, parent = ?event.parent, slot = event.slot, "inspector: moved");
    }

    fn element_rebuilt(&self, event: &ElementRebuilt) {
        self.0.rebuilds.fetch_add(1, Ordering::Relaxed);
        for reason in event.reasons.iter() {
            if let Some(counter) = self.0.per_reason.get(reason as u8 as usize) {
                counter.fetch_add(1, Ordering::Relaxed);
            }
        }
        tracing::debug!(element = ?event.element, reasons = %event.reasons, "inspector: rebuilt");
    }

    fn element_unmounted(&self, event: &ElementUnmounted) {
        self.0.unmounts.fetch_add(1, Ordering::Relaxed);
        tracing::debug!(element = ?event.element, "inspector: unmounted");
    }

    fn detached(&self) {
        // Release pairs with the Acquire in `snapshot()`: a reader that
        // sees the final flag sees every count that preceded it.
        self.0.detached.store(true, Ordering::Release);
        tracing::debug!("inspector: stream detached");
    }
}

/// Point-in-time counters. `#[non_exhaustive]` — fields append.
#[non_exhaustive]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InspectorSnapshot {
    /// Elements mounted since attach (including replay-seeded mounts).
    pub mounts: u64,
    /// Elements unmounted since attach.
    pub unmounts: u64,
    /// Completed builds since attach (first builds included — see
    /// `ElementRebuilt`'s docs).
    pub rebuilds: u64,
    /// Moves (reparents + keyed reorders) since attach.
    pub moves: u64,
    /// Per-reason rebuild tallies; read via [`Self::rebuilds_for`].
    per_reason: [u64; RebuildReason::COUNT],
    /// Whether the stream ended (`detached()` fired) before this snapshot.
    detached: bool,
}

impl InspectorSnapshot {
    /// Rebuilds whose cause set contained `reason`.
    ///
    /// A build accumulating several causes counts once per contained
    /// cause, so per-reason tallies can sum to more than
    /// [`rebuilds`](Self::rebuilds).
    #[must_use]
    pub fn rebuilds_for(&self, reason: RebuildReason) -> u64 {
        self.per_reason
            .get(reason as u8 as usize)
            .copied()
            .unwrap_or(0)
    }

    /// Whether the observation stream has ended (`detached()` fired).
    #[must_use]
    pub fn is_final(&self) -> bool {
        self.detached
    }
}
