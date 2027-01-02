//! # FLUI Widgets
//!
//! The user-facing widget catalog for FLUI — the layer an app
//! author composes. Every widget here is a small, immutable **configuration
//! object** that either:
//!
//! - wraps a render object from [`flui_objects`] (a [`RenderView`]), or
//! - composes other widgets (a [`StatelessView`]), or
//! - configures parent-layout data on its single child (a [`ParentDataView`]).
//!
//! The render *machine* (layout/paint) lives in [`flui_rendering`] and
//! [`flui_objects`]; this crate is the declarative surface over it.
//!
//! ## Architecture
//!
//! ```text
//! flui-widgets  ← you are here (declarative config)
//!     │  View → Element → RenderObject
//!     ▼
//! flui-view     ← View/Element lifecycle + reconciliation
//!     ▼
//! flui-objects  ← concrete RenderBox catalog
//!     ▼
//! flui-rendering ← layout/paint/composite engine
//! ```
//!
//! ## Authoring style
//!
//! Widgets favour a constructor + chainable-config surface. Single
//! children are taken as `impl IntoView`; a list of children is a
//! [`ViewSeq`](flui_view::ViewSeq): a tuple (the static path), whose places hold a view, an
//! `Option` or a list, an array
//! of one type, or `Vec<BoxedView>` (the dynamic path).
//!
//! ```rust
//! use flui_widgets::prelude::*;
//!
//! let _tree = Container::new()
//!     .padding(EdgeInsets::all(8.0))
//!     .color(Color::rgb(26, 102, 230))
//!     .child(Column::new((
//!         Text::new("Hello"),
//!         Padding::all(4.0).child(Text::new("World")),
//!     )));
//! ```
//!
//! [`RenderView`]: flui_view::prelude::RenderView
//! [`StatelessView`]: flui_view::prelude::StatelessView
//! [`ParentDataView`]: flui_view::prelude::ParentDataView

#![deny(unsafe_code)]
// Lint levels come from `[workspace.lints]`. Every public
// item is documented; keep it that way.
#![deny(missing_docs)]
#![expect(
    clippy::module_inception,
    reason = "a one-type family module named after its type (`flex/flex.rs`, `text/text.rs`) is the catalog's house style"
)]

// `#[derive(Routable)]` and `#[derive(Intent)]` name this crate by its absolute path, which also
// resolves inside the crate and its doctests through this alias.
#[allow(
    unused_extern_crates,
    reason = "derive expansions resolve the owner by its absolute crate name"
)]
extern crate self as flui_widgets;

// ============================================================================
// Modules
// ============================================================================
//
// Every widget module is private: an item has one public path, the crate
// root (`flui_widgets::Padding`, `flui::widgets::Padding`), as Flutter's
// `widgets.dart` is one flat library. A module's `pub use` list is what the
// root re-exports from it. The exceptions are namespaces the root keeps whole
// rather than flattening (`particles`), and the doc-hidden seams below.
// A type another crate owns (a semantics role, a pointer event, a render
// delegate, a layout enum) is reached from its owner's module
// (`flui::semantics`, `flui::interaction`, `flui::rendering`, …); the
// prelude imports the ones an app author needs.

mod command_modifiers;
mod controller_binding;
mod generic_render_view;
mod retirement;

// Framework seams for the sibling `flui-*` widget crates: no semver
// guarantee, workspace-only.
#[doc(hidden)]
pub mod __private;
// Private items this crate's own integration tests name (ADR-0083 §4). Built
// only with `testing`, which the crate's dev-dependency on itself turns on, so
// no application build carries it.
#[cfg(feature = "testing")]
#[doc(hidden)]
pub mod __test_access;
mod anchored_box;

