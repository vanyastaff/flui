//! `RenderAbsorbPointer` — single-child proxy that, when active,
//! catches pointer events itself and prevents its child from
//! receiving them. Siblings *below* in the paint order also see
//! nothing (the box is "opaque" to pointers).
//!
//! # Design
//!
//! * `absorbing` is a typed `bool` boundary; setter returns
//!   `bool` change-flag for pipeline `mark_needs_paint` /
//!   `mark_needs_layout` short-circuit.
//! * Semantic contrast with [`crate::RenderIgnorePointer`]
//!   ("absorb = self-catch, nothing below" vs "ignore = nothing
//!   here, pointers fall through") lives in `hit_test` — both objects
//!   share the same transparent-proxy layout/paint pipeline so the
//!   `hit_test` body is the *only* place the semantic differs.

use flui_foundation::Single;
use flui_foundation::geometry::Offset;

use flui_rendering::{context::BoxHitTestContext, parent_data::BoxParentData, traits::RenderBox};

/// A render object that, when `absorbing` is true, takes any pointer
/// hit within its bounds for itself — its child is never tested.
///
/// Layout and paint are pure pass-throughs (the child is laid out
/// with the parent's constraints and painted normally); only
/// hit-test diverges.
#[derive(Debug, Clone)]
pub struct RenderAbsorbPointer {
    absorbing: bool,
    has_child: bool,
}

impl RenderAbsorbPointer {
    /// Creates an absorb-pointer render object with the given flag.
    pub const fn new(absorbing: bool) -> Self {
        Self {
            absorbing,
            has_child: false,
        }
    }

    /// Returns whether pointer events are currently absorbed.
    #[inline]
    pub fn absorbing(&self) -> bool {
        self.absorbing
    }

    /// Updates the absorbing flag and reports a semantics update when changed.
    pub fn set_absorbing(&mut self, absorbing: bool) -> flui_rendering::RenderUpdateImpact {
        if self.absorbing == absorbing {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.absorbing = absorbing;
        flui_rendering::RenderUpdateImpact::SEMANTICS
    }
}

impl Default for RenderAbsorbPointer {
    /// Defaults to `absorbing = true`.
    fn default() -> Self {
        Self::new(true)
    }
}

impl flui_foundation::inspect::Inspect for RenderAbsorbPointer {
    fn kind(&self) -> &'static str {
        "RenderAbsorbPointer"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("absorbing", &self.absorbing).default(&false);
    }
}

impl RenderBox for RenderAbsorbPointer {
    type Arity = Single;
    type ParentData = BoxParentData;

    /// `hit_test` misses outside the size before anything else, and the type
    /// has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    flui_rendering::forward_single_child_box_layout!();

    flui_rendering::forward_single_child_box_queries!();

    // paint: default pass-through (splices the child in order).

    /// What a pointer cannot reach here, an assistive technology cannot act on either: the
    /// subtree stays announced and its actions are blocked.
    fn describe_semantics_configuration(
        &self,
        config: &mut flui_semantics::SemanticsConfiguration,
    ) {
        config.set_blocks_user_actions(self.absorbing);
    }

    /// An absorbing box is a pointer barrier: a neighbour's expanded hit area
    /// never takes a position that landed on it.
    fn blocks_hit_slop(&self) -> bool {
        self.absorbing
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }
        if self.absorbing {
            // We are the target. The child is never tested.
            //
            // The truthy return IS the registration: the driver owns the
            // hit path and builds the entry from this node's own id. A node
            // that needs to appear in the path WITHOUT blocking what is
            // behind it uses `ctx.register_self_hit_entry()`.
            true
        } else if self.has_child {
            ctx.hit_test_child_at_offset(0, Offset::ZERO)
        } else {
            false
        }
    }
}

// ===========================================================================
// Tests
// ===========================================================================
