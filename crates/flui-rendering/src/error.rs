//! The error a render operation returns instead of panicking, and the fill
//! that stands in for a render object whose build or paint failed.

use flui_foundation::RenderId;
use flui_painting::styling::Color;
use thiserror::Error;

/// [`error_fill`] in a debug build: dark red.
const DEBUG_ERROR_FILL: Color = Color::from_argb(0xF090_0000);

/// [`error_fill`] in a release build: a neutral grey.
const RELEASE_ERROR_FILL: Color = Color::from_argb(0xF0C0_C0C0);

/// The colour that fills the box of a render object whose paint panicked
/// (ADR-0478 §1) and the background of the error box a failed build shows:
/// dark red in a debug build, grey in a release one.
#[must_use]
pub const fn error_fill() -> Color {
    if cfg!(debug_assertions) {
        DEBUG_ERROR_FILL
    } else {
        RELEASE_ERROR_FILL
    }
}

/// What the semantics pass found wrong in the tree it assembled. The frame's
/// semantics are not published; layout and paint have already committed.
#[derive(Error, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SemanticsError {
    /// A render object authored a sort order that is not finite.
    #[error("render object {host:?} authored a non-finite semantics sort order")]
    InvalidSortKey {
        /// The render object whose configuration holds the sort key.
        host: RenderId,
    },
    /// A render object listed one region key twice in one contribution list.
    #[error(
        "render object {host:?} authored duplicate semantics region key {key} in one contribution list"
    )]
    DuplicateRegion {
        /// The render object that authored the list.
        host: RenderId,
        /// The repeated key.
        key: u64,
    },
    /// No identity is left for a synthetic region node.
    #[error("synthetic semantics identity space exhausted")]
    RegionIdentityExhausted,
    /// The semantics root names a render object the tree does not hold.
    #[error("semantics root render object {root:?} is missing from the render tree")]
    MissingRootRenderObject {
        /// The missing root.
        root: RenderId,
    },
    /// The root's assembly produced other than one formed node.
    #[error(
        "semantics root assembly produced {actual} fragments; exactly one formed root is required"
    )]
    InvalidRootFragmentCount {
        /// How many fragments it produced.
        actual: usize,
    },
    /// The root stayed a pending fragment instead of forming a node.
    #[error("semantics root {root:?} remained pending instead of forming a node")]
    PendingRoot {
        /// The root.
        root: RenderId,
    },
}

/// The offset or the transform a sliver asked to place a child under is not finite. The child is
/// not placed by the layout pass that asked
/// ([`place_child_under`](crate::SliverLayoutContext::place_child_under)).
#[derive(Error, Debug, Clone, Copy, PartialEq, Eq)]
#[error("child {index} was given a placement that is not finite")]
#[non_exhaustive]
pub struct NonFinitePlacement {
    /// The child, by its place among the sliver's children.
    pub index: usize,
}

/// Errors that can occur during rendering operations.
///
/// Errors are terminal values that travel through `?`, so the type is not
/// `Clone`; a caller that fans one out wraps it in an `Arc`.
#[derive(Error, Debug)]
#[non_exhaustive]
pub enum RenderError {
    /// Render node not found in tree.
    #[error("render node not found: {0:?}")]
    NodeNotFound(RenderId),

    /// A render object cannot lay out under the constraints it was given,
    /// though it could under others: the pipeline retries it up to the
    /// poison budget instead of poisoning it on the first failure.
    #[error("invalid constraints for {render_object}: {reason}")]
    InvalidConstraints {
        /// Static debug name of the render object that refused them.
        render_object: &'static str,
        /// What the render object needs that the constraints do not give.
        reason: &'static str,
    },

    /// Another independently held loan is using the runtime's text resource.
    /// The current operation is refused without poisoning or native preparation
    /// debt; it can be repeated after the competing loan ends.
    #[error("the runtime's text context is already lent")]
    TextContextBusy,

    /// The context has no text context to lend: a
    /// [`CustomPaintContext`](crate::delegates::CustomPaintContext) built
    /// apart from a paint pass, with
    /// [`without_text`](crate::delegates::CustomPaintContext::without_text).
    #[error("this context has no text context to lend")]
    TextContextUnavailable,