mod animated;
mod app;
mod async_builders;
mod clip;
mod container;
mod context_menu;
mod controls;
mod flex;
mod form;
mod icon;
mod image;
mod interaction;
mod layout;
mod localization;
mod magnifier;
mod menu_anchor;
mod menu_bar;
mod motion;
mod native_view;
// The route stack beneath `Navigator` (ADR-0019, ADR-0330 §4): the pages,
// routes and heroes an application names are re-exported below, and the stack,
// its lifecycle and the result channel are not public.
mod navigator;
mod observe;
// `Overlay` / `OverlayEntry` (ADR-0076): the types and the lookup contract are
// re-exported below; `OverlayScope` and the `Theater`/`OverlayState`
// machinery are not.
mod overlay;
mod paint;
mod physical_model;
mod popup_menu;
mod reorderable;
// The typed `Router` (ADR-0330).
mod router;
mod scene3d_view;
mod scroll;
mod semantics;
mod signal_builder;
mod stack;
mod surface_point;
mod swipe;
mod text;
mod tooltip;
mod transitions;
mod value_listenable_builder;
mod video;
mod web_page;
mod widget_state;
mod wrap;

// ============================================================================
// Re-exports: the crate root is each widget item's one public path.
// ============================================================================

// Application composition.
pub use app::{
    AppBuilder, Fullscreen, FullscreenState, HoldOrientation, HoldOrientationState, KeepScreenOn,
    KeepScreenOnState, SafeArea, WidgetsApp, WidgetsAppState, app_root,
};
pub use magnifier::{
    InvalidMagnifierScale, MagnifierDecoration, MagnifierScale, MagnifierShape, RawMagnifier,
};
pub use native_view::{NativeView, NativeViewState};
pub use scene3d_view::Scene3dView;
// Ambient direction, the locale of a subtree and its message catalogs
// (ADR-0550).
#[doc(hidden)]
pub use flui_macros::pack_tables as __pack_tables;
/// The macros of a message catalog (ADR-0550): `catalog!` compiles a directory of
/// MessageFormat 2 sources, `pack!` one file an application binds.
pub use flui_macros::{catalog, pack};
#[doc(hidden)]
pub use localization::messages::__catalog;
pub use localization::{
    Arguments, BoundPack, BoxedLocalizationsDelegate, Catalog, CatalogDef, CatalogKey,
    CatalogLocale, Directionality, Integer, Localizations, LocalizationsDelegate,
    LocalizationsState, LocalizedLabel, Message, MessageText, Messages, Pack, PackSize,
    WidgetsMessages, basic_locale_list_resolution,
};

