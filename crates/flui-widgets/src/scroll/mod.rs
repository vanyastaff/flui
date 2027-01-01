//! Scroll widgets — show a scrollable window into content larger than the
//! available space, over `flui-objects`' viewport/sliver render objects.
//!
//! The low-level primitives ([`Viewport`], [`SliverToBoxAdapter`],
//! [`SliverFixedExtentList`]) compose the cross-protocol box→sliver→box layout
//! path, and [`ListView`] is the common user-facing widget over it;
//! [`SingleChildScrollView`] scrolls one box, over a viewport of its own.
//!
//! The user-facing views scroll themselves (see [`ScrollView`]): give one a
//! [`ScrollController`] to read or move its offset, and wrap it in a
//! [`Scrollbar`] for a visual position indicator, or in a [`ScrollListener`]
//! to hear it scroll. [`Scrollable`] puts the scroll gestures over a viewport
//! of your own.

mod anchored_drag;
mod carousel;
#[cfg(test)]
pub(crate) use anchored_drag::anchor_keys;
#[cfg(test)]
#[cfg(test)]
pub(crate) use refresh_indicator::refresh_keys;
#[cfg(test)]
pub(crate) use scene_gestures::zoom_keys;
mod animated_list;
mod collapsing_header;
mod config;
mod custom_scroll_view;
mod decorated_sliver;
mod drag_autoscroll;
mod focusable_sliver;
mod grid_view;
mod header_frame;
mod interactive_viewer;
mod item_step;
mod list_focus;
mod list_view;
mod list_wheel;
mod nested;
mod page_indicator;
mod page_view;
mod pinned_header_sliver;
mod refresh_indicator;
mod row_place;
mod run_path;
pub(crate) mod scene_gestures;
mod scroll_activity;
mod scroll_behavior;
mod scroll_controller;
mod scroll_listener;
mod scroll_observer;
mod scroll_owner;
mod scroll_physics;
mod scroll_position_scope;
mod scrollable;
mod scrollbar;
mod single_child_scroll_view;
mod sliver_clip;
mod sliver_constrained_cross_axis;
mod sliver_cross_axis_group;
mod sliver_fill_remaining;
mod sliver_fill_viewport;
mod sliver_fixed_extent_list;
mod sliver_floating_header;
mod sliver_fractional_padding;
mod sliver_grid;
mod sliver_ignore_pointer;
mod sliver_layout_builder;
mod sliver_list;
mod sliver_main_axis_group;
mod sliver_offstage;
mod sliver_opacity;
mod sliver_padding;
mod sliver_persistent_header;
mod sliver_resizing_header;
mod sliver_table;
mod sliver_to_box_adapter;
mod sliver_varied_extent_list;
mod sliver_visibility;
mod snap_trigger;
mod tree_sliver;
mod viewport;
mod way;

