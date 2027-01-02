//! Typed contracts for implementing custom box and sliver render objects.
//!
//! Implement [`RenderBox`] or [`RenderSliver`] and connect it to a
//! [`crate::view::RenderView`]. Layout, painting, hit testing, semantics, and
//! invalidation use the same types as built-in widgets; the built-in render objects are in
//! [`objects`]. A wrapper that passes one child through is written as its configuration instead
//! ([`layout`], [`crate::view::ConfiguredView`]). [`PipelineOwner`] and [`PipelineCell`] are here
//! because the view layer's signatures name them (a lifecycle hook's pipeline handle, a custom
//! element's owner); the render tree they own and the GPU compositor are the runtime's, not
//! authoring contracts.

pub use flui_foundation::{
    Arity, AtLeast, Exact, Fin, Leaf, Never, NonLeafArity, Optional, Range, Single, Variable,
};
pub use flui_interaction::pointer::{
    HitMetadata, HitTestBehavior, MouseTrackerAnnotation, PanZoomTarget, PointerTarget,
    ScrollTarget, SmartZoomTarget,
};
// What keeps its place in the window says so to `PaintContext::paint_child_in_own_space`.
pub use flui_layer::StaysWithin;
pub use flui_rendering::constraints::{
    BoxConstraints, GrowthDirection, MovesAlong, SliverConstraints, SliverGeometry,
};
pub use flui_rendering::context::{
    BoxDryBaselineContext, BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext,
    BoxLayoutContext, FragmentRecorder, HitTestContext, LayoutContext, PaintAnchor, PaintContext,
    PaintFragment, SliverHitTestContext, SliverLayoutContext,
};
// The layout delegates the delegate-driven widgets (`CustomMultiChildLayout`,
// `CustomSingleChildLayout`, `Flow`, `GridView`, `SliverGrid`) take.
pub use flui_rendering::delegates::{
    AspectRatioDelegate, CenterLayoutDelegate, FlowDelegate, FlowPaintingContext,
    MultiChildLayoutContext, MultiChildLayoutDelegate, SingleChildLayoutDelegate,
    SliverGridDelegate, SliverGridDelegateWithFixedCrossAxisCount,
    SliverGridDelegateWithMaxCrossAxisExtent, SliverGridLayout,
};
pub use flui_rendering::input_regions::InputRegionSink;
pub use flui_rendering::layout;
pub use flui_rendering::parent_data::{
    BoxParentData, FlexFit, FlexParentData, HorizontalInsets, MultiChildLayoutParentData,
    ParentData, SliverCrossAxisAllocation, SliverCrossAxisParentData,
    SliverMultiBoxAdaptorParentData, SliverParentData, SliverPhysicalParentData, SliverSlot,
    StackParentData, TableCellParentData, TableCellVerticalAlignment,
};
pub use flui_rendering::pipeline::{
    DirtySendError, RenderInvalidationHandle, TextContextMut, TextSource,
};
/// What [`PipelineOwner::take_paint_panics`] hands a host that drives an owner by hand: the
/// render objects whose paint panicked, each left out of its frame with its box filled in
/// [`error_fill`] (ADR-0478).
pub use flui_rendering::pipeline::{
    PAINT_PANIC_REPORT_BOUND, PaintPanic, PaintPanicSite, TakenPaintPanics,
};
/// The render pipeline's owner and the owner-local handle to it that
/// [`crate::view::LifecycleContext::pipeline_owner`] hands a lifecycle hook.
pub use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
pub use flui_rendering::protocol::{
    BoxChildSize, BoxProtocol, ChildLayout, MainAxisPosition, Protocol, SliverProtocol,
};
// The scroll state a `ScrollController` hands out and a `Viewport` takes.
pub use flui_rendering::traits::{
    HitTestOutcome, PaintClip, PaintEffects, PaintFilter, PaintOpacity, PaintTransform, RenderBox,
    RenderObject, RenderSliver, SemanticsClip, TextBaseline, TransformMotion,
};
pub use flui_rendering::view::ScrollPosition;
pub use flui_rendering::{
    RenderError, RenderResult, RenderUpdateImpact, SemanticsError, error_fill,
};
pub use flui_rendering::{
    forward_single_child_box_hit_test, forward_single_child_box_layout,
    forward_single_child_box_queries, forward_single_child_intrinsics,
};

/// The concrete render objects behind the built-in widgets, such as [`objects::RenderAlign`],
/// [`objects::RenderFlex`] and [`objects::RenderSliverList`], with the configuration types they
/// take.
///
/// A custom widget wraps one of these in its [`crate::view::RenderView`] the way the built-in
/// widgets do, and each built-in widget's `RenderView::RenderObject` names its object here.
/// [`objects::RenderOpacity`] is one written as its configuration, which [`layout::Mounted`] holds.
pub mod objects {
    pub use flui_objects::*;
}
