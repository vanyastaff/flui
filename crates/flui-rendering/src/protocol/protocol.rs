//! The [`Protocol`] trait: the types and rules of one layout protocol.

use std::fmt::Debug;

use super::erased_layout::{ErasedLayoutContext, LeafLayoutContext};

// ============================================================================
// SEALED TRAIT
// ============================================================================

/// Private module for sealed trait pattern.
pub(crate) mod sealed {
    /// Sealed marker trait preventing external Protocol implementations.
    pub trait Sealed {
        /// The entry of `node` when it is a node of this protocol.
        fn entry(node: &crate::storage::RenderNode) -> Option<&crate::storage::RenderEntry<Self>>
        where
            Self: super::Protocol;

        /// The entry of `node`, mutably, when it is a node of this protocol.
        fn entry_mut(
            node: &mut crate::storage::RenderNode,
        ) -> Option<&mut crate::storage::RenderEntry<Self>>
        where
            Self: super::Protocol;

        /// The walk's answers to a node without children, as this protocol's trait object.
        fn erase_leaf<'a, 'text: 'a>(
            leaf: &'a mut super::LeafLayoutContext<'text, Self>,
        ) -> &'a mut Self::ErasedLayoutContext<'a>
        where
            Self: super::Protocol;
    }
}

// ============================================================================
// PROTOCOL TRAIT
// ============================================================================

/// A layout protocol: what a parent passes down, what a child answers, and
/// how a position is tested against it.
///
/// Sealed: [`BoxProtocol`](super::BoxProtocol) (2D constraints and sizes) and
/// [`SliverProtocol`](super::SliverProtocol) (scroll-axis constraints and
/// sliver geometry) are the only implementors. Generic code names a
/// protocol's types as `P::Constraints`, `P::Geometry`, `P::Position`, ….
///
/// Paint is not part of the protocol: every render object paints through the
/// same canvas API whatever its protocol.
///
/// # Thread confinement
///
/// No bound asks for `Send` or `Sync`: every value of a protocol lives in a
/// render tree that one pipeline owner drives on its own thread (ADR-0323 §1).
pub trait Protocol: Debug + Clone + Copy + sealed::Sealed + 'static {
    /// Layout constraints from the parent.
    type Constraints: Clone + Debug + 'static;

    /// Layout geometry output, returned to the parent after layout.
    type Geometry: Clone + Debug + Default + 'static;

    /// Hit test position (an [`Offset`](flui_foundation::geometry::Offset)
    /// for the box protocol, a main-axis position for slivers).
    type Position: Clone + Debug + Default + 'static;

    /// What the layout walk answers a node with, for
    /// [`RenderObject::perform_layout_raw`](crate::traits::RenderObject::perform_layout_raw):
    /// `dyn ErasedBoxLayoutContext` or `dyn ErasedSliverLayoutContext`.
    ///
    /// [`LayoutContext`](crate::context::LayoutContext) gives it the arity and the parent data
    /// type of the node back.
    type ErasedLayoutContext<'ctx>: ErasedLayoutContext<Self> + ?Sized
    where
        Self: 'ctx;

    /// Per-node layout calculation cache stored on `RenderState<Self>`.
    ///
    /// For `BoxProtocol` this is the four-map
    /// [`BoxLayoutCache`](crate::storage::BoxLayoutCache) (intrinsic
    /// dimensions, dry layout, dry baselines); the sliver protocol carries no cache yet
    /// (`()`), so its `clear` never triggers the boundary-crossing
    /// invalidation escalation.
    type LayoutCache: crate::storage::ProtocolLayoutCache;

    /// Where `RenderState<Self>` keeps the constraints of a node's last
    /// layout and the geometry it produced: inline for the box protocol,
    /// behind one allocation made on first write for the sliver protocol,
    /// whose record would otherwise size every slot of the render slab.
    type LayoutRecord: crate::storage::LayoutRecord<Self::Geometry, Self::Constraints>;

    /// Protocol name for debugging and diagnostics.
    fn name() -> &'static str;

    /// Default geometry for uninitialized state.
    #[must_use]
    fn default_geometry() -> Self::Geometry {
        Self::Geometry::default()
    }

    /// Validate constraints before layout (returns true if valid).
    fn validate_constraints(_constraints: &Self::Constraints) -> bool {
        true
    }

    /// Records after a layout whether the node is a relayout boundary, which is where
    /// [`PipelineOwner::mark_needs_layout`](crate::pipeline::PipelineOwner::mark_needs_layout)
    /// stops. A node that has not been laid out is none, and a mark on it goes to the root.
    ///
    /// Nothing by default: a sliver is never a boundary.
    fn bootstrap_relayout_boundary(state: &crate::storage::RenderState<Self>, has_parent: bool) {
        let _ = (state, has_parent);
    }

    /// Debug-only check that a freshly computed layout result is well-formed:
    /// a finite geometry that satisfies the constraints it was laid out under.
    ///
    /// Called at every layout-commit site (leaf and container paths). The
    /// default is a no-op — sliver geometry validation is deferred to Core.2.
    /// `BoxProtocol` overrides it: a node's own size must be finite and
    /// within its constraints. The `debug_assert!` bodies compile out in release builds,
    /// leaving the override an empty call the optimizer can drop.
    fn debug_assert_layout_output(constraints: &Self::Constraints, geometry: &Self::Geometry)
    where
        Self: Sized,
    {
        let _ = (constraints, geometry);
    }

    /// Runtime validation for a freshly computed layout result before it is
    /// committed to [`RenderState`](crate::storage::RenderState).
    ///
    /// The default is a no-op. Protocols with recoverable geometry contracts
    /// override this to surface
    /// [`RenderError::InvalidGeometry`](crate::error::RenderError::InvalidGeometry)
    /// while leaving the previous committed geometry intact.
    fn validate_layout_output(
        render_object: &'static str,
        constraints: &Self::Constraints,
        geometry: &Self::Geometry,
    ) -> crate::error::RenderResult<()>
    where
        Self: Sized,
    {
        let _ = (render_object, constraints, geometry);
        Ok(())
    }
}
