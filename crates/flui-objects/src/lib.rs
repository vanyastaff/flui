//! Concrete [`RenderBox`] and [`RenderSliver`] catalog for Flui.
//!
//! This crate contains all ready-to-use render objects, organized into domain
//! families. It sits directly above the [`flui_rendering`] engine crate (which
//! owns traits, pipeline, arena, protocol, and contexts) and validates that the
//! engine's custom-object-authoring API through real consumers outside the
//! engine crate. `RENDER_OBJECT_TYPES` in `tests/render_object_harness.rs`
//! tracks exported concrete types; `render_object_types_match_exports` checks
//! that inventory. Behavioral harness rows separately pin their contracts.
//!
//! # Organization
//!
//! Objects are grouped into seven domain families:
//!
//! - `layout` — sizing, padding, alignment, baseline, aspect ratio, flex, wrap, overflow bar,
//!   first that fits, flow, list body, stack, indexed stack, theater, table, grid, transform,
//!   fractional translation, fitted box, intrinsics, overflow and limits, rotation, custom layout
//!   delegates, layout builder, container, toolbar items
//! - `proxy` — paint-effect and annotation proxies (opacity, clips, decoration, color, custom
//!   paint, backdrop filter, shader mask, physical model, repaint boundary, leader/follower,
//!   paint and subtree anchors, semantics annotations,
//!   annotated region, visibility, skeleton and shimmer mask, ignore baseline, error box)
//! - `interaction` — hit-test and visibility proxies (absorb/ignore pointer, listener, mouse
//!   region, hit slop, content shape, input region, interactive, press pass-through, offstage,
//!   metadata)
//! - `text`: [`RenderEditable`] and the [`FieldLines`] it shows, [`RenderIcon`],
//!   [`RenderParagraph`], and the [`TextLeader`]s a text publishes its places under
//! - `image`: [`RenderImage`] and the [`DisplayDemand`] its layout writes, [`RenderTexture`]
//! - `scene3d`: [`RenderScene3dView`], a 3D scene over its box, hit where a mesh is, its child
//!   shown on a mesh
//! - `sliver`: the `RenderSliver*` objects, and
//!   the Box viewports: [`RenderViewport`] and [`RenderShrinkWrappingViewport`], which drive them,
//!   and [`RenderSingleChildViewport`], which scrolls one box
//!
//! # Flat public surface
//!
//! Render-object types are re-exported flat from this crate root, so the import
//! path is `flui_objects::RenderPadding`.
//!
//! [`RenderBox`]: flui_rendering::traits::RenderBox
//! [`RenderSliver`]: flui_rendering::traits::RenderSliver

// Every public item is documented; keep it that way.
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod animation_sample;
mod decoration_paint;
mod decoration_position;
mod dynamic_type;
mod image;
mod interaction;
mod layout;
mod paint_subscriptions;
mod painter_part;
mod proxy;
mod scene3d;
mod shimmer;
mod shown;
mod sliver;
mod subscription;
mod text;

// --- flat re-exports (layout) ---
pub use layout::{
    AspectRatioFactor, BuildDuringLayoutCell, FractionFactor, HeaderShrink, HeaderShrinkCell,
    LayoutConstraintsCell, RenderAlign, RenderAnimatedAlign, RenderAnimatedInset,
    RenderAnimatedSize, RenderAnimatedSizeFactor, RenderAspectRatio, RenderBaseline,
    RenderConstrainedBox, RenderConstrainedOverflowBox, RenderConstraintsTransformBox,
    RenderContainer, RenderCustomMultiChildLayoutBox, RenderCustomSingleChildLayoutBox,
    RenderFirstThatFits, RenderFittedBox, RenderFlex, RenderFlow, RenderFractionalTranslation,
    RenderFractionallySizedBox, RenderGrid, RenderIndexedStack, RenderIntrinsicHeight,
    RenderIntrinsicWidth, RenderLayoutBuilder, RenderLimitedBox, RenderListBody, RenderOverflowBar,
    RenderPadding, RenderRotatedBox, RenderSizedBox, RenderSizedOverflowBox, RenderSpace3d,
    RenderStack, RenderTable, RenderTheater, RenderToolbarItems, RenderToolbarPages,
    RenderTransform, RenderWrap, SizeMotion, SizeMotionHandle, SliverBuildInput,
    SliverConstraintsCell, SliverLayoutDimensions, ToolbarDivider, ToolbarItemsSplit,
    ToolbarPagesReport, WrapSplit,
};
pub use layout::{
    BackFace, ColumnContent, CrossAxisAlignment, FitAxes, FlexDirection, GridParentData,
    MAX_GRID_TRACKS, MainAxisAlignment, MainAxisSize, OverflowBarAlignment, OverflowBoxFit,
    Placement3d, PositionedSpec, StackFit, TrackSize, TranslationFraction, VerticalDirection,
    WrapAlignment, WrapCrossAlignment,
};

// --- flat re-exports (shared by proxy and sliver) ---
pub use decoration_position::DecorationPosition;

