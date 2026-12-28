//! Stable identity for nodes exported to accessibility adapters.

use core::{fmt, num::NonZeroU64};

use flui_foundation::RenderId;

/// Stable OS-facing identity for one semantics boundary.
///
/// This is deliberately distinct from `SemanticsId`: `SemanticsId` locates a
/// node in the semantics arena rebuilt by the rendering pipeline, while this
/// value follows the name ([`RenderId::name`]: slot and count) of the render object that forms
/// the boundary. Configuration changes and sibling reordering therefore keep
/// the same accessibility identity, while removal and slab-slot reuse mint a
/// different value.
///
/// The all-zero value is unrepresentable. No process-global allocator is used;
/// render boundaries use the render tree's authority, while authored regions
/// use the presentation-local [`crate::SemanticsIdentitySource`].
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AccessibilityNodeId(NonZeroU64);

impl AccessibilityNodeId {
    /// Returns the packed non-zero value exposed at the platform boundary.
    #[inline]
    #[must_use]
    pub const fn as_u64(self) -> u64 {
        self.0.get()
    }

    /// Re-enters the identity space from a raw platform value.
    ///
    /// The inbound half of [`Self::as_u64`]: an assistive-technology action
    /// request carries back the same packed value the published tree
    /// exported. `None` for zero, which no exported identity ever is — a
    /// platform handing one back is out of contract, and the caller should
    /// drop the request rather than panic.
    #[inline]
    #[must_use]
    pub const fn from_u64(value: u64) -> Option<Self> {
        match NonZeroU64::new(value) {
            Some(value) => Some(Self(value)),
            None => None,
        }
    }
}

/// A render-backed identity is the packed [`SlotName`](flui_foundation::generation::SlotName)
/// of its render object, which carries no seal (ADR-0548 §4).
impl From<RenderId> for AccessibilityNodeId {
    #[inline]
    fn from(render_id: RenderId) -> Self {
        Self(
            NonZeroU64::new(render_id.name().as_u64())
                .expect("BUG: a name's count makes its packed value non-zero"),
        )
    }
}

impl fmt::Display for AccessibilityNodeId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}