pub use anchored_drag::{
    AnchorIntent, AnchoredDrag, AnchoredDragController, AnchoredDragState, AnchorsError,
    DraggableAnchors, DraggableAnchorsBuilder,
};
pub use animated_list::{AnimatedGrid, AnimatedList, SliverAnimatedList, SliverAnimatedListState};
pub use carousel::{
    Carousel, CarouselAutoplay, CarouselAutoplayError, CarouselController, CarouselItemScope,
    CarouselState, KeylineSnap, MIN_AUTOPLAY_PERIOD,
};
pub use collapsing_header::{
    CollapsingHeader, CollapsingHeaderState, HeaderExtents, HeaderExtentsError, HeaderOrder,
};
pub use config::{ScrollView, ScrollViewConfig};
pub use custom_scroll_view::CustomScrollView;
pub use decorated_sliver::DecoratedSliver;
pub use flui_objects::TreeIndentation;
pub use focusable_sliver::{FocusableSliver, FocusableSliverParts, IntoFocusableSliver};
pub use grid_view::GridView;
pub use header_frame::{HeaderFrame, HeaderFrameState, HeaderLayout};
pub use interactive_viewer::{
    InteractionEndDetails, InteractionStartDetails, InteractionUpdateDetails, InteractiveViewer,
};
pub use list_view::ListView;
pub use list_wheel::{ListWheelController, ListWheelScrollView, ListWheelScrollViewState};
pub use nested::{
    AnchorSnap, AnchorSnapError, FlingHandoff, FlingStep, InvalidViewportFraction, NestedScroll,
    NestedScrollConnection, NestedScrollState, OverscrollBehavior, PageSnap, ScrollCause,
    ScrollDevice, ScrollEndReason, ScrollStep, SnapPolicy, SnapTravel, ViewportFraction,
};
pub use page_indicator::{
    PageIndicator, PageIndicatorState, PageIndicatorStyle, PageIndicatorStyleError,
};
pub use page_view::{PageController, PageIntent, PageView, PageViewState};
pub use pinned_header_sliver::PinnedHeaderSliver;
pub use refresh_indicator::{
    RefreshController, RefreshIndicator, RefreshIndicatorPhase, RefreshIndicatorState,
    RefreshIndicatorStyle, RefreshIntent,
};
pub use scene_gestures::{PanAxis, PanIntent, WheelScaleGate, ZoomIntent};
pub use scroll_behavior::{
    DefaultScrollBehavior, ScrollBehavior, ScrollBehaviorDetails, ScrollConfiguration,
    ScrollableDetails,
};
pub use scroll_controller::{InvalidExtents, ScrollController};
pub use scroll_listener::{ScrollChange, ScrollListener, ScrollListenerState, ScrollNotification};
pub use scroll_owner::SharedSnapPolicy;
pub use scroll_physics::{
    BouncingScrollPhysics, ClampingScrollPhysics, ScrollMetrics, ScrollPhysics, ScrollPhysicsError,
    ScrollPhysicsParameter, SharedScrollPhysics,
};
pub use scroll_position_scope::ScrollPositionScope;
pub(crate) use scrollable::ScrollReveal;
use scrollable::wheel_axis_delta;
pub use scrollable::{InvalidWheelScrollDistance, Scrollable, WheelScrollDistances};
pub use scrollbar::{Scrollbar, ScrollbarOrientation, ScrollbarState};
pub use single_child_scroll_view::SingleChildScrollView;
pub use sliver_clip::{SliverClipRRect, SliverClipRect};
pub use sliver_constrained_cross_axis::SliverConstrainedCrossAxis;
pub use sliver_cross_axis_group::{SliverCrossAxisGroup, SliverCrossAxisItem};
pub use sliver_fill_remaining::{
    SliverFillRemaining, SliverFillRemainingAndOverscroll, SliverFillRemainingWithScrollable,
};
pub use sliver_fill_viewport::SliverFillViewport;
pub use sliver_fixed_extent_list::SliverFixedExtentList;
pub use sliver_floating_header::{
    FloatingHeaderSnapConfiguration, FloatingHeaderSnapMode, SliverFloatingHeader,
    SliverFloatingHeaderState,
};
pub use sliver_fractional_padding::SliverFractionalPadding;
pub use sliver_grid::SliverGrid;
pub use sliver_ignore_pointer::SliverIgnorePointer;
pub use sliver_layout_builder::{SliverLayoutBuilder, SliverLayoutDimensions};
pub use sliver_list::{SliverChildBuilderDelegate, SliverList};
pub use sliver_main_axis_group::SliverMainAxisGroup;
pub use sliver_offstage::SliverOffstage;
pub use sliver_opacity::SliverOpacity;
pub use sliver_padding::SliverPadding;
pub use sliver_persistent_header::SliverPersistentHeader;
pub use sliver_resizing_header::SliverResizingHeader;
pub use sliver_table::{
    RevealAlignment, RevealRowError, RowExtent, SliverTable, SliverTableController,
    SliverTableState,
};
pub use sliver_to_box_adapter::SliverToBoxAdapter;
pub use sliver_varied_extent_list::{
    EAGER_EXTENT_LIMIT, ItemAppearance, ItemEffect, ItemExtentDelegate, ItemExtentDimensions,
    ItemProgress, SliverVariedExtentList, StickyRows, StickyRowsError,
};
pub use sliver_visibility::SliverVisibility;
pub use tree_sliver::{
    DEFAULT_TREE_TOGGLE_DURATION, TreeCommandError, TreeNodeSource, TreeRow, TreeRowExtent,
    TreeSliver, TreeSliverController, TreeSliverState,
};
pub use viewport::{ShrinkWrappingViewport, Viewport};