// --- flat re-exports (proxy) ---
pub use proxy::{
    AnimatedClipShape, ClipShape, ClipSourceToken, ERROR_BOX_FALLBACK_EXTENT, InsetClip, LinkClaim,
    LinkClaims, Movement, OvalClip, PathClip, RRectClip, RSuperellipseClip, RectClip,
    RenderAnimatedBackdropBlur, RenderAnimatedBlur, RenderAnimatedClip, RenderAnimatedClipRRect,
    RenderAnimatedClipRSuperellipse, RenderAnimatedDecoratedBox, RenderAnimatedMeshGradient,
    RenderAnimatedOpacity, RenderAnimatedTransform, RenderAnnotatedRegion, RenderBackdropFilter,
    RenderBlendGroup, RenderClip, RenderClipOval, RenderClipPath, RenderClipRRect,
    RenderClipRSuperellipse, RenderClipRect, RenderColorFiltered, RenderColoredBox,
    RenderCustomPaint, RenderDecoratedBox, RenderErrorBox, RenderFollowerLayer,
    RenderIgnoreBaseline, RenderImageFiltered, RenderLeaderLayer, RenderMask, RenderMeshGradient,
    RenderNativeView, RenderOpacity, RenderOverPopups, RenderPaintAnchor, RenderPhysicalModel,
    RenderPhysicalShape, RenderPopup, RenderRepaintBoundary, RenderSemanticsAnnotations,
    RenderShaderMask, RenderShimmerMask, RenderSkeleton, RenderSubtreeAnchor, RenderVisibility,
    Scaling, ScrollItems, ScrolledItem, Shifting, Sliding, Turning,
};
pub use proxy::{
    GatedCustomAction, RenderExcludeSemantics, RenderIndexedSemantics, RenderMergeSemantics,
    RoutedActions, SemanticsActionRoute,
};
pub use proxy::{PhysicalClipShape, PhysicalClipSource, RenderPhysicalClip, SurfaceOutline};
pub use shimmer::{ShimmerBand, ShimmerSweep};

pub use flui_rendering::layout::SubtreeAnchor;

// --- flat re-exports (interaction) ---
pub use interaction::{
    FocusRingStyle, HitShape, MinTarget, RenderAbsorbPointer, RenderContentShape, RenderHitSlop,
    RenderIgnorePointer, RenderInputRegion, RenderInteractive, RenderListener, RenderMetadata,
    RenderMouseRegion, RenderOffstage, RenderPressPassThrough, RenderTapRegion,
    RenderTapRegionScope,
};

// --- flat re-exports (text) ---
pub use text::{
    AnchoredText, FieldLines, LineMove, LineStep, RenderEditable, RenderIcon, RenderParagraph,
    ShownLinksListener, TextCutListener, TextLeader, TextLinkFocus, TextLinkKey, TextLinkRoute,
};

// --- flat re-exports (image) ---
pub use image::{DisplayDemand, RenderImage, RenderTexture};

// --- flat re-exports (scene3d) ---
pub use scene3d::{RenderScene3dView, SurfaceBinding};

// --- flat re-exports (sliver) ---
pub use sliver::{
    CarouselConfig, CarouselGeometry, CarouselItemFrames, CarouselItemPlacement, CarouselLayout,
    CarouselLayoutError, CarouselLayoutKind, MAX_ITEM_EXTENT, RenderSliverCarousel,
};
pub use sliver::{
    ClipOverlapBehavior, RenderDecoratedSliver, RenderSliverClip, RenderSliverClipRRect,
    RenderSliverClipRect, SliverClipGeometry,
};
pub use sliver::{
    EAGER_EXTENT_LIMIT, ItemAppearance, ItemEffect, ItemExtentDelegate, ItemExtentDimensions,
    ItemProgress, MAX_TREE_REVEALS, RenderSliverVariedExtentList, RenderTreeSliver, RosterEdit,
    RosterId, RosterRevision, StickyRows, StickyRowsError, TreeIndentation, TreeIndentationError,
    TreeReveal, TreeRowDelegate,
};
pub use sliver::{
    FloatingHeaderMode, FloatingMode, FloatingPinnedMode, RenderSliverFloatingExtentHeader,
};
pub use sliver::{
    FloatingHeaderSnapConfiguration, OverScrollHeaderStretchConfiguration,
    RenderShrinkWrappingViewport, RenderSingleChildViewport, RenderSliverConstrainedCrossAxis,
    RenderSliverCrossAxisGroup, RenderSliverFillRemaining, RenderSliverFillRemainingAndOverscroll,
    RenderSliverFillRemainingWithScrollable, RenderSliverFillViewport, RenderSliverFixedExtentList,
    RenderSliverFloatingPersistentHeader, RenderSliverFloatingPinnedPersistentHeader,
    RenderSliverFractionalPadding, RenderSliverGrid, RenderSliverLayoutBuilder, RenderSliverList,
    RenderSliverMainAxisGroup, RenderSliverPadding, RenderSliverPinnedPersistentHeader,
    RenderSliverScrollingPersistentHeader, RenderSliverSemanticsAnnotations,
    RenderSliverToBoxAdapter, RenderViewport, SliverCrossAxisExtentError,
    SliverPaddingFractionError, SnapAction, SnapCommand, StretchTrigger,
};
pub use sliver::{
    FloatingHeaderSnapMode, HeaderFrameRecord, HeaderLayout, HeaderPrototypes,
    RenderPinnedHeaderSliver, RenderSliverFloatingHeader, RenderSliverResizingHeader,
};
pub use sliver::{Placement, PlacementSlot};
pub use sliver::{
    RenderSliverWheel, WheelConfig, WheelDiameterRatio, WheelGeometry, WheelItemExtent,
    WheelMagnification, WheelOffAxisFraction, WheelOpacity, WheelParameterError, WheelPerspective,
    WheelPose, WheelShape, WheelSqueeze,
};