pub use animated::{
    Animated, AnimatedAlign, AnimatedAlignState, AnimatedBackdropBlur, AnimatedBackdropBlurState,
    AnimatedBlur, AnimatedBlurState, AnimatedClip, AnimatedClipRRect, AnimatedClipRSuperellipse,
    AnimatedClipState, AnimatedContainer, AnimatedContainerState, AnimatedDecoratedBox,
    AnimatedDecoratedBoxState, AnimatedLerp, AnimatedLerpState, AnimatedMeshGradient,
    AnimatedMeshGradientState, AnimatedOpacity, AnimatedOpacityState, AnimatedPadding,
    AnimatedPaddingState, AnimatedPositioned, AnimatedPositionedState, AnimatedRotation,
    AnimatedRotationState, AnimatedScale, AnimatedScaleState, AnimatedSize, AnimatedSizeState,
    AnimatedSlide, AnimatedSlideState, AnimatedState, ColorMotion, MotionBuilder, MotionScope,
    RepeatingMotion, RepeatingPhase, RotationPath, TickerMode, TickerModeState,
};
// `FutureBuilder`/`StreamBuilder` and their snapshot vocabulary are defined in
// `flui-view` beside their element state; the catalog is their path.
pub use async_builders::{
    AsyncSnapshot, BoxedResultFuture, BoxedResultStream, ConnectionState, FutureBuilder,
    FutureFactory, InitialDataFactory, SnapshotBuilder, Stream, StreamBuilder, StreamFactory,
};
pub use clip::{ClipOval, ClipPath, ClipRRect, ClipRSuperellipse, ClipRect};
pub use container::Container;
pub use context_menu::{ContextMenuArea, ContextMenuAreaState};
pub use controls::{
    ActivityArc, ActivityIndicator, ActivityIndicatorState, Disclosure, DisclosureState,
    ExpansionState, Slider, SliderState,
};
pub use flex::{Column, Expanded, Flex, Flexible, Row, Spacer};
pub use icon::{
    AnimatedIcon, AnimatedIconData, AnimatedIconState, DiscreteEffect, Icon, IconCommand,
    IconCommandBuf, IconData, IconDataError, IconPath, IconPathBuf, IconTheme, IconThemeData,
    IndefiniteEffect, PathEffect, RotateEffect, Speed, SymbolEffect,
};
#[cfg(feature = "images")]
pub use image::AssetImage;
#[cfg(feature = "images")]
pub use image::NetworkImage;
pub use image::{
    DecodeJob, DirectImageProvider, Image, ImageCacheKey, ImageProvider, ImageProviderError,
    ImageServices, ImageState, Texture,
};
#[cfg(feature = "images")]
pub use image::{FileImage, MemoryImage};
pub use interaction::{
    AbsorbPointer, Action, ActionOutcome, Actions, ActivateIntent, ActivateLinkIntent,
    ActivationPressIntent, Alternative, AlternativeKind, AnimatedCrossFade, AnimatedCrossFadeState,
    BackIntent, BoundPress, ButtonActivateIntent, CallbackAction, CallbackShortcuts,
    CommandAppearance, CommandHandle, CompanionGap, CompanionLink, CompanionRegistration,
    CompanionSpec, ContactAdmission, ContentShape, ControlPlacement, ControlSpec,
    CopySelectionTextIntent, CrossFadeState, DefaultFocusRingStyle, DefaultFocusTraversal,
    DefaultFocusTraversalState, DirectionalFocusAction, DirectionalFocusIntent, DismissIntent,
    DragAnchor, DragCommands, Draggable, DraggableState, DropCommands, DropHover, DropTarget,
    DropTargetState, ExcludeFocus, FirstClick, Focus, FocusChangeHandler, FocusRing, FocusScope,
    FocusScopeState, FocusState, FocusTraversalGroup, FocusTraversalGroupState,
    GestureAlternatives, GestureAlternativesError, GestureAlternativesState, GestureCommand,
    GestureDetector, GestureDetectorState, GestureRecognizerFactory, HitSlop, Intent, Listener,
    MenuCause, MenuEntry, MenuItem, MenuPresenter, MenuRequest, MenuSpec, Metadata, MouseRegion,
    NextFocusAction, NextFocusIntent, Offstage, PanClaimRegion, PasteTextIntent, Press,
    PressFeedback, PressFeedbackMode, PreviousFocusAction, PreviousFocusIntent, RawButton,
    RawGestureDetector, RawGestureDetectorState, RecognizerContext, SelectAllTextIntent,
    ShortcutCallback, Shortcuts, ShortcutsState, ShowContextMenuIntent, SingleActivator,
    SystemGestureExclusion, TapRegion, TapRegionScope, TapRegionState, TextHistoryIntent,
    TransformationController, Visibility, VisibilityGate, WindowCaptionButton, WindowChromeState,
    WindowMovePassThrough, WindowResizeArea, WindowTitleBar,
};
pub use interaction::{DragSlot, ForcePressSlot, TransformSlot};
pub use layout::{
    Align, AspectRatio, Baseline, Center, ConstrainedBox, CustomMultiChildLayout,
    CustomSingleChildLayout, FirstThatFits, FittedBox, Flow, FractionalTranslation,
    FractionallySizedBox, Grid, GridCell, IgnoreBaseline, IntrinsicHeight, IntrinsicWidth,
    LayoutBuilder, LayoutId, LimitedBox, ListBody, OverflowBar, OverflowBox, Padding, Plane3d,
    PreferredSize, PreferredSizeView, RotatedBox, SizedBox, SizedOverflowBox, Space3d, Table,
    TableCell, TableRow, Transform, Transform3d, UnconstrainedBox,
};
pub use motion::{
    Animate, AnimateExt, AnimateState, AnimatedSwitcher, AnimatedSwitcherLayoutBuilder,
    AnimatedSwitcherState, AnimatedSwitcherTransitionBuilder, Effect, Effects, Shimmer,
    ShimmerState, Skeleton, SkeletonState, Transition, Trigger,
};
// Particle effects: `ParticleEmitter`, its checked `ParticleConfig` and the
// `ParticleController` that fires bursts — a namespace of its own, so its
// configuration vocabulary (`Sprite`, `Coverage`, `MAX_CAPACITY`, …) does not
// crowd the catalog.
pub use form::{
    AutovalidateMode, Form, FormField, FormFieldHandle, FormFieldHandleAlreadyAttached,
    FormFieldSetter, FormFieldState, FormFieldValidator, FormHandle, FormHandleAlreadyAttached,
    FormState, RawTextFormField, RawTextFormFieldState,
};
pub use menu_anchor::{MenuAnchor, MenuAnchorState, MenuHandle};
pub use menu_bar::{MenuBar, MenuBarState, MenuBarStyle, StandardMenu};
pub use motion::particles;
pub use navigator::{
    CapturedThemes, FlightDirection, Hero, HeroController, HeroControllerScope, HeroMode,
    InheritedTheme, InheritedThemeCapture, MaybePopped, PageError, PageHandle, PageRoute,
    PageTransitionBuilder, PageTransitions, ParallaxPageTransition, PopInvoked, PopOutcome,
    PopScope, PopupRoute, PushCompletion, RefusedPop, ResultType, Route, RouteAnimation,
    RouteBindingSlot, RouteContentBuilder, RouteId, RoutePageBuilder, RouteResult, RouteSettings,
    RouteTransitionsBuilder,
};
pub use observe::{
    GeometryObserver, GeometryObserverState, ObservedGeometry, ObservedVisibility,
    VisibilityObserver, VisibilityObserverState, VisibilityThresholds, VisibilityThresholdsError,
};
pub use popup_menu::{MenuPopup, MenuStyle, PlainSelectionMenu};
// The `Overlay::of`/`maybe_of` lookup contract (ADR-0076) and the types it
// resolves. The mutation surface (`insert`/`rearrange`/…) stays private to
// the crate — `Navigator` and `Draggable`'s feedback layer are its callers.
pub use overlay::{InsertPosition, Overlay, OverlayEntry, OverlayEntryId, OverlayHandle};
// A floating child (a menu, a selection toolbar) laid out against its anchor,
// inside the overlay less the keyboard and the safe area, and the placement it
// takes, which the platform states (ADR-0536 §1).
pub use flui_platform::ScreenOrientation;
pub use flui_platform::popup::{
    NoFit, PlacedPopup, PlacementAlignment, PlacementSide, PopupPlacement,
};
pub use overlay::{AnchoredLayout, PlacementArea, PlacementMemory};
pub use paint::{
    AnnotatedRegion, BackdropFilter, BackdropGroup, BackdropGroupState, BlendGroup, ColorFiltered,
    ColoredBox, CustomPaint, DecoratedBox, DriftingMeshGradient, DriftingMeshGradientState,
    IgnorePointer, ImageFiltered, Mask, MeshGradientBox, Opacity, RepaintBoundary,
    RepeatingDecoratedBox, RepeatingDecoratedBoxState,
};
pub use physical_model::{PhysicalModel, PhysicalShape};
pub use reorderable::{
    Reorder, ReorderCause, ReorderHandles, ReorderIntent, ReorderPreview, ReorderableGrid,
    ReorderableGridState, ReorderableItem, ReorderableList, ReorderableListState,
};
pub use router::{
    AdaptiveRouterScene, BlockedNavigation, BlockerCause, BlockerDecision, Branches, BranchesState,
    Guard, LinkMode, ListDetailStrategy, Navigation, NavigationBlocker, NavigationBlockerState,
    NavigationCause, Nested, Outlet, OutletState, ParkedRun, ParkedRunError, Recheck, Restore,
    Routable, RouteLink, Router, RouterError, RouterHandle, RouterState, RunStart, RunStartError,
    Scene, SceneStrategy, SinglePaneStrategy,
};
// What `#[derive(Routable)]` expands to calls of, and the types the hidden
// `Routable` methods name: no semver guarantee.
#[doc(hidden)]
pub use router::__derive;
/// The gestures of something that is looked at through a view, apart from what that is (ADR-0613).
///
/// [`SceneGestures`](scene::SceneGestures) knows fingers, wheels, keys, inertia and the bounds'
/// rubber band. [`SceneRules`](scene::SceneRules) say what a place of the scene is and where a
/// step leads, and [`SceneController`](scene::SceneController) holds the place. For a widget that
/// is to be panned and zoomed, take [`InteractiveViewer`]: this is for whoever draws the scene.
pub mod scene {
    pub use crate::scroll::scene_gestures::{
        AppliedStep, DoubleTap, SceneController, SceneGestures, SceneInput, SceneReading,
        SceneRoute, SceneRules, SceneStep, SceneStretch,
    };
}
/// The arguments of an operation (ADR-0526): what an open field of an [`Intent`] takes, the
/// [`ArgumentValues`](arguments::ArgumentValues) a call gives and the types `#[derive(Intent)]` writes its
/// methods with. A namespace of its own, for whoever writes an intent or an argument by hand.
pub mod arguments {
    /// `#[derive(Argument)]`: an enum of variants without fields, of which a call names one.
    pub use flui_macros::Argument;
    pub use flui_semantics::arguments::*;
}
pub use scroll::ScrollPositionScope;
pub use scroll::{AnchorIntent, PageIntent};
pub use scroll::{
    AnchorSnap, AnchorSnapError, AnchoredDrag, AnchoredDragController, AnchoredDragState,
    AnchorsError, AnimatedGrid, AnimatedList, BouncingScrollPhysics, ClampingScrollPhysics,
    CollapsingHeader, CollapsingHeaderState, CustomScrollView, DecoratedSliver,
    DefaultScrollBehavior, DraggableAnchors, DraggableAnchorsBuilder, FlingHandoff, FlingStep,
    FocusableSliver, FocusableSliverParts, GridView, HeaderExtents, HeaderExtentsError,
    HeaderOrder, IntoFocusableSliver, InvalidExtents, InvalidViewportFraction,
    InvalidWheelScrollDistance, ListView, ListWheelController, ListWheelScrollView,
    ListWheelScrollViewState, NestedScroll, NestedScrollConnection, NestedScrollState,
    OverscrollBehavior, PageController, PageIndicator, PageIndicatorState, PageIndicatorStyle,
    PageIndicatorStyleError, PageSnap, PageView, PageViewState, RefreshController,
    RefreshIndicator, RefreshIndicatorPhase, RefreshIndicatorState, RefreshIndicatorStyle,
    RefreshIntent, RevealAlignment, RevealRowError, RowExtent, ScrollBehavior,
    ScrollBehaviorDetails, ScrollCause, ScrollChange, ScrollConfiguration, ScrollController,
    ScrollDevice, ScrollEndReason, ScrollListener, ScrollListenerState, ScrollMetrics,
    ScrollNotification, ScrollPhysics, ScrollPhysicsError, ScrollPhysicsParameter, ScrollStep,
    ScrollView, ScrollViewConfig, Scrollable, ScrollableDetails, Scrollbar, ScrollbarOrientation,
    ScrollbarState, SharedScrollPhysics, SharedSnapPolicy, ShrinkWrappingViewport,
    SingleChildScrollView, SliverAnimatedList, SliverAnimatedListState, SliverChildBuilderDelegate,
    SliverClipRRect, SliverClipRect, SliverConstrainedCrossAxis, SliverCrossAxisGroup,
    SliverCrossAxisItem, SliverFillRemaining, SliverFillRemainingAndOverscroll,
    SliverFillRemainingWithScrollable, SliverFillViewport, SliverFixedExtentList,
    SliverFractionalPadding, SliverGrid, SliverIgnorePointer, SliverLayoutBuilder,
    SliverLayoutDimensions, SliverList, SliverMainAxisGroup, SliverOffstage, SliverOpacity,
    SliverPadding, SliverPersistentHeader, SliverTable, SliverTableController, SliverTableState,
    SliverToBoxAdapter, SliverVisibility, SnapPolicy, SnapTravel, Viewport, ViewportFraction,
    WheelScrollDistances,
};
pub use scroll::{
    Carousel, CarouselAutoplay, CarouselAutoplayError, CarouselController, CarouselItemScope,
    CarouselState, KeylineSnap, MIN_AUTOPLAY_PERIOD,
};
pub use scroll::{
    DEFAULT_TREE_TOGGLE_DURATION, TreeCommandError, TreeIndentation, TreeNodeSource, TreeRow,
    TreeRowExtent, TreeSliver, TreeSliverController, TreeSliverState,
};
pub use scroll::{
    EAGER_EXTENT_LIMIT, ItemAppearance, ItemEffect, ItemExtentDelegate, ItemExtentDimensions,
    ItemProgress, SliverVariedExtentList, StickyRows, StickyRowsError,
};
pub use scroll::{
    FloatingHeaderSnapConfiguration, FloatingHeaderSnapMode, HeaderFrame, HeaderFrameState,
    HeaderLayout, PinnedHeaderSliver, SliverFloatingHeader, SliverFloatingHeaderState,
    SliverResizingHeader,
};
pub use scroll::{
    InteractionEndDetails, InteractionStartDetails, InteractionUpdateDetails, InteractiveViewer,
    PanAxis, PanIntent, WheelScaleGate, ZoomIntent,
};
pub use semantics::{
    BlockSemantics, ExcludeSemantics, IndexedSemantics, MergeSemantics, Semantics, SliverSemantics,
};
pub use signal_builder::SignalBuilder;
pub use stack::{DirectionalPositioned, IndexedStack, Positioned, Stack};
pub use swipe::{
    DismissDirection, DismissSide, DismissSideCallback, DismissThreshold, DismissThresholdError,
    DismissUpdateCallback, DismissUpdateDetails, Dismissible, DismissibleState, SwipeAction,
    SwipeActions, SwipeActionsError, SwipeActionsState, SwipeAlternative, SwipeEdge,
};
pub use text::{
    AnchoredText, AnimatedDefaultTextStyle, CaretHandle, DefaultSelectionControls,
    DefaultSelectionStyle, DefaultTextBreaks, DefaultTextLimits, DefaultTextStyle, DotHandles,
    EditRangeError, EditableText, EditableTextState, EditingPlaceholder, EditingSegment,
    EditingSnapshot, EditingText, FieldLines, HandleInfo, HandleSide, InlineContent,
    InlineContentBuilder, InsertPlaceholderError, LeaderPart, LeaderParts, LinkedText,
    LongPressSelection, MagnifierInfo, PlaceholderContent, PlaceholderHandle, PlaceholderId,
    PlainMagnifier, PopupOrigin, RawTextField, RawTextFieldState, RichText, SelectError,
    SelectedText, SelectionArea, SelectionChange, SelectionChangeCause, SelectionContainer,
    SelectionController, SelectionHandles, SelectionInput, SelectionMagnifier, SelectionMenu,
    SelectionMenuPolicy, SelectionPopup, SelectionStyle, SubmitCallback, Text, TextAnchor,
    TextAnchorGeometry, TextAnchorObserver, TextAnchorObserverState, TextCut,
    TextEditingController, TextFollower, ToolbarItems, ToolbarItemsController, ToolbarItemsState,
    ToolbarPageStep, ToolbarPages, ToolbarPagesState, ToolbarPlacement, ToolbarPlacementWatch,
    ToolbarSide, ToolbarUnfold, ToolbarUnfoldState,
};
pub use tooltip::{RawTooltip, RawTooltipState};
pub use transitions::{
    AlignTransition, AnimatedBuilder, AnimatedBuilderState, DecoratedBoxTransition, FadeTransition,
    MatrixTransition, PositionedTransition, RotationTransition, ScaleTransition, SizeTransition,
    SlideTransition, SliverFadeTransition,
};
pub use value_listenable_builder::{ValueListenableBuilder, ValueListenableBuilderState};
// The interactive-state vocabulary a widget's visual properties can vary
// over (hover/focus/press/…) — see the module's own docs for named
// deferrals.
pub use video::{Video, VideoProgress, VideoProgressState, VideoView, VideoViewState};
pub use web_page::{WebPage, WebView, WebViewState};
pub use widget_state::{
    WidgetState, WidgetStateConstraint, WidgetStateProperty, WidgetStates, WidgetStatesController,
};
// An activation's hold on `Pressed`, for the official catalogs (ADR-0322 §3).
#[doc(hidden)]
pub use widget_state::PressHold;
pub use wrap::{OverflowIndicator, Wrap, WrapSplitState};