    /// Text preparation or shaping refused the current layout request.
    /// This is an ordinary input/geometry error, not a caught render panic.
    #[error(transparent)]
    TextLayout(#[from] flui_painting::TextLayoutError),
    /// Numeric sizing answers are unavailable for this captured preference.
    #[error(transparent)]
    TextPreparationPending(#[from] flui_painting::TextPreparationPendingError),

    /// A scroll input changed while its layout proposal was being measured.
    /// Retry against the accepted input; the proposal has not been published.
    #[error("viewport offset changed during layout")]
    ViewportOffsetChanged,

    /// The paint phase began with layout work still pending: the
    /// scheduler's layout queue was non-empty when
    /// [`FramePass::run_paint`](crate::pipeline::FramePass::run_paint)
    /// was entered.
    ///
    /// Phase order is a type (each `run_*` is a method of its phase's
    /// `FramePass`), but a caller may drive the passes by hand
    /// (`layout_pass().into_paint()`) and skip `run_layout`
    /// with work queued, so completeness stays a run-time check. With the
    /// queue empty that chain is allowed and returns `Ok`. The error aborts
    /// the frame and names no node.
    #[error("paint phase began with layout work still pending")]
    PaintBeforeLayout,

    /// The semantics pass refused the tree it assembled.
    #[error(transparent)]
    Semantics(#[from] SemanticsError),

    /// Geometry returned from a render object's `perform_layout` is
    /// structurally invalid (NaN, negative dimensions, larger than
    /// `f64::MAX / 2`, etc.). The frame is dropped; the previous
    /// geometry remains valid.
    #[error("invalid geometry from {render_object}: {reason}")]
    InvalidGeometry {
        /// Static debug name of the offending render object.
        render_object: &'static str,
        /// Reason the geometry failed validation.
        reason: &'static str,
    },

    /// A render object received an unbounded constraint where it
    /// expected bounded input. The parent must provide bounds (e.g.
    /// wrap the child in a `SizedBox` or `Container`).
    #[error("unbounded constraint at {render_object}; parent must provide bounds")]
    UnboundedConstraint {
        /// Static debug name of the render object that needed bounds.
        render_object: &'static str,
    },

    /// A render object's `perform_layout_raw` panicked. The pipeline catches
    /// the panic, poisons the node's layout and surfaces this variant, and
    /// the frame is dropped.
    ///
    /// [`RenderEntry::layout_leaf_only`](crate::storage::RenderEntry::layout_leaf_only)
    /// and the box and sliver layout walks of `pipeline::owner::subtree_arena`
    /// hold the catch. A panic in a render object's paint is no error: the
    /// paint walk fills the node's box and leaves its subtree out of the
    /// frame, and [`PipelineOwner::take_paint_panics`](crate::PipelineOwner::take_paint_panics)
    /// reports it (ADR-0478).
    #[error("render object {render_object} panicked during layout")]
    Poisoned {
        /// Static debug name of the offending render object.
        render_object: &'static str,
    },

    /// A pipeline walk reached a node whose protocol does not match the
    /// protocol the walk expects. Returned by the layout walk (a `Box(_)`
    /// constraint handed to a `Sliver` node or vice versa) and by the paint
    /// walk (a sliver node reached by the box paint walk). Indicates a bug in
    /// the pipeline-dispatch caller — the message is phase-agnostic because
    /// more than one walk produces it.
    #[error("protocol mismatch: node is {node_protocol}, walk expected {constraints_protocol}")]
    ProtocolMismatch {
        /// Protocol of the node that received the call.
        node_protocol: &'static str,
        /// Protocol the walk expected (e.g. `"Box"` for the box layout/paint
        /// walks).
        constraints_protocol: &'static str,
    },

    /// A layout recursed (through `LayoutContext::layout_child`) back into a
    /// node whose layout was still in flight on the same frame. The layout
    /// walk's `LayoutFrame` marks each slot in flight while its frame
    /// runs and refuses a second entry with this variant.
    #[error("layout cycle detected: node {0:?} re-entered while its own layout was in flight")]
    LayoutCycle(RenderId),

    /// A render object violated a named layout contract, which the bridge
    /// or the pipeline detected and reports by name.
    ///
    /// A panic in user code is [`Poisoned`](Self::Poisoned) instead; this
    /// variant reaches the caller through `Result` (`perform_layout_raw`
    /// returns `RenderResult`), not through an unwind.
    #[error("contract violation in {render_object}: {what}")]
    ContractViolation {
        /// Static debug name of the render object that violated the contract.
        render_object: &'static str,
        /// The contract that was violated.
        what: &'static str,
    },

    /// An authored source of extents (a varied-extent list's delegate, a tree's row delegate)
    /// answered an extent that is not finite or is negative. The layout fails, and the sliver
    /// keeps the geometry it had.
    #[error(
        "{render_object} was given the extent {extent} for item {index}; an extent is finite and not negative"
    )]
    RefusedExtent {
        /// Static debug name of the render object that asked for the extent.
        render_object: &'static str,
        /// The item the answer was for.
        index: usize,
        /// The refused answer, in logical pixels.
        extent: f64,
    },

    /// Two children name places that overlap, in a render object that gives each place to one
    /// child.
    #[error(
        "children {first} and {second} of {render_object} name overlapping cells; layering inside a cell is a Stack's job"
    )]
    OverlappingChildren {
        /// Static debug name of the render object that refused them.
        render_object: &'static str,
        /// The earlier child, by its place among the children.
        first: usize,
        /// The later child.
        second: usize,
    },
}

