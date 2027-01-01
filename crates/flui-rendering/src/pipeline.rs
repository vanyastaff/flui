//! Pipeline management for render tree.
//!
//! The pipeline coordinates the rendering phases:
//! 1. Layout - compute sizes and positions
//! 2. Paint - generate display lists
//! 3. Semantics - build accessibility tree

mod dirty;
pub(crate) mod handle;
pub mod hit_test_probe;
mod layout_origins;
mod local_invalidation;
mod node_record;
mod notifier;
mod owner;
pub mod phase;
pub(super) mod scheduler;
mod text_context;

pub(crate) use dirty::PaintKind;
pub use handle::{RenderInvalidationHandle, SendError as DirtySendError};
pub use local_invalidation::{LocalRenderInvalidationHandle, LocalRenderNode, NotedLayouts};
pub(crate) use node_record::NodeRecord;
pub use notifier::DeferredVisualUpdate;
#[cfg(any(test, feature = "testing"))]
pub use owner::SemanticsAssembly;
pub(crate) use owner::popup_placement;
pub use owner::{
    AppliedScene, AttachRenderSubtreesError, AttachRenderSubtreesFailure,
    DetachRenderSubtreesError, DetachedRenderSubtrees, FramePass, HitQuery, InsertedRenderObject,
    LayoutPremise, LeaderGeometry, LeaderWatch, PAINT_PANIC_REPORT_BOUND, PaintPanic,
    PaintPanicSite, ParentDataSlot, PipelineCell, PipelineCounters, PipelineOwner, PopupRoot,
    PresentedKind, PresentedNode, PresentedPlacement, ReleaseDetachedRenderSubtreesError,
    ReleaseDetachedRenderSubtreesFailure, RenderChildrenEdit, TakenPaintPanics, WeakPipelineCell,
};
pub use phase::{Layout, PaintPhase, PipelinePhase, Semantics};
pub(crate) use text_context::lend as lend_text;
pub(crate) use text_context::{RatioLender, TextLender, read_ratio};
pub use text_context::{TextContextHandle, TextContextMut, TextSource};

/// The one panic of every testing constructor of a render tree or an owner, which a test or a
/// bench reaches when the render id domain's table leases it no seal (ADR-0565 §3).
#[cfg(any(test, feature = "testing"))]
#[cold]
#[track_caller]
pub(crate) fn owner_bound_refused(refusal: flui_foundation::generation::SealRefused) -> ! {
    panic!(
        "no render owner was built: {refusal}. At most 4095 render owners and trees live at once \
         in a process. A bench whose inputs each hold an owner keeps that many alive under \
         `BatchSize::SmallInput` or `LargeInput`; name a batch below 4095 inputs with \
         `BatchSize::NumIterations` or `BatchSize::PerIteration` (ADR-0565 §3)"
    )
}