// ============================================================================
// Prelude
// ============================================================================

/// Commonly used widgets and supporting types for `use flui_widgets::prelude::*;`.
pub mod prelude {
    // Authoring spine re-exported so a single prelude import is enough to write
    // a widget tree (View traits, BuildContext, ViewSeq, derives).
    pub use flui_view::prelude::*;

    // The widget catalog.
    pub use crate::{
        AbsorbPointer, Action, ActionOutcome, Actions, ActivateIntent, Align, AnchoredText,
        AnimatedContainer, AnimatedOpacity, AnimatedSwitcher, AspectRatio, AutovalidateMode,
        BackdropFilter, BackdropGroup, Baseline, BlendGroup, BlockSemantics, Branches,
        ButtonActivateIntent, CallbackAction, CallbackShortcuts, Center, ClipOval, ClipPath,
        ClipRRect, ClipRSuperellipse, ClipRect, ColorFiltered, ColoredBox, Column, ConstrainedBox,
        Container, ContentShape, CopySelectionTextIntent, CustomMultiChildLayout, CustomPaint,
        CustomScrollView, CustomSingleChildLayout, DecoratedBox, DecoratedSliver,
        DefaultFocusTraversal, DefaultFocusTraversalState, DefaultSelectionControls,
        DefaultSelectionStyle, DefaultTextBreaks, DefaultTextLimits, DefaultTextStyle,
        Directionality, Disclosure, DisclosureState, DotHandles, DragSlot, Draggable, DropTarget,
        EditableText, EditableTextState, ExcludeFocus, ExcludeSemantics, Expanded, ExpansionState,
        FieldLines, FirstThatFits, FittedBox, Flex, Flexible, FlightDirection, Flow, Focus,
        FocusScope, FocusTraversalGroup, Form, FormField, FormFieldHandle, FormHandle,
        FractionalTranslation, FractionallySizedBox, Fullscreen, FutureBuilder, GeometryObserver,
        GestureDetector, Grid, GridCell, GridView, HandleInfo, HandleSide, Hero, HeroController,
        HeroMode, HitSlop, HoldOrientation, Icon, IconData, IconTheme, IconThemeData,
        IgnoreBaseline, IgnorePointer, Image, ImageFiltered, ImageProvider, IndexedSemantics,
        IndexedStack, InheritedTheme, InlineContent, InlineContentBuilder, Intent, IntrinsicHeight,
        IntrinsicWidth, KeepScreenOn, LayoutBuilder, LayoutId, LeaderPart, LimitedBox, LinkedText,
        ListBody, ListView, Listener, Localizations, LocalizationsDelegate, Mask, MergeSemantics,
        MeshGradientBox, MouseRegion, NativeView, Nested, NextFocusAction, NextFocusIntent,
        Offstage, Opacity, Outlet, OverflowBar, OverflowBox, Overlay, OverlayEntry, OverlayEntryId,
        OverlayHandle, Padding, PageController, PageHandle, PageRoute, PageView, PanClaimRegion,
        PasteTextIntent, PhysicalModel, PhysicalShape, Plane3d, PopScope, PopupRoute, Positioned,
        PreferredSize, PreferredSizeView, PressFeedback, PressFeedbackMode, PreviousFocusAction,
        PreviousFocusIntent, RawButton, RawTextField, RawTextFieldState, RawTextFormField,
        RepaintBoundary, RichText, RotatedBox, Routable, Router, RouterHandle, Row, SafeArea,
        Scene3dView, ScrollController, ScrollListener, ScrollView, Scrollable, Scrollbar,
        SelectAllTextIntent, SelectionArea, SelectionContainer, SelectionController,
        SelectionHandles, SelectionStyle, Semantics, Shortcuts, ShrinkWrappingViewport,
        SignalBuilder, SingleActivator, SingleChildScrollView, SizedBox, SizedOverflowBox, Slider,
        SliderState, SliverChildBuilderDelegate, SliverClipRRect, SliverClipRect,
        SliverFadeTransition, SliverFillRemaining, SliverFillRemainingAndOverscroll,
        SliverFillRemainingWithScrollable, SliverFillViewport, SliverFixedExtentList, SliverGrid,
        SliverIgnorePointer, SliverList, SliverOffstage, SliverOpacity, SliverPadding, SliverTable,
        SliverToBoxAdapter, SliverVisibility, Space3d, Spacer, Stack, StreamBuilder,
        SubmitCallback, Table, TableCell, TableRow, Text, TextAnchor, TextAnchorObserver, TextCut,
        TextEditingController, TextFollower, TickerMode, Transform, Transform3d, UnconstrainedBox,
        ValueListenableBuilder, Viewport, Visibility, VisibilityGate, VisibilityObserver, WebPage,
        WebView, WidgetState, WidgetStateConstraint, WidgetStateProperty, WidgetStates,
        WidgetStatesController, WidgetsApp, WidgetsMessages, Wrap,
    };