/// Result type alias for render operations.
pub type RenderResult<T> = Result<T, RenderError>;

impl From<flui_painting::TextMeasurementError> for RenderError {
    fn from(error: flui_painting::TextMeasurementError) -> Self {
        match error {
            flui_painting::TextMeasurementError::Layout(error) => Self::TextLayout(error),
            flui_painting::TextMeasurementError::Pending(pending) => {
                Self::TextPreparationPending(pending)
            }
        }
    }
}

impl RenderError {
    /// The node this error names, when it carries one: the node a lookup
    /// missed or a layout cycle re-entered.
    ///
    /// Errors that name no node (a panic caught in a render object, an
    /// invalid constraint) answer `None`; the pipeline owner attaches the
    /// node when it knows it.
    #[must_use]
    pub fn node(&self) -> Option<RenderId> {
        match self {
            Self::NodeNotFound(id) | Self::LayoutCycle(id) => Some(*id),
            _ => None,
        }
    }

    /// An ordinary layout refusal must propagate without a poisoned stand-in.
    pub(crate) fn is_recoverable_layout_error(&self) -> bool {
        matches!(
            self,
            Self::TextContextBusy
                | Self::TextLayout(_)
                | Self::TextPreparationPending(_)
                | Self::ViewportOffsetChanged
        )
    }

    /// The object said it has no size under these constraints. A tree that is broken (a missing node, a
    /// cycle, a wrong protocol), a caught panic and text that is not ready are no such answer.
    pub(crate) fn is_dry_layout_refusal(&self) -> bool {
        matches!(
            self,
            Self::InvalidConstraints { .. }
                | Self::InvalidGeometry { .. }
                | Self::UnboundedConstraint { .. }
                | Self::ContractViolation { .. }
                | Self::RefusedExtent { .. }
                | Self::OverlappingChildren { .. }
        )
    }

    /// Creates an [`InvalidConstraints`](Self::InvalidConstraints) error.
    #[must_use]
    pub fn invalid_constraints(render_object: &'static str, reason: &'static str) -> Self {
        Self::InvalidConstraints {
            render_object,
            reason,
        }
    }

    /// Creates an [`InvalidGeometry`](Self::InvalidGeometry) error.
    #[must_use]
    pub fn invalid_geometry(render_object: &'static str, reason: &'static str) -> Self {
        Self::InvalidGeometry {
            render_object,
            reason,
        }
    }

    /// Creates an [`UnboundedConstraint`](Self::UnboundedConstraint) error.
    #[must_use]
    pub fn unbounded_constraint(render_object: &'static str) -> Self {
        Self::UnboundedConstraint { render_object }
    }

    /// Creates a [`ContractViolation`](Self::ContractViolation) error.
    #[must_use]
    pub fn contract_violation(render_object: &'static str, what: &'static str) -> Self {
        Self::ContractViolation {
            render_object,
            what,
        }
    }

    /// Creates a [`Poisoned`](Self::Poisoned) error.
    #[must_use]
    pub fn poisoned(render_object: &'static str) -> Self {
        Self::Poisoned { render_object }
    }

    /// Logs a panic `perform_layout` raised and answers [`Poisoned`](Self::Poisoned) for the node.
    pub(crate) fn poisoned_by_layout_panic(
        render_object: &'static str,
        payload: Box<dyn std::any::Any + Send>,
    ) -> Self {
        let msg =
            flui_foundation::panic::payload_text(&*payload).unwrap_or("(non-string panic payload)");
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0287: a panic report runs tracing subscribers, contained"
        )]
        if let Err(reporting_payload) =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                tracing::error!(
                    render_object,
                    panic_msg = msg,
                    "perform_layout panicked; the node is poisoned"
                );
            }))
        {
            // Reporting is secondary; do not retire its opaque failure or report it again.
            flui_foundation::panic::discard_payload(reporting_payload);
        }
        // The reporting borrow has ended (ADR-0281 §2).
        flui_foundation::panic::discard_payload(payload);
        Self::poisoned(render_object)
    }

    /// Creates a [`LayoutCycle`](Self::LayoutCycle) error.
    #[must_use]
    pub fn layout_cycle(id: RenderId) -> Self {
        Self::LayoutCycle(id)
    }
}