    // The implicit widgets' duration/curve/spring builders.
    pub use crate::MotionBuilder;

    // Effects on any view (`view.animate(effects)`) and the vocabulary they take.
    pub use crate::{Animate, AnimateExt, Effects, Transition};

    // Localization configuration.
    pub use crate::basic_locale_list_resolution;
    pub use crate::{BoxedLocalizationsDelegate, LocalizedLabel, Message, Messages, catalog, pack};

    // The value types the widgets above take, from the crates that own them, so
    // an app author needs only this import.
    pub use flui_foundation::geometry::Axis;
    pub use flui_foundation::geometry::{EdgeInsets, Matrix4};
    pub use flui_foundation::{TextDirection, ValueKey};
    pub use flui_interaction::gesture::{
        DragDownDetails, DragEndDetails, DragStartDetails, DragUpdateDetails, GestureEndReason,
        TapDetails,
    };
    pub use flui_interaction::{
        events::{CursorIcon, PointerEvent},
        ids::DeviceId,
        pointer::{EventPropagation, HitTestBehavior, PointerDispatch},
    };
    pub use flui_objects::{
        ClipOverlapBehavior, CrossAxisAlignment, FitAxes, HitShape, MainAxisAlignment,
        MainAxisSize, OverflowBarAlignment, OverflowBoxFit, StackFit, TrackSize, VerticalDirection,
        WrapAlignment, WrapCrossAlignment,
    };
    pub use flui_painting::paint::{Clip, FilterQuality, ImageRepeat};
    pub use flui_painting::styling::{BorderRadius, BoxDecoration, Color, TableBorder};
    pub use flui_painting::typography::{
        FontWeight, TextAlign, TextBaseline, TextOverflow, TextStyle,
    };
    pub use flui_painting::{Alignment, BoxFit, ImagePlacement};
    pub use flui_platform::input::pointer::PanZoomEvent;
    pub use flui_platform::{Brightness, InvalidLocale, Locale};
    pub use flui_rendering::constraints::{AxisDirection, BoxConstraints};
    pub use flui_rendering::delegates::{
        AspectRatioDelegate, CenterLayoutDelegate, CustomPaintContext, CustomPainter, FlowDelegate,
        FlowPaintingContext, MultiChildLayoutContext, MultiChildLayoutDelegate,
        SingleChildLayoutDelegate, SliverGridDelegate, SliverGridDelegateWithFixedCrossAxisCount,
        SliverGridDelegateWithMaxCrossAxisExtent, SliverGridLayout,
    };
    pub use flui_rendering::parent_data::{FlexFit, TableCellVerticalAlignment};
    pub use flui_rendering::view::ScrollPosition;
    pub use flui_semantics::{
        HeadingLevel, LiveSetting, NumericRange, NumericRangeError, SemanticsAnchor,
        SemanticsConfiguration, SemanticsRole, Toggled, Urgency,
    };
    pub use flui_view::navigation::RoutePath;
}
