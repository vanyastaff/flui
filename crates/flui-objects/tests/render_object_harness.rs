//! Render-object harness catalog — every concrete render type is exercised
//! through [`RenderTester`] + [`Probe`] so CI can pin layout, hit-test, and
//! diagnostics contracts without visual inspection.
//!
//! # Coverage map (one row per exported render type)
//!
//! | Type | Harness test(s) | Layout | Hit-test | Paint | Diagnostics | Queries |
//! |------|-----------------|--------|----------|-------|-------------|---------|
//! | `RenderSizedBox` | `harness_sized_box_*` | yes | — | — | yes | queries |
//! | `RenderColoredBox` | `harness_colored_box_*` | yes | yes | yes | yes | — |
//! | `RenderErrorBox` | `harness_render_error_box_*` | yes | — | — | yes | — |
//! | `RenderCustomPaint` | `harness_custom_paint_*` | yes | yes | yes | yes | order, paint size, poison |
//! | `RenderImage` | `harness_image_*` | yes | — | yes | yes | intrinsics before the image resolves |
//! | `RenderParagraph` | `harness_paragraph_*` | yes | yes | yes | yes | queries with inline children, shown children, semantics runs |
//! | `RenderIcon` | `harness_icon_*` | yes | — | yes | yes | — |
//! | `RenderEditable` | `harness_editable_*` | yes | yes | yes | yes | — |
//! | `RenderPadding` | `harness_padding_*` | yes | yes | — | yes | queries |
//! | `RenderCustomSingleChildLayoutBox` | `harness_custom_single_child_layout_*` | yes | yes | yes | yes | queries, baseline |
//! | `RenderCustomMultiChildLayoutBox` | `harness_custom_multi_child_layout_*` | yes | yes | yes | yes | queries |
//! | `RenderAlign` | `harness_align_*`, `harness_center_*`, `harness_nested_extreme_alignments_*`, `harness_aligning_boxes_*` | yes | no | yes | no | dry baseline, finite semantics |
//! | `RenderAspectRatio` | `harness_aspect_ratio_*` | yes | — | — | yes | — |
//! | `RenderBaseline` | `harness_baseline_*` | yes | — | — | yes | queries |
//! | `RenderConstrainedBox` | `harness_constrained_box_*` | yes | — | — | yes | — |
//! | `RenderContainer` | `harness_container_*` | yes | yes | yes | yes | yes |
//! | `RenderLayoutBuilder` | `harness_layout_builder_*` | yes | — | — | yes | dry |
//! | `RenderLimitedBox` | `harness_limited_box_*` | yes | — | — | yes | — |
//! | `RenderOffstage` | `harness_offstage_*`, `harness_sliver_offstage_*`, `harness_a_sliver_proxy_*`, `harness_a_childless_sliver_proxy_*` | yes | yes | no | yes | box and sliver, dropped correction |
//! | `RenderOpacity` | `harness_opacity_*`, `harness_sliver_opacity_*`, `harness_static_opacity_*`, `harness_a_sliver_proxy_*`, `harness_a_childless_sliver_proxy_*` | yes | yes | yes | yes | box and sliver, queries, compositing, pass-through |
//! | `RenderVisibility` | `harness_visibility_*` | yes | — | yes | yes | queries |
//! | `RenderAnimatedOpacity` | `harness_animated_opacity_*`, `harness_sliver_animated_opacity_*`, `harness_a_sliver_proxy_*`, `harness_a_childless_sliver_proxy_*` | yes | yes | yes | yes | tick dirty-marking, track, both trees |
//! | `RenderAnimatedBackdropBlur` | `harness_animated_backdrop_blur_*` | yes | yes | yes | yes | tick dirty-marking, track, group |
//! | `RenderAnimatedBlur` | `harness_animated_blur_*` | yes | yes | yes | yes | tick dirty-marking, track |
//! | `RenderAnimatedClipRRect` | `harness_animated_clip_*` | yes | yes | yes | yes | tick dirty-marking, track |
//! | `RenderAnimatedClipRSuperellipse` | `harness_animated_clip_*` | yes | yes | yes | yes | tick dirty-marking, track |
//! | `RenderAnimatedMeshGradient` | `harness_animated_mesh_gradient_*` | yes | yes | yes | yes | track, cut at its box |
//! | `RenderAnimatedMatrix` | `harness_animated_matrix_*` | yes | yes | yes | yes | step patches, refused value, pivot |
//! | `RenderAnimatedTransform` | `harness_animated_transform_*` | yes | yes | yes | yes | tick dirty-marking, cached sample |
//! | `RenderAnimatedAlign` | `harness_animated_align_*` | yes | yes | no | yes | tick relayout, refused value |
//! | `RenderAnimatedSizeFactor` | `harness_animated_size_factor_*` | yes | yes | no | yes | tick relayout, queries, overshoot |
//! | `RenderAnimatedInset` | `harness_animated_inset_*` | yes | yes | yes | yes | tick relayout, queries, shown clip |
//! | `RenderAnimatedDecoratedBox` | `harness_animated_decorated_box_*` | yes | yes | yes | yes | tick repaint, track |
//! | `RenderPaintAnchor` | `harness_paint_anchor_*`, `harness_skeleton_band_*` | yes | yes | yes | — | anchor offset across a boundary |
//! | `RenderNativeView` | `harness_native_view_*` | yes | yes | yes | yes | hole over the stand-in, semantics |
//! | `RenderVideo` | `harness_video_*` | yes | yes | yes | yes | hole of the fitted picture, semantics |
//! | `RenderOverPopups` | `harness_over_popups_*` | yes | yes | yes | no | over the pages of popups |
//! | `RenderPopup` | `popup::*` | yes | yes | yes | no | past the window: clips, fades, semantics, regions |
//! | `RenderSkeleton` | `harness_skeleton_*` | yes | — | yes | — | tick repaint, shared band |
//! | `RenderShimmerMask` | `harness_shimmer_mask_*` | yes | yes | yes | — | mask only mid-sweep |
//! | `RenderTransform` | `harness_transform_*` | yes | — | yes | yes | paint transform |
//! | `RenderFittedBox` | `harness_fitted_box_*` | yes | yes | yes | yes | paint transform, shown clip |
//! | `RenderFractionallySizedBox` | `harness_fractionally_sized_box_*` | yes | — | — | yes | — |
//! | `RenderFractionalTranslation` | `harness_fractional_translation_*` | yes | — | — | yes | paint transform |
//! | `RenderDecoratedBox` | `harness_decorated_box_*` | yes | — | yes | yes | — |
//! | `RenderClipRect` | `harness_clip_rect_*` | yes | — | — | yes | — |
//! | `RenderClipRRect` | `harness_clip_rrect_*` | yes | — | — | yes | — |
//! | `RenderTexture` | `harness_texture_*` | yes | yes | yes | yes | another texture repaints |
//! | `RenderScene3dView` | `harness_scene3d_view_*` | yes | yes | yes | yes | another scene repaints, hit only on a mesh, a bound child entered at its surface point, the nearest of several |
//! | `RenderAnnotatedRegion` | `harness_annotated_region_*` | yes | yes | yes | yes | scene lookup |
//! | `RenderClipRSuperellipse` | `harness_clip_rsuperellipse_*` | yes | yes | yes | yes | drawn-curve hit test |
//! | `RenderClipOval` | `harness_clip_oval_*` | yes | — | — | yes | — |
//! | `RenderClipPath` | `harness_clip_path_*` | yes | — | — | yes | — |
//! | `RenderShaderMask` | `harness_shader_mask_*` | yes | yes | yes | yes | — |
//! | `RenderBackdropFilter` | `harness_backdrop_filter_*` | yes | yes | yes | yes | — |
//! | `RenderBlendGroup` | `harness_blend_group_*` | yes | yes | yes | yes | another composite patches |
//! | `RenderMask` | `harness_mask_*`, `harness_a_mask*` | yes | yes | content | content | two children, the mask painted alone |
//! | `RenderMeshGradient` | `harness_mesh_gradient_*` | yes | yes | yes | yes | cut at its box |
//! | `RenderColorFiltered` | `harness_color_filtered_*`, `harness_a_filtered_*`, `harness_a_filter_with_no_child_*` | yes | yes | yes | yes | another filter patches |
//! | `RenderImageFiltered` | `harness_image_filtered_*`, `harness_an_animated_filter_*`, `harness_a_filtered_*`, `harness_a_filter_with_no_child_*` | yes | yes | yes | yes | another filter patches, pivot in the box |
//! | `RenderLeaderLayer` | `harness_leader_layer_*` | yes | yes | yes | yes | — |
//! | `RenderFollowerLayer` | `harness_follower_layer_*` | yes | yes | yes | yes | — |
//! | `RenderPhysicalModel` | `harness_physical_model_*` | yes | yes | yes | yes | — |
//! | `RenderPhysicalShape` | `harness_physical_shape_*` | yes | yes | yes | yes | — |
//! | `RenderRepaintBoundary` | `harness_repaint_boundary_*` | yes | — | yes | yes | — |
//! | `RenderSubtreeAnchor` | `harness_subtree_anchor_*`, `harness_sliver_subtree_anchor_*`, `harness_a_sliver_proxy_*`, `harness_a_childless_sliver_proxy_*` | yes | yes | yes | yes | identity, box and sliver pass-through |
//! | `RenderSemanticsAnnotations` | `harness_semantics_annotations_*` | yes | — | — | yes | semantics |
//! | `RenderSliverSemanticsAnnotations` | `harness_sliver_semantics_annotations_*`, `harness_a_sliver_proxy_*`, `harness_a_childless_sliver_proxy_*` | yes | yes | yes | — | semantics, pass-through |
//! | `RenderSliverConstrainedCrossAxis` | `harness_sliver_constrained_cross_axis_*`, `harness_a_sliver_proxy_*`, `harness_a_childless_sliver_proxy_*` | yes | yes | yes | — | updates, pass-through |
//! | `RenderSliverClipRect` | `harness_sliver_clip_*`, `harness_a_sliver_proxy_*`, `harness_a_childless_sliver_proxy_*` | yes | yes | yes | yes | clip at the pinned edge, pass-through |
//! | `RenderSliverClipRRect` | `harness_sliver_clip_*`, `harness_a_sliver_proxy_*`, `harness_a_childless_sliver_proxy_*` | yes | yes | yes | yes | shape under an overlap, pass-through |
//! | `RenderDecoratedSliver` | `harness_decorated_sliver_*`, `harness_a_sliver_proxy_*`, `harness_a_childless_sliver_proxy_*` | yes | yes | yes | yes | whole scroll extent, pass-through |
//! | `RenderIndexedSemantics` | `harness_indexed_semantics_*` | yes | — | — | yes | semantics |
//! | `RenderMergeSemantics` | `harness_merge_semantics_*` | yes | — | — | yes | semantics |
//! | `RenderExcludeSemantics` | `harness_exclude_semantics_*` | yes | — | — | yes | semantics |
//! | `RenderMetadata` | `harness_metadata_*` | yes | - | - | yes | - |
//! | `RenderFlex` | `harness_flex_*` | yes | yes | - | yes | queries, baseline |
//! | `RenderStack` | `harness_stack_*` | yes | yes | yes | yes | queries, shown clip |
//! | `RenderIndexedStack` | `harness_indexed_stack_*` | yes | yes | yes | yes | baseline, shown clip |
//! | `RenderTheater` | `harness_theater_*` | yes | yes | yes | yes | skip_count, semantics_blocked_count |
//! | `RenderToolbarItems` | `harness_toolbar_items_*` | yes | yes | yes | yes | split, semantics |
//! | `RenderToolbarPages` | `harness_toolbar_pages_*` | yes | yes | yes | yes | report, semantics |
//! | `RenderFlow` | `harness_flow_*` | yes | yes | yes | yes | order, paint transform |
//! | `RenderSpace3d` | `harness_space_3d_*` | yes | yes | yes | yes | order, hidden backs, paint transform, baseline |
//! | `RenderTable` | `harness_table_*` | yes | yes | yes | yes | column widths |
//! | `RenderAbsorbPointer` | `harness_absorb_pointer_*` | yes | yes | — | yes | — |
//! | `RenderContentShape` | `harness_content_shape_*` | yes | yes | — | yes | — |
//! | `RenderHitSlop` | `harness_hit_slop_*` | yes | yes | — | yes | — |
//! | `RenderIgnorePointer` | `harness_ignore_pointer_*`, `harness_sliver_ignore_pointer_*`, `harness_a_sliver_proxy_*`, `harness_a_childless_sliver_proxy_*` | yes | yes | no | yes | box and sliver, pass-through |
//! | `RenderInputRegion` | `harness_input_regions*` | yes | yes | — | yes | input regions |
//! | `RenderPressPassThrough` | `harness_press_pass_through_*`, `harness_input_regions_cut_*` | yes | yes | — | yes | input regions |
//! | `RenderTapRegion` | `harness_tap_region_*` | no | yes | no | no | attach/detach identity |
//! | `RenderTapRegionScope` | `harness_tap_region_scope_*` | no | yes | no | no | hit metadata |
//! | `RenderIgnoreBaseline` | `harness_ignore_baseline_*` | yes | yes | — | yes | baseline hidden |
//! | `RenderListener` | `harness_listener_*` | yes | yes | — | yes | — |
//! | `RenderMouseRegion` | `harness_mouse_region_*` | yes | yes | — | yes | cursor/annotation |
//! | `RenderInteractive` | `harness_interactive_*` | yes | yes | yes | yes | targets, semantics, baseline, identity, drawing |
//! | `RenderSliverCarousel` | `harness_sliver_carousel_*`, `harness_a_sliver_part_*` | yes | yes | yes | yes | frames, shown record |
//! | `RenderSliverWheel` | `harness_wheel_*`, `harness_sliver_wheel_*` | yes | yes | yes | yes | shown record, a transform for each child |
//! | `RenderSliverFixedExtentList` | `harness_sliver_fixed_extent_list_*` | yes | yes | yes | yes | shown record |
//! | `RenderSliverGrid` | `harness_sliver_grid_*`, `harness_overlapping_parts_*` | yes | yes | yes | yes | shown record |
//! | `RenderSliverPadding` | `harness_sliver_padding_*` | yes | — | — | yes | — |
//! | `RenderSliverToBoxAdapter` | `harness_sliver_to_box_adapter_*` | yes | — | — | yes | — |
//! | `RenderSliverFillViewport` | `harness_sliver_fill_viewport_*` | yes | — | — | yes | — |
//! | `RenderSliverFillRemaining` | `harness_sliver_fill_remaining_*` | yes | — | — | yes | — |
//! | `RenderSliverFillRemainingAndOverscroll` | `harness_sliver_fill_remaining_and_overscroll_*` | yes | — | — | yes | — |
//! | `RenderSliverFillRemainingWithScrollable` | `harness_sliver_fill_remaining_with_scrollable_*` | yes | — | — | yes | — |
//! | `RenderSliverList` | `harness_sliver_list_*`, `harness_sticky_row_*` | yes | yes | yes | yes | shown record, sticky rows |
//! | `RenderSliverVariedExtentList` | `harness_varied_extent_list_*`, `harness_lazy_slivers_*`, `harness_a_lazy_sliver_*`, `harness_sticky_row_*` | yes | yes | yes | yes | authored extents, shown record, sticky rows |
//! | `RenderTreeSliver` | `harness_tree_sliver_*`, `harness_lazy_slivers_*`, `harness_a_lazy_sliver_*` | yes | yes | yes | yes | authored extents, reveals, roster edits, shown record |
//! | `RenderSliverMainAxisGroup` | `harness_sliver_main_axis_group_*` | yes | — | — | yes | — |
//! | `RenderSliverCrossAxisGroup` | `harness_sliver_cross_axis_group_*` | yes | yes | yes | — | axes, tracks |
//! | `RenderSliverLayoutBuilder` | `harness_sliver_layout_builder_*`, `harness_sliver_constraints_*`, `harness_a_sliver_proxy_*`, `harness_a_childless_sliver_proxy_*` | yes | yes | no | yes | published constraints, pass-through |
//! | `RenderSliverFractionalPadding` | `harness_sliver_fractional_padding_*` | yes | yes | no | yes | viewport fraction, refused fraction |
//! | `RenderViewport` | `harness_viewport_*` | yes | — | — | yes | — |
//! | `RenderShrinkWrappingViewport` | `harness_shrink_wrapping_viewport_*` | yes | — | — | yes | — |
//! | `RenderSingleChildViewport` | `harness_single_child_viewport_*` | yes | yes | yes | yes | dry layout, intrinsics, semantics clip, stand-in |
//! | `RenderWrap` | `harness_render_wrap_*`, `harness_wrap_*` | yes | yes | yes | yes | shown clip |
//! | `RenderOverflowBar` | `harness_overflow_bar_*` | yes | yes | no | yes | dry layout, intrinsics, baseline, rtl |
//! | `RenderFirstThatFits` | `harness_first_that_fits_*` | yes | yes | yes | yes | dry layout, baseline, shown record |
//! | `RenderGrid` | `harness_grid_*` | yes | yes | no | yes | intrinsics, dry layout, dry baseline, rtl, errors |
//! | `RenderIntrinsicWidth` | `harness_intrinsic_width_*` | yes | — | — | yes | queries |
//! | `RenderIntrinsicHeight` | `harness_intrinsic_height_*` | yes | — | — | yes | queries |
//! | `RenderConstrainedOverflowBox` | `harness_constrained_overflow_box_*` | yes | — | — | yes | — |
//! | `RenderSizedOverflowBox` | `harness_sized_overflow_box_*` | yes | — | — | yes | — |
//! | `RenderConstraintsTransformBox` | `harness_constraints_transform_box_*` | yes | yes | yes | yes | intrinsics, shown clip |
//! | `RenderRotatedBox` | `harness_rotated_box_*` | yes | yes | — | yes | paint transform |
//! | `RenderAnimatedSize` | `harness_render_animated_size_*`, `harness_animated_size_*` | yes | yes | yes | yes | state machine, shown clip |
//! | `RenderSliverScrollingPersistentHeader` | `harness_sliver_persistent_header_scrolling_*` | yes | — | — | — | stretch trigger |
//! | `RenderSliverPinnedPersistentHeader` | `harness_sliver_persistent_header_pinned_*` | yes | — | — | — | viewport wiring |
//! | `RenderSliverFloatingPersistentHeader` | `harness_sliver_persistent_header_floating_*` | yes | — | — | — | state machine |
//! | `RenderSliverFloatingPinnedPersistentHeader` | `harness_sliver_persistent_header_floating_pinned_*` | yes | — | — | — | state machine |
//! | `RenderPinnedHeaderSliver` | `harness_pinned_header_*`, `harness_child_sized_header_*`, `harness_a_header_frame_*`, group rows | yes | yes | yes | no | header frame, groups |
//! | `RenderSliverResizingHeader` | `harness_resizing_header_*`, `harness_child_sized_header_*`, `harness_pinned_header_taller_than_the_viewport_stays_finite`, group rows | yes | yes | yes | yes | prototypes, header frame, shown record, groups |
//! | `RenderSliverFloatingHeader` | `harness_floating_header_*`, `harness_child_sized_header_*` | yes | yes | no | yes | floating state, snap, header frame |
//!
//! [`catalog_covers_every_render_object_name`] guards the catalog: every type
//! of `RENDER_OBJECT_TYPES` must appear, as a whole identifier in code (not in
//! a comment), inside a row (a column-0 `fn harness_*` under any visibility,
//! with no attribute over it and no block comment opened above it, up to its
//! closing column-0 `}`) of this file or of a family file under
//! `tests/harness/` that `FAMILY_FILES` lists and this file mounts, so a type
//! with no row fails CI; [`coverage_map_lists_every_render_object_type`] holds
//! the table above to the same list. `rows_naming` gives the whole rule, and
//! `compiled_at_top_level` the limits of a guard that reads text, which these
//! files keep to: literal guard input is written on one line with `\n`
//! escapes, and no string holds a `/*` its line does not close (one is spelled
//! through `BLOCK_COMMENT_OPENER`) or a `//` followed by a block comment.

// Row functions are plain `fn`s run by the family tables below, so clippy no
// longer treats them as `#[test]` bodies where `unwrap` is allowed.
#![expect(
    clippy::unwrap_used,
    reason = "row functions are plain `fn`s, which clippy does not treat as `#[test]` bodies where `unwrap` is allowed"
)]

#[global_allocator]
static ALLOCATOR: flui_foundation::testing::heap::CountingAllocator =
    flui_foundation::testing::heap::CountingAllocator;

// Single-binary consolidation (`autotests = false` in `Cargo.toml`): the
// snapshot dogfood suite compiles as a module of this target instead of
// linking the full dependency stack a second time. Its insta snapshots are
// prefixed `render_object_harness__harness_snapshot__` accordingly.
#[path = "harness_snapshot.rs"]
mod harness_snapshot;

// The modules of `harness/`, listed in `FAMILY_FILES`.
#[path = "harness/any_constraints.rs"]
mod any_constraints;
#[path = "harness/blend_group.rs"]
mod blend_group;
#[path = "harness/cells.rs"]
mod cells;
#[path = "harness/child_sized_header.rs"]
mod child_sized_header;
#[path = "harness/column_content.rs"]
mod column_content;
#[path = "harness/configuration.rs"]
mod configuration;
#[path = "harness/content_sizes.rs"]
mod content_sizes;
#[path = "harness/editable_inline_children.rs"]
mod editable_inline_children;
#[path = "harness/editable_lines.rs"]
mod editable_lines;
#[path = "harness/filters.rs"]
mod filters;
#[path = "harness/first_that_fits.rs"]
mod first_that_fits;
#[path = "harness/flex_hit.rs"]
mod flex_hit;
#[path = "harness/flutter_corpus.rs"]
mod flutter_corpus;
#[path = "harness/flutter_hit_corpus.rs"]
mod flutter_hit_corpus;
#[path = "harness/flutter_viewport_corpus.rs"]
mod flutter_viewport_corpus;
#[path = "harness/frame_contracts.rs"]
mod frame_contracts;
#[path = "harness/grid.rs"]
mod grid;
#[path = "harness/icon.rs"]
mod icon;
#[path = "harness/image_paint.rs"]
mod image_paint;
#[path = "harness/inline_children.rs"]
mod inline_children;
#[path = "harness/interactive_drawing.rs"]
mod interactive_drawing;
#[path = "harness/item_effect.rs"]
mod item_effect;
#[path = "harness/layout_geometry.rs"]
mod layout_geometry;
#[path = "harness/lazy_demand.rs"]
mod lazy_demand;
#[path = "harness/live_paint.rs"]
mod live_paint;
#[path = "harness/mesh_gradient.rs"]
mod mesh_gradient;
#[path = "harness/native_view.rs"]
mod native_view;
#[path = "harness/one_child_boxes.rs"]
mod one_child_boxes;
#[path = "harness/overflow_bar.rs"]
mod overflow_bar;
#[path = "harness/paragraph_overflow.rs"]
mod paragraph_overflow;
#[path = "harness/pointer_areas.rs"]
mod pointer_areas;
#[path = "harness/popup.rs"]
mod popup;
#[path = "harness/predictions.rs"]
mod predictions;
#[path = "harness/shown.rs"]
mod shown;
#[path = "harness/single_child_viewport.rs"]
mod single_child_viewport;
#[path = "harness/sliver_clip.rs"]
mod sliver_clip;
#[path = "harness/sliver_decorated.rs"]
mod sliver_decorated;
#[path = "harness/sliver_geometry.rs"]
mod sliver_geometry;
#[path = "harness/sliver_layout_builder.rs"]
mod sliver_layout_builder;
#[path = "harness/sliver_pass_through.rs"]
mod sliver_pass_through;
#[path = "harness/sliver_testing.rs"]
mod sliver_testing;
#[path = "harness/space_3d.rs"]
mod space_3d;
#[path = "harness/sticky_rows.rs"]
mod sticky_rows;
#[path = "harness/tap_region.rs"]
mod tap_region;
#[path = "harness/text_leaders.rs"]
mod text_leaders;
#[path = "harness/toolbar_pages.rs"]
mod toolbar_pages;
#[path = "harness/transform_motion.rs"]
mod transform_motion;
#[path = "harness/tree_sliver.rs"]
mod tree_sliver;
#[path = "harness/varied_extent.rs"]
mod varied_extent;
#[path = "harness/video.rs"]
mod video;
#[path = "harness/wheel.rs"]
mod wheel;
#[path = "harness/wrap_overflow.rs"]
mod wrap_overflow;
#[path = "harness/wrapper_impacts.rs"]
mod wrapper_impacts;

use std::{any::Any, cell::Cell, rc::Rc, sync::Arc, time::Duration};

use flui_animation::__runtime::VsyncDriver;
use flui_animation::SharedCurve;
use flui_animation::{
    Animation, AnimationController, MotionClock, MotionSpec, ProxyAnimation, curves,
};
use flui_foundation::geometry::Axis;
use flui_foundation::geometry::{
    EdgeInsets, Matrix4, Offset, Point, RRect, Rect, RelativeRect, Size,
};
use flui_foundation::inspect::{Fields, Inspect, OwnedValue, Rgba, Variant};
use flui_foundation::panic::CaughtPanic;
use flui_foundation::{ChangeNotifier, TextDirection};
use flui_interaction::pointer::{
    HitMetadata, HitTestBehavior, HitTestResult, MouseRegionCallbacks,
};
use flui_interaction::pointer::{InteractionLane, PathClipTarget};
use flui_interaction::pointer::{MouseTracker, PointerMotionKind};
use flui_layer::{Layer, LayerLink, LeaderClip};
use flui_objects::TrackSize;
use flui_objects::*;
use flui_painting::{Alignment, BoxFit, BoxShape, ImagePlacement};
use flui_painting::{Canvas, DrawOp, PaintValue, paint::Paint};
use flui_painting::{
    paint::{Clip, FilterLength, ImageFilter, Path, Shader},
    styling::{BorderSide, BorderStyle, BoxDecoration, Color, TableBorder},
    typography::{TextSpan, TextStyle, TextWrap},
};
use flui_rendering::constraints::AxisDirection;
use flui_rendering::layout::{Mounted, Render, Targets, Through};
use flui_rendering::lazy::IndexBand;
use flui_rendering::parent_data::TableCellVerticalAlignment;
use flui_rendering::{
    RenderUpdateImpact,
    constraints::BoxConstraints,
    context::BoxIntrinsicsContext,
    delegates::{
        CustomPaintContext, CustomPainter, FlowDelegate, FlowPaintingContext,
        MultiChildLayoutContext, MultiChildLayoutDelegate, SingleChildLayoutDelegate,
        SliverGridDelegateWithFixedCrossAxisCount,
    },
    parent_data::{
        HorizontalInsets, MultiChildLayoutParentData, SliverMultiBoxAdaptorParentData,
        StackParentData, TableCellParentData,
    },
    protocol::SliverProtocol,
    testing::{
        BoxQueryRun, FrameRun, ParentDataSeed, Probe, RenderTester, TreeNode,
        assert_descendant_properties, assert_has_committed_geometry, assert_has_committed_size,
        box_node, sliver_node, update_render_object,
    },
    traits::{PaintTransform, RenderBox, TextBaseline},
    view::{OffsetWriteCause, ScrollDirection, ScrollPosition, ViewportOffset},
};
use flui_semantics::{
    SemanticsActionHandler, SemanticsConfiguration, SemanticsRole, SetSize, Toggled,
};
use live_paint::{
    ELEVATION, FILL, OneValue, SHADOW, SurfacePaint, SurfaceSource, Written, live, one_value, set,
};

/// Describes a test double that has no fields of its own to report.
macro_rules! inspect_nothing {
    ($($ty:ty),+ $(,)?) => {$(
        impl Inspect for $ty {
            fn kind(&self) -> &'static str {
                stringify!($ty)
            }

            fn inspect(&self, _out: &mut Fields<'_>) {}
        }
    )+};
}

/// Every concrete render-object type exported from `flui_objects`.
const RENDER_OBJECT_TYPES: &[&str] = &[
    "RenderAlign",
    "RenderSizedBox",
    "RenderColoredBox",
    "RenderErrorBox",
    "RenderCustomPaint",
    "RenderImage",
    "RenderTexture",
    "RenderScene3dView",
    "RenderParagraph",
    "RenderIcon",
    "RenderEditable",
    "RenderPadding",
    "RenderCustomSingleChildLayoutBox",
    "RenderCustomMultiChildLayoutBox",
    "RenderAspectRatio",
    "RenderBaseline",
    "RenderConstrainedBox",
    "RenderContainer",
    "RenderLayoutBuilder",
    "RenderLimitedBox",
    "RenderOffstage",
    "RenderOpacity",
    "RenderVisibility",
    "RenderAnimatedOpacity",
    "RenderAnimatedBackdropBlur",
    "RenderAnimatedBlur",
    "RenderAnimatedClipRRect",
    "RenderAnimatedClipRSuperellipse",
    "RenderAnimatedMeshGradient",
    "RenderAnimatedMatrix",
    "RenderAnimatedTransform",
    "RenderAnimatedAlign",
    "RenderAnimatedSizeFactor",
    "RenderAnimatedInset",
    "RenderAnimatedDecoratedBox",
    "RenderPaintAnchor",
    "RenderNativeView",
    "RenderVideo",
    "RenderOverPopups",
    "RenderPopup",
    "RenderSkeleton",
    "RenderShimmerMask",
    "RenderTransform",
    "RenderFittedBox",
    "RenderFractionallySizedBox",
    "RenderFractionalTranslation",
    "RenderDecoratedBox",
    "RenderClipRect",
    "RenderClipRRect",
    "RenderClipRSuperellipse",
    "RenderClipOval",
    "RenderClipPath",
    "RenderShaderMask",
    "RenderBackdropFilter",
    "RenderBlendGroup",
    "RenderMask",
    "RenderMeshGradient",
    "RenderColorFiltered",
    "RenderImageFiltered",
    "RenderAnnotatedRegion",
    "RenderLeaderLayer",
    "RenderFollowerLayer",
    "RenderPhysicalModel",
    "RenderPhysicalShape",
    "RenderRepaintBoundary",
    "RenderSubtreeAnchor",
    "RenderSemanticsAnnotations",
    "RenderSliverSemanticsAnnotations",
    "RenderSliverConstrainedCrossAxis",
    "RenderSliverClipRect",
    "RenderSliverClipRRect",
    "RenderDecoratedSliver",
    "RenderIndexedSemantics",
    "RenderMergeSemantics",
    "RenderExcludeSemantics",
    "RenderMetadata",
    "RenderFlex",
    "RenderStack",
    "RenderIndexedStack",
    "RenderFlow",
    "RenderSpace3d",
    "RenderTable",
    "RenderGrid",
    "RenderTheater",
    "RenderToolbarItems",
    "RenderToolbarPages",
    "RenderAbsorbPointer",
    "RenderContentShape",
    "RenderHitSlop",
    "RenderInputRegion",
    "RenderPressPassThrough",
    "RenderTapRegion",
    "RenderTapRegionScope",
    "RenderIgnorePointer",
    "RenderIgnoreBaseline",
    "RenderListener",
    "RenderInteractive",
    "RenderMouseRegion",
    "RenderSliverCarousel",
    "RenderSliverWheel",
    "RenderSliverFixedExtentList",
    "RenderSliverGrid",
    "RenderSliverPadding",
    "RenderSliverMainAxisGroup",
    "RenderSliverCrossAxisGroup",
    "RenderSliverToBoxAdapter",
    "RenderSliverFillViewport",
    "RenderSliverFillRemaining",
    "RenderSliverFillRemainingAndOverscroll",
    "RenderSliverFillRemainingWithScrollable",
    "RenderSliverList",
    "RenderSliverVariedExtentList",
    "RenderTreeSliver",
    "RenderSliverLayoutBuilder",
    "RenderSliverFractionalPadding",
    "RenderViewport",
    "RenderShrinkWrappingViewport",
    "RenderSingleChildViewport",
    "RenderWrap",
    "RenderOverflowBar",
    "RenderFirstThatFits",
    "RenderIntrinsicWidth",
    "RenderIntrinsicHeight",
    "RenderConstrainedOverflowBox",
    "RenderSizedOverflowBox",
    "RenderConstraintsTransformBox",
    "RenderRotatedBox",
    "RenderAnimatedSize",
    "RenderSliverScrollingPersistentHeader",
    "RenderSliverPinnedPersistentHeader",
    "RenderSliverFloatingPersistentHeader",
    "RenderSliverFloatingPinnedPersistentHeader",
    "RenderPinnedHeaderSliver",
    "RenderSliverResizingHeader",
    "RenderSliverFloatingHeader",
];

fn loose(max: f64) -> BoxConstraints {
    BoxConstraints::new(0.0, max, 0.0, max)
}

/// A semantics configuration carrying `label`.
fn labelled(label: &str) -> SemanticsConfiguration {
    let mut configuration = SemanticsConfiguration::new();
    configuration.set_label(label);
    configuration
}

/// A node of `annotations`.
fn annotated(annotations: RenderSemanticsAnnotations) -> TreeNode {
    box_node(Mounted::new(annotations))
}

// ============================================================================
// Intrinsics test doubles (RenderIntrinsicWidth / RenderIntrinsicHeight)
// ============================================================================

/// Leaf reporting independently configurable min/max intrinsic width and
/// height, regardless of the queried extent — a test-only fixture.
///
/// Lays itself out at the midpoint of its min/max on each axis, clamped to
/// whatever constraints its parent hands it (`constraints.constrain(...)`).
#[derive(Debug, Clone, Copy)]
struct RenderTestBox {
    min_width: f64,
    max_width: f64,
    min_height: f64,
    max_height: f64,
}

impl RenderTestBox {
    fn new(min_width: f64, max_width: f64, min_height: f64, max_height: f64) -> Self {
        Self {
            min_width,
            max_width,
            min_height,
            max_height,
        }
    }
}

inspect_nothing!(RenderTestBox);

impl RenderBox for RenderTestBox {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<
            '_,
            flui_foundation::Leaf,
            Self::ParentData,
        >,
    ) -> flui_rendering::RenderResult<Size> {
        Ok({
            let midpoint = Size::new(
                self.min_width + (self.max_width - self.min_width) / 2.0,
                self.min_height + (self.max_height - self.min_height) / 2.0,
            );
            ctx.constraints().constrain(midpoint)
        })
    }

    fn hit_test(
        &self,
        _ctx: &mut flui_rendering::context::BoxHitTestContext<
            '_,
            flui_foundation::Leaf,
            Self::ParentData,
        >,
    ) -> bool {
        false
    }

    fn compute_min_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.min_width)
    }

    fn compute_max_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.max_width)
    }

    fn compute_min_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.min_height)
    }

    fn compute_max_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.max_height)
    }
}

#[derive(Debug)]
struct RemovalNotifierState {
    source: flui_foundation::ChangeNotifier,
    held: std::cell::RefCell<Vec<Option<flui_foundation::Subscription>>>,
    fail: Rc<Cell<bool>>,
    before: Rc<Cell<bool>>,
    fail_add: Rc<Cell<bool>>,
    /// The most listeners it had at once.
    most: Cell<usize>,
    name: &'static str,
}

struct RemovalNotifier {
    state: Rc<RemovalNotifierState>,
}
impl std::ops::Deref for RemovalNotifier {
    type Target = RemovalNotifierState;
    fn deref(&self) -> &Self::Target {
        &self.state
    }
}

impl std::fmt::Debug for RemovalNotifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemovalNotifier")
            .field("name", &self.state.name)
            .finish_non_exhaustive()
    }
}

impl RemovalNotifier {
    fn new(name: &'static str, fail: bool) -> Rc<Self> {
        Rc::new(Self {
            state: Rc::new(RemovalNotifierState {
                source: flui_foundation::ChangeNotifier::new(),
                held: std::cell::RefCell::new(Vec::new()),
                fail: Rc::new(Cell::new(fail)),
                before: Rc::new(Cell::new(false)),
                fail_add: Rc::new(Cell::new(false)),
                most: Cell::new(0),
                name,
            }),
        })
    }

    /// Hand out a subscription whose removal runs this source's own
    /// machinery: the inner channel subscription stays in the source, named
    /// by its slot.
    fn hold(&self, inner: flui_foundation::Subscription) -> flui_foundation::Subscription {
        self.state
            .most
            .set(self.state.most.get().max(self.state.source.len()));
        let slot = {
            let mut held = self.state.held.borrow_mut();
            held.push(Some(inner));
            held.len() - 1
        };
        flui_foundation::Subscription::for_source(&self.state, slot, |state, slot, _recovery| {
            let inner = state.held.borrow_mut()[slot].take();
            state.withdraw(inner);
        })
    }
}

impl RemovalNotifierState {
    fn withdraw(&self, subscription: Option<flui_foundation::Subscription>) {
        assert!(!self.before.replace(false), "{} removal", self.name);
        if let Some(subscription) = subscription {
            subscription.detach();
        }
        assert!(!self.fail.replace(false), "{} removal", self.name);
    }
}

impl flui_foundation::Listenable for RemovalNotifier {
    fn listen(&self, listener: flui_foundation::ListenerCallback) -> flui_foundation::Subscription {
        // A registration that fails once does so before the channel admits
        // anything; the caller holds the closure and never gets a
        // subscription.
        assert!(!self.fail_add.replace(false), "{} registration", self.name);
        self.hold(self.source.listen(listener))
    }
    fn listen_with_recovery(
        &self,
        relay: flui_foundation::ListenerObserver,
    ) -> flui_foundation::Subscription {
        self.hold(self.source.listen_with_recovery(relay))
    }
}

#[derive(Debug)]
struct ListeningPainter(Rc<RemovalNotifier>, Color);

impl CustomPainter for ListeningPainter {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let size = ctx.size();
        let canvas = ctx.canvas();
        canvas.draw_rect(
            Rect::from_origin_size(Point::ZERO, size),
            &Paint::fill(self.1),
        );
    }
    fn should_repaint(&self, _old_delegate: &dyn CustomPainter) -> bool {
        true
    }
    fn repaint(&self) -> Option<Rc<dyn flui_foundation::Listenable>> {
        Some(self.0.clone())
    }
}

fn listening_custom_paint(
    background: &Rc<RemovalNotifier>,
    foreground: &Rc<RemovalNotifier>,
) -> FrameRun {
    RenderTester::mount(box_node(custom_paint(
        Some(Rc::new(ListeningPainter(background.clone(), Color::RED))),
        Some(Rc::new(ListeningPainter(foreground.clone(), Color::GREEN))),
        Size::new(20.0, 20.0),
    )))
    .with_size(Size::new(20.0, 20.0))
    .run_frame()
}

fn harness_custom_paint_detach_finishes_both_subscriptions_after_failure() {
    for (background_fails, foreground_fails) in
        [(false, false), (true, false), (false, true), (true, true)]
    {
        let background = RemovalNotifier::new("background", background_fails);
        let foreground = RemovalNotifier::new("foreground", foreground_fails);
        let mut run = listening_custom_paint(&background, &foreground);
        assert_eq!((background.source.len(), foreground.source.len()), (1, 1));
        let root = run.root();
        let result = flui_foundation::panic::catch(|| run.owner_mut().remove_render_object(root));
        if background_fails || foreground_fails {
            let payload = result.expect_err("removal failure propagates");
            let expected = if background_fails {
                "background removal"
            } else {
                "foreground removal"
            };
            assert_eq!(
                payload
                    .payload()
                    .downcast_ref::<String>()
                    .map(String::as_str),
                Some(expected)
            );
        } else {
            assert_eq!(result.expect("healthy removal"), 1);
        }
        assert_eq!(
            (background.source.len(), foreground.source.len()),
            (0, 0),
            "both registration obligations finish: background={background_fails}, foreground={foreground_fails}"
        );
        let _ = run.owner_mut().remove_render_object(root);
        let mut fresh = listening_custom_paint(&background, &foreground);
        let root = fresh.root();
        assert_eq!(fresh.owner_mut().remove_render_object(root), 1);
        assert_eq!((background.source.len(), foreground.source.len()), (0, 0));
    }
}

fn harness_custom_paint_owner_release_removes_external_subscriptions() {
    let background = RemovalNotifier::new("background", false);
    let foreground = RemovalNotifier::new("foreground", false);
    let run = listening_custom_paint(&background, &foreground);
    assert_eq!((background.source.len(), foreground.source.len()), (1, 1));
    drop(run);
    assert_eq!(
        (background.source.len(), foreground.source.len()),
        (0, 0),
        "releasing a presentation must not accumulate inert callbacks in external notifiers"
    );
}

fn harness_custom_paint_failed_replacement_commits_new_painter_and_revokes_old_relay() {
    for foreground in [false, true] {
        for before in [false, true] {
            let old = RemovalNotifier::new("old", !before);
            old.before.set(before);
            let new = RemovalNotifier::new("new", false);
            let painter: Rc<dyn CustomPainter> = Rc::new(ListeningPainter(old.clone(), Color::RED));
            let object = if foreground {
                custom_paint(None, Some(painter), Size::new(20.0, 20.0))
            } else {
                custom_paint(Some(painter), None, Size::new(20.0, 20.0))
            };
            let mut run = RenderTester::mount(box_node(object))
                .with_size(Size::new(20.0, 20.0))
                .run_frame();
            let root = run.root();
            let result = flui_foundation::panic::catch(|| {
                let painter: Option<Rc<dyn CustomPainter>> =
                    Some(Rc::new(ListeningPainter(new.clone(), Color::BLUE)));
                let (behind, in_front) = if foreground {
                    (None, painter)
                } else {
                    (painter, None)
                };
                show_painters(&mut run, root, behind, in_front);
            });
            assert!(result.is_err(), "removal failure is observable");
            assert_eq!(
                new.source.len(),
                1,
                "the admitted replacement is subscribed despite old cleanup failure"
            );
            assert!(
                run.pump().painted,
                "accepted replacement retains its paint work though letting go of the replaced painter unwinds"
            );
            assert!(
                run.draw_list().colors().contains(&Color::BLUE),
                "the next frame paints the replacement"
            );
            old.source.notify_listeners();
            assert!(
                !run.pump().painted,
                "a revoked old relay must stay silent even if upstream cancellation panicked before removal"
            );
            new.source.notify_listeners();
            assert!(
                run.pump().painted,
                "the replacement continues making progress"
            );
            old.source.dispose();
            assert_eq!(run.owner_mut().remove_render_object(root), 1);
            assert_eq!(new.source.len(), 0);
        }
    }
}

/// A page that builds again brings another painter over the same listenable. The list of listeners has
/// room for one in itself, so an update that has two of them there at once allocates.
///
/// Red-check: let the replaced painter listen until it is dropped, and two listen at once.
/// ```diff
/// src/painter_part.rs
/// -            replaced.silence(&mut failure);
/// +            let _ = replaced;
/// ```
fn harness_custom_paint_a_replaced_painter_leaves_their_listenable_first() {
    let shared = RemovalNotifier::new("shared", false);
    let idle = RemovalNotifier::new("idle", false);
    let mut run = listening_custom_paint(&shared, &idle);
    let root = run.root();
    let next: Rc<dyn CustomPainter> = Rc::new(ListeningPainter(shared.clone(), Color::BLUE));
    show_painters(&mut run, root, Some(next), None);
    assert_eq!((shared.source.len(), shared.most.get()), (1, 1));
    shared.source.notify_listeners();
    assert!(run.pump().painted, "the painter shown now is listened to");
}

#[derive(Debug)]
struct ListeningFlowDelegate(Rc<RemovalNotifier>);

impl FlowDelegate for ListeningFlowDelegate {
    fn size(&self, constraints: BoxConstraints) -> Size {
        constraints.biggest()
    }
    fn constraints_for_child(&self, _index: usize, constraints: BoxConstraints) -> BoxConstraints {
        constraints
    }
    fn paint_children(&self, context: &mut FlowPaintingContext<'_, '_>) {
        for index in 0..context.child_count() {
            context.paint_child(index, Matrix4::IDENTITY);
        }
    }
    fn should_relayout(&self, _old_delegate: &dyn FlowDelegate) -> bool {
        false
    }
    fn should_repaint(&self, _old_delegate: &dyn FlowDelegate) -> bool {
        true
    }
    fn repaint(&self) -> Option<Rc<dyn flui_foundation::Listenable>> {
        Some(self.0.clone())
    }
}

fn harness_flow_subscription_migration_and_owner_release_finish_after_failure() {
    let old = RemovalNotifier::new("flow", true);
    let new = RemovalNotifier::new("replacement", false);
    let mut run = RenderTester::mount(box_node(RenderFlow::new(Rc::new(ListeningFlowDelegate(
        old,
    )))))
    .with_size(Size::new(20.0, 20.0))
    .run_frame();
    let root = run.root();
    let result = flui_foundation::panic::catch(|| {
        flui_rendering::testing::update_render_object::<RenderFlow>(
            run.owner_mut(),
            root,
            |flow| flow.set_delegate(Rc::new(ListeningFlowDelegate(new.clone()))),
        );
    });
    assert!(result.is_err());
    assert_eq!(
        new.source.len(),
        1,
        "flow subscribes the committed replacement after an old cancellation panic"
    );
    assert!(run.pump().painted);
    drop(run);
    assert_eq!(new.source.len(), 0, "owner release cancels the replacement");
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ComparisonFailure {
    Paint,
    Semantics,
}

#[derive(Debug, Default)]
struct PainterFaults {
    comparison: Cell<Option<ComparisonFailure>>,
    getter: Cell<bool>,
    retirement: Cell<bool>,
    drops: Cell<usize>,
}

#[derive(Debug)]
struct FaultPainter {
    source: Rc<RemovalNotifier>,
    faults: Rc<PainterFaults>,
    color: Color,
    name: &'static str,
}

impl CustomPainter for FaultPainter {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let size = ctx.size();
        let canvas = ctx.canvas();
        canvas.draw_rect(
            Rect::from_origin_size(Point::ZERO, size),
            &Paint::fill(self.color),
        );
    }
    fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
        assert!(
            self.faults.comparison.get() != Some(ComparisonFailure::Paint),
            "paint comparison"
        );
        true
    }
    fn should_rebuild_semantics(&self, _old: &dyn CustomPainter) -> bool {
        assert!(
            self.faults.comparison.get() != Some(ComparisonFailure::Semantics),
            "semantics comparison"
        );
        true
    }
    fn repaint(&self) -> Option<Rc<dyn flui_foundation::Listenable>> {
        assert!(!self.faults.getter.replace(false), "repaint getter");
        Some(self.source.clone())
    }
}

impl Drop for FaultPainter {
    fn drop(&mut self) {
        self.faults.drops.set(self.faults.drops.get() + 1);
        assert!(
            !self.faults.retirement.replace(false),
            "{} retirement",
            self.name
        );
    }
}

/// Clicks what `run` publishes as `target`, as assistive technology does.
fn click(run: &flui_rendering::testing::FrameRun, target: flui_semantics::AccessibilityNodeId) {
    use flui_semantics::{ActionCall, SemanticsActionRequest};
    let owner = run.owner().semantics_owner();
    let click = SemanticsActionRequest::new(target, ActionCall::click());
    let resolved = owner.expect("the run has semantics").resolve_action(click);
    #[expect(
        clippy::disallowed_methods,
        reason = "ADR-0424: a test below the runtime has no presentation to dispatch through"
    )]
    let clicked = resolved.expect("the target takes a click").invoke();
    clicked.expect("a click gives no arguments");
}

fn caught_failure<T>(outcome: Result<T, CaughtPanic>) -> String {
    let caught = outcome.err().expect("authored failure propagates");
    caught.text().expect("string fixture payload").to_owned()
}

fn harness_custom_paint_comparison_failure_keeps_the_old_presentation() {
    for comparison in [ComparisonFailure::Paint, ComparisonFailure::Semantics] {
        let old = RemovalNotifier::new("old", false);
        let new = RemovalNotifier::new("new", false);
        let old_faults = Rc::new(PainterFaults::default());
        let mut run = RenderTester::mount(box_node(custom_paint(
            Some(Rc::new(FaultPainter {
                source: old.clone(),
                faults: old_faults.clone(),
                color: Color::RED,
                name: "old",
            })),
            None,
            Size::new(20.0, 20.0),
        )))
        .with_size(Size::new(20.0, 20.0))
        .run_frame();
        let rejected_faults = Rc::new(PainterFaults::default());
        rejected_faults.comparison.set(Some(comparison));
        let root = run.root();
        let outcome = flui_foundation::panic::catch(|| {
            let painter = Rc::new(FaultPainter {
                source: new.clone(),
                faults: rejected_faults.clone(),
                color: Color::BLUE,
                name: "rejected",
            });
            show_painters(&mut run, root, Some(painter), None);
        });
        let expected = if comparison == ComparisonFailure::Paint {
            "paint comparison"
        } else {
            "semantics comparison"
        };
        assert_eq!(caught_failure(outcome), expected);
        assert_eq!((old.source.len(), new.source.len()), (1, 0));
        assert_eq!(
            rejected_faults.drops.get(),
            1,
            "the rejected painter is destroyed, not retained"
        );
        assert!(run.pump().painted, "a failed update is done again");
        assert!(run.draw_list().colors().contains(&Color::RED));
        assert!(!run.pump().painted, "and once");
        old.source.notify_listeners();
        assert!(run.pump().painted, "the kept painter is still heard");
        assert!(run.draw_list().colors().contains(&Color::RED));
        drop(run);
        assert_eq!(
            old_faults.drops.get(),
            1,
            "healthy ownership still retires normally"
        );
    }
}

fn harness_custom_paint_failed_subscription_is_inert_and_can_be_replaced() {
    for register_then_panic in [false, true] {
        for old_cancellation_fails in [false, true] {
            let old = RemovalNotifier::new("old", old_cancellation_fails);
            let new = RemovalNotifier::new("new", false);
            let mut run = RenderTester::mount(box_node(custom_paint(
                Some(Rc::new(ListeningPainter(old, Color::RED))),
                None,
                Size::new(20.0, 20.0),
            )))
            .with_size(Size::new(20.0, 20.0))
            .run_frame();
            let faults = Rc::new(PainterFaults::default());
            faults.getter.set(!register_then_panic);
            new.fail_add.set(register_then_panic);
            let replacement: Rc<dyn CustomPainter> = Rc::new(FaultPainter {
                source: new.clone(),
                faults,
                color: Color::BLUE,
                name: "replacement",
            });
            let root = run.root();
            let mut next =
                RenderCustomPaint::new(Some(replacement.clone()), None, Size::new(20.0, 20.0));
            let outcome = flui_foundation::panic::catch(|| {
                update_render_object::<Mounted<RenderCustomPaint>>(run.owner_mut(), root, |node| {
                    node.update(&mut next)
                });
            });
            // The replaced painter leaves its listenable before the other is asked for its own.
            let expected = if old_cancellation_fails {
                "old removal"
            } else if register_then_panic {
                "new registration"
            } else {
                "repaint getter"
            };
            assert_eq!(caught_failure(outcome), expected);
            drop(next);
            assert!(run.pump().painted);
            new.source.notify_listeners();
            assert!(
                !run.pump().painted,
                "an unacknowledged registration is revoked before failure escapes"
            );
            show_painters(&mut run, root, Some(replacement.clone()), None);
            new.source.notify_listeners();
            assert!(run.pump().painted, "retry installs a working registration");
            new.source.dispose();
            assert_eq!(run.owner_mut().remove_render_object(root), 1);
        }
    }
}

fn harness_custom_paint_owner_release_preserves_first_retirement_failure() {
    for (background_fails, foreground_fails) in
        [(false, false), (true, false), (false, true), (true, true)]
    {
        let background = RemovalNotifier::new("background", false);
        let foreground = RemovalNotifier::new("foreground", false);
        let a = Rc::new(PainterFaults::default());
        let b = Rc::new(PainterFaults::default());
        let run = RenderTester::mount(box_node(custom_paint(
            Some(Rc::new(FaultPainter {
                source: background.clone(),
                faults: a.clone(),
                color: Color::RED,
                name: "background",
            })),
            Some(Rc::new(FaultPainter {
                source: foreground.clone(),
                faults: b.clone(),
                color: Color::BLUE,
                name: "foreground",
            })),
            Size::new(20.0, 20.0),
        )))
        .with_size(Size::new(20.0, 20.0))
        .run_frame();
        a.retirement.set(background_fails);
        b.retirement.set(foreground_fails);
        let result = flui_foundation::panic::catch(|| drop(run));
        if background_fails || foreground_fails {
            let expected = if background_fails {
                "background retirement"
            } else {
                "foreground retirement"
            };
            assert_eq!(caught_failure(result), expected);
        } else {
            result.expect("healthy retirement");
        }
        assert_eq!((background.source.len(), foreground.source.len()), (0, 0));
        if !background_fails && !foreground_fails {
            assert_eq!((a.drops.get(), b.drops.get()), (1, 1));
        }
        let fresh = listening_custom_paint(&background, &foreground);
        drop(fresh);
        assert_eq!((background.source.len(), foreground.source.len()), (0, 0));
    }
}

fn harness_custom_paint_old_painter_retirement_cannot_erase_the_replacement() {
    let old = RemovalNotifier::new("old", false);
    let new = RemovalNotifier::new("new", false);
    let faults = Rc::new(PainterFaults::default());
    let mut run = RenderTester::mount(box_node(custom_paint(
        Some(Rc::new(FaultPainter {
            source: old.clone(),
            faults: faults.clone(),
            color: Color::RED,
            name: "old",
        })),
        None,
        Size::new(20.0, 20.0),
    )))
    .with_size(Size::new(20.0, 20.0))
    .run_frame();
    faults.retirement.set(true);
    let root = run.root();
    let result = flui_foundation::panic::catch(|| {
        let painter = Rc::new(ListeningPainter(new.clone(), Color::BLUE));
        show_painters(&mut run, root, Some(painter), None);
    });
    assert_eq!(caught_failure(result), "old retirement");
    assert_eq!((old.source.len(), new.source.len()), (0, 1));
    assert!(run.pump().painted);
    assert!(run.draw_list().colors().contains(&Color::BLUE));
    new.source.notify_listeners();
    assert!(run.pump().painted);
    assert_eq!(run.owner_mut().remove_render_object(root), 1);
    assert_eq!(new.source.len(), 0);
}

#[derive(Debug)]
struct HarnessPainter {
    color: Color,
    hit: Option<bool>,
}

impl HarnessPainter {
    fn new(color: Color) -> Self {
        Self { color, hit: None }
    }
}

impl CustomPainter for HarnessPainter {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let size = ctx.size();
        let canvas = ctx.canvas();
        canvas.draw_rect(
            Rect::from_origin_size(Point::ZERO, size),
            &Paint::fill(self.color),
        );
    }

    fn should_repaint(&self, old_delegate: &dyn CustomPainter) -> bool {
        (old_delegate as &dyn Any)
            .downcast_ref::<Self>()
            .is_none_or(|old| old.color != self.color || old.hit != self.hit)
    }

    fn hit_test(&self, _position: Offset) -> Option<bool> {
        self.hit
    }
}

fn custom_paint(
    painter: Option<Rc<dyn CustomPainter>>,
    foreground: Option<Rc<dyn CustomPainter>>,
    preferred_size: Size,
) -> Mounted<RenderCustomPaint> {
    Mounted::new(RenderCustomPaint::new(painter, foreground, preferred_size))
}

/// Shows `painter` and `foreground` in the custom paint `id`, and lets go of what they replace once
/// the tree is no longer borrowed.
fn show_painters(
    run: &mut FrameRun,
    id: flui_foundation::RenderId,
    painter: Option<Rc<dyn CustomPainter>>,
    foreground: Option<Rc<dyn CustomPainter>>,
) {
    let mut next = RenderCustomPaint::new(painter, foreground, Size::new(20.0, 20.0));
    update_render_object::<Mounted<RenderCustomPaint>>(run.owner_mut(), id, |node| {
        node.update(&mut next)
    });
}

fn custom_painter(color: Color) -> std::rc::Rc<dyn CustomPainter> {
    std::rc::Rc::new(HarnessPainter::new(color))
}

#[derive(Debug)]
struct HarnessSingleChildLayoutDelegate {
    size: Size,
    child_constraints: BoxConstraints,
    offset: Offset,
}

impl HarnessSingleChildLayoutDelegate {
    fn new(size: Size, child_constraints: BoxConstraints, offset: Offset) -> Self {
        Self {
            size,
            child_constraints,
            offset,
        }
    }
}

impl SingleChildLayoutDelegate for HarnessSingleChildLayoutDelegate {
    fn size(&self, _constraints: BoxConstraints) -> Size {
        self.size
    }

    fn constraints_for_child(&self, _constraints: BoxConstraints) -> BoxConstraints {
        self.child_constraints
    }

    fn position_for_child(&self, _size: Size, _child_size: Size) -> Offset {
        self.offset
    }

    fn should_relayout(&self, old_delegate: &dyn SingleChildLayoutDelegate) -> bool {
        (old_delegate as &dyn Any)
            .downcast_ref::<Self>()
            .is_none_or(|old| {
                self.size != old.size
                    || self.child_constraints != old.child_constraints
                    || self.offset != old.offset
            })
    }
}

fn custom_single_child_delegate(
    size: Size,
    child_constraints: BoxConstraints,
    offset: Offset,
) -> Rc<dyn SingleChildLayoutDelegate> {
    Rc::new(HarnessSingleChildLayoutDelegate::new(
        size,
        child_constraints,
        offset,
    ))
}

#[derive(Debug)]
struct HarnessMultiChildLayoutDelegate {
    size: Size,
}

impl HarnessMultiChildLayoutDelegate {
    fn new(size: Size) -> Self {
        Self { size }
    }
}

impl MultiChildLayoutDelegate for HarnessMultiChildLayoutDelegate {
    fn size(&self, _constraints: BoxConstraints) -> Size {
        self.size
    }

    fn perform_layout(
        &self,
        context: &mut dyn MultiChildLayoutContext,
        size: Size,
    ) -> flui_rendering::RenderResult<()> {
        if context.has_child("header") {
            context.layout_child("header", BoxConstraints::tight(Size::new(size.width, 20.0)))?;
            context.position_child("header", Offset::ZERO);
        }
        if context.has_child("body") {
            context.layout_child("body", BoxConstraints::tight(Size::new(70.0, 30.0)))?;
            context.position_child("body", Offset::new(10.0, 25.0));
        }
        Ok(())
    }

    fn should_relayout(&self, old_delegate: &dyn MultiChildLayoutDelegate) -> bool {
        (old_delegate as &dyn Any)
            .downcast_ref::<Self>()
            .is_none_or(|old| self.size != old.size)
    }
}

fn custom_multi_child_delegate(size: Size) -> Rc<dyn MultiChildLayoutDelegate> {
    Rc::new(HarnessMultiChildLayoutDelegate::new(size))
}

fn multi_child_layout_parent_data(id: &str) -> MultiChildLayoutParentData {
    MultiChildLayoutParentData::zero().with_id(id.to_owned())
}

fn viewport(sliver: TreeNode) -> TreeNode {
    viewport_multi([sliver])
}

/// A request-strategy fixed-extent list over `children`, each seeded with the
/// logical index of its position — the parent data the element tree would
/// have stamped at adoption.
fn fixed_extent_list(item_extent: f64, children: Vec<TreeNode>) -> TreeNode {
    let count = children.len();
    let mut node = sliver_node(RenderSliverFixedExtentList::new(item_extent, count));
    for (index, child) in children.into_iter().enumerate() {
        node = node.child(
            child.with_parent_data_seed(ParentDataSeed::SliverMultiBoxAdaptor(
                SliverMultiBoxAdaptorParentData::new(index),
            )),
        );
    }
    node
}

/// A position at `pixels` whose user scrolls in `direction`: a write of its
/// own writer, which the harness drops once the activity is recorded.
fn scrolled(pixels: f64, direction: ScrollDirection) -> ScrollPosition {
    let (position, writer) = ScrollPosition::with_writer(pixels);
    writer.set_is_scrolling(direction != ScrollDirection::Idle);
    writer.set_user_scroll_direction(direction);
    position
}

fn viewport_with_scroll(offset: f64, sliver: TreeNode) -> TreeNode {
    box_node(RenderViewport::with_offset(
        AxisDirection::TopToBottom,
        AxisDirection::LeftToRight,
        ScrollPosition::fixed(offset),
    ))
    .label("viewport")
    .child(sliver)
}

fn viewport_multi(slivers: impl IntoIterator<Item = TreeNode>) -> TreeNode {
    let mut node = box_node(RenderViewport::new(AxisDirection::TopToBottom)).label("viewport");
    for sliver in slivers {
        node = node.child(sliver);
    }
    node
}

fn shrink_wrapping_viewport(sliver: TreeNode) -> TreeNode {
    box_node(RenderShrinkWrappingViewport::new(
        AxisDirection::TopToBottom,
    ))
    .label("shrink_viewport")
    .child(sliver)
}

// ============================================================================
// Leaf box objects
// ============================================================================

fn harness_sized_box_forces_dimensions() {
    let run = RenderTester::mount(box_node(RenderSizedBox::fixed(80.0, 60.0)))
        .with_constraints(loose(200.0))
        .run_layout();

    assert_eq!(run.box_geometry(run.root()), Size::new(80.0, 60.0));
    assert_descendant_properties(
        &run.render_snapshot(),
        "RenderSizedBox",
        &["width", "height"],
    );
}

fn harness_colored_box_self_describes_and_paints() {
    let run = RenderTester::mount(box_node(RenderColoredBox::red(50.0, 50.0)))
        .with_size(Size::new(100.0, 100.0))
        .run_frame();

    assert!(run.painted());
    let tree = run.render_snapshot();
    let colored_box = tree
        .find_by_kind("RenderColoredBox")
        .unique()
        .expect("colored box");
    assert_eq!(
        colored_box.get::<Rgba>("color"),
        Ok(Rgba::new(1.0, 0.0, 0.0, 1.0)),
    );
    assert_has_committed_size(colored_box);
}

fn harness_render_error_box_fills_bounded_constraints_and_paints() {
    let mut run = RenderTester::mount(box_node(RenderErrorBox::new("boom", None)))
        .with_size(Size::new(100.0, 60.0))
        .run_frame();
    assert!(run.painted(), "an error box must paint something visible");
    let tree = run.render_snapshot();
    let node = tree
        .find_by_kind("RenderErrorBox")
        .unique()
        .expect("error box");
    assert_has_committed_size(node);
    assert_eq!(
        node.get::<&str>("message"),
        Ok("boom"),
        "the caught message reaches the description in every build"
    );
    assert_eq!(error_box_size(&run), (100.0, 60.0));
    // The message is shaped at layout, through the ui_runtime's text context, and
    // painted in debug builds only.
    let paints = |run: &flui_rendering::testing::FrameRun, message: &str| {
        run.draw_list()
            .texts()
            .iter()
            .any(|text| text.contains(message))
    };
    assert_eq!(
        paints(&run, "boom"),
        cfg!(debug_assertions),
        "a debug build paints the message, a release build withholds it"
    );

    // A new message is shaped at the next layout: the impact `set_error`
    // reports must schedule one, or the old paragraph is painted again.
    let root = run.root();
    flui_rendering::testing::update_render_object::<RenderErrorBox>(
        run.owner_mut(),
        root,
        |error_box| error_box.set_error("bang", None),
    );
    run.pump();
    assert_eq!(
        (paints(&run, "bang"), paints(&run, "boom")),
        (cfg!(debug_assertions), false),
        "the next frame paints the new message and not the old one"
    );
}

/// The committed size of the mounted `RenderErrorBox`, read back from the
/// render snapshot's facts.
fn error_box_size(run: &flui_rendering::testing::FrameRun) -> (f64, f64) {
    let tree = run.render_snapshot();
    let size = tree
        .find_by_kind("RenderErrorBox")
        .unique()
        .expect("error box")
        .fact_as::<Size>("size")
        .expect("committed size");
    (size.width, size.height)
}

fn harness_render_error_box_falls_back_to_a_finite_extent_on_an_unbounded_axis() {
    // A lazy list's main axis is unbounded: the box must take a finite row,
    // not the whole scroll extent.
    let run = RenderTester::mount(box_node(RenderErrorBox::new("boom", None)))
        .with_constraints(BoxConstraints::new(0.0, 200.0, 0.0, f64::INFINITY))
        .run_frame();
    assert_eq!(error_box_size(&run), (200.0, ERROR_BOX_FALLBACK_EXTENT));
}

fn harness_custom_paint_orders_background_child_foreground() {
    let run = RenderTester::mount(
        box_node(custom_paint(
            Some(custom_painter(Color::RED)),
            Some(custom_painter(Color::BLUE)),
            Size::ZERO,
        ))
        .child(box_node(RenderColoredBox::green(20.0, 10.0))),
    )
    .with_constraints(loose(200.0))
    .run_frame();

    // CustomPaint sizes to its child (20x10 `RenderColoredBox`), so both
    // painters must be invoked with THAT size, not the Size::ZERO preferred
    // size given at construction (background/foreground painters share the
    // node's one committed `size`).
    let committed = Rect::from_origin_size(Point::ZERO, Size::new(20.0, 10.0));
    assert_eq!(
        run.draw_list().rects(),
        [
            (committed, Color::RED),
            (committed, Color::GREEN),
            (committed, Color::BLUE),
        ],
        "the background painter, the child and the foreground painter, in that order, each \
         at the node's committed size"
    );
}

/// A painter that calls `canvas.save()` without a matching `restore()` before
/// `paint()` returns is contained in its node rather than silently corrupting
/// the canvas save/restore stack: the frame commits and reports the node's
/// paint panic (ADR-0478).
///
/// The check is the `debug_assert_eq!` in `CustomPaintContext::paint_with`
/// (`crates/flui-rendering/src/delegates/custom_paint_context.rs`), which
/// raises a Rust panic; the paint walk catches it in the node, fills the
/// node's box and reports the panic with its text.
// Debug-only: in release nothing panics and no report is made.
#[cfg(debug_assertions)]
fn harness_custom_paint_unbalanced_save_reports_a_paint_panic() {
    #[derive(Debug)]
    struct UnbalancedSavePainter;

    impl CustomPainter for UnbalancedSavePainter {
        fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
            let canvas = ctx.canvas();
            canvas.save();
            // Deliberately no matching `restore()`.
        }

        fn should_repaint(&self, _old_delegate: &dyn CustomPainter) -> bool {
            true
        }
    }

    let run = RenderTester::mount(box_node(custom_paint(
        Some(std::rc::Rc::new(UnbalancedSavePainter)),
        None,
        Size::new(10.0, 10.0),
    )))
    .with_constraints(loose(200.0))
    .try_run_frame()
    .expect("a paint panic is contained in its node");

    let [panic] = run.paint_panics() else {
        panic!("one paint panic, got {:?}", run.paint_panics());
    };
    assert!(
        panic.render_object.contains("RenderCustomPaint"),
        "the report names the offending node; got {}",
        panic.render_object,
    );
    assert_eq!(panic.render_id, run.root());
    assert_eq!(panic.site, flui_rendering::PaintPanicSite::Paint);
    assert!(run.painted(), "the frame is presented");
}

fn harness_listener_passes_layout_through_and_attaches_handler() {
    // A lane-registered no-op target — the harness verifies its identity
    // reaches the hit entry (the pipeline wiring); that it FIRES end-to-end is
    // covered by the Listener widget's dispatch test.
    let lane = flui_interaction::pointer::InteractionLane::try_new().expect("interaction lane");
    let target = lane.enter(|| {
        lane.dispatch_handle()
            .register_pointer(|_event| {})
            .expect("register no-op pointer target")
    });
    let run = RenderTester::mount(
        // DeferToChild over a hittable ColoredBox: the listener registers when
        // the child is hit.
        box_node(Mounted::new(
            RenderListener::new(HitTestBehavior::DeferToChild)
                .with_targets(Targets::NONE.with_pointer(Some(target.clone()))),
        ))
        .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_frame();

    // Layout is a pure pass-through: the listener sizes to its 40×40 child.
    assert_eq!(run.box_geometry(run.root()), Size::new(40.0, 40.0));

    // A pointer landing on the child hits the listener (it registers itself in
    // the leaf-first path alongside its child), and its hit entry carries the
    // data-only target identity supplied by the render object.
    assert!(
        run.hit(20.0, 20.0).contains(&run.root()),
        "the listener registers itself in the hit path",
    );
    let mut result = HitTestResult::new();
    run.pipeline().hit_test(
        Offset::new(20.0, 20.0),
        flui_interaction::events::PointerKind::Touch,
        &mut result,
    );
    assert!(
        result
            .path()
            .iter()
            .any(|entry| entry.pointer_target.as_ref() == Some(&target)),
        "the listener's hit entry must carry its pointer target:\n{}",
        run.render_snapshot(),
    );
}

/// A control hit all over its box, with its pointer part alone.
fn interactive() -> RenderInteractive {
    RenderInteractive::new(RenderListener::new(HitTestBehavior::Opaque))
}

/// One hit entry of a `RenderInteractive` answers both dispatch paths: the
/// pointer target for contacts and the mouse target for tracking.
fn harness_interactive_carries_its_pointer_and_mouse_targets_on_one_entry() {
    let enters = Rc::new(Cell::new(0));
    let lane = flui_interaction::pointer::InteractionLane::try_new().expect("interaction lane");
    let (pointer_target, mouse_target) = lane.enter(|| {
        let handle = lane.dispatch_handle();
        let enter_counter = Rc::clone(&enters);
        (
            handle
                .register_pointer(|_event| {})
                .expect("register no-op pointer target"),
            handle
                .register_mouse_region(MouseRegionCallbacks {
                    on_enter: Some(Rc::new(move |_device, _position| {
                        enter_counter.set(enter_counter.get() + 1);
                    })),
                    on_exit: None,
                    on_hover: None,
                })
                .expect("register mouse-region target"),
        )
    });

    let mouse = RenderMouseRegion::new().with_target(Some(mouse_target));
    let pointer = RenderListener::new(HitTestBehavior::Opaque)
        .with_targets(Targets::NONE.with_pointer(Some(pointer_target.clone())));
    let interactive = Mounted::new(RenderInteractive::new(pointer).with_mouse(Some(mouse)));
    // The child fills a quarter of the box; an opaque control is hit over
    // all of it.
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderAlign::new(Alignment::TOP_LEFT))).child(
            box_node(interactive)
                .label("interactive")
                .child(box_node(RenderSizedBox::new(Some(60.0), Some(30.0))).label("child")),
        ),
    )
    .with_constraints(BoxConstraints::tight(Size::new(200.0, 100.0)))
    .run_frame();
    let id = run.id("interactive");
    assert_eq!(run.box_geometry(id), Size::new(60.0, 30.0));

    let position = Offset::new(50.0, 20.0);
    let mut result = HitTestResult::new();
    run.pipeline().hit_test(
        position,
        flui_interaction::events::PointerKind::Mouse,
        &mut result,
    );
    assert!(
        result
            .path()
            .iter()
            .any(|entry| entry.pointer_target.as_ref() == Some(&pointer_target)),
        "the hit entry carries the pointer target:\n{}",
        run.render_snapshot(),
    );

    let tracker = MouseTracker::new();
    let event = flui_interaction::events::make_move_event(
        position,
        flui_interaction::events::PointerKind::Mouse,
    )
    .expect("finite mouse position");
    lane.enter(|| {
        tracker.update_with_motion(&event, PointerMotionKind::Hover, &result);
    });
    assert_eq!(enters.get(), 1, "the same entry enters the mouse target");

    assert!(
        !run.hit(120.0, 20.0).contains(&id),
        "outside its box the control is not hit",
    );
}

/// The three behaviours differ only where no child is hit.
fn harness_interactive_behavior_decides_the_hit_outside_its_child() {
    for (behavior, hit_on_empty, blocks_behind) in [
        (HitTestBehavior::Opaque, true, true),
        (HitTestBehavior::DeferToChild, false, false),
        (HitTestBehavior::Translucent, true, false),
    ] {
        // Two layers in a stack: a hittable box behind, the control in
        // front with no child to be hit.
        let run = RenderTester::mount(
            box_node(Mounted::new(RenderStack::new()))
                .child(box_node(RenderColoredBox::red(80.0, 80.0)).label("behind"))
                .child(
                    box_node(Mounted::new(RenderInteractive::new(RenderListener::new(
                        behavior,
                    ))))
                    .label("interactive"),
                ),
        )
        .with_constraints(loose(200.0))
        .run_frame();
        let hit = run.hit(40.0, 40.0);
        assert_eq!(
            hit.contains(&run.id("interactive")),
            hit_on_empty,
            "{behavior:?}: the control's own entry",
        );
        assert_eq!(
            !hit.contains(&run.id("behind")),
            blocks_behind,
            "{behavior:?}: what is behind the control",
        );
    }
}

/// The configuration is described whole, and an object with no semantics
/// adds no node.
fn harness_interactive_describes_one_semantics_configuration() {
    let mut configuration = labelled("Submit");
    configuration.set_role(SemanticsRole::Button);
    configuration.set_enabled(Some(true));

    let named = |container| {
        RenderInteractive::new(RenderListener::new(HitTestBehavior::Opaque)).with_semantics(Some(
            RenderSemanticsAnnotations::from_configuration(configuration.clone())
                .with_container(container),
        ))
    };
    let mut control = Mounted::new(interactive());
    let mut update = |container| control.update(&mut named(container));
    assert_eq!(update(true), flui_rendering::RenderUpdateImpact::SEMANTICS);
    assert_eq!(
        update(false),
        flui_rendering::RenderUpdateImpact::SEMANTICS,
        "the part is configured as the object it is",
    );
    assert_eq!(update(false), flui_rendering::RenderUpdateImpact::NONE);
    assert_eq!(update(true), flui_rendering::RenderUpdateImpact::SEMANTICS);

    let run = RenderTester::mount(
        box_node(control)
            .label("interactive")
            .child(box_node(RenderSizedBox::new(Some(40.0), Some(20.0)))),
    )
    .with_constraints(loose(200.0))
    .with_semantics_enabled()
    .run_to_semantics();

    let owner = run.semantics_owner().expect("semantics enabled");
    let root_id = owner.root().expect("root semantics node");
    let node = owner.get(root_id).expect("root id must resolve");
    assert_eq!(owner.tree().len(), 1);
    assert_eq!(node.label(), Some("Submit"));
    assert_eq!(node.config().role(), SemanticsRole::Button);
    assert_eq!(node.config().is_enabled(), Some(true));

    let labelled_child = || {
        annotated(RenderSemanticsAnnotations::from_configuration(labelled(
            "Label",
        )))
        .child(box_node(RenderSizedBox::new(Some(40.0), Some(20.0))))
    };
    let trees = [
        box_node(Mounted::new(RenderAlign::new(Alignment::TOP_LEFT)))
            .child(box_node(Mounted::new(interactive())).child(labelled_child())),
        box_node(Mounted::new(RenderAlign::new(Alignment::TOP_LEFT))).child(labelled_child()),
    ]
    .map(|tree| {
        let run = RenderTester::mount(tree)
            .with_constraints(loose(200.0))
            .with_semantics_enabled()
            .run_to_semantics();
        let owner = run.semantics_owner().expect("semantics enabled");
        let root = owner.get(owner.root().expect("root node")).expect("root");
        (owner.tree().len(), root.label().map(str::to_owned))
    });
    assert_eq!(
        trees[0], trees[1],
        "a control with no semantics leaves its child's tree as it is",
    );
}

/// A semantics part set on a mounted object listens to its source, and one removed does not.
fn harness_interactive_listens_for_the_part_it_has() {
    let changed = ChangeNotifier::new();
    let mut run = RenderTester::mount(
        box_node(Mounted::new(interactive()))
            .label("interactive")
            .child(box_node(RenderSizedBox::new(Some(40.0), Some(20.0)))),
    )
    .with_constraints(loose(200.0))
    .with_semantics_enabled()
    .run_frame();
    let node = run.id("interactive");
    let mut marks_with = |part: Option<RenderSemanticsAnnotations>| {
        update_render_object::<Mounted<RenderInteractive>>(run.owner_mut(), node, |shown| {
            shown.update(&mut interactive().with_semantics(part))
        });
        run.pump();
        assert!(!run.owner().has_dirty_nodes(), "at rest");
        changed.notify_listeners();
        let marked = run.owner().has_dirty_nodes();
        run.pump();
        marked
    };
    let part = || {
        RenderSemanticsAnnotations::from_configuration(labelled("Submit"))
            .with_refresh_sources([changed.clone()])
    };
    assert!(marks_with(Some(part())), "set");
    assert!(marks_with(Some(part())), "kept");
    assert!(!marks_with(None), "removed");
    assert!(!changed.has_listeners());
}

/// The ring is the last thing painted, inside the box, and only while shown.
fn harness_interactive_paints_the_focus_ring_over_its_child() {
    let commands = |ring: Option<FocusRingStyle>| {
        let interactive = Mounted::new(
            interactive().with_focus_ring(ring.map(|ring| (ring, SurfaceOutline::RECTANGLE))),
        );
        let run = RenderTester::mount(
            box_node(interactive).child(box_node(RenderColoredBox::blue(40.0, 40.0))),
        )
        .with_constraints(loose(200.0))
        .run_frame();
        run.draw_list().colors()
    };

    assert_eq!(commands(None), [Color::BLUE], "only the child paints");
    assert_eq!(
        commands(Some(FocusRingStyle::BUILT_IN)),
        [Color::BLUE, Color::WHITE, Color::BLACK],
        "the child paints first, then the inner band and the outer band over its outer part"
    );

    let mut shown = Mounted::new(interactive());
    let mut ringed = || {
        shown.update(
            &mut interactive()
                .with_focus_ring(Some((FocusRingStyle::BUILT_IN, SurfaceOutline::RECTANGLE))),
        )
    };
    assert_eq!(ringed(), flui_rendering::RenderUpdateImpact::PAINT);
    assert_eq!(ringed(), flui_rendering::RenderUpdateImpact::NONE);
}

/// Both bands of the ring follow the outline the control paints.
///
/// Red-check:
/// ```diff
/// src/interaction/interactive.rs
/// -                style.paint_inside(ctx.canvas(), outline.resolve(shown.size), ratio);
/// +                let _ = outline;
/// +                let square = SurfaceOutline::RECTANGLE.resolve(shown.size);
/// +                style.paint_inside(ctx.canvas(), square, ratio);
/// ```
fn harness_interactive_ring_follows_the_outline() {
    let ring = (FocusRingStyle::BUILT_IN, SurfaceOutline::Stadium);
    let run = RenderTester::mount(
        box_node(Mounted::new(interactive().with_focus_ring(Some(ring))))
            .child(box_node(RenderColoredBox::blue(80.0, 40.0))),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    let stadium = SurfaceOutline::Stadium.resolve(Size::new(80.0, 40.0));
    assert_eq!(
        shapes_painted(&run)[1..],
        [(Color::WHITE, stadium), (Color::BLACK, stadium)]
    );
}

/// A control that takes presses is cut out of a window's move area while it is shown: not under a
/// follower whose leader is not.
fn harness_interactive_claims_presses_for_the_input_regions() {
    use flui_rendering::input_regions::{InputRegion, InputRegionKind};
    let regions = |claims: bool, shown: bool| {
        let listener = RenderListener::new(HitTestBehavior::Opaque).with_claims_presses(claims);
        let follower = RenderFollowerLayer::new(LayerLink::new()).with_show_when_unlinked(shown);
        let run = RenderTester::mount(
            box_node(Mounted::new(RenderInputRegion::new(
                InputRegionKind::WindowMove,
            )))
            .child(
                box_node(Mounted::new(RenderStack::new()))
                    .child(box_node(RenderColoredBox::red(200.0, 32.0)))
                    .child(
                        box_node(Mounted::new(follower))
                            .child(
                                box_node(Mounted::new(RenderInteractive::new(listener)))
                                    .child(box_node(RenderColoredBox::green(20.0, 20.0))),
                            )
                            .with_stack_parent_data(
                                StackParentData::new().with_top(6.0).with_left(10.0),
                            ),
                    ),
            ),
        )
        .with_size(Size::new(200.0, 32.0))
        .run_frame();
        run.owner().input_regions()
    };
    let move_area = InputRegion::new(
        InputRegionKind::WindowMove,
        Rect::from_ltrb(0.0, 0.0, 200.0, 32.0),
    );
    assert_eq!(regions(false, true), vec![move_area]);
    assert_eq!(regions(true, false), vec![move_area]);
    assert_eq!(
        regions(true, true),
        vec![
            move_area,
            InputRegion::new(
                InputRegionKind::WindowContent,
                Rect::from_ltrb(10.0, 6.0, 30.0, 26.0),
            ),
        ],
    );
}

fn harness_interactive_preserves_child_baselines() {
    let run = RenderTester::mount(
        box_node(Mounted::new(
            RenderFlex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Baseline)
                .with_text_baseline(TextBaseline::Alphabetic),
        ))
        .child(
            box_node(Mounted::new(interactive()))
                .label("interactive")
                .child(box_node(SizedBaselineProbe {
                    box_size: Size::new(100.0, 50.0),
                    alphabetic_offset: Some(40.0),
                })),
        )
        .child(
            box_node(SizedBaselineProbe {
                box_size: Size::new(100.0, 60.0),
                alphabetic_offset: Some(10.0),
            })
            .label("peer"),
        ),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    assert_eq!(
        run.offset(run.id("peer")).dy,
        30.0,
        "the peer aligns to the baseline the control forwards",
    );
}

/// `object` names itself, by the id the pipeline knows it by, in the anchor
/// `set_anchor` gives it: from its mount on, no longer in an anchor another one
/// replaced, and in none once it is removed.
#[track_caller]
fn publishes_its_identity_while_mounted<
    T: flui_rendering::RenderObject<flui_rendering::protocol::BoxProtocol>,
>(
    mut object: T,
    set_anchor: fn(&mut T, Option<SubtreeAnchor>),
) {
    use flui_rendering::RenderUpdateImpact;
    use flui_rendering::pipeline::PipelineOwner;
    use flui_rendering::protocol::BoxProtocol;

    let (first, second) = (SubtreeAnchor::new(), SubtreeAnchor::new());
    set_anchor(&mut object, Some(first.clone()));
    assert_eq!(first.get(), None, "nothing is named before mount");

    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let id = owner.insert::<BoxProtocol>(Box::new(object));
    assert_eq!(first.get(), Some(id));

    let give = |owner: &mut PipelineOwner, anchor: Option<&SubtreeAnchor>| {
        update_render_object::<T>(owner, id, |object| {
            set_anchor(object, anchor.cloned());
            RenderUpdateImpact::NONE
        });
    };
    give(&mut owner, Some(&second));
    assert_eq!((first.get(), second.get()), (None, Some(id)));
    give(&mut owner, None);
    assert_eq!((first.get(), second.get()), (None, None));

    give(&mut owner, Some(&first));
    owner.remove_render_object(id);
    assert_eq!(first.get(), None, "a removed object is named nowhere");
}

/// The control's owner measures it through its anchor.
fn harness_interactive_publishes_its_identity_into_its_anchor() {
    publishes_its_identity_while_mounted(Mounted::new(interactive()), |shown, anchor| {
        let impact = shown.update(&mut interactive().with_anchor(anchor));
        assert_eq!(impact, flui_rendering::RenderUpdateImpact::NONE);
    });
}

/// A selection area and a text's links read the glyphs through the paragraph's
/// anchor.
fn harness_paragraph_publishes_its_identity_into_its_anchor() {
    publishes_its_identity_while_mounted(
        RenderParagraph::new(TextSpan::new("named"), TextDirection::Ltr),
        RenderParagraph::set_anchor,
    );
}

fn harness_mouse_region_uses_one_tracker_target_for_hover_enter_and_exit() {
    let hovers = Rc::new(Cell::new(0));
    let enters = Rc::new(Cell::new(0));
    let exits = Rc::new(Cell::new(0));
    let lane = flui_interaction::pointer::InteractionLane::try_new().expect("interaction lane");
    let mouse_target = lane.enter(|| {
        let handle = lane.dispatch_handle();
        let hover_counter = Rc::clone(&hovers);
        let enter_counter = Rc::clone(&enters);
        let exit_counter = Rc::clone(&exits);
        handle
            .register_mouse_region(MouseRegionCallbacks {
                on_enter: Some(Rc::new(move |_device, _position| {
                    enter_counter.set(enter_counter.get() + 1);
                })),
                on_exit: Some(Rc::new(move |_device, _position| {
                    exit_counter.set(exit_counter.get() + 1);
                })),
                on_hover: Some(Rc::new(move |_device, _position| {
                    hover_counter.set(hover_counter.get() + 1);
                })),
            })
            .expect("register mouse-region target")
    });

    let region = Mounted::new(RenderMouseRegion::new().with_target(Some(mouse_target.clone())));

    let run = RenderTester::mount(box_node(region))
        .with_constraints(BoxConstraints::tight(Size::new(60.0, 30.0)))
        .run_frame();

    let mut inside = HitTestResult::new();
    let inside_position = Offset::new(10.0, 10.0);
    run.pipeline().hit_test(
        inside_position,
        flui_interaction::events::PointerKind::Mouse,
        &mut inside,
    );
    let tracker = MouseTracker::new();
    let device = flui_interaction::events::DeviceId::try_from(1).expect("nonzero mouse device");
    let mouse_move = |position, buttons| {
        let event = flui_interaction::events::make_move_event(
            position,
            flui_interaction::events::PointerKind::Mouse,
        )
        .expect("finite mouse position");
        let flui_interaction::events::PointerEvent::Move(mut update) = event else {
            unreachable!("make_move_event always returns PointerEvent::Move")
        };
        update.pointer = update.pointer.with_device(device);
        update.buttons = buttons;
        flui_interaction::events::PointerEvent::Move(update)
    };

    // `update_with_motion` (enter/exit/cursor tracking) and `dispatch_hover`
    // (on_hover) are two independent dispatch paths that both resolve the
    // SAME `MouseRegionTarget` -- one tracker target really does serve all
    // three callbacks, just not through one call. `make_move_event` defaults
    // `buttons` to a button held (it targets contact-motion tests), so a
    // genuine hover-shaped move needs buttons cleared explicitly.
    let hover_event = mouse_move(
        inside_position,
        flui_interaction::events::PointerButtons::NONE,
    );

    lane.enter(|| {
        tracker.update_with_motion(&hover_event, PointerMotionKind::Hover, &inside);
    });
    assert_eq!(enters.get(), 1, "first tracker update enters the region");
    assert_eq!(
        hovers.get(),
        0,
        "on_hover is dispatch_hover's concern, not update_with_motion's",
    );

    lane.enter(|| {
        assert!(
            tracker
                .dispatch_hover(&hover_event, &inside)
                .held()
                .is_none()
        );
    });
    assert_eq!(
        hovers.get(),
        1,
        "dispatch_hover resolves the same tracker target enter/exit used",
    );

    let contact_event = mouse_move(
        inside_position,
        flui_interaction::events::PointerButtons::only(
            flui_interaction::events::PointerButton::PRIMARY,
        ),
    );
    lane.enter(|| {
        tracker.update_with_motion(&contact_event, PointerMotionKind::Contact, &inside);
        assert!(
            tracker
                .dispatch_hover(&contact_event, &inside)
                .held()
                .is_none()
        );
    });
    assert_eq!(
        hovers.get(),
        1,
        "a buttons-held move refreshes tracking but must not invoke on_hover",
    );

    let mut outside = HitTestResult::new();
    let outside_position = Offset::new(80.0, 10.0);
    run.pipeline().hit_test(
        outside_position,
        flui_interaction::events::PointerKind::Mouse,
        &mut outside,
    );
    let outside_event = mouse_move(
        outside_position,
        flui_interaction::events::PointerButtons::NONE,
    );
    lane.enter(|| {
        lane.dispatch_handle()
            .unregister_mouse_region(mouse_target)
            .expect("unregister mouse target after prior annotation was resolved");
        tracker.update_with_motion(&outside_event, PointerMotionKind::Hover, &outside);
    });
    assert_eq!(
        exits.get(),
        1,
        "tracker must retain the prior annotation long enough to fire exit",
    );
}

/// A texture fills the largest box its constraints allow (the smallest on an
/// unbounded axis), draws its id over that box, and repaints when it is given
/// another texture only.
fn harness_texture_fills_its_box_and_repaints_on_another_texture() {
    use flui_painting::paint::{FilterQuality, TextureId};

    let id = TextureId::new(7);
    let run = RenderTester::mount(box_node(RenderTexture::new(id, FilterQuality::Low)))
        .with_constraints(loose(120.0))
        .run_frame();
    assert_eq!(run.box_geometry(run.root()), Size::new(120.0, 120.0));
    assert!(
        run.draw_list()
            .count(|op| matches!(op, DrawOp::Texture { .. }))
            > 0,
        "{:#?}",
        run.draw_list()
    );
    assert!(run.hit(60.0, 60.0).contains(&run.root()));

    let unbounded = RenderTester::mount(box_node(RenderTexture::new(id, FilterQuality::Low)))
        .with_constraints(BoxConstraints::new(10.0, f64::INFINITY, 20.0, 30.0))
        .run_layout();
    assert_eq!(
        unbounded.box_geometry(unbounded.root()),
        Size::new(10.0, 30.0)
    );

    let mut texture = RenderTexture::new(id, FilterQuality::Low);
    assert_eq!(
        texture.set_texture(id),
        flui_rendering::RenderUpdateImpact::NONE
    );
    assert_eq!(
        texture.set_texture(TextureId::new(8)),
        flui_rendering::RenderUpdateImpact::PAINT
    );
}
/// A unit cube at the origin seen from four units in front, filling the middle of any square
/// viewport and leaving its corners empty.
fn cube_scene() -> flui_painting::scene3d::Scene3d {
    use flui_painting::scene3d::{Camera3d, Mesh3d, MeshInstance3d, PbrMaterial, Scene3d};
    use flui_painting::styling::Color;

    Scene3d::new(Camera3d::perspective(
        [0.0, 0.0, 4.0],
        [0.0, 0.0, 0.0],
        std::f64::consts::FRAC_PI_4,
    ))
    .with_instance(MeshInstance3d::new(
        Mesh3d::cube(1.0),
        PbrMaterial::from_color(Color::BLUE, 0.5),
        Matrix4::identity(),
    ))
}

/// A scene view fills the largest box its constraints allow (the smallest on an unbounded axis),
/// draws its scene over that box, is hit over the cube and not over the empty corner, and
/// repaints only when it is given another scene.
fn harness_scene3d_view_paints_its_scene_and_is_hit_only_on_a_mesh() {
    let run = RenderTester::mount(box_node(RenderScene3dView::new(cube_scene())))
        .with_constraints(loose(200.0))
        .run_frame();
    assert_eq!(run.box_geometry(run.root()), Size::new(200.0, 200.0));
    assert_eq!(
        run.draw_list()
            .count(|op| matches!(op, DrawOp::Spatial { dst, .. } if *dst == Rect::from_ltrb(0.0, 0.0, 200.0, 200.0))),
        1,
        "{:#?}",
        run.draw_list()
    );
    assert!(
        run.hit(100.0, 100.0).contains(&run.root()),
        "the middle of the view is the cube"
    );
    assert!(
        !run.hit(4.0, 4.0).contains(&run.root()),
        "the corner of the view shows no mesh, so it is not hit"
    );

    let unbounded = RenderTester::mount(box_node(RenderScene3dView::new(cube_scene())))
        .with_constraints(BoxConstraints::new(10.0, f64::INFINITY, 20.0, 30.0))
        .run_layout();
    assert_eq!(
        unbounded.box_geometry(unbounded.root()),
        Size::new(10.0, 30.0)
    );

    let scene = cube_scene();
    let mut view = RenderScene3dView::new(scene.clone());
    assert_eq!(
        view.set_scene(scene),
        flui_rendering::RenderUpdateImpact::NONE
    );
    assert_eq!(
        view.set_scene(cube_scene().with_clear_color(flui_painting::styling::Color::RED)),
        flui_rendering::RenderUpdateImpact::PAINT
    );
}

/// A scene view with a surface binding lays its child out tight at the binding's size, paints
/// it under a mesh surface layer (so it is no draw of the window) before the scene, and enters
/// it where a hit on the bound instance lands on its surface: at `uv * size`, through the
/// transform the hit entry records. A hit on the scene's background enters nothing.
///
/// Red-check: a drag on a copy of the surface goes on over the one from `0.0` to `1.0`
/// ```diff
/// /crates/flui-painting/src/scene3d/placement.rs
/// -        finite((to_viewport * plane * tile).flattened())
/// +        finite((to_viewport * plane).flattened())
/// ```
fn harness_scene3d_view_enters_its_child_where_a_hit_lands_on_its_surface() {
    use flui_layer::Layer;
    use flui_painting::scene3d::{LayerSurface, MeshSurfaceId, SurfaceContent};

    let surface = Size::new(120.0, 60.0);
    let run = RenderTester::mount(
        box_node(RenderScene3dView::new(cube_scene()).surfaces(&[SurfaceBinding::new(0, surface)]))
            .child(box_node(RenderColoredBox::red(10.0, 10.0))),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    let child = run
        .hit(100.0, 100.0)
        .into_iter()
        .find(|id| *id != run.root())
        .expect("a hit on the cube's face enters the child");
    assert_eq!(
        run.box_geometry(child),
        surface,
        "laid out at the binding's size"
    );
    let tree = run.layer_tree().expect("a painted frame");
    assert_eq!(
        tree.iter()
            .filter(|(_, node)| matches!(node.layer(), Layer::MeshSurface(_)))
            .count(),
        1,
        "the child is painted under one mesh surface"
    );
    let zoom = tree.iter().find_map(|(_, node)| match node.layer() {
        Layer::MeshSurface(layer) => Some(layer.zoom()),
        _ => None,
    });
    let shown = cube_scene().surface_zoom(0, surface, Size::new(200.0, 200.0));
    assert_eq!(zoom, Some(shown), "at the size the camera shows it");
    assert!(shown[1] > 1.0, "a square face is higher than the child");
    assert_eq!(
        run.draw_list()
            .count(|op| matches!(op, DrawOp::Rect { .. })),
        0,
        "the child's fill is drawn on the mesh, not in the window: {:#?}",
        run.draw_list()
    );

    // An off-centre point of the front face, so the mapping is not the identity at the centre.
    let (x, y) = (88.0, 112.0);
    let hit = cube_scene()
        .with_layer_surface(0, LayerSurface::new(MeshSurfaceId::mint(), surface))
        .raycast(Point::new(x, y), Rect::from_ltrb(0.0, 0.0, 200.0, 200.0))
        .expect("the point is on the cube");
    let expected = hit.surface_2d_point.expect("a layer surface maps the hit");
    assert!(
        (expected.x - f64::from(hit.uv[0]) * surface.width).abs() < 1e-9
            && (expected.y - f64::from(hit.uv[1]) * surface.height).abs() < 1e-9,
        "the surface point is uv times the size"
    );
    let path = run.hit_with_transforms(x, y);
    let (_, transform) = path
        .iter()
        .find(|(id, _)| *id == child)
        .expect("the child is on the hit path");
    let local = flui_rendering::testing::inspect::localize_hit_point(
        transform.expect("a recorded transform"),
        x,
        y,
    )
    .expect("an invertible transform");
    // The raycast answers `uv` in single precision: seven digits of the 120 pixels.
    assert!(
        (local.dx - expected.x).abs() < 1e-4 && (local.dy - expected.y).abs() < 1e-4,
        "the child receives the pointer at its surface point: {local:?} vs {expected:?}"
    );
    assert!(
        run.hit(4.0, 4.0).is_empty(),
        "the empty corner enters neither the view nor its child"
    );

    {
        // Of three children, one shares its quad with a later one and one is on a quad turned away: the
        // third alone is there for assistive technology, and stands where the pointer enters it.
        let quad = |turn: f64| {
            flui_painting::scene3d::MeshInstance3d::new(
                flui_painting::scene3d::Mesh3d::quad(2.0, 1.0),
                flui_painting::scene3d::PbrMaterial::default(),
                Matrix4::rotation_y(turn),
            )
        };
        let scene = cube_scene()
            .with_instance(quad(std::f64::consts::PI))
            .with_instance(quad(0.5));
        let run = RenderTester::mount(
            box_node(RenderScene3dView::new(scene.clone()).surfaces(&[
                SurfaceBinding::new(2, Size::new(7.0, 7.0)),
                SurfaceBinding::new(1, surface),
                SurfaceBinding::new(2, surface),
            ]))
            .child(box_node(RenderColoredBox::red(1.0, 1.0)))
            .child(box_node(RenderColoredBox::red(1.0, 1.0)))
            .child(box_node(RenderColoredBox::red(1.0, 1.0)).label("shown")),
        )
        .with_constraints(loose(200.0))
        .run_frame();
        let size = Size::new(200.0, 200.0);
        let visited =
            flui_rendering::testing::RenderReads::read_all(&run, |view: &RenderScene3dView| {
                [0, 1, 2]
                    .map(|child| view.visits_child_for_semantics(child, Size::new(200.0, 200.0)))
            });
        assert!(
            matches!(visited[..], [(_, [false, false, true])]),
            "{visited:?}"
        );
        let placed = run
            .owner()
            .transform_to(run.id("shown"), run.root())
            .expect("the view places its child");
        let at = scene
            .with_layer_surface(2, LayerSurface::new(MeshSurfaceId::mint(), surface))
            .raycast(
                Point::new(135.0, 90.0),
                Rect::from_origin_size(Point::ZERO, size),
            )
            .and_then(|hit| hit.surface_2d_point)
            .expect("the turned quad is under the point");
        let (x, y) = placed.transform_point(at.x, at.y);
        assert!(
            (x - 135.0).abs() < 1e-3 && (y - 90.0).abs() < 1e-3,
            "{at:?} of the child is drawn at (135, 90) and not at ({x}, {y})"
        );
    }

    {
        // A child on a surface whose coordinates run past its sides is entered where it shows there.
        use flui_painting::scene3d::{Mesh3d, MeshInstance3d, PbrMaterial, TextureWrap, Vertex3d};
        let quad = Mesh3d::quad(2.0, 2.0);
        let moved = quad.vertices().iter().map(|vertex| {
            let uv = vertex.uv.map(|at| at + 0.75);
            Vertex3d::new(vertex.position, vertex.normal, vertex.tangent, uv)
        });
        let mesh = Mesh3d::try_new(moved.collect(), quad.indices().to_vec()).expect("a quad");
        let size = Size::new(200.0, 200.0);
        let bindings = [SurfaceBinding::new(1, surface)];
        let far = Matrix4::translation(0.0, 0.0, 1.5) * Matrix4::rotation_y(0.4);
        for (along_u, along_v, part) in [
            (TextureWrap::Repeat, TextureWrap::Mirror, [0.25, 0.75]),
            (TextureWrap::Mirror, TextureWrap::Repeat, [0.75, 0.25]),
        ] {
            let material = PbrMaterial::default().wrap(along_u, along_v);
            let scene =
                cube_scene().with_instance(MeshInstance3d::new(mesh.clone(), material, far));
            let at = |x, y| {
                let hit = RenderScene3dView::pick(&scene, &bindings, Point::new(x, y), size);
                hit.and_then(|hit| hit.surface_2d_point).expect("the wall")
            };
            let run = RenderTester::mount(
                box_node(RenderScene3dView::new(scene.clone()).surfaces(&bindings))
                    .child(box_node(RenderColoredBox::red(1.0, 1.0)).label("tile")),
            )
            .with_constraints(loose(200.0))
            .run_frame();
            let path = run.hit_with_transforms(100.0, 100.0);
            let entered = path.iter().find(|(id, _)| *id == run.id("tile"));
            let entered = entered.and_then(|(_, transform)| *transform);
            let entered = entered.expect("the child is on the hit path");
            let local = |x, y| {
                flui_rendering::testing::inspect::localize_hit_point(entered, x, y)
                    .expect("an invertible transform")
            };
            let pressed = local(100.0, 100.0);
            let (x, y) = (part[0] * surface.width, part[1] * surface.height);
            assert!(
                (pressed.dx - x).abs() < 1e-2 && (pressed.dy - y).abs() < 1e-2,
                "{pressed:?} is not ({x}, {y})"
            );
            // The press goes on over the copy it is on as the pointer moves.
            let (moved, there) = (local(108.0, 94.0), at(108.0, 94.0));
            assert!(
                (moved.dx - there.x).abs() < 1e-2 && (moved.dy - there.y).abs() < 1e-2,
                "{moved:?} is not {there:?}"
            );
        }
    }

    // The view draws a child within its own box alone, a view of no area shows none, and semantics
    // hears of each new place.
    {
        let bindings = [SurfaceBinding::new(0, surface)];
        let mut view = RenderScene3dView::new(cube_scene()).surfaces(&bindings);
        let size = Size::new(200.0, 100.0);
        assert_eq!(
            view.describe_approximate_paint_clip(0, size),
            Some(Rect::from_origin_size(Point::ZERO, size))
        );
        assert!(!view.visits_child_for_semantics(0, Size::new(200.0, 0.0)));
        assert!(!view.visits_child_for_semantics(0, Size::new(0.0, 200.0)));
        let moved = RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS;
        let closer = |z| {
            cube_scene().with_camera(flui_painting::scene3d::Camera3d::perspective(
                [0.0, 0.0, z],
                [0.0; 3],
                0.8,
            ))
        };
        assert_eq!(view.set_scene(closer(5.0)), moved);
        assert_eq!(view.set_surfaces(&[SurfaceBinding::new(1, surface)]), moved);
        let mut plain = RenderScene3dView::new(cube_scene());
        assert_eq!(plain.set_scene(closer(5.0)), RenderUpdateImpact::PAINT);
    }

    // A hit enters the child at its point where no plane holds it: on a mesh whose texture
    // coordinates are one point, and past the edge of the surface, where the mesh shows the edge: a
    // tenth of a pixel past it is two units of a large child.
    for (uv, surface, press, expected) in [
        ((|_| 0.5) as fn(f32) -> f32, surface, 70.0, (60.0, 30.0)),
        (|uv| 2.0 * uv - 1.0, surface, 70.0, (0.0, 0.0)),
        (
            |uv| 2.0 * uv - 1.0,
            Size::new(1200.0, 600.0),
            99.9,
            (0.0, 0.0),
        ),
    ] {
        use flui_painting::scene3d::{Mesh3d, MeshInstance3d, PbrMaterial};
        let quad = Mesh3d::quad(2.0, 2.0);
        let mut vertices = quad.vertices().to_vec();
        for vertex in &mut vertices {
            vertex.uv = vertex.uv.map(uv);
        }
        let mesh = Mesh3d::try_new(vertices, quad.indices().to_vec()).expect("a valid mesh");
        let scene = flui_painting::scene3d::Scene3d::new(*cube_scene().camera()).with_instance(
            MeshInstance3d::new(mesh, PbrMaterial::default(), Matrix4::IDENTITY),
        );
        let run = RenderTester::mount(
            box_node(RenderScene3dView::new(scene).surfaces(&[SurfaceBinding::new(0, surface)]))
                .child(box_node(RenderColoredBox::red(10.0, 10.0)).label("child")),
        )
        .with_constraints(loose(200.0))
        .run_frame();
        let path = run.hit_with_transforms(press, press);
        let (_, transform) = path
            .iter()
            .find(|(id, _)| *id == run.id("child"))
            .expect("the child is on the hit path");
        let local = flui_rendering::testing::inspect::localize_hit_point(
            transform.expect("a recorded transform"),
            press,
            press,
        )
        .expect("an invertible transform");
        assert!(
            (local.dx - expected.0).abs() < 1e-4 && (local.dy - expected.1).abs() < 1e-4,
            "the child receives the pointer at {local:?} and not at {expected:?}"
        );
    }

    // The painted instance names the surface while a child is laid out on it, and keeps its own
    // texture under a binding with no child, which no walk would record.
    let surface_texture = |run: &flui_rendering::testing::FrameRun| {
        run.draw_list()
            .iter()
            .find_map(|command| match &command.op {
                DrawOp::Spatial { spatial, .. } => match command.payload(*spatial) {
                    flui_painting::SpatialPlacement::Scene3d(scene) => {
                        Some(scene.instances()[0].material.base_color_texture.clone())
                    }
                    flui_painting::SpatialPlacement::CardScene3d(_) => None,
                },
                _ => None,
            })
            .expect("the view draws its scene")
    };
    assert!(
        matches!(surface_texture(&run), Some(SurfaceContent::Layer(bound)) if bound.size == surface),
        "the painted cube samples the child's surface"
    );
    let childless = RenderTester::mount(box_node(
        RenderScene3dView::new(cube_scene()).surfaces(&[SurfaceBinding::new(0, surface)]),
    ))
    .with_constraints(loose(200.0))
    .run_frame();
    assert!(
        surface_texture(&childless).is_none(),
        "a binding with no child leaves the cube's own texture"
    );
}

/// A scene view with several children lays each out at its binding's size, paints each under a
/// mesh surface of its own, and a hit enters the child of the nearest mesh alone. Of two
/// bindings that name one instance the later is shown and hit, a child that is not hit at a point
/// lets it through, one of no area leaves the others shown, and a child without a binding
/// is neither.
fn harness_scene3d_view_enters_the_child_of_the_nearest_mesh() {
    use flui_layer::Layer;
    use flui_painting::scene3d::{Mesh3d, MeshInstance3d, PbrMaterial};
    use flui_painting::styling::Color;

    // Instance 1 stands before the left of the cube, which is instance 0.
    let scene = cube_scene().with_instance(MeshInstance3d::new(
        Mesh3d::quad(0.5, 2.0),
        PbrMaterial::from_color(Color::RED, 0.5),
        Matrix4::translation(-0.25, 0.0, 1.0),
    ));
    let sizes = [
        Size::new(10.0, 20.0),
        Size::new(120.0, 60.0),
        Size::new(30.0, 90.0),
    ];
    let run = RenderTester::mount(
        box_node(RenderScene3dView::new(scene.clone()).surfaces(&[
            SurfaceBinding::new(1, sizes[0]),
            SurfaceBinding::new(0, sizes[1]),
            SurfaceBinding::new(1, sizes[2]),
        ]))
        .child(box_node(RenderColoredBox::red(1.0, 1.0)))
        .child(box_node(RenderColoredBox::red(1.0, 1.0)))
        .child(box_node(RenderColoredBox::red(1.0, 1.0)))
        .child(box_node(RenderColoredBox::red(1.0, 1.0))),
    )
    .with_constraints(loose(200.0))
    .run_frame();

    let entered = |x: f64, y: f64| -> Vec<Size> {
        run.hit(x, y)
            .into_iter()
            .filter(|id| *id != run.root())
            .map(|id| run.box_geometry(id))
            .collect()
    };
    assert_eq!(
        entered(80.0, 100.0),
        [sizes[2]],
        "the quad is before the cube, and the later of its two children is shown"
    );
    assert_eq!(
        entered(120.0, 100.0),
        [sizes[1]],
        "the cube beside the quad"
    );
    let tree = run.layer_tree().expect("a painted frame");
    assert_eq!(
        tree.iter()
            .filter(|(_, node)| matches!(node.layer(), Layer::MeshSurface(_)))
            .count(),
        3,
        "a surface for each binding, and none for the child without one"
    );

    // The quad's child is not hit where it is empty, and a size that covers no area leaves the
    // quad its own texture: the first lets the pointer through to the cube, the second does not.
    let before_the_cube = |quad: Size, child: RenderColoredBox| {
        RenderTester::mount(
            box_node(RenderScene3dView::new(scene.clone()).surfaces(&[
                SurfaceBinding::new(1, quad),
                SurfaceBinding::new(0, sizes[1]),
            ]))
            .child(
                box_node(Mounted::new(RenderAlign::new(Alignment::TOP_LEFT)))
                    .child(box_node(child)),
            )
            .child(box_node(RenderColoredBox::red(1.0, 1.0))),
        )
        .with_constraints(loose(200.0))
        .run_frame()
    };
    let sizes_entered = |run: &flui_rendering::testing::FrameRun| -> Vec<Size> {
        run.hit(80.0, 100.0)
            .into_iter()
            .filter(|id| *id != run.root())
            .map(|id| run.box_geometry(id))
            .collect()
    };
    let empty_there = before_the_cube(sizes[0], RenderColoredBox::red(1.0, 1.0));
    assert_eq!(
        sizes_entered(&empty_there),
        [sizes[1]],
        "the pointer passes an empty part of the quad's child"
    );
    for nothing in [Size::ZERO, Size::new(f64::NAN, 10.0), Size::new(10.0, -1.0)] {
        let run = before_the_cube(nothing, RenderColoredBox::red(1.0, 1.0));
        assert_eq!(
            run.draw_list()
                .count(|op| matches!(op, DrawOp::Spatial { .. })),
            1,
            "{nothing:?}: the scene is drawn"
        );
        assert!(
            sizes_entered(&run).is_empty() && run.hit(80.0, 100.0).contains(&run.root()),
            "{nothing:?}: the quad has no child and covers the cube"
        );
        assert_eq!(
            run.hit(120.0, 100.0).len(),
            2,
            "{nothing:?}: the cube still shows its child"
        );
    }

    let mut view = RenderScene3dView::new(cube_scene()).surfaces(&[
        SurfaceBinding::new(0, sizes[0]),
        SurfaceBinding::new(1, sizes[0]),
    ]);
    assert_eq!(
        view.set_surfaces(&[
            SurfaceBinding::new(1, sizes[0]),
            SurfaceBinding::new(0, sizes[0])
        ]),
        flui_rendering::RenderUpdateImpact::PAINT | flui_rendering::RenderUpdateImpact::SEMANTICS,
        "children that change places keep their layout"
    );
    assert_eq!(
        view.set_surfaces(&[SurfaceBinding::new(1, sizes[0])]),
        flui_rendering::RenderUpdateImpact::LAYOUT | flui_rendering::RenderUpdateImpact::SEMANTICS
    );
    assert_eq!(
        view.set_surfaces(&[SurfaceBinding::new(1, sizes[0])]),
        flui_rendering::RenderUpdateImpact::NONE
    );
}

fn harness_image_paints_placeholder_frame() {
    let run = RenderTester::mount(box_node(RenderImage::new(
        Size::new(50.0, 50.0),
        ImagePlacement::fitted(BoxFit::Cover, Alignment::CENTER),
    )))
    .with_size(Size::new(100.0, 100.0))
    .run_frame();

    assert!(run.painted());
}

fn harness_image_extreme_scale_preserves_constrained_aspect_and_paint() {
    for (scale, layout, scale_down, natural_crop) in [
        (
            f64::from_bits(1),
            Size::new(50.0, 100.0),
            Size::new(50.0, 100.0),
            Size::new(100.0, 100.0),
        ),
        (
            1e-320,
            Size::new(50.0, 100.0),
            Size::new(50.0, 100.0),
            Size::new(100.0, 100.0),
        ),
        (
            1e-300,
            Size::new(50.0, 100.0),
            Size::new(50.0, 100.0),
            Size::new(100.0, 100.0),
        ),
        (
            0.5,
            Size::new(4.0, 8.0),
            Size::new(4.0, 8.0),
            Size::new(4.0, 8.0),
        ),
        (
            1.0,
            Size::new(2.0, 4.0),
            Size::new(2.0, 4.0),
            Size::new(2.0, 4.0),
        ),
        (
            2.0,
            Size::new(1.0, 2.0),
            Size::new(1.0, 2.0),
            Size::new(1.0, 2.0),
        ),
    ] {
        for (fit, expected) in [
            (BoxFit::Cover, Size::new(100.0, 100.0)),
            (BoxFit::Contain, Size::new(50.0, 100.0)),
            (BoxFit::ScaleDown, scale_down),
            (BoxFit::Fill, Size::new(100.0, 100.0)),
            (BoxFit::None, natural_crop),
        ] {
            let mut image = RenderImage::from_image(
                flui_painting::paint::Image::from_rgba8(2, 4, [255, 0, 0, 255].repeat(8)),
                ImagePlacement::fitted(fit, Alignment::TOP_LEFT),
            );
            let _ = image.set_scale(scale);
            assert_eq!(
                image.compute_size(&loose(100.0)),
                layout,
                "scale={scale}, fit={fit:?}"
            );
            assert_eq!(
                image
                    .paint_rect_in(Size::new(100.0, 100.0))
                    .map(|rect| rect.size()),
                Some(expected),
                "scale={scale}, fit={fit:?}"
            );
            let run = RenderTester::mount(box_node(image))
                .with_size(Size::new(100.0, 100.0))
                .run_frame();
            assert!(
                run.draw_list()
                    .count(|op| matches!(op, DrawOp::ImageRegion { .. }))
                    > 0,
                "accepted image scale must still paint: scale={scale}, fit={fit:?}"
            );
        }
    }
}

/// A mounted scaled image paints its placement in logical units: a 2x
/// nine-slice keeps half-size corners, and repetition tiles at the logical
/// size. Placement is paint-only.
fn harness_image_placement_slices_and_repeats_in_logical_units() {
    use flui_painting::paint::ImageRepeat;

    let pixels = flui_painting::paint::Image::from_rgba8(4, 4, [0, 0, 255, 255].repeat(16));
    let mut image = RenderImage::from_image(
        pixels.clone(),
        ImagePlacement::sliced(Rect::from_ltrb(1.0, 1.0, 3.0, 3.0)),
    );
    let _ = image.set_scale(2.0);
    let run = RenderTester::mount(box_node(image))
        .with_size(Size::new(20.0, 10.0))
        .run_frame();
    let regions: Vec<Rect> = run
        .draw_list()
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::ImageRegion { region, .. } => Some(command.payload(*region).dst),
            _ => None,
        })
        .collect();
    assert_eq!(regions.len(), 9, "{regions:#?}");
    assert_eq!(
        regions[0],
        Rect::from_origin_size(Point::ZERO, Size::new(0.5, 0.5)),
        "the top-left corner keeps its logical size: {regions:#?}"
    );

    let mut tiled = RenderImage::from_image(pixels, ImagePlacement::default());
    let _ = tiled.set_scale(2.0);
    let repeat = ImagePlacement::Fitted {
        fit: BoxFit::ScaleDown,
        alignment: Alignment::TOP_LEFT,
        repeat: ImageRepeat::Repeat,
    };
    assert_eq!(
        tiled.set_placement(repeat),
        flui_rendering::RenderUpdateImpact::PAINT
    );
    assert_eq!(
        tiled.paint_rect_in(Size::new(20.0, 10.0)),
        Some(Rect::from_ltrb(0.0, 0.0, 2.0, 2.0)),
        "one tile is the 2x image's logical size"
    );
}

fn harness_paragraph_paints_text_frame() {
    let run = RenderTester::mount(box_node(RenderParagraph::new(
        TextSpan::new("paint me"),
        TextDirection::Ltr,
    )))
    .with_size(Size::new(200.0, 100.0))
    .run_frame();

    assert!(run.painted());
}

/// A paragraph describes its text from the span, without building a string: one run is the
/// `text` field and several are the `text_runs` sequence, which `paragraph_text` joins.
fn harness_paragraph_describes_one_run_as_text_and_several_as_runs() {
    use flui_painting::typography::{PlaceholderAlignment, PlaceholderSpan};
    use flui_rendering::testing::inspect::paragraph_text;

    let single = RenderTester::mount(box_node(RenderParagraph::new(
        TextSpan::new("one run"),
        TextDirection::Ltr,
    )))
    .with_size(Size::new(200.0, 100.0))
    .run_frame();
    let snapshot = single.render_snapshot();
    let node = snapshot
        .find_by_kind("RenderParagraph")
        .unique()
        .expect("one paragraph");
    assert_eq!(node.get::<&str>("text"), Ok("one run"));
    assert!(node.get::<&str>("text_runs").is_err());

    let rich = TextSpan::new("Hello, ")
        .with_child(TextSpan::new("rich ").with_child(TextSpan::new("text")));
    let several = RenderTester::mount(box_node(RenderParagraph::new(rich, TextDirection::Ltr)))
        .with_size(Size::new(200.0, 100.0))
        .run_frame();
    let snapshot = several.render_snapshot();
    let node = snapshot
        .find_by_kind("RenderParagraph")
        .unique()
        .expect("one paragraph");
    assert!(
        node.get::<&str>("text").is_err(),
        "several runs are not one string"
    );
    assert_eq!(paragraph_text(node).as_deref(), Some("Hello, rich text"));

    // A placeholder among them is its one character.
    let boxed = TextSpan::new("a ")
        .with_child(PlaceholderSpan::fixed(
            8.0,
            8.0,
            PlaceholderAlignment::Baseline,
        ))
        .with_child(TextSpan::new(" box"));
    let run = RenderTester::mount(box_node(RenderParagraph::new(boxed, TextDirection::Ltr)))
        .with_size(Size::new(200.0, 100.0))
        .run_frame();
    let snapshot = run.render_snapshot();
    let node = snapshot
        .find_by_kind("RenderParagraph")
        .unique()
        .expect("one paragraph");
    assert_eq!(paragraph_text(node).as_deref(), Some("a \u{FFFC} box"));
}

/// A selectable paragraph merges its descendants, declares its anchor and
/// publishes its laid-out text as runs; the same paragraph not selectable
/// publishes none (ADR-0214).
fn harness_paragraph_publishes_runs_only_while_selectable() {
    use flui_semantics::SemanticsAnchor;

    let anchor = SemanticsAnchor::new();
    for (selectable, expected_runs) in [(Some(anchor.clone()), 2_usize), (None, 0)] {
        let mut paragraph = RenderParagraph::new(TextSpan::new("one\ntwo"), TextDirection::Ltr);
        let _ = paragraph.set_selectable(selectable.clone());
        let run = RenderTester::mount(box_node(paragraph))
            .with_constraints(loose(200.0))
            .with_semantics_enabled()
            .run_to_semantics();
        let owner = run.semantics_owner().expect("semantics enabled");
        let (_, node) = owner
            .tree()
            .iter()
            .find(|(_, node)| node.label() == Some("one\ntwo"))
            .expect("the paragraph is published");
        let config = node.config();
        assert_eq!(
            config
                .text_content()
                .map_or(0, flui_semantics::TextContent::run_count),
            expected_runs,
            "one run per line while selectable, none otherwise"
        );
        if let Some(content) = config.text_content() {
            let lines: Vec<usize> = content.runs().map(|run| run.line()).collect();
            assert_eq!(lines, [0, 1], "each run names its line");
            assert!(
                content
                    .runs()
                    .all(|run| run.character_positions()[0] == 0.0),
                "a run counts its characters from its own edge"
            );
            let boxes: Vec<_> = content.runs().map(|run| run.rect()).collect();
            assert_eq!((boxes[0].left(), boxes[0].top()), (0.0, 0.0));
            assert!((boxes[1].top() - boxes[0].bottom()).abs() < 0.01);
        }
        assert_eq!(
            config.is_merging_semantics_of_descendants(),
            selectable.is_some()
        );
        assert_eq!(config.anchors().contains(&anchor), selectable.is_some());
    }
}

/// A selectable paragraph cuts its runs where a span read by another name starts, and one
/// that starts a line needs no cut: every run holds text.
fn harness_paragraph_cuts_its_runs_at_a_renamed_span() {
    for before in ["one ", "one\n"] {
        let text = TextSpan::new(before).with_child(TextSpan::new("two").with_semantics_label("2"));
        let mut paragraph = RenderParagraph::new(text, TextDirection::Ltr);
        let _ = paragraph.set_selectable(Some(flui_semantics::SemanticsAnchor::new()));
        let run = RenderTester::mount(box_node(paragraph))
            .with_constraints(loose(200.0))
            .with_semantics_enabled()
            .run_to_semantics();
        let owner = run.semantics_owner().expect("semantics enabled");
        let content = owner
            .tree()
            .iter()
            .find_map(|(_, node)| node.config().text_content())
            .expect("the paragraph publishes its text");
        let bytes: Vec<_> = content.runs().map(|run| run.byte_range()).collect();
        assert_eq!(bytes, [0..4, 4..7], "{before:?}");
    }
}

/// A paragraph tells its shown-links listener which of its links have glyphs whenever the
/// links change, where no glyph moves too: another target in the same place, or the same
/// target on other words. An equal text tells nothing.
fn harness_paragraph_tells_which_links_show_whenever_its_links_change() {
    use flui_objects::ShownLinksListener;

    // The first two words fit the line, and the last one is cut.
    let text =
        |first: Option<&'static str>, second: Option<&'static str>, last: Option<&'static str>| {
            let word = |word: &'static str, link: Option<&'static str>| match link {
                Some(link) => TextSpan::new(word).with_link(link),
                None => TextSpan::new(word),
            };
            TextSpan::new("")
                .with_child(word("first", first))
                .with_child(word(" an", second))
                .with_child(TextSpan::new("d words that fill the only line there is "))
                .with_child(word("last", last))
        };
    let heard = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let listener = {
        let heard = std::rc::Rc::clone(&heard);
        ShownLinksListener::new(move |shown| heard.borrow_mut().push(shown.to_vec()))
    };
    let paragraph = RenderParagraph::new(text(Some("a"), None, Some("b")), TextDirection::Ltr)
        .with_max_lines(Some(1))
        .with_shown_links_listener(listener);
    let mut run = RenderTester::mount(box_node(paragraph).label("paragraph"))
        .with_constraints(loose(100.0))
        .run_frame();
    let id = run.id("paragraph");
    let mut hears = |first, second, last| {
        heard.borrow_mut().clear();
        update_render_object::<RenderParagraph>(run.owner_mut(), id, |paragraph| {
            paragraph.set_text(text(first, second, last))
        });
        run.pump();
        heard.borrow().clone()
    };

    let silent: [Vec<bool>; 0] = [];
    let (a, b, c) = (Some("a"), Some("b"), Some("c"));
    assert_eq!(hears(a, None, b), silent, "the same links");
    assert_eq!(hears(a, None, c), [[true, false]], "a new target");
    assert_eq!(hears(a, None, None), [[true]], "a link less");
    assert_eq!(
        hears(None, a, None),
        [[true]],
        "the link on other words of the line"
    );
    assert_eq!(
        hears(None, None, a),
        [[false]],
        "the link on words that are cut"
    );
}

/// A link behind a box covers its own words, which start behind the box's one character: the
/// one that is cut shows nothing, though the box before it is seen, and one that is seen shows.
fn harness_paragraph_finds_a_link_behind_a_box() {
    use flui_objects::ShownLinksListener;
    use flui_painting::typography::{PlaceholderAlignment, PlaceholderSpan};

    for (width, shown) in [(60.0, false), (200.0, true)] {
        let heard = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let listener = {
            let heard = std::rc::Rc::clone(&heard);
            ShownLinksListener::new(move |shown| heard.borrow_mut().push(shown.to_vec()))
        };
        // The line breaks behind the box, whose character is as long as the link.
        let text = TextSpan::new("")
            .with_child(PlaceholderSpan::fixed(
                50.0,
                8.0,
                PlaceholderAlignment::Baseline,
            ))
            .with_child(TextSpan::new("cut").with_link("a"));
        let paragraph = RenderParagraph::new(text, TextDirection::Ltr)
            .with_max_lines(Some(1))
            .with_shown_links_listener(listener);
        let _run = RenderTester::mount(box_node(paragraph))
            .with_constraints(loose(width))
            .run_frame();
        assert_eq!(*heard.borrow(), [[shown]], "in a box {width} wide");
    }
}

/// A paragraph given the same words in another size says its semantics changed with its layout: the
/// text it reads is the same, and the boxes of its links are not.
fn harness_paragraph_in_another_size_changes_its_semantics_too() {
    use flui_painting::typography::TextStyle;
    use flui_rendering::RenderUpdateImpact;

    let text = |size| TextSpan::styled("words", TextStyle::default().with_font_size(size));
    let mut paragraph = RenderParagraph::new(text(14.0), TextDirection::Ltr);
    assert_eq!(
        paragraph.set_text(text(14.0)),
        flui_rendering::RenderUpdateImpact::NONE
    );
    assert_eq!(
        paragraph.set_text(text(20.0)),
        RenderUpdateImpact::LAYOUT | RenderUpdateImpact::SEMANTICS
    );
}

/// A weight adjustment past what a text keeps is the largest it keeps, and the same one again
/// changes nothing.
fn harness_a_weight_adjustment_past_the_largest_is_set_once() {
    use flui_painting::typography::TextStyle;
    use flui_rendering::RenderUpdateImpact;

    let mut paragraph = RenderParagraph::new(TextSpan::new("words"), TextDirection::Ltr);
    let mut field = RenderEditable::new("words", TextStyle::default(), TextDirection::Ltr);
    for adjustment in [i32::MAX, i32::MIN] {
        for (name, set) in [
            (
                "a paragraph",
                paragraph.set_font_weight_adjustment(adjustment),
            ),
            ("a field", field.set_font_weight_adjustment(adjustment)),
        ] {
            assert_ne!(set, RenderUpdateImpact::NONE, "{name}: {adjustment}");
        }
        for (name, again) in [
            (
                "a paragraph",
                paragraph.set_font_weight_adjustment(adjustment),
            ),
            ("a field", field.set_font_weight_adjustment(adjustment)),
        ] {
            assert_eq!(
                again,
                RenderUpdateImpact::NONE,
                "{name}: {adjustment} again"
            );
        }
    }
}

/// A paragraph's selection paints one box per selected line, behind the
/// glyphs, and nothing for no range, an empty range, a range past the text
/// or a transparent colour.
///
/// Red-check: paint the selection after the glyphs (the order assertion
/// fails), or drop `paint_selection` (no box is painted).
/// ```diff
/// src/text/paragraph.rs
///  fn paint_text(&self, ctx: &mut PaintContext<'_, Variable>) {
/// -        self.paint_selection(ctx);
/// @@
///              None => self.paint_glyphs(ctx.canvas()),
///          }
/// +        self.paint_selection(ctx);
/// ```
/// ```diff
/// src/text/paragraph.rs
///  fn paint_text(&self, ctx: &mut PaintContext<'_, Variable>) {
/// -        self.paint_selection(ctx);
/// ```
fn harness_paragraph_paints_its_selection_behind_the_glyphs() {
    for (selection, color, expected_boxes) in [
        (Some(0..7), Color::BLUE, 2_usize),
        (Some(4..7), Color::BLUE, 1),
        (Some(2..99), Color::BLUE, 2),
        (Some(3..3), Color::BLUE, 0),
        (None, Color::BLUE, 0),
        (Some(0..7), Color::TRANSPARENT, 0),
    ] {
        let mut paragraph = RenderParagraph::new(TextSpan::new("one\ntwo"), TextDirection::Ltr);
        let _ = paragraph.set_selection(selection.clone());
        let _ = paragraph.set_selection_color(color);
        let run = RenderTester::mount(box_node(paragraph))
            .with_constraints(loose(200.0))
            .run_frame();
        let commands = run.draw_list();
        let boxes: Vec<usize> = commands
            .iter()
            .enumerate()
            .filter(|(_, command)| matches!(command.op, DrawOp::Rect { .. }))
            .map(|(index, _)| index)
            .collect();
        assert_eq!(
            boxes.len(),
            expected_boxes,
            "{selection:?} in {color:?}; commands: {commands:#?}"
        );
        let glyphs = commands
            .position(|op| matches!(op, DrawOp::Paragraph { .. }))
            .unwrap_or_else(|| panic!("the text must paint; commands: {commands:#?}"));
        assert!(
            boxes.iter().all(|&index| index < glyphs),
            "the highlight precedes the glyphs; commands: {commands:#?}"
        );
    }
}

fn harness_icon_resolves_square_and_optional_glyph_together() {
    use flui_foundation::{TextScaleProfile, TextSize, TextSizeRequest, TextSizingIntent};
    use flui_painting::TextSizing;

    let authored = TextSize::try_new(20.0).expect("valid side");
    let exact = TextSizing::exact([
        (
            TextSizeRequest {
                size: authored,
                profile: TextScaleProfile::Body,
            },
            TextSize::try_new(32.0).expect("valid body size"),
        ),
        (
            TextSizeRequest {
                size: authored,
                profile: TextScaleProfile::Headline,
            },
            TextSize::try_new(45.0).expect("valid headline size"),
        ),
    ])
    .expect("consistent answers");
    let cases = [
        (None, TextSizing::linear(1.5).expect("valid scale"), 30.0),
        (None, exact.clone(), 32.0),
        (
            Some(TextSizingIntent::Profile(TextScaleProfile::Body)),
            exact.clone(),
            32.0,
        ),
        (
            Some(TextSizingIntent::Profile(TextScaleProfile::Headline)),
            exact,
            45.0,
        ),
        (
            Some(TextSizingIntent::Fixed),
            TextSizing::exact([]).expect("empty capture"),
            20.0,
        ),
    ];
    for (intent, sizing, expected) in cases {
        for glyph in [None, Some('A')] {
            let style = TextStyle::new().with_font_size(77.0).with_sizing(intent);
            let run = RenderTester::mount(box_node(
                RenderIcon::new(20.0, glyph, style).with_text_sizing(Some(sizing.clone())),
            ))
            .with_constraints(loose(80.0))
            .run_frame();

            assert_eq!(run.box_geometry(run.root()), Size::new(expected, expected));
            let commands = run.draw_list();
            assert_eq!(
                !commands.texts().is_empty(),
                glyph.is_some(),
                "only a valid glyph shapes and paints text: {commands:#?}",
            );
        }
    }
}

fn harness_icon_without_a_glyph_retains_its_committed_size_answer() {
    use flui_foundation::{TextScaleProfile, TextSize, TextSizeRequest};
    use flui_painting::{TextSizing, TextSizingAdmissionError};

    let request = TextSizeRequest {
        size: TextSize::try_new(20.0).expect("valid authored icon side"),
        profile: TextScaleProfile::Body,
    };
    let (sizing, mut admission) = TextSizing::captured();
    admission.set_warm_capacity(1);
    let cohort = sizing.begin_cohort();
    admission
        .admit([(
            request,
            TextSize::try_new(30.5).expect("valid resolved side"),
        )])
        .expect("initial captured answer");
    let run = RenderTester::mount(box_node(
        RenderIcon::new(20.0, None, flui_painting::typography::TextStyle::default())
            .with_text_sizing(Some(cohort.policy())),
    ))
    .with_constraints(loose(80.0))
    .run_frame();
    let root = run.root();
    assert_eq!(run.box_geometry(root), Size::new(30.5, 30.5));
    assert!(
        run.draw_list().texts().is_empty(),
        "the live square must retain its answer without a shaped glyph"
    );
    drop(cohort);

    admission
        .admit([(
            TextSizeRequest {
                size: TextSize::try_new(40.0).expect("valid unrelated request"),
                profile: TextScaleProfile::Body,
            },
            TextSize::try_new(50.0).expect("valid unrelated answer"),
        )])
        .expect("a newer answer replaces the one-entry warm history");
    let error = admission
        .admit([(
            request,
            TextSize::try_new(20.0).expect("valid conflicting size"),
        )])
        .expect_err("live icon geometry must retain the original captured answer");
    assert!(matches!(
        error,
        TextSizingAdmissionError::Conflict(conflict) if conflict.request == request
    ));
    assert_eq!(run.box_geometry(root), Size::new(30.5, 30.5));
}

fn harness_icon_equal_inputs_install_the_new_measurement_attempt() {
    use flui_foundation::{TextScaleProfile, TextSize, TextSizeRequest};
    use flui_painting::{TextSizing, TextSizingAdmissionError};

    let request = TextSizeRequest {
        size: TextSize::try_new(20.0).expect("valid authored icon side"),
        profile: TextScaleProfile::Body,
    };
    let (sizing, mut admission) = TextSizing::captured();
    admission.set_warm_capacity(1);
    admission
        .admit([(
            request,
            TextSize::try_new(30.5).expect("valid resolved side"),
        )])
        .expect("initial captured answer");
    let first_attempt = sizing.begin_cohort();
    let mut run = RenderTester::mount(box_node(
        RenderIcon::new(20.0, None, flui_painting::typography::TextStyle::default())
            .with_text_sizing(Some(first_attempt.policy())),
    ))
    .with_constraints(loose(80.0))
    .run_frame();
    let root = run.root();
    assert_eq!(run.box_geometry(root), Size::new(30.5, 30.5));
    drop(first_attempt);

    let second_attempt = sizing.begin_cohort();
    flui_rendering::testing::update_render_object::<RenderIcon>(run.owner_mut(), root, |icon| {
        icon.update(
            20.0,
            None,
            flui_painting::typography::TextStyle::default(),
            Some(second_attempt.policy()),
            0,
        )
    });
    assert_eq!(run.min_intrinsic_width(root, 80.0), 30.5);

    flui_rendering::testing::update_render_object::<RenderIcon>(run.owner_mut(), root, |icon| {
        icon.update(
            0.0,
            None,
            flui_painting::typography::TextStyle::default(),
            Some(second_attempt.policy()),
            0,
        )
    });
    run.pump();
    assert_eq!(run.box_geometry(root), Size::ZERO);
    admission
        .admit([(
            TextSizeRequest {
                size: TextSize::try_new(40.0).expect("valid unrelated request"),
                profile: TextScaleProfile::Body,
            },
            TextSize::try_new(50.0).expect("valid unrelated answer"),
        )])
        .expect("evict the original answer from warm history");
    let error = admission
        .admit([(
            request,
            TextSize::try_new(20.0).expect("valid conflicting size"),
        )])
        .expect_err("the new attempt must retain the answer observed by its intrinsic query");
    assert!(matches!(
        error,
        TextSizingAdmissionError::Conflict(conflict) if conflict.request == request
    ));
    drop(second_attempt);
}

fn harness_icon_zero_side_without_a_glyph_remains_empty() {
    use flui_painting::TextSizing;

    for sizing in [
        TextSizing::fixed(),
        TextSizing::linear(2.0).expect("valid scale"),
        TextSizing::exact([]).expect("empty capture"),
    ] {
        for constraints in [loose(80.0), BoxConstraints::tight(Size::new(12.0, 8.0))] {
            let mut run = RenderTester::mount(box_node(
                RenderIcon::new(0.0, None, flui_painting::typography::TextStyle::default())
                    .with_text_sizing(Some(sizing.clone())),
            ))
            .with_constraints(constraints)
            .run_frame();
            let root = run.root();
            let expected = constraints.constrain(Size::ZERO);
            assert_eq!(run.box_geometry(root), expected);
            assert_eq!(run.dry_layout(root, constraints), expected);
            assert_eq!(run.min_intrinsic_width(root, 80.0), 0.0);
            assert_eq!(run.max_intrinsic_width(root, 80.0), 0.0);
            assert_eq!(run.min_intrinsic_height(root, 80.0), 0.0);
            assert_eq!(run.max_intrinsic_height(root, 80.0), 0.0);
            assert_eq!(
                run.dry_baseline(root, constraints, TextBaseline::Alphabetic),
                None
            );
            assert!(
                run.draw_list().texts().is_empty(),
                "an empty zero-side icon must not shape a glyph",
            );
        }
    }
}

/// A mirrored icon paints its glyph under a transform that negates x and maps
/// its box onto itself (`x -> side - x`); an unmirrored one paints it under the
/// identity. `set_mirrored` reports paint only, since the box is symmetric.
fn harness_icon_mirrored_paints_its_glyph_flipped_about_its_box() {
    for (mirrored, expected) in [
        (false, Matrix4::IDENTITY),
        (
            true,
            Matrix4::translation(20.0, 0.0, 0.0) * Matrix4::scaling(-1.0, 1.0, 1.0),
        ),
    ] {
        let run = RenderTester::mount(box_node(
            RenderIcon::new(
                20.0,
                Some('A'),
                flui_painting::typography::TextStyle::default(),
            )
            .with_mirrored(mirrored),
        ))
        .with_constraints(loose(80.0))
        .run_frame();
        let commands = run.draw_list();
        let glyphs: Vec<Matrix4> = commands
            .iter()
            .filter(|command| matches!(command.op, DrawOp::Paragraph { .. }))
            .map(|command| command.transform)
            .collect();
        assert_eq!(glyphs, [expected], "mirrored={mirrored}: {commands:#?}");
    }

    let mut icon = RenderIcon::new(
        20.0,
        Some('A'),
        flui_painting::typography::TextStyle::default(),
    );
    assert_eq!(
        icon.set_mirrored(true),
        flui_rendering::RenderUpdateImpact::PAINT
    );
    assert_eq!(
        icon.set_mirrored(true),
        flui_rendering::RenderUpdateImpact::NONE
    );
}

fn harness_icon_pending_layout_withdraws_old_glyph_geometry() {
    let mut run = RenderTester::mount(box_node(RenderIcon::new(
        20.0,
        Some('A'),
        flui_painting::typography::TextStyle::default(),
    )))
    .with_constraints(loose(80.0))
    .run_frame();
    let root = run.root();
    let has_baseline = flui_rendering::testing::edit_render_object::<RenderIcon, _>(
        run.owner_mut(),
        root,
        |icon| {
            icon.compute_distance_to_actual_baseline(TextBaseline::Alphabetic)
                .unwrap()
                .is_some()
        },
    );
    assert!(has_baseline, "the initial glyph commits a baseline");

    flui_rendering::testing::update_render_object::<RenderIcon>(run.owner_mut(), root, |icon| {
        icon.update(
            20.0,
            Some('A'),
            flui_painting::typography::TextStyle::default(),
            Some(flui_painting::TextSizing::exact([]).expect("consistent capture")),
            0,
        )
    });
    let result = run.try_pump();
    assert!(matches!(
        result,
        Err(flui_rendering::RenderError::TextPreparationPending(_))
    ));
    flui_rendering::testing::edit_render_object::<RenderIcon, _>(run.owner_mut(), root, |icon| {
        assert!(
            icon.compute_distance_to_actual_baseline(TextBaseline::Alphabetic)
                .unwrap()
                .is_none()
        );
        let text = flui_rendering::TextContextHandle::standalone();
        let mut recorder = flui_rendering::context::FragmentRecorder::new(
            Offset::ZERO,
            flui_foundation::geometry::DevicePixelRatio::ONE,
        );
        icon.paint(&mut flui_rendering::context::PaintContext::new(
            &mut recorder,
            text.source(),
            0,
            Size::new(20.0, 20.0),
        ));
        assert!(
            recorder.finish().is_empty(),
            "pending geometry must not paint the old glyph"
        );
    });

    flui_rendering::testing::update_render_object::<RenderIcon>(run.owner_mut(), root, |icon| {
        icon.update(
            20.0,
            Some('A'),
            flui_painting::typography::TextStyle::default(),
            Some(flui_painting::TextSizing::fixed()),
            0,
        )
    });
    run.pump();
    assert_eq!(run.draw_list().texts().len(), 1, "the glyph is painted");
}

fn harness_editable_lays_out_and_paints_collapsed_caret() {
    let run = RenderTester::mount(box_node(
        RenderEditable::new("edit me", TextStyle::default(), TextDirection::Ltr)
            .with_caret_byte_offset(7)
            .with_show_caret(true)
            .with_caret_width(2.0)
            .with_caret_height(18.0),
    ))
    .with_constraints(loose(160.0))
    .run_frame();

    let size = run.box_geometry(run.root());
    assert_eq!(size.width, 160.0);
    assert!(size.height >= 18.0);

    let commands = run.draw_list();
    assert_eq!(
        commands.texts(),
        ["edit me"],
        "RenderEditable must paint its text span; commands: {commands:#?}"
    );
    assert!(
        !commands.rects().is_empty(),
        "RenderEditable must paint the collapsed caret; commands: {commands:#?}"
    );
    assert_descendant_properties(
        &run.render_snapshot(),
        "RenderEditable",
        &["text", "caret_byte_offset", "force_line"],
    );
}

/// The selection highlight paints **behind** the glyphs: it runs before the
/// text is painted.
///
/// The caret is hidden so the only `DrawRect` in the frame is the highlight;
/// the assertion is a strict index comparison, not "a rect exists somewhere".
///
/// Red-check: move `self.paint_selection(ctx)` after `self.text.paint(..)`,
/// and the indices invert.
/// ```diff
/// src/text/editable.rs
/// -        self.paint_selection(ctx);
/// @@
///          self.text.paint(ctx.canvas(), -scroll, shown, &underlined);
/// +        self.paint_selection(ctx);
/// ```
fn harness_editable_paints_the_selection_behind_the_glyphs() {
    let run = RenderTester::mount(box_node(
        RenderEditable::new("edit me", TextStyle::default(), TextDirection::Ltr)
            .with_show_caret(false)
            .with_selection(Some(0..4))
            .with_selection_color(Color::BLUE),
    ))
    .with_constraints(loose(160.0))
    .run_frame();

    let commands = run.draw_list();
    let highlight = commands
        .position(|op| matches!(op, DrawOp::Rect { .. }))
        .unwrap_or_else(|| panic!("a selection must paint a rect; commands: {commands:#?}"));
    let glyphs = commands
        .position(|op| matches!(op, DrawOp::Paragraph { .. }))
        .unwrap_or_else(|| panic!("the text must paint; commands: {commands:#?}"));

    assert!(
        highlight < glyphs,
        "the highlight must precede the glyphs it sits behind, got \
         highlight at {highlight} and glyphs at {glyphs}; commands: {commands:#?}"
    );
}

// ------------------------------------------------------------------------
// Composing-region underline (ADR-0030, ADR-0310)
// ------------------------------------------------------------------------

/// The composing region is underlined exactly as a span underlining the same
/// bytes is (ADR-0310 §5): where the font puts its underline, as thick as
/// the font's, under the region alone. A MULTIBYTE (CJK) range catches a
/// char-count vs byte-count mixup in the composing-range plumbing, which a
/// pure-ASCII range cannot (every ASCII char is one byte), and the large
/// font makes the font's underline distinguishable from a one-pixel bar a
/// pixel under the baseline.
fn harness_editable_composing_underline_is_the_span_underline_of_its_bytes() {
    use flui_painting::typography::{TextDecoration, TextStyle};
    use flui_painting::{DrawOp, FontCollection, TextContext, TextPainter};

    // "abc" (3 ASCII bytes) + "你好" (two 3-byte CJK chars = 6 bytes) + "def".
    let (before, composing, after) = ("abc", "你好", "def");
    let text = format!("{before}{composing}{after}");
    let composing_start = before.len();
    let composing_end = composing_start + composing.len();
    let style = TextStyle::default().with_font_size(40.0);

    let run = RenderTester::mount(box_node(
        RenderEditable::new(text, style.clone(), TextDirection::Ltr)
            .with_composing_range(Some(composing_start..composing_end))
            .with_show_caret(false),
    ))
    .with_constraints(loose(400.0))
    .run_frame();

    // The same text with the composed bytes underlined as a span.
    let mut spanned = TextPainter::new()
        .with_text(
            TextSpan::styled("", style)
                .with_child(TextSpan::new(before))
                .with_child(TextSpan::styled(
                    composing,
                    TextStyle::new().with_decoration(TextDecoration::UNDERLINE),
                ))
                .with_child(TextSpan::new(after)),
        )
        .with_text_direction(TextDirection::Ltr);
    spanned
        .layout(&mut TextContext::new(&FontCollection::new()), 0.0, 400.0)
        .expect("the reference text lays out");
    let mut canvas = Canvas::new();
    spanned.paint(&mut canvas, Offset::ZERO);
    let underline = canvas
        .finish()
        .iter()
        .find_map(|command| match &command.op {
            DrawOp::Rect { rect, .. } => Some(*rect),
            _ => None,
        })
        .expect("a span underline records a rect");

    let editable = run
        .owner()
        .render_tree()
        .get(run.root())
        .expect("root render id must be live")
        .as_box()
        .expect("root is a box node")
        .render_object()
        .downcast_ref::<RenderEditable>()
        .expect("root is a RenderEditable");
    let boxes = editable.boxes_for_range(composing_start..composing_end);
    assert_eq!(
        boxes.len(),
        1,
        "one line, one direction, one box: {boxes:?}"
    );
    let region = boxes[0].rect;
    assert!(
        (underline.left() - region.left()).abs() < 1e-3
            && (underline.right() - region.right()).abs() < 1e-3,
        "the span underline runs under the composed bytes alone: {underline:?}, {region:?}"
    );
    let baseline = editable
        .compute_distance_to_actual_baseline(TextBaseline::Alphabetic)
        .expect("a successfully laid-out editable has valid baseline geometry")
        .expect("layout ran, so a baseline must be available");
    assert!(
        underline.top() > baseline + 1.0 && underline.height() > 1.5,
        "at this size the font's underline is not a one-pixel bar a pixel under the \
         baseline: {underline:?}, baseline {baseline}"
    );

    let commands = run.draw_list();
    assert!(
        commands.rects().iter().any(|(rect, _)| *rect == underline),
        "the composing underline is the span underline of its bytes; expected \
         {underline:?}; commands: {commands:#?}"
    );
}

// ============================================================================
// Single-child box proxies
// ============================================================================

fn harness_padding_deflates_child_offset() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderPadding::all(12.0)))
            .child(box_node(RenderColoredBox::red(30.0, 30.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_layout();

    assert_eq!(run.offset(run.id("child")), Offset::new(12.0, 12.0));
    assert_descendant_properties(&run.render_snapshot(), "RenderPadding", &["padding"]);
}

fn harness_custom_single_child_layout_positions_child_with_delegate() {
    let delegate = custom_single_child_delegate(
        Size::new(120.0, 80.0),
        BoxConstraints::tight(Size::new(30.0, 20.0)),
        Offset::new(70.0, 50.0),
    );
    let run = RenderTester::mount(
        box_node(RenderCustomSingleChildLayoutBox::new(delegate))
            .child(box_node(RenderColoredBox::red(10.0, 10.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_frame();

    assert_eq!(
        run.box_geometry(run.root()),
        Size::new(120.0, 80.0),
        "parent size must come from delegate.size constrained by incoming constraints",
    );
    assert_eq!(
        run.box_geometry(run.id("child")),
        Size::new(30.0, 20.0),
        "child must be laid out under delegate.constraints_for_child",
    );
    assert_eq!(run.offset(run.id("child")), Offset::new(70.0, 50.0));
    assert_eq!(run.hit_first(75.0, 55.0), Some(run.id("child")));
    assert_eq!(run.hit(10.0, 10.0), [] as [flui_foundation::RenderId; 0]);
    assert!(
        run.draw_list().colors().contains(&Color::RED),
        "delegated child must still paint through the parent",
    );
    assert_descendant_properties(
        &run.render_snapshot(),
        "RenderCustomSingleChildLayoutBox",
        &["delegate"],
    );
}

fn harness_custom_multi_child_layout_positions_children_by_layout_id() {
    let delegate = custom_multi_child_delegate(Size::new(120.0, 90.0));
    let run = RenderTester::mount(
        box_node(RenderCustomMultiChildLayoutBox::new(delegate))
            .child(
                box_node(RenderColoredBox::red(10.0, 10.0))
                    .with_multi_child_layout_parent_data(multi_child_layout_parent_data("header"))
                    .label("header"),
            )
            .child(
                box_node(RenderColoredBox::green(10.0, 10.0))
                    .with_multi_child_layout_parent_data(multi_child_layout_parent_data("body"))
                    .label("body"),
            ),
    )
    .with_constraints(loose(200.0))
    .run_frame();

    assert_eq!(
        run.box_geometry(run.root()),
        Size::new(120.0, 90.0),
        "parent size must come from delegate.size constrained by incoming constraints",
    );
    assert_eq!(
        run.box_geometry(run.id("header")),
        Size::new(120.0, 20.0),
        "header receives tight constraints from the delegate",
    );
    assert_eq!(
        run.box_geometry(run.id("body")),
        Size::new(70.0, 30.0),
        "body receives different tight constraints from the delegate",
    );
    assert_eq!(run.offset(run.id("header")), Offset::ZERO);
    assert_eq!(run.offset(run.id("body")), Offset::new(10.0, 25.0));
    assert_eq!(run.hit_first(15.0, 30.0), Some(run.id("body")));
    assert_eq!(run.hit_first(5.0, 5.0), Some(run.id("header")));
    assert!(
        run.draw_list().colors().contains(&Color::GREEN),
        "delegated body child must still paint through the parent",
    );
    assert_descendant_properties(
        &run.render_snapshot(),
        "RenderCustomMultiChildLayoutBox",
        &["delegate"],
    );
}

fn harness_center_centers_child() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderAlign::new(Alignment::CENTER)))
            .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_size(Size::new(100.0, 100.0))
    .run_layout();

    assert_eq!(run.offset(run.id("child")), Offset::new(30.0, 30.0));
    assert!(
        run.render_snapshot()
            .find_by_kind("RenderAlign")
            .unique()
            .is_ok()
    );
}

fn harness_baseline_positions_text_at_offset() {
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderBaseline::new(
            TextBaseline::Alphabetic,
            0.0,
        )))
        .child(
            box_node(RenderParagraph::new(
                TextSpan::new("Ag"),
                TextDirection::Ltr,
            ))
            .label("text"),
        ),
    )
    .with_size(Size::new(200.0, 100.0))
    .run_layout();

    let tree = run.render_snapshot();
    assert_has_committed_size(
        tree.find_by_kind("RenderBaseline")
            .unique()
            .expect("RenderBaseline"),
    );
    assert_descendant_properties(&tree, "RenderBaseline", &["baseline"]);
    let constraints = BoxConstraints::loose(Size::new(200.0, 100.0));
    let baseline = run
        .dry_baseline(run.root(), constraints, TextBaseline::Alphabetic)
        .expect("paragraph reports a dry baseline");
    assert_eq!(baseline, 0.0);
}

/// Baselines of different kinds.
///
/// A leaf probe reports independent alphabetic/ideographic offsets. With the box's
/// own kind set to Alphabetic:
/// - a same-kind query cancels to the configured `baseline_offset` alone
///   (`1.0 + 50 - 50 = 1.0`);
/// - a cross-kind query adds the requested/own child delta
///   (`1.0 + 60 - 50 = 11.0`), matching `compute_dry_baseline`'s
///   `baseline_offset + requested - own` formula.
///
/// After the probe's offsets are cleared to `None` and the child is marked
/// layout-dirty, the explicitly authored alphabetic baseline stays at 1.0,
/// while the derived ideographic baseline disappears rather than staying 11.0 —
/// a stale-value regression (whether the dry-baseline query is memoized per
/// call or always recomputed live, the observable contract — fresh state in,
/// fresh answer out — must hold).
fn harness_baseline_dry_baseline_recomputes_per_kind_offsets_after_relayout() {
    use flui_foundation::Leaf;
    use flui_rendering::context::{BoxDryBaselineContext, BoxDryLayoutContext, BoxLayoutContext};
    use flui_rendering::parent_data::BoxParentData;

    /// Leaf render object with independently settable per-kind baseline
    /// offsets.
    #[derive(Debug)]
    struct BaselineOffsetProbe {
        box_size: Size,
        alphabetic_offset: Option<f64>,
        ideographic_offset: Option<f64>,
    }

    inspect_nothing!(BaselineOffsetProbe);

    impl RenderBox for BaselineOffsetProbe {
        type Arity = Leaf;
        type ParentData = BoxParentData;

        fn perform_layout(
            &mut self,
            ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
        ) -> flui_rendering::RenderResult<Size> {
            Ok(ctx.constraints().constrain(self.box_size))
        }

        fn compute_dry_layout(
            &self,
            constraints: BoxConstraints,
            _ctx: &mut BoxDryLayoutContext<'_>,
        ) -> flui_rendering::RenderResult<Size> {
            Ok(constraints.constrain(self.box_size))
        }

        fn compute_distance_to_actual_baseline(
            &self,
            baseline: TextBaseline,
        ) -> flui_rendering::RenderResult<Option<f64>> {
            Ok(match baseline {
                TextBaseline::Alphabetic => self.alphabetic_offset,
                TextBaseline::Ideographic => self.ideographic_offset,
            })
        }

        fn compute_dry_baseline(
            &self,
            _constraints: BoxConstraints,
            baseline: TextBaseline,
            _ctx: &mut BoxDryBaselineContext<'_>,
        ) -> flui_rendering::RenderResult<Option<f64>> {
            Ok(match baseline {
                TextBaseline::Alphabetic => self.alphabetic_offset,
                TextBaseline::Ideographic => self.ideographic_offset,
            })
        }
    }

    // Each box above the subject reads one line of it from the layout: the one below places its
    // ideographic line at 200, and the one above that its alphabetic line at 300.
    let above = |kind, offset: f64| box_node(Mounted::new(RenderBaseline::new(kind, offset)));
    let mut run = RenderTester::mount(
        above(TextBaseline::Alphabetic, 300.0).child(
            above(TextBaseline::Ideographic, 200.0)
                .label("ideographic")
                .child(
                    above(TextBaseline::Alphabetic, 1.0).label("subject").child(
                        box_node(BaselineOffsetProbe {
                            box_size: Size::new(100.0, 100.0),
                            alphabetic_offset: Some(50.0),
                            ideographic_offset: Some(60.0),
                        })
                        .label("child"),
                    ),
                ),
        ),
    )
    .with_constraints(loose(1000.0))
    .run_layout();

    let root = run.id("subject");
    let constraints = loose(1000.0);
    let top_of =
        |run: &flui_rendering::testing::LayoutRun, label: &str| run.offset(run.id(label)).dy;

    assert_eq!(
        200.0 - top_of(&run, "subject"),
        11.0,
        "live and dry queries must agree for a different baseline kind"
    );

    assert_eq!(
        run.dry_baseline(root, constraints, TextBaseline::Alphabetic),
        Some(1.0),
        "same-kind dry baseline must cancel to the configured baseline_offset",
    );
    assert_eq!(
        run.dry_baseline(root, constraints, TextBaseline::Ideographic),
        Some(11.0),
        "cross-kind dry baseline must be baseline_offset + requested - own",
    );

    run.update::<BaselineOffsetProbe>(run.id("child"), |probe| {
        probe.alphabetic_offset = None;
        probe.ideographic_offset = None;
    });
    run.relayout();

    assert_eq!(
        300.0 - top_of(&run, "ideographic") - top_of(&run, "subject"),
        1.0,
        "the authored baseline remains available without a child's own baseline"
    );

    assert_eq!(
        run.dry_baseline(root, constraints, TextBaseline::Alphabetic),
        Some(1.0),
        "dry layout preserves the explicit baseline, as the live table-layout path does",
    );
    assert_eq!(
        run.dry_baseline(root, constraints, TextBaseline::Ideographic),
        None,
        "cross-kind dry baseline must also recompute to None after relayout",
    );
}

/// Leaf render object with independently settable per-kind baseline offsets
/// and a fixed size — the deterministic (size, baseline) pair the flex
/// cross-extent tests need.
#[derive(Debug)]
struct SizedBaselineProbe {
    box_size: Size,
    alphabetic_offset: Option<f64>,
}

inspect_nothing!(SizedBaselineProbe);

impl RenderBox for SizedBaselineProbe {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn compute_min_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.box_size.width)
    }
    fn compute_max_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.box_size.width)
    }
    fn compute_min_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.box_size.height)
    }
    fn compute_max_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.box_size.height)
    }

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<
            '_,
            flui_foundation::Leaf,
            flui_rendering::parent_data::BoxParentData,
        >,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(ctx.constraints().constrain(self.box_size))
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _ctx: &mut flui_rendering::context::BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(constraints.constrain(self.box_size))
    }

    fn compute_distance_to_actual_baseline(
        &self,
        baseline: TextBaseline,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        Ok(match baseline {
            TextBaseline::Alphabetic => self.alphabetic_offset,
            TextBaseline::Ideographic => None,
        })
    }

    fn compute_dry_baseline(
        &self,
        _constraints: BoxConstraints,
        baseline: TextBaseline,
        _ctx: &mut flui_rendering::context::BoxDryBaselineContext<'_>,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        Ok(match baseline {
            TextBaseline::Alphabetic => self.alphabetic_offset,
            TextBaseline::Ideographic => None,
        })
    }
}

/// A `RenderIgnoreBaseline` reports no baseline of its own, and its wrapped
/// child neither aligns to nor grows a baseline-aligned row: the row falls
/// back to the remaining children's ascent/descent stack, and the wrapped
/// child sits flush at the cross start.
fn harness_ignore_baseline_hides_its_child_from_a_baseline_row() {
    let run = RenderTester::mount(
        box_node(Mounted::new(
            RenderFlex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Baseline)
                .with_text_baseline(TextBaseline::Alphabetic),
        ))
        .child(
            box_node(Mounted::new(RenderIgnoreBaseline))
                .label("ignored")
                .child(
                    box_node(SizedBaselineProbe {
                        box_size: Size::new(100.0, 50.0),
                        alphabetic_offset: Some(40.0),
                    })
                    .label("hidden_child"),
                ),
        )
        .child(
            box_node(SizedBaselineProbe {
                box_size: Size::new(100.0, 60.0),
                alphabetic_offset: Some(10.0),
            })
            .label("visible"),
        ),
    )
    .with_constraints(loose(1000.0))
    .run_layout();

    assert_eq!(
        run.offset(run.id("ignored")).dy,
        0.0,
        "the wrapped child is not baseline-aligned — it sits at the cross start",
    );
    assert_eq!(
        run.offset(run.id("visible")).dy,
        0.0,
        "with only one baseline left in the row, that child defines the common \
         baseline and is not shifted either",
    );
    assert_eq!(
        run.box_geometry(run.root()).height,
        60.0,
        "the row is sized by the surviving ascent (10) + descent (50) and the \
         raw heights — the hidden child's 40px ascent must not stretch it to 90",
    );
}

fn harness_aspect_ratio_enforces_ratio() {
    // Loose constraints let `_apply_aspect_ratio` honour the ratio; tight
    // constraints return `constraints.smallest()` unchanged.
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderAspectRatio::new(
            AspectRatioFactor::new_unchecked(2.0),
        )))
        .child(box_node(RenderColoredBox::red(10.0, 10.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_layout();

    let size = run.box_geometry(run.root());
    assert!((size.width / size.height - 2.0).abs() < 0.01);
    assert_eq!(
        run.render_snapshot()
            .find_by_kind("RenderAspectRatio")
            .unique()
            .expect("aspect ratio")
            .get::<f64>("aspect_ratio"),
        Ok(2.0)
    );
}

fn harness_aspect_ratio_unbounded_minima_remain_finite() {
    fn check(ratio: AspectRatioFactor, constraints: BoxConstraints, expected: Size) {
        let mut run = RenderTester::mount(
            box_node(Mounted::new(RenderAspectRatio::new(ratio)))
                .child(box_node(RenderColoredBox::red(10.0, 10.0)).label("child")),
        )
        .with_constraints(constraints)
        .run_layout();
        assert_eq!(run.box_geometry(run.root()), expected);
        assert_eq!(run.box_geometry(run.id("child")), expected);
        assert_eq!(run.dry_layout(run.root(), constraints), expected);
    }
    fn ratio(value: f64) -> AspectRatioFactor {
        AspectRatioFactor::try_new(value).expect("valid ratio")
    }
    fn height_minimum() {
        check(
            ratio(2.0),
            BoxConstraints::new(40.0, f64::INFINITY, 30.0, f64::INFINITY),
            Size::new(60.0, 30.0),
        );
    }
    fn width_minimum() {
        check(
            ratio(2.0),
            BoxConstraints::new(80.0, f64::INFINITY, 30.0, f64::INFINITY),
            Size::new(80.0, 40.0),
        );
    }
    fn zero_minima() {
        check(ratio(2.0), BoxConstraints::UNCONSTRAINED, Size::ZERO);
    }
    fn tiny_ratio() {
        // MAX = (2 - 2^-52) * 2^1023: multiplying by 2^-1022
        // gives the representable predecessor of 4, without overflow.
        check(
            ratio(f64::MIN_POSITIVE),
            BoxConstraints::new(0.0, 100.0, 0.0, f64::INFINITY),
            Size::new(f64::from_bits(0x400f_ffff_ffff_ffff), f64::MAX),
        );
    }
    fn huge_ratio() {
        check(
            ratio(f64::MAX),
            BoxConstraints::new(0.0, f64::INFINITY, 0.0, 100.0),
            Size::new(f64::MAX, 1.0),
        );
    }
    fn unrepresentable_ratio_with_minimum() {
        check(
            ratio(f64::MIN_POSITIVE),
            BoxConstraints::new(100.0, f64::INFINITY, 30.0, f64::INFINITY),
            Size::new(100.0, f64::MAX),
        );
    }
    fn tight_constraints() {
        check(
            ratio(2.0),
            BoxConstraints::tight(Size::new(40.0, 30.0)),
            Size::new(40.0, 30.0),
        );
    }
    fn unrepresentable_inverse() {
        // The reciprocal of the smallest positive value is not representable.
        check(
            ratio(f64::from_bits(1)).inverse(),
            BoxConstraints::new(40.0, 100.0, 30.0, 100.0),
            Size::new(40.0, 30.0),
        );
    }
    run_family(
        "aspect ratio finite geometry",
        &[
            ("height_minimum", height_minimum),
            ("width_minimum", width_minimum),
            ("zero_minima", zero_minima),
            ("tiny_ratio", tiny_ratio),
            ("huge_ratio", huge_ratio),
            (
                "unrepresentable_ratio_with_minimum",
                unrepresentable_ratio_with_minimum,
            ),
            ("tight_constraints", tight_constraints),
            ("unrepresentable_inverse", unrepresentable_inverse),
        ],
    );
}

fn harness_aspect_ratio_infinite_minima_reject_without_panicking() {
    fn check(additional: BoxConstraints) {
        let mut run = RenderTester::mount(
            box_node(Mounted::new(RenderConstrainedBox::new(additional))).child(
                box_node(Mounted::new(RenderAspectRatio::new(
                    AspectRatioFactor::SQUARE,
                )))
                .label("ratio"),
            ),
        )
        .with_constraints(BoxConstraints::UNCONSTRAINED)
        .run_layout();
        let ratio = run.id("ratio");
        // Descendant failures are contained as stand-in geometry. Re-arm the
        // affected node and use the same production driver directly to inspect
        // its typed rejection rather than the parent's contained result.
        run.owner_mut().mark_needs_layout(ratio);
        let error = run
            .owner_mut()
            .layout_pass()
            .layout_dirty_root(ratio, additional)
            .expect_err("infinite minima cannot admit finite geometry");
        assert!(
            matches!(
                error,
                flui_rendering::RenderError::InvalidGeometry {
                    render_object,
                    ..
                } if render_object == "RenderAspectRatio"
            ),
            "expected typed geometry rejection, got {error:?}"
        );

        // A real parent update must make the same child usable again.
        let root = run.root();
        run.update::<Mounted<RenderConstrainedBox>>(root, |parent| {
            // LayoutRun::update marks this node for layout.
            let _ = parent.update(&mut RenderConstrainedBox::new(BoxConstraints::tight(
                Size::new(40.0, 30.0),
            )));
        });
        run.relayout();
        assert_eq!(run.box_geometry(ratio), Size::new(40.0, 30.0));
    }
    fn both_axes() {
        check(BoxConstraints::expand());
    }
    fn width_only() {
        check(BoxConstraints::tight_for(Some(f64::INFINITY), None));
    }
    run_family(
        "aspect ratio infinite minimum rejection",
        &[("both_axes", both_axes), ("width_only", width_only)],
    );
}

fn harness_constrained_box_enforces_minimums() {
    let extra = BoxConstraints::new(100.0, f64::INFINITY, 100.0, f64::INFINITY);
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderConstrainedBox::new(extra)))
            .child(box_node(RenderColoredBox::red(10.0, 10.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_layout();

    let child = run.box_geometry(run.id("child"));
    assert!(child.width >= 100.0);
    assert!(child.height >= 100.0);
    assert_descendant_properties(
        &run.render_snapshot(),
        "RenderConstrainedBox",
        &["additional_min_width", "additional_max_height"],
    );
    // The unbounded maximum is described as infinity, which differs from "no field".
    let snapshot = run.render_snapshot();
    let constrained = snapshot
        .find_by_kind("RenderConstrainedBox")
        .unique()
        .expect("one constrained box");
    assert_eq!(
        constrained.get::<f64>("additional_max_width"),
        Ok(f64::INFINITY),
        "an unbounded maximum is infinite"
    );
    assert_eq!(
        constrained.get::<f64>("additional_min_width"),
        Ok(100.0),
        "a finite minimum is published"
    );

    // `expand()` makes the stored minimum itself infinite, and the description says so.
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderConstrainedBox::new(
            BoxConstraints::expand(),
        )))
        .child(box_node(RenderColoredBox::red(10.0, 10.0))),
    )
    .with_constraints(loose(200.0))
    .run_layout();
    let snapshot = run.render_snapshot();
    let expanded = snapshot
        .find_by_kind("RenderConstrainedBox")
        .unique()
        .expect("one constrained box");
    assert_eq!(
        expanded.get::<f64>("additional_min_width"),
        Ok(f64::INFINITY)
    );
    assert_eq!(
        expanded.get::<f64>("additional_min_height"),
        Ok(f64::INFINITY)
    );
}

// ════════════════════════════════════════════════════════════════════════
// RenderContainer — the collapsed form of the Container widget stack
// ════════════════════════════════════════════════════════════════════════

/// One configuration of the stack `RenderContainer` collapses, used by
/// [`assert_container_matches_stack`].
#[derive(Clone)]
struct ContainerStackCase {
    case: &'static str,
    margin: EdgeInsets,
    extra: Option<BoxConstraints>,
    /// `None` means padding was never set — the container stack inserts no
    /// `Padding` level at all in that case, distinct from
    /// `Some(EdgeInsets::ZERO)`, which still gets a real (zero-inset) level
    /// that gates a hit-test the way any other level does. Collapsing the two
    /// into a bare `EdgeInsets` is exactly the bug this case exists to catch,
    /// so the composed tree below must actually omit the level when this is
    /// `None`.
    padding: Option<EdgeInsets>,
    alignment: Option<Alignment>,
    child: Size,
    constraints: BoxConstraints,
    color: Option<Color>,
    decoration: Option<BoxDecoration>,
    transform: Option<Matrix4>,
    /// When set, the CHILD itself is wrapped in a `RenderTransform` using
    /// this matrix — distinct from `transform` above, which is the
    /// CONTAINER's own outer transform applied to the whole collapsed
    /// fragment. `RenderTransform::hit_test` deliberately does not bound
    /// itself to its own laid-out box (a scaled child visually covering
    /// more than that box must stay hittable across the whole area), so a
    /// case that sets this exercises a child whose hit region can overflow
    /// past whatever box the levels between the margin and the child gate
    /// on — proving those gates still apply ahead of the collapsed node's
    /// own child recursion.
    child_overflow_transform: Option<Matrix4>,
}

/// Asserts that one `RenderContainer` configuration is geometrically
/// indistinguishable from the widget stack it collapses.
///
/// The stack is assembled here out of the individual render objects, each of
/// which already carries its own tests — so this is the reference for the
/// collapse: size, child size, absolute child position, the
/// child hit path, and chrome self-hit (whether *anything* was hit, not only
/// whether the child was) all have to agree.
///
/// `Align` and `ConstrainedBox` appear only when their property is set,
/// as in the conditional stack. The margin `Padding` level is
/// always present (the container inserts one whenever `margin` is
/// set, which every case here does). The INNER `Padding` level — the one
/// `padding` controls — is present only when `padding` is `Some`, even
/// `Some(EdgeInsets::ZERO)`: an explicit zero inset still gets a real
/// (zero-inset) level that gates a hit-test the way any other level does,
/// but an absent `padding` gets no level at all,
/// which is observably different
/// for hit-testing even though the two are geometrically identical. A
/// version of this helper that always inserted a `Padding(EdgeInsets::ZERO)`
/// level regardless would silently endorse that divergence instead of
/// detecting it — which is exactly what an earlier version of this file did.
/// Color, decoration and transform are included when `Some`, so a case that
/// sets them actually compares against `DecoratedBox` / `RenderTransform`
/// rather than omitting those levels.
fn assert_container_matches_stack(spec: ContainerStackCase) {
    const CHILD_COLOR: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
    let ContainerStackCase {
        case,
        margin,
        extra,
        padding,
        alignment,
        child,
        constraints,
        color,
        decoration,
        transform,
        child_overflow_transform,
    } = spec;

    // The CHILD subtree: a plain colored leaf, or that leaf wrapped in a
    // `RenderTransform` when `child_overflow_transform` is set — built
    // identically for both trees, so only the levels between the margin
    // and the child can disagree about whether it stays reachable.
    // `"child"` always labels whatever RenderContainer treats as ITS
    // child — the leaf itself, or the wrapping `RenderTransform` when one
    // is present — so the existing size/position parity checks below (which
    // assume "child" is the node RenderContainer positions directly) still
    // apply unchanged; the leaf gets its own `"leaf"` label underneath.
    let build_child = || -> TreeNode {
        match child_overflow_transform {
            Some(matrix) => box_node(Mounted::new(RenderTransform::new(matrix)))
                .label("child")
                .child(box_node(RenderColoredBox::new(CHILD_COLOR, child)).label("leaf")),
            None => box_node(RenderColoredBox::new(CHILD_COLOR, child)).label("child"),
        }
    };

    let mut container = RenderContainer::new().with_margin(margin);
    if let Some(padding) = padding {
        container = container.with_padding(padding);
    }
    if let Some(extra) = extra {
        container = container.with_additional_constraints(extra);
    }
    if let Some(alignment) = alignment {
        container = container.with_alignment(alignment);
    }
    if let Some(color) = color {
        container = container.with_color(color);
    }
    if let Some(decoration) = decoration.clone() {
        container = container.with_decoration(decoration);
    }
    if let Some(transform) = transform {
        container = container.with_transform(PaintTransform::at_rest(transform));
    }
    let collapsed = RenderTester::mount(box_node(Mounted::new(container)).child(build_child()))
        .with_constraints(constraints)
        .run_frame();

    let mut levels = vec!["child"];
    let mut node = build_child();
    if let Some(alignment) = alignment {
        node = box_node(Mounted::new(RenderAlign::new(alignment)))
            .label("align")
            .child(node);
        levels.push("align");
    }
    if let Some(padding) = padding {
        node = box_node(Mounted::new(RenderPadding::new(padding)))
            .label("padding")
            .child(node);
        levels.push("padding");
    }
    if let Some(color) = color {
        node = box_node(Mounted::new(RenderDecoratedBox::new(
            BoxDecoration::with_color(color),
        )))
        .label("color")
        .child(node);
        levels.push("color");
    }
    if let Some(decoration) = decoration {
        node = box_node(Mounted::new(RenderDecoratedBox::new(decoration)))
            .label("decoration")
            .child(node);
        levels.push("decoration");
    }
    if let Some(extra) = extra {
        node = box_node(Mounted::new(RenderConstrainedBox::new(extra)))
            .label("constraints")
            .child(node);
        levels.push("constraints");
    }
    node = box_node(Mounted::new(RenderPadding::new(margin)))
        .label("margin")
        .child(node);
    levels.push("margin");
    if let Some(transform) = transform {
        node = box_node(Mounted::new(RenderTransform::new(transform)))
            .label("transform")
            .child(node);
        levels.push("transform");
    }

    let composed = RenderTester::mount(node)
        .with_constraints(constraints)
        .run_frame();

    assert_eq!(
        collapsed.box_geometry(collapsed.root()),
        composed.box_geometry(composed.root()),
        "[{case}] the collapsed container must size exactly like the stack it replaces"
    );
    assert_eq!(
        collapsed.box_geometry(collapsed.id("child")),
        composed.box_geometry(composed.id("child")),
        "[{case}] the child must be laid out under the same constraints in both trees"
    );

    // Child POSITION parity. The collapsed tree reaches the child in one hop,
    // so its local offset is already absolute; the stack's has to be summed
    // across the levels it spreads that same offset over. A paint transform
    // does not change layout offsets, so it is included in the sum (it
    // contributes zero) and applied only to the hit probes below.
    let origin = levels
        .into_iter()
        .map(|label| composed.offset(composed.id(label)))
        .fold(Offset::ZERO, |acc, step| {
            Offset::new(acc.dx + step.dx, acc.dy + step.dy)
        });
    assert_eq!(
        collapsed.offset(collapsed.id("child")),
        origin,
        "[{case}] the child must land at the same absolute position in both trees"
    );

    let shift = transform
        .and_then(|matrix| matrix.as_translation())
        .map_or(Offset::ZERO, |(dx, dy)| Offset::new(dx, dy));

    // And the hit path must agree at probes that straddle the child's edges,
    // so a shifted child is caught rather than landing inside both windows.
    let child_size = composed.box_geometry(composed.id("child"));
    for (x, y) in [
        (0.0, 0.0),
        (origin.dx + shift.dx - 1.0, origin.dy + shift.dy - 1.0),
        (origin.dx + shift.dx + 1.0, origin.dy + shift.dy + 1.0),
        (
            origin.dx + shift.dx + child_size.width - 1.0,
            origin.dy + shift.dy + child_size.height - 1.0,
        ),
        (
            origin.dx + shift.dx + child_size.width + 1.0,
            origin.dy + shift.dy + child_size.height + 1.0,
        ),
    ] {
        assert_eq!(
            collapsed.hit_first(x, y) == Some(collapsed.id("child")),
            composed.hit_first(x, y) == Some(composed.id("child")),
            "[{case}] child hit disagreement at ({x}, {y})"
        );
    }

    // Chrome self-hit. Comparing only `hit == child` hid a half-open vs
    // inclusive disagreement on the decoration's max edge: the stack's
    // `DecoratedBox` gates with `is_within_own_size` (half-open on the
    // chrome size), while a collapsed node gates on the *outer* size
    // (margin included) and then used inclusive `Rect::contains`.
    let outer = collapsed.box_geometry(collapsed.root());
    let chrome_left = margin.left + shift.dx;
    let chrome_top = margin.top + shift.dy;
    let chrome_right = chrome_left + outer.width - margin.horizontal_total();
    let chrome_bottom = chrome_top + outer.height - margin.vertical_total();
    let chrome_mid_x = chrome_left + (chrome_right - chrome_left) / 2.0;
    let chrome_mid_y = chrome_top + (chrome_bottom - chrome_top) / 2.0;
    for (x, y, why) in [
        (chrome_right, chrome_mid_y, "exclusive max-x of the chrome"),
        (chrome_mid_x, chrome_bottom, "exclusive max-y of the chrome"),
        (
            margin.left * 0.5 + shift.dx,
            chrome_mid_y,
            "inside the margin band (left)",
        ),
        // Mirrored right/bottom probes: an overflowing child
        // (`child_overflow_transform`) that grows toward the right/bottom
        // from a top-left pivot reaches these bands, not the left/top one
        // above — the left-only probe would miss exactly that regression.
        (
            chrome_right + margin.right * 0.5,
            chrome_mid_y,
            "inside the margin band (right)",
        ),
        (
            chrome_mid_x,
            chrome_bottom + margin.bottom * 0.5,
            "inside the margin band (bottom)",
        ),
    ] {
        assert_eq!(
            collapsed.hit_first(x, y).is_some(),
            composed.hit_first(x, y).is_some(),
            "[{case}] chrome hit disagreement at ({x}, {y}) ({why})"
        );
    }
}

/// The load-bearing parity test. Each case makes a different level decide the
/// outcome, so no single level can be dropped without a failure: an alignment
/// that leaves slack, additional constraints that pin the size against a
/// smaller child, a tight incoming constraint, and a minimum on one axis only.
fn harness_container_matches_the_widget_stack_it_collapses() {
    let unbounded = f64::INFINITY;

    assert_container_matches_stack(ContainerStackCase {
        case: "alignment leaves slack in both axes",
        margin: EdgeInsets::all(5.0),
        extra: Some(BoxConstraints::new(80.0, unbounded, 0.0, unbounded)),
        padding: Some(EdgeInsets::all(8.0)),
        alignment: Some(Alignment::BOTTOM_RIGHT),
        child: Size::new(30.0, 20.0),
        constraints: loose(200.0),
        color: None,
        decoration: None,
        transform: None,
        child_overflow_transform: None,
    });

    assert_container_matches_stack(ContainerStackCase {
        case: "tight additional constraints outvote a smaller child",
        margin: EdgeInsets::all(4.0),
        extra: Some(BoxConstraints::tight(Size::new(120.0, 60.0))),
        padding: Some(EdgeInsets::all(6.0)),
        alignment: None,
        child: Size::new(20.0, 20.0),
        constraints: loose(200.0),
        color: None,
        decoration: None,
        transform: None,
        child_overflow_transform: None,
    });

    assert_container_matches_stack(ContainerStackCase {
        case: "tight incoming constraints with a centred child",
        margin: EdgeInsets::ZERO,
        extra: None,
        padding: Some(EdgeInsets::all(12.0)),
        alignment: Some(Alignment::CENTER),
        child: Size::new(40.0, 40.0),
        constraints: BoxConstraints::tight(Size::new(200.0, 200.0)),
        color: None,
        decoration: None,
        transform: None,
        child_overflow_transform: None,
    });

    assert_container_matches_stack(ContainerStackCase {
        case: "a minimum on one axis only",
        margin: EdgeInsets::all(7.0),
        extra: Some(BoxConstraints::new(0.0, unbounded, 150.0, unbounded)),
        padding: Some(EdgeInsets::ZERO),
        alignment: None,
        child: Size::new(30.0, 30.0),
        constraints: loose(300.0),
        color: None,
        decoration: None,
        transform: None,
        child_overflow_transform: None,
    });

    assert_container_matches_stack(ContainerStackCase {
        case: "color, decoration and a translation wrap the same child",
        margin: EdgeInsets::all(5.0),
        extra: Some(BoxConstraints::new(80.0, unbounded, 0.0, unbounded)),
        padding: Some(EdgeInsets::all(8.0)),
        alignment: Some(Alignment::TOP_LEFT),
        child: Size::new(30.0, 20.0),
        constraints: loose(200.0),
        color: Some(Color::RED),
        decoration: Some(BoxDecoration::with_color(Color::BLUE)),
        transform: Some(Matrix4::translation(10.0, 4.0, 0.0)),
        child_overflow_transform: None,
    });

    // Every case above hands the Align level a BOUNDED incoming axis —
    // `extra`'s own unbounded maxes (where present) are clamped back to
    // finite by `additional.enforce(&after_margin)` before they ever reach
    // it. The shrink-wrap arm of `Room::fill`
    // (`crates/flui-rendering/src/layout/room.rs`) only fires on a
    // genuinely unbounded axis, which none of the above ever supplies — no
    // `extra` here, so the incoming width's own infinity survives margin and
    // padding deflation unclamped.
    //
    // What this specifically pins is REACHABILITY, not an independent check
    // of the fork's behavior: the body of `RenderContainer` calls the
    // same `Room::fill` a real `RenderAlign` does, with
    // the exact same derived constraints, so a bug inside that shared
    // function is wrong identically on both sides of the diff below and a
    // value mismatch would never surface it — this case was unreachable
    // before, not undiffed once reached. What DOES make a wrong fork fail
    // here is `debug_assert_layout_output` (`box_protocol.rs`): an
    // unbounded axis that never shrinks commits a non-finite size on
    // `RenderContainer` itself, which panics before either tree's geometry
    // is compared. The absolute pin right after this case is the
    // independent reference: a fixed expected size and child offset, computed
    // by hand from the constraint math, not from the shared function.
    let unbounded_case = ContainerStackCase {
        case: "an unbounded incoming width shrink-wraps to the child under alignment",
        margin: EdgeInsets::all(3.0),
        extra: None,
        padding: Some(EdgeInsets::all(4.0)),
        alignment: Some(Alignment::CENTER),
        child: Size::new(30.0, 20.0),
        constraints: BoxConstraints::new(0.0, unbounded, 0.0, 200.0),
        color: None,
        decoration: None,
        transform: None,
        child_overflow_transform: None,
    };
    assert_container_matches_stack(unbounded_case.clone());

    // Independent of `assert_container_matches_stack`: a fixed expected
    // size and child offset for the exact same configuration, computed by
    // hand — content shrinks to the child's 30 width; height expands to
    // 200 − margin.vertical(6) − padding.vertical(8) = 186; CENTER splits
    // the child's 166px of vertical slack in half. Padding(4) + margin(3) +
    // that 83 gives the child's absolute offset (7, 90); the outer box is
    // margin(3×2) + padding(4×2) + content (30×186) = 44×200.
    let unbounded = RenderTester::mount(
        box_node(Mounted::new(
            RenderContainer::new()
                .with_margin(unbounded_case.margin)
                .with_padding(unbounded_case.padding.expect("case sets padding"))
                .with_alignment(unbounded_case.alignment.expect("case sets alignment")),
        ))
        .child(
            box_node(RenderColoredBox::new(
                [0.0, 0.0, 1.0, 1.0],
                unbounded_case.child,
            ))
            .label("child"),
        ),
    )
    .with_constraints(unbounded_case.constraints)
    .run_frame();
    assert_eq!(
        unbounded.box_geometry(unbounded.root()),
        Size::new(44.0, 200.0),
        "the unbounded-width case's outer box must be exactly 44×200"
    );
    assert_eq!(
        unbounded.offset(unbounded.id("child")),
        Offset::new(7.0, 90.0),
        "the unbounded-width case's child must land at exactly (7, 90)"
    );

    // A non-zero margin, NOTHING else set, no alignment — `padding: None`
    // means `Container.build` inserts no level at all between
    // `Padding(margin)` and the child (`_paddingIncludingDecoration` is
    // null), so a scaled child whose own `hit_test` does not bound itself
    // (`RenderTransform`, deliberately, so a visually-overflowing child
    // stays hittable across its whole painted area) is reachable straight
    // through the margin band — both trees must AGREE it hits there, not
    // that it doesn't.
    assert_container_matches_stack(ContainerStackCase {
        case: "a non-zero margin with nothing else set does not gate an overflowing scaled child",
        margin: EdgeInsets::all(10.0),
        extra: None,
        padding: None,
        alignment: None,
        child: Size::new(30.0, 30.0),
        constraints: loose(200.0),
        color: None,
        decoration: None,
        transform: None,
        child_overflow_transform: Some(Matrix4::scaling(2.0, 2.0, 1.0)),
    });

    // The mirror case, with exactly one property added: a real `padding`
    // level. Now `Container.build` inserts `Padding(padding)` between
    // `Padding(margin)` and the child, and its own box (the decorated area) gates
    // the same overflowing child before it is ever reached — so the overflow
    // must NOT leak into the margin band here. This is the "inside the
    // margin band (right)" / "(bottom)" probes' load-bearing case: the
    // scale(2) pivot sits at the child's own top-left, so the overflow grows
    // toward the right/bottom, past the inner box and into the margin there,
    // never toward the left/top.
    assert_container_matches_stack(ContainerStackCase {
        case: "a non-zero margin with a real padding level gates an overflowing scaled child",
        margin: EdgeInsets::all(10.0),
        extra: None,
        padding: Some(EdgeInsets::all(5.0)),
        alignment: None,
        child: Size::new(30.0, 30.0),
        constraints: loose(200.0),
        color: None,
        decoration: None,
        transform: None,
        child_overflow_transform: Some(Matrix4::scaling(2.0, 2.0, 1.0)),
    });
}

/// A childless container stands in for a placeholder subtree,
/// `LimitedBox(0, 0, child: ConstrainedBox(expand))`: it fills the space it is
/// given, and collapses where that space is unbounded.
fn harness_container_childless_fills_bounded_and_collapses_unbounded() {
    let bounded = RenderTester::mount(box_node(Mounted::new(RenderContainer::new())))
        .with_constraints(loose(200.0))
        .run_layout();
    assert_eq!(
        bounded.box_geometry(bounded.root()),
        Size::new(200.0, 200.0),
    );

    let unbounded = RenderTester::mount(box_node(Mounted::new(RenderContainer::new())))
        .with_constraints(BoxConstraints::new(0.0, f64::INFINITY, 0.0, f64::INFINITY))
        .run_layout();
    assert_eq!(
        unbounded.box_geometry(unbounded.root()),
        Size::ZERO,
        "an unbounded axis must collapse, not expand to infinity"
    );

    // A half-unbounded axis resolves independently of the other.
    let half = RenderTester::mount(box_node(Mounted::new(RenderContainer::new())))
        .with_constraints(BoxConstraints::new(0.0, 300.0, 0.0, f64::INFINITY))
        .run_layout();
    assert_eq!(half.box_geometry(half.root()), Size::new(300.0, 0.0),);
}

/// A container whose decoration has a border, with a padding of 2, over a 20 by 10 child.
fn bordered_container() -> TreeNode {
    container_with_side(BorderSide::new(Color::BLUE, 1.0, BorderStyle::Solid))
}

/// The same container with `side` on each of its sides.
fn container_with_side(side: BorderSide) -> TreeNode {
    let border = flui_painting::styling::Border::all(side);
    box_node(Mounted::new(
        RenderContainer::new()
            .with_decoration(BoxDecoration::new().set_border(Some(border)))
            .with_padding(EdgeInsets::all(2.0)),
    ))
    .child(box_node(RenderColoredBox::green(20.0, 10.0)).label("child"))
}

fn device_pixel_ratio(ratio: f64) -> flui_foundation::geometry::DevicePixelRatio {
    flui_foundation::geometry::DevicePixelRatio::try_new(ratio).expect("a ratio in range")
}

/// A decoration border's widths are the container's padding, each resolved at the
/// presentation's ratio (ADR-0425 §5): a border of one logical pixel insets the child by one
/// logical pixel at a ratio of 1 and by one device pixel at 1.5, 1.75 and 2.0's two, in
/// layout, in a dry layout and in the intrinsics alike, so the child meets the inner edge of
/// the band the container paints.
fn harness_container_insets_its_child_by_its_resolved_border() {
    let mut run = RenderTester::mount(bordered_container())
        .with_constraints(loose(200.0))
        .run_frame();
    assert_eq!(run.offset(run.id("child")), Offset::new(3.0, 3.0));
    assert_eq!(run.box_geometry(run.root()), Size::new(26.0, 16.0));
    for (ratio, device_width) in [(1.25, 1.0), (1.5, 1.0), (1.75, 1.0), (2.0, 2.0)] {
        run.owner_mut()
            .set_device_pixel_ratio(device_pixel_ratio(ratio));
        run.pump();
        let inset = 2.0 + device_width / ratio;
        let child = run.offset(run.id("child"));
        assert!(
            (child.dx - inset).abs() < 1e-9 && (child.dy - inset).abs() < 1e-9,
            "ratio {ratio}: the child sits at {child:?}, inside a band of {device_width} device pixels"
        );
        let size = run.box_geometry(run.root());
        assert!(
            (size.width - (20.0 + 2.0 * inset)).abs() < 1e-9
                && (size.height - (10.0 + 2.0 * inset)).abs() < 1e-9,
            "ratio {ratio}: the container is {size:?}"
        );
        let root = run.root();
        let child_id = run.id("child");
        let owner = run.owner_mut();
        assert_eq!(
            owner
                .box_dry_layout(root, loose(200.0))
                .expect("a dry layout"),
            size,
            "ratio {ratio}: the dry layout"
        );
        let child_width = owner
            .box_intrinsic_dimension(
                child_id,
                flui_rendering::storage::IntrinsicDimension::MaxWidth,
                f64::INFINITY,
            )
            .expect("the child's intrinsic width");
        let width = owner
            .box_intrinsic_dimension(
                root,
                flui_rendering::storage::IntrinsicDimension::MaxWidth,
                f64::INFINITY,
            )
            .expect("the container's intrinsic width");
        assert!(
            (width - (child_width + 2.0 * inset)).abs() < 1e-9,
            "ratio {ratio}: the intrinsic width {width} over a child of {child_width}"
        );
    }

    // Of a border centred on the edge the half inside insets the child, of one around none.
    for (align, inset) in [(0.5, 4.0), (1.0, 2.0)] {
        let side = BorderSide::new(Color::BLUE, 4.0, BorderStyle::Solid).with_stroke_align(align);
        let run = RenderTester::mount(container_with_side(side))
            .with_constraints(loose(200.0))
            .run_frame();
        assert_eq!(run.offset(run.id("child")), Offset::new(inset, inset));
    }
}

/// A change of ratio lays out again the nodes that read it in layout, and the dry layouts and
/// intrinsics cached from the read go with it; a node that did not read it stays clean
/// (ADR-0425 §5).
fn harness_a_ratio_change_lays_out_the_nodes_that_read_it() {
    let mut run = RenderTester::mount(bordered_container())
        .with_constraints(loose(200.0))
        .run_frame();
    let root = run.root();
    let owner = run.owner_mut();
    let dry_at_one = owner
        .box_dry_layout(root, loose(200.0))
        .expect("a dry layout");
    let intrinsic_at_one = owner
        .box_intrinsic_dimension(
            root,
            flui_rendering::storage::IntrinsicDimension::MinHeight,
            200.0,
        )
        .expect("an intrinsic height");
    owner.set_device_pixel_ratio(device_pixel_ratio(1.5));
    assert!(
        owner.has_dirty_nodes(),
        "a container that resolved its border in layout is marked for layout"
    );
    assert_ne!(
        owner
            .box_dry_layout(root, loose(200.0))
            .expect("a dry layout"),
        dry_at_one,
        "the dry layout cached at a ratio of 1 is dropped"
    );
    let intrinsic_at_one_and_a_half = owner
        .box_intrinsic_dimension(
            root,
            flui_rendering::storage::IntrinsicDimension::MinHeight,
            200.0,
        )
        .expect("an intrinsic height");
    assert!(
        (intrinsic_at_one_and_a_half - intrinsic_at_one).abs() > 0.1,
        "the intrinsic cached at a ratio of 1 is dropped: {intrinsic_at_one} then \
         {intrinsic_at_one_and_a_half}"
    );

    let mut plain = RenderTester::mount(
        box_node(Mounted::new(
            RenderContainer::new().with_padding(EdgeInsets::all(2.0)),
        ))
        .child(box_node(RenderColoredBox::green(20.0, 10.0))),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    plain
        .owner_mut()
        .set_device_pixel_ratio(device_pixel_ratio(1.5));
    assert!(
        !plain.owner().has_dirty_nodes(),
        "a container with no border reads no ratio and stays clean"
    );
}

/// A matrix change that keeps the container's `TransformLayer` patches it;
/// one that makes or removes the layer (none, a translation painted as an
/// offset, a matrix that collapses or is not finite) repaints. A childless
/// container owns the layer too, since it paints its chrome through it; a
/// childless `RenderTransform` paints nothing and owns none.
fn harness_container_transform_change_patches_only_a_kept_layer() {
    use flui_rendering::RenderUpdateImpact;
    let turn = Matrix4::rotation_z(0.1);
    let flat = Matrix4::scaling(0.0, 1.0, 1.0);
    let endless = Matrix4::translation(f64::INFINITY, 0.0, 0.0);
    let moved = Matrix4::translation(10.0, 0.0, 0.0);
    for (case, from, to, patched) in [
        (
            "a turn to another turn",
            Some(turn),
            Some(Matrix4::rotation_z(0.2)),
            true,
        ),
        ("a translation to a turn", Some(moved), Some(turn), false),
        ("a turn to a translation", Some(turn), Some(moved), false),
        (
            "a turn to a flattened matrix",
            Some(turn),
            Some(flat),
            false,
        ),
        (
            "a turn to a non-finite translation",
            Some(turn),
            Some(endless),
            false,
        ),
        ("none to a turn", None, Some(turn), false),
    ] {
        let of = |matrix: Option<Matrix4>| match matrix {
            Some(matrix) => RenderContainer::new().with_transform(PaintTransform::at_rest(matrix)),
            None => RenderContainer::new(),
        };
        let impact = Mounted::new(of(from)).update(&mut of(to));
        let expected = if patched {
            RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
        } else {
            RenderUpdateImpact::PAINT
        } | RenderUpdateImpact::SEMANTICS;
        assert_eq!(impact, expected, "{case}");
    }
    // A transform with no child paints nothing, so it has no layer, and no change brings one.
    let mut childless = RenderTester::mount(
        box_node(Mounted::new(RenderFlex::row())).child(
            box_node(Mounted::new(RenderRepaintBoundary))
                .child(box_node(Mounted::new(RenderTransform::new(turn))).label("transform")),
        ),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    for matrix in [turn, Matrix4::rotation_z(0.2)] {
        let id = childless.id("transform");
        flui_rendering::testing::update_render_object::<Mounted<RenderTransform>>(
            childless.owner_mut(),
            id,
            |node| node.update(&mut RenderTransform::new(matrix)),
        );
        childless.pump();
        assert!(!childless.structure().contains(&"Transform"), "{matrix:?}");
    }
}

/// A singular matrix compresses the subtree below a pixel, so nothing is
/// painted and nothing is hit.
fn harness_container_singular_transform_paints_and_hits_nothing() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderContainer::new().with_transform(
            PaintTransform::at_rest(Matrix4::scaling(0.0, 1.0, 1.0)),
        )))
        .child(box_node(RenderColoredBox::blue(20.0, 20.0)).label("child")),
    )
    .with_size(Size::new(100.0, 100.0))
    .run_frame();

    assert_eq!(run.hit_first(5.0, 5.0), None);
    assert!(
        run.draw_list().is_empty(),
        "a singular transform must skip paint entirely, child included; \
         commands: {:#?}",
        run.draw_list()
    );
}

/// A child inset by a margin and a padding is hit across its own box, out to its far corner, and
/// not in the inset around it.
///
/// Fails where the container hands its child the parent's point unmoved, so the far corner no
/// longer hits; where the child's entry on the path is not moved by the inset, so the child reads
/// the pointer in the container's frame; where a hit child leaves the container off the path; or
/// where an aligned child that answers past its box is reached in the padding or the border around
/// its content box. The parity rows compare child ids with the stack the container collapses, so they see none
/// of these but the first.
fn harness_container_hits_its_child_across_its_inset_box() {
    let run = RenderTester::mount(
        box_node(Mounted::new(
            RenderContainer::new()
                .with_margin(EdgeInsets::all(2.0))
                .with_padding(EdgeInsets::all(3.0)),
        ))
        .child(box_node(RenderColoredBox::blue(20.0, 20.0)).label("child")),
    )
    .with_size(Size::new(100.0, 100.0))
    .run_frame();
    let child = run.id("child");

    // The tight 100×100 box insets its child by 5 on each side: the child is 90×90 at (5, 5).
    assert_eq!(run.box_geometry(child), Size::new(90.0, 90.0));
    for (x, y) in [
        (5.5, 5.5),
        (50.0, 50.0),
        (94.5, 94.5),
        (94.5, 5.5),
        (5.5, 94.5),
    ] {
        assert_eq!(
            run.hit(x, y),
            vec![child, run.root()],
            "inside the child at ({x}, {y})"
        );
    }
    for (x, y) in [(4.5, 50.0), (95.5, 50.0), (50.0, 4.5), (50.0, 95.5)] {
        assert!(
            !run.hit(x, y).contains(&child),
            "in the inset at ({x}, {y})"
        );
    }
    // The child's entry carries the inset, so the child reads the pointer at (45, 45).
    let path = run.hit_with_transforms(50.0, 50.0);
    let (_, transform) = path
        .iter()
        .find(|(id, _)| *id == child)
        .expect("the child is on the hit path");
    let local = flui_rendering::testing::inspect::localize_hit_point(
        transform.expect("the child's entry records a transform"),
        50.0,
        50.0,
    );
    assert_eq!(
        local,
        Some(Offset::new(45.0, 45.0)),
        "the child's local point"
    );

    // Aligned, the child sits at the centre of the 90×90 content box, and a slop of 60 makes it
    // answer for the whole box and the padding around it. The padding still gates it.
    let aligned = RenderTester::mount(
        box_node(Mounted::new(
            RenderContainer::new()
                .with_margin(EdgeInsets::all(2.0))
                .with_padding(EdgeInsets::all(3.0))
                .with_alignment(Alignment::CENTER),
        ))
        .child(
            box_node(Mounted::new(RenderHitSlop::new(EdgeInsets::all(60.0), 0.0)))
                .label("slop")
                .child(box_node(RenderColoredBox::blue(20.0, 20.0))),
        ),
    )
    .with_size(Size::new(100.0, 100.0))
    .run_frame();
    let slop = aligned.id("slop");
    assert!(aligned.hit(6.0, 50.0).contains(&slop), "in the content box");
    for (x, y) in [(3.5, 50.0), (96.5, 50.0), (50.0, 3.5), (50.0, 96.5)] {
        assert!(
            !aligned.hit(x, y).contains(&slop),
            "in the padding at ({x}, {y})"
        );
    }

    // A border bounds the content by the width it was laid out at, of one device pixel: at a ratio
    // of 1.5 it ends at 2 + 2/3.
    let mut bordered = RenderTester::mount(
        box_node(Mounted::new(
            RenderContainer::new()
                .with_margin(EdgeInsets::all(2.0))
                .with_decoration(BoxDecoration::new().set_border(Some(
                    flui_painting::styling::Border::all(BorderSide::new(
                        Color::BLUE,
                        1.0,
                        BorderStyle::Solid,
                    )),
                )))
                .with_alignment(Alignment::CENTER),
        ))
        .child(
            box_node(Mounted::new(RenderHitSlop::new(EdgeInsets::all(60.0), 0.0)))
                .label("slop")
                .child(box_node(RenderColoredBox::blue(20.0, 20.0))),
        ),
    )
    .with_size(Size::new(100.0, 100.0))
    .run_frame();
    let slop = bordered.id("slop");
    for (ratio, first) in [(1.0, 3.1), (1.5, 2.8)] {
        bordered
            .owner_mut()
            .set_device_pixel_ratio(device_pixel_ratio(ratio));
        bordered.pump();
        for at in [first, 100.0 - first] {
            assert!(
                bordered.hit(at, 50.0).contains(&slop),
                "inside the border at {at}, ratio {ratio}"
            );
        }
        for at in [first - 0.2, 100.2 - first] {
            assert!(
                !bordered.hit(at, 50.0).contains(&slop),
                "in the border at {at}, ratio {ratio}"
            );
        }
    }
}

/// Paints its children through one matrix.
#[derive(Debug)]
struct MatrixFlowDelegate(Matrix4);

impl FlowDelegate for MatrixFlowDelegate {
    fn size(&self, constraints: BoxConstraints) -> Size {
        constraints.biggest()
    }

    fn constraints_for_child(&self, _index: usize, constraints: BoxConstraints) -> BoxConstraints {
        BoxConstraints::loose(constraints.biggest())
    }

    fn paint_children(&self, context: &mut FlowPaintingContext<'_, '_>) {
        for i in 0..context.child_count() {
            context.paint_child(i, self.0);
        }
    }

    fn should_relayout(&self, _old_delegate: &dyn FlowDelegate) -> bool {
        false
    }

    fn should_repaint(&self, _old_delegate: &dyn FlowDelegate) -> bool {
        true
    }
}

/// A matrix that scales depth to nothing, or whose determinant in space overflows, still maps the
/// plane, and a layer is drawn by that map alone (ADR-0437): the child shows and is hit there.
///
/// Fails where one side judges the matrix by its determinant in space: a child that is not
/// painted takes hits, or one that shows takes none.
fn harness_a_transform_of_no_depth_shows_and_hits_its_child() {
    let huge = {
        let mut matrix = Matrix4::scaling(2e100, 2e100, 1e100);
        matrix.m[15] = 1e100;
        matrix
    };
    for (matrix, what) in [
        (Matrix4::scaling(2.0, 2.0, 0.0), "no depth"),
        (huge, "a determinant that overflows"),
    ] {
        for (holder, node) in [
            (
                "RenderTransform",
                box_node(Mounted::new(RenderTransform::new(matrix))),
            ),
            (
                "RenderContainer",
                box_node(Mounted::new(
                    RenderContainer::new().with_transform(PaintTransform::at_rest(matrix)),
                )),
            ),
            (
                "RenderFlow",
                box_node(RenderFlow::new(Rc::new(MatrixFlowDelegate(matrix)))),
            ),
        ] {
            let case = format!("{holder}, {what}");
            let run = RenderTester::mount(
                node.child(box_node(RenderColoredBox::blue(20.0, 20.0)).label("child")),
            )
            .with_constraints(BoxConstraints::loose(Size::new(100.0, 100.0)))
            .run_frame();

            assert_eq!(
                run.draw_list().rects_of(Color::BLUE),
                [Rect::from_ltrb(0.0, 0.0, 40.0, 40.0)],
                "{case}"
            );
            assert_eq!(run.hit_first(30.0, 30.0), Some(run.id("child")), "{case}");
            assert_eq!(
                run.hit_first(50.0, 50.0)
                    .filter(|hit| *hit == run.id("child")),
                None,
                "{case}"
            );
        }
    }
}

fn harness_limited_box_caps_unbounded_width_in_row() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderFlex::row())).child(
            box_node(Mounted::new(RenderLimitedBox::width(60.0)))
                .child(box_node(RenderColoredBox::green(200.0, 20.0)).label("child")),
        ),
    )
    .with_size(Size::new(200.0, 100.0))
    .run_layout();

    assert_eq!(run.box_geometry(run.id("child")).width, 60.0);
}

fn harness_offstage_hidden_collapses_and_misses_hits() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderOffstage::hidden()))
            .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_layout();

    // Under LOOSE constraints `constraints.smallest()` is zero, so the box does
    // collapse — but only incidentally. See the two tests below.
    assert_eq!(run.box_geometry(run.root()), Size::ZERO);
    assert_eq!(run.hit(10.0, 10.0), [] as [flui_foundation::RenderId; 0]);
    assert_descendant_properties(&run.render_snapshot(), "RenderOffstage", &["offstage"]);
}

/// An offstage subtree is dropped from the semantics walk. The
/// node's own config is still built; only its descendants vanish.
///
/// Red-check: leave the `offstage` hook out of `excludes_semantics_subtree`; the child's
/// labelled semantics node reappears in the tree.
/// ```diff
/// /crates/flui-rendering/src/layout/node.rs
///          fn excludes_semantics_subtree(&self) -> bool {
/// -            self.is_offstage()
/// -                || T::HOOKS
/// +                T::HOOKS
/// ```
fn harness_offstage_hidden_drops_its_semantics_subtree() {
    let annotated = || {
        annotated(
            RenderSemanticsAnnotations::from_configuration(labelled("Hidden")).with_container(true),
        )
        .child(box_node(RenderSizedBox::new(Some(40.0), Some(20.0))))
    };

    let hidden =
        RenderTester::mount(box_node(Mounted::new(RenderOffstage::hidden())).child(annotated()))
            .with_constraints(loose(200.0))
            .with_semantics_enabled()
            .run_to_semantics();

    let owner = hidden.semantics_owner().expect("semantics enabled");
    assert!(
        !owner
            .tree()
            .iter()
            .any(|(_, node)| node.label() == Some("Hidden")),
        "an offstage subtree must not reach the semantics tree"
    );

    // Control: visible, the same child is announced — so the assertion above is
    // not vacuous.
    let visible =
        RenderTester::mount(box_node(Mounted::new(RenderOffstage::visible())).child(annotated()))
            .with_constraints(loose(200.0))
            .with_semantics_enabled()
            .run_to_semantics();

    let owner = visible.semantics_owner().expect("semantics enabled");
    assert!(
        owner
            .tree()
            .iter()
            .any(|(_, node)| node.label() == Some("Hidden")),
        "control: a visible child is announced"
    );
}

fn harness_opacity_paints_with_alpha_layer() {
    for alpha in [1e-17, 0.0025, 0.005, 0.5, 1.0 - f64::EPSILON] {
        let run = RenderTester::mount(
            box_node(Mounted::new(RenderOpacity::new(alpha)))
                .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
        )
        .with_constraints(loose(200.0))
        .run_frame();

        assert!(run.painted());
        assert!(run.structure().contains(&"Opacity"));
        assert_eq!(run.paint().opacities(), [alpha]);
    }
    exercise_static_opacity_updates(false);
}

fn exercise_static_opacity_updates(sliver: bool) {
    let render = Mounted::new(RenderOpacity::transparent());
    let opacity = if sliver {
        viewport(
            sliver_node(render)
                .label("opacity")
                .child(fixed_extent_list(
                    30.0,
                    vec![box_node(RenderColoredBox::red(300.0, 1000.0))],
                )),
        )
    } else {
        box_node(Mounted::new(RenderFlex::row())).child(
            box_node(render)
                .label("opacity")
                .child(box_node(RenderColoredBox::red(40.0, 40.0))),
        )
    };
    let mut run = RenderTester::mount(opacity)
        .with_size(Size::new(300.0, 100.0))
        .run_frame();
    let id = run.id("opacity");
    for value in [1e-17, 0.0025, 0.005, 1.0, 0.0, 0.005, 0.0025] {
        configure(&mut run, id, RenderOpacity::new(value));
        run.pump();
        assert_eq!(
            run.paint().opacities(),
            (value > 0.0 && value < 1.0).then_some(value).as_slice(),
            "accepted opacity update: sliver={sliver}, value={value}"
        );
    }
}

// ── RenderAnimatedOpacity ────────────────────────────────────────────────

fn ticking_controller(ms: u64, value: f64) -> AnimationController {
    let controller = AnimationController::builder(Duration::from_millis(ms)).build();
    controller.set_value(value).expect("no build is running");
    controller
}

/// `controller` behind a [`ProxyAnimation<f64>`], whose parent a test can replace. `controller` is an
/// `Arc`-backed shared handle, so the caller's own clone keeps driving the
/// SAME underlying state the proxy wraps (`controller.set_value` after this
/// call is still observed).
fn animation_from(controller: &AnimationController) -> ProxyAnimation<f64> {
    let parent: std::rc::Rc<dyn Animation<f64>> = std::rc::Rc::new(controller.clone());
    ProxyAnimation::new(parent)
}

/// A fade by `opacity`, for a box tree or a sliver tree.
fn fading(
    opacity: ProxyAnimation<f64>,
    always_include_semantics: bool,
) -> Mounted<RenderAnimatedOpacity> {
    Mounted::new(
        RenderAnimatedOpacity::new(Rc::new(opacity))
            .with_always_include_semantics(always_include_semantics),
    )
}

/// What a box answers once its tracks have settled at `at`.
fn settled_at<T: Render<Children = Through>>(
    node: &mut Mounted<T>,
    at: flui_layer::TrackTime,
) -> RenderUpdateImpact {
    flui_rendering::RenderObject::<flui_rendering::protocol::BoxProtocol>::track_settled(node, at)
}

fn harness_animated_opacity_owner_release_releases_its_animation_parent() {
    for sliver in [false, true] {
        let parent = Rc::new(flui_animation::ConstantAnimation::new(0.5));
        let witness = Rc::downgrade(&parent);
        let animation = ProxyAnimation::new(parent);
        let root = if sliver {
            viewport(sliver_node(fading(animation, false)))
        } else {
            box_node(fading(animation, false))
        };
        let run = RenderTester::mount(root)
            .with_size(Size::new(100.0, 100.0))
            .run_frame();
        assert!(
            witness.upgrade().is_some(),
            "mounted animation owns its parent"
        );
        drop(run);
        assert!(
            witness.upgrade().is_none(),
            "released tree retains its animation: sliver={sliver}"
        );
    }
}

fn harness_animated_opacity_paint_alpha_tracks_controller_value_at_0_partial_255() {
    for value in [0.0, 1e-17, 0.0025, 0.005, 0.5, 1.0 - f64::EPSILON, 1.0] {
        let expect_layer = value > 0.0 && value < 1.0;
        let controller = ticking_controller(100, value);
        let mut run = RenderTester::mount(
            box_node(fading(animation_from(&controller), false))
                .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
        )
        .with_constraints(loose(200.0))
        .run_frame();

        assert_eq!(
            run.paint().opacities(),
            expect_layer.then_some(value).as_slice()
        );
        assert_eq!(
            run.structure().contains(&"Opacity"),
            expect_layer,
            "opacity={value} must {}emit an OpacityLayer (alpha 0/255 -> \
             no layer): {:?}",
            if expect_layer { "" } else { "NOT " },
            run.structure(),
        );
        for next in [0.0, 0.0025, 0.005, 1.0, 1e-17, 0.0] {
            controller.set_value(next).expect("no build is running");
            run.pump();
            assert_eq!(
                run.paint().opacities(),
                (next > 0.0 && next < 1.0).then_some(next).as_slice()
            );
        }
    }
}

/// A stated fade takes the place of the sample until it rests on it: the layer carries the track
/// over a sample of nothing, a fade turned back patches the layer, a rest away from the sample
/// stays drawn, and the same fade stated again after its rest draws nothing new.
fn harness_animated_opacity_states_its_fade() {
    use flui_layer::{CubicBezier, CubicBezierTrack, MotionTrack, TrackTime};
    use flui_rendering::RenderUpdateImpact as Impact;
    use flui_rendering::testing::RenderReads;
    use flui_rendering::testing::inspect::opacity_alphas_at;

    fn change(
        run: &mut FrameRun,
        of: impl Fn(&mut Mounted<RenderAnimatedOpacity>) -> RenderUpdateImpact,
    ) -> RenderUpdateImpact {
        let id = run
            .only::<Mounted<RenderAnimatedOpacity>>()
            .expect("one")
            .render;
        let impact = Cell::new(RenderUpdateImpact::NONE);
        update_render_object::<Mounted<RenderAnimatedOpacity>>(run.owner_mut(), id, |node| {
            impact.set(of(node));
            impact.get()
        });
        run.pump();
        impact.get()
    }
    let start = TrackTime::from_nanos(2_000_000_000);
    let whole = Duration::from_millis(100);
    let mid = start.saturating_add(whole / 2);
    let fade = |from, to| -> MotionTrack {
        CubicBezierTrack::try_new(CubicBezier::LINEAR, start, whole, from, to)
            .expect("a fade")
            .into()
    };

    let controller = ticking_controller(100, 0.0);
    let opacity = Rc::new(animation_from(&controller));
    let stated = |track| RenderAnimatedOpacity::new(opacity.clone()).with_track(track);
    let mut run = RenderTester::mount(
        box_node(Mounted::new(stated(None))).child(box_node(RenderColoredBox::red(40.0, 40.0))),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    let alphas =
        |run: &FrameRun, at| opacity_alphas_at(run.layer_tree().expect("a painted frame"), at);
    assert_eq!(run.paint().pictures(), 0, "nothing is painted at nothing");

    let out = fade(1.0, 0.0);
    assert_eq!(
        change(&mut run, |node| node.update(&mut stated(Some(out)))),
        Impact::PAINT
    );
    assert_eq!(
        run.paint().pictures(),
        1,
        "the child is drawn on its way out"
    );
    assert!((alphas(&run, mid)[0] - 0.5).abs() < 1e-6);
    assert_eq!(alphas(&run, TrackTime::REST), [0.0]);
    let _ = change(&mut run, |node| {
        assert!(
            !flui_rendering::RenderObject::<flui_rendering::protocol::BoxProtocol>::visits_child_for_semantics(node, 0, Size::ZERO),
            "semantics read the sample, not the fade that is drawn"
        );
        Impact::NONE
    });

    let away = fade(0.5, 0.8);
    assert_eq!(
        change(&mut run, |node| node.update(&mut stated(Some(away)))),
        Impact::COMPOSITED_LAYER_UPDATE
    );
    assert_eq!(alphas(&run, start), [0.5]);
    let settle = |node: &mut Mounted<RenderAnimatedOpacity>| settled_at(node, TrackTime::REST);
    assert_eq!(
        change(&mut run, settle),
        Impact::NONE,
        "a rest the sample does not hold stays drawn"
    );

    let _ = change(&mut run, |node| node.update(&mut stated(Some(out))));
    assert_eq!(
        change(&mut run, |node| settled_at(node, mid)),
        Impact::NONE,
        "still on its way"
    );
    assert_eq!(change(&mut run, settle), Impact::PAINT);
    assert_eq!(run.paint().pictures(), 0, "gone at rest");
    assert_eq!(
        change(&mut run, |node| node.update(&mut stated(Some(out)))),
        Impact::NONE,
        "the settled fade stated again"
    );
    assert_eq!(
        change(&mut run, |node| node.update(&mut stated(None))),
        Impact::NONE,
        "the settled fade taken back"
    );
    assert_eq!(run.paint().pictures(), 0);
}

/// A blur follows its animation by layer updates, a refused value keeps the last one, and the
/// child is laid out and hit where it is. A stated track takes the place of the sample until it
/// rests on it; a rest away from the sample stays drawn, and the same track stated again after its
/// rest, or taken back, changes nothing. The boundary is painted as a motion starts and as it rests
/// where the strongest blur of the motion is on another step of its reach, else never.
fn harness_animated_blur_states_its_sample_and_its_track() {
    use flui_layer::{CubicBezier, CubicBezierTrack, MotionTrack, TrackTime};
    use flui_painting::paint::{FilterLength, ImageFilter};
    use flui_rendering::RenderUpdateImpact as Impact;
    use flui_rendering::testing::RenderReads;
    use flui_rendering::testing::inspect::image_filters_at;

    fn change(
        run: &mut FrameRun,
        of: impl Fn(&mut Mounted<RenderAnimatedBlur>) -> RenderUpdateImpact,
    ) -> RenderUpdateImpact {
        let id = run
            .only::<Mounted<RenderAnimatedBlur>>()
            .expect("one")
            .render;
        let impact = Cell::new(RenderUpdateImpact::NONE);
        update_render_object::<Mounted<RenderAnimatedBlur>>(run.owner_mut(), id, |node| {
            impact.set(of(node));
            impact.get()
        });
        run.pump();
        impact.get()
    }
    let blur = |sigma| ImageFilter::blur(FilterLength::new(sigma));
    let start = TrackTime::from_nanos(2_000_000_000);
    let whole = Duration::from_millis(100);
    let track = |from, to| -> MotionTrack {
        CubicBezierTrack::try_new(CubicBezier::LINEAR, start, whole, from, to)
            .expect("a track")
            .into()
    };

    let controller = AnimationController::builder(Duration::from_millis(100))
        .bounds(flui_animation::ValueRange::try_new(-100.0, 100.0).expect("a range"))
        .build();
    controller.set_value(3.0).expect("no build is running");
    let sigma = Rc::new(animation_from(&controller));
    let stated = |track| RenderAnimatedBlur::new(sigma.clone()).with_track(track);
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderFlex::row())).child(
            box_node(Mounted::new(RenderRepaintBoundary)).child(
                box_node(Mounted::new(stated(None)))
                    .label("blur")
                    .child(box_node(RenderColoredBox::red(40.0, 30.0)).label("child")),
            ),
        ),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    let filters =
        |run: &FrameRun, at| image_filters_at(run.layer_tree().expect("a painted frame"), at);
    assert_eq!(run.box_geometry(run.id("blur")), Size::new(40.0, 30.0));
    assert_eq!(filters(&run, start), [blur(3.0)]);
    for (sigma, shown) in [(12.0, 12.0), (-1.0, 0.0), (5.0, 5.0)] {
        controller.set_value(sigma).expect("no build is running");
        run.pump();
        assert_eq!(filters(&run, start), [blur(shown)], "a sample of {sigma}");
    }

    sigma.set_parent(Rc::new(flui_animation::ConstantAnimation::new(f64::NAN)));
    run.pump();
    let kept = run.read(run.id("blur"), |blur: &Mounted<RenderAnimatedBlur>| {
        blur.configuration().sigma()
    });
    assert_eq!(
        kept.expect("mounted"),
        5.0,
        "a refused value keeps the last"
    );
    sigma.set_parent(Rc::new(controller));
    let unread = RenderTester::mount(
        box_node(Mounted::new(RenderAnimatedBlur::new(Rc::new(held(
            f64::NAN,
        )))))
        .child(box_node(RenderColoredBox::red(40.0, 30.0))),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    assert_eq!(filters(&unread, start), [blur(0.0)], "none was usable yet");
    let child = run.id("child");
    assert!(run.hit(39.0, 29.0).contains(&child));
    assert!(!run.hit(41.0, 29.0).contains(&child), "the halo is not hit");

    // Twelve reaches 60 units along each axis, five and six on the step below it.
    let clears = track(12.0, 5.0);
    let painted = |run: &FrameRun| run.owner().counters().nodes_painted;
    let before = painted(&run);
    assert_eq!(
        change(&mut run, |node| node.update(&mut stated(Some(clears)))),
        Impact::COMPOSITED_LAYER_UPDATE
    );
    let started = painted(&run);
    assert!(started > before, "the paint holds for the strongest blur");
    assert_eq!(filters(&run, start), [blur(12.0)]);
    assert_eq!(
        filters(&run, start.saturating_add(whole / 2)),
        [blur(8.5)],
        "the layer carries the track"
    );
    let settle = |node: &mut Mounted<RenderAnimatedBlur>| settled_at(node, TrackTime::REST);
    assert_eq!(
        change(&mut run, |node| settled_at(node, start)),
        Impact::NONE,
        "still on its way"
    );
    assert_eq!(painted(&run), started);
    assert_eq!(change(&mut run, settle), Impact::COMPOSITED_LAYER_UPDATE);
    let rested = painted(&run);
    assert!(rested > started, "the paint holds for the sample again");
    assert_eq!(filters(&run, start), [blur(5.0)], "the sample alone");
    assert_eq!(
        change(&mut run, |node| node.update(&mut stated(Some(clears)))),
        Impact::NONE,
        "the settled track stated again"
    );
    assert_eq!(
        change(&mut run, |node| node.update(&mut stated(None))),
        Impact::NONE,
        "the settled track taken back"
    );
    let near = track(6.0, 5.0);
    for track in [Some(near), None] {
        let _ = change(&mut run, |node| node.update(&mut stated(track)));
        assert_eq!(painted(&run), rested, "a motion inside one step");
    }

    let away = track(5.0, 9.0);
    let _ = change(&mut run, |node| node.update(&mut stated(Some(away))));
    assert_eq!(filters(&run, TrackTime::REST), [blur(9.0)]);
    assert_eq!(
        change(&mut run, settle),
        Impact::NONE,
        "a rest the sample does not hold stays drawn"
    );
}

/// The value `of` makes of a number.
#[derive(Clone, Debug)]
struct Made<V>(fn(f64) -> V);

impl<V: Clone + 'static> flui_animation::Animatable for Made<V> {
    type Value = V;

    fn transform(&self, t: f64) -> V {
        (self.0)(t)
    }
}

/// A clip follows its animation, or a track in its place until it rests, by updates of the layer
/// and of what semantics is hidden; a value that is not finite is not taken, and what is cut off is
/// not hit unless the clip cuts nothing.
fn harness_animated_clip_states_its_sample_and_its_track() {
    use flui_animation::Animatable as _;
    use flui_foundation::geometry::{Corners, EdgeInsets, Edges, RRect};
    use flui_layer::{ClipMotion, CubicBezier, CubicBezierTrack, LayerTree, TrackTime};
    use flui_objects::{AnimatedClipShape, InsetClip, RenderAnimatedClip};
    use flui_rendering::RenderUpdateImpact as Impact;
    use flui_rendering::testing::inspect::{clip_rrects_at, clip_superellipses_at};

    fn check<S: AnimatedClipShape>(
        cut_by: fn(Rc<dyn Animation<InsetClip>>, Clip) -> RenderAnimatedClip<S>,
        shown: fn(&LayerTree, TrackTime) -> Vec<S>,
    ) {
        fn change<S: AnimatedClipShape>(
            run: &mut FrameRun,
            of: impl FnOnce(&mut Mounted<RenderAnimatedClip<S>>) -> Impact,
        ) -> Impact {
            let id = run.id("clip");
            let impact = Cell::new(Impact::NONE);
            update_render_object::<Mounted<RenderAnimatedClip<S>>>(run.owner_mut(), id, |node| {
                impact.set(of(node));
                impact.get()
            });
            run.pump();
            impact.get()
        }
        let layer = Impact::COMPOSITED_LAYER_UPDATE;
        let start = TrackTime::from_nanos(2_000_000_000);
        let whole = Duration::from_millis(100);
        // The value moves the lower side as far in as the corners are round.
        let card = |by| {
            let rect = Rect::from_xywh(0.0, 0.0, 40.0, 30.0 - by);
            S::like(RRect::from_rect_circular(rect, by))
        };
        let moved = |from, to| {
            let track = |from, to| {
                CubicBezierTrack::try_new(CubicBezier::LINEAR, start, whole, from, to)
                    .expect("a track")
                    .into()
            };
            let still = track(0.0, 0.0);
            let insets = Edges::new(still, still, track(from, to), still);
            Some(ClipMotion::new(insets, Corners::all(track(from, to))))
        };
        let controller = AnimationController::builder(whole)
            .bounds(flui_animation::ValueRange::try_new(-100.0, 100.0).expect("a range"))
            .build();
        controller.set_value(10.0).expect("no build is running");
        let value = Made(|by| InsetClip {
            insets: EdgeInsets::new(0.0, 0.0, by, 0.0),
            radii: Corners::all(by),
        });
        let value: Rc<dyn Animation<InsetClip>> =
            Rc::new(value.animate(Rc::new(controller.clone())));
        let stated = |track, behavior| cut_by(Rc::clone(&value), behavior).with_track(track);
        let mut run = RenderTester::mount(
            box_node(Mounted::new(RenderFlex::row())).child(
                box_node(Mounted::new(RenderRepaintBoundary)).child(
                    box_node(Mounted::new(stated(None, Clip::AntiAlias)))
                        .label("clip")
                        .child(box_node(RenderColoredBox::red(40.0, 30.0)).label("child")),
                ),
            ),
        )
        .with_constraints(loose(200.0))
        .run_frame();
        let shapes = |run: &FrameRun, at| shown(run.layer_tree().expect("a painted frame"), at);
        let child = run.id("child");
        assert_eq!(run.box_geometry(run.id("clip")), Size::new(40.0, 30.0));
        assert_eq!(shapes(&run, start), [card(10.0)]);
        assert!(!run.hit(1.0, 1.0).contains(&child), "cut off");
        assert!(run.hit(20.0, 1.0).contains(&child));
        assert!(!run.hit(41.0, 15.0).contains(&child));
        assert!(
            !run.hit(20.0, 25.0).contains(&child),
            "under the lower side"
        );
        for (radius, drawn) in [(-4.0, 0.0), (5.0, 5.0)] {
            controller.set_value(radius).expect("no build is running");
            run.pump();
            assert_eq!(shapes(&run, start), [card(drawn)], "a sample of {radius}");
        }

        let cut = |track, behavior| {
            let mut next = stated(track, behavior);
            move |node: &mut Mounted<RenderAnimatedClip<S>>| node.update(&mut next)
        };
        assert_eq!(
            change(&mut run, cut(None, Clip::None)),
            layer | Impact::SEMANTICS
        );
        assert!(run.hit(0.0, 0.0).contains(&child), "nothing is cut");
        assert_eq!(
            change(&mut run, cut(None, Clip::HardEdge)),
            layer | Impact::SEMANTICS
        );
        assert_eq!(change(&mut run, cut(None, Clip::AntiAlias)), layer);
        assert_eq!(change(&mut run, cut(None, Clip::AntiAlias)), Impact::NONE);

        let closes = moved(15.0, 5.0);
        let state = |track: &Option<ClipMotion>| cut(track.clone(), Clip::AntiAlias);
        assert_eq!(change(&mut run, state(&closes)), layer);
        let half = start.saturating_add(whole / 2);
        assert_eq!(
            shapes(&run, half),
            [card(10.0)],
            "the layer carries the track"
        );
        assert!(
            run.hit(1.6, 1.6).contains(&child),
            "a hit meets the shape at rest"
        );
        let _ = change(&mut run, cut(closes.clone(), Clip::None));
        assert_eq!(shapes(&run, half), [card(5.0)], "nothing to move");
        let _ = change(&mut run, cut(closes.clone(), Clip::AntiAlias));
        assert_eq!(shapes(&run, half), [card(10.0)], "the same motion");
        assert_eq!(
            change::<S>(&mut run, |node| settled_at(node, start)),
            Impact::NONE
        );
        assert_eq!(
            run.owner_mut().settle_tracks(start.saturating_add(whole)),
            1
        );
        run.pump();
        assert_eq!(shapes(&run, start), [card(5.0)], "the sample at rest");
        assert_eq!(
            change(&mut run, state(&closes)),
            Impact::NONE,
            "the settled track stated again"
        );

        let elsewhere = change(&mut run, state(&moved(5.0, 12.0)));
        assert_eq!(elsewhere, layer | Impact::SEMANTICS);
        assert!(
            !run.hit(20.0, 20.0).contains(&child),
            "a hit meets the side at rest"
        );
        assert_eq!(
            change::<S>(&mut run, |node| settled_at(node, TrackTime::REST)),
            Impact::NONE,
            "a track that rests at another shape stays"
        );
        let told = Cell::new(None);
        let _ = change::<S>(&mut run, |node| {
            let node = &*node;
            told.set(flui_rendering::RenderObject::<
                flui_rendering::protocol::BoxProtocol,
            >::describe_approximate_paint_clip(
                node, 0, Size::new(40.0, 30.0)
            ));
            Impact::NONE
        });
        assert_eq!(
            told.get(),
            Some(Rect::from_xywh(0.0, 0.0, 40.0, 18.0)),
            "semantics hide what the shape at rest cuts off"
        );
        assert_eq!(change(&mut run, state(&None)), layer | Impact::SEMANTICS);
        assert!(run.hit(20.0, 20.0).contains(&child));
        assert_eq!(shapes(&run, TrackTime::REST), [card(5.0)]);

        for (lower, radius, impact) in [(5.0, 9.0, layer), (8.0, 9.0, layer | Impact::SEMANTICS)] {
            let value = InsetClip {
                insets: EdgeInsets::new(0.0, 0.0, lower, 0.0),
                radii: Corners::all(radius),
            };
            let value = Rc::new(flui_animation::ConstantAnimation::new(value));
            let mut next = cut_by(value, Clip::AntiAlias);
            let marked = change(&mut run, |node| node.update(&mut next));
            assert_eq!(marked, impact, "to {lower} and {radius}");
        }
    }
    check(RenderAnimatedClipRRect::new, clip_rrects_at);
    check(RenderAnimatedClipRSuperellipse::new, clip_superellipses_at);
}

/// Ink that grows and fades is recorded once and shown where its tracks stand, inside a clip that
/// stands still, from the origin of the box whatever the painter left on the canvas; at rest, and
/// at once in a bounded drawing, it is drawn as it rests, and ink that rests at no alpha not at
/// all.
///
/// The clip stands inside the fades, where the engine multiplies their alpha into the ink and takes
/// no target.
///
/// Red-check: draw the ink that rests at no alpha in `CustomPaintContext::draw_in_motion`, and a
/// circle stays; put its clip outside the fades in `InkMotion::scopes`, and the order of the
/// layers is another.
/// ```diff
/// /crates/flui-rendering/src/delegates/custom_paint_context.rs
/// -        if alpha <= 0.0 {
/// +        if false {
/// ```
/// ```diff
/// /crates/flui-rendering/src/delegates/ink_motion.rs
/// -        fades.chain(clip).chain(moves)
/// +        clip.into_iter().chain(fades).chain(moves)
/// ```
fn harness_custom_paint_moves_ink_by_the_tracks_of_a_motion() {
    use flui_layer::testing::inspect::structure;
    use flui_layer::{CubicBezier, CubicBezierTrack, SceneVersion, TrackTime, TransformTrack};
    use flui_rendering::delegates::InkMotion;
    use flui_rendering::testing::frame::shown_commands;

    const BOX: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 20.0, 20.0);

    #[derive(Debug)]
    struct Wave {
        motion: InkMotion,
        bounded: bool,
    }
    impl CustomPainter for Wave {
        fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
            let ink = |canvas: &mut Canvas| {
                canvas.draw_circle(Point::new(10.0, 10.0), 8.0, &Paint::fill(Color::RED));
                canvas.translate(7.0, 0.0);
            };
            if self.bounded {
                ctx.draw_within(BOX, |ctx| ctx.draw_in_motion(&self.motion, ink));
            } else {
                ctx.canvas().translate(5.0, 0.0);
                ctx.draw_in_motion(&self.motion, ink);
                // Nothing of the above is left for what the painter draws next.
                ctx.canvas().draw_rect(BOX, &Paint::fill(Color::RED));
            }
        }
        fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
            false
        }
    }

    let start = TrackTime::from_nanos(2_000_000_000);
    let whole = Duration::from_millis(100);
    let way = |from, to| {
        CubicBezierTrack::try_new(CubicBezier::LINEAR, start, whole, from, to).expect("a track")
    };
    let (half, end) = (start.saturating_add(whole / 2), start.saturating_add(whole));
    let motion = |alpha: f64| {
        InkMotion::new()
            .clipped(flui_foundation::geometry::RRect::from_rect_circular(
                BOX, 4.0,
            ))
            .transformed(TransformTrack::scale(
                way(0.5, 1.0).into(),
                Point::new(10.0, 10.0),
            ))
            .faded(way(0.0, 1.0).into())
            .faded(way(1.0, alpha).into())
    };
    let mount = |motion: InkMotion, bounded: bool| {
        let wave = Wave { motion, bounded };
        let object = custom_paint(Some(Rc::new(wave)), None, Size::new(20.0, 20.0));
        RenderTester::mount(box_node(Mounted::new(RenderRepaintBoundary)).child(box_node(object)))
            .with_constraints(loose(200.0))
            .run_frame()
    };
    // Where the circle stands, its alpha by the layers above it and what their clip leaves.
    let shown = |run: &FrameRun, at: TrackTime| {
        let version = SceneVersion::from_tree(run.layer_tree().expect("a painted frame"));
        shown_commands(&version, version.root(), at, |_| true)
            .into_iter()
            .filter_map(|shown| match shown.command.op {
                DrawOp::Circle { center, radius, .. } => {
                    let bounds =
                        Rect::from_center_size(center, Size::new(2.0 * radius, 2.0 * radius));
                    let bounds = shown.command.transform.transform_rect(&bounds);
                    Some((bounds, shown.opacity, shown.clip))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let circle = |radius: f64| {
        Rect::from_center_size(
            Point::new(10.0, 10.0),
            Size::new(2.0 * radius, 2.0 * radius),
        )
    };

    // Where the rectangle after the ink stands, and the groups the canvas opens.
    let after = |run: &FrameRun| {
        let list = run.draw_list();
        let rects: Vec<_> = list.rects().into_iter().map(|(rect, _)| rect).collect();
        assert_eq!(rects, [BOX]);
        list.count(|op| matches!(op, DrawOp::SaveLayer { .. }))
    };

    for alpha in [0.0, 0.5, 1.0] {
        let mut run = mount(motion(alpha), false);
        assert_eq!(after(&run), 0);
        let faded = 0.5 * f64::midpoint(1.0, alpha);
        assert_eq!(shown(&run, start), [(circle(4.0), 0.0, Some(BOX))]);
        assert_eq!(shown(&run, half), [(circle(6.0), faded, Some(BOX))]);
        let order: Vec<_> = structure(run.layer_tree().expect("a painted frame"))
            .into_iter()
            .filter(|kind| ["Opacity", "ClipRRect", "Transform"].contains(kind))
            .collect();
        assert_eq!(order, ["Opacity", "Opacity", "ClipRRect", "Transform"]);
        assert_eq!(run.owner_mut().settle_tracks(end), 1);
        run.pump();
        // At rest the clip is a command of the painter's own chunk.
        let rests: &[_] = if alpha > 0.0 {
            &[(circle(8.0), 1.0, None)]
        } else {
            &[]
        };
        assert_eq!(shown(&run, end), rests, "to {alpha}");
        assert_eq!(run.draw_list().clips(), rests.len());
        assert_eq!(after(&run), usize::from(alpha == 0.5), "a group at {alpha}");

        assert_eq!(
            shown(&mount(motion(alpha), true), start),
            rests,
            "bounded, to {alpha}"
        );
    }

    // Without a track there is nothing to move: the ink is drawn at once, apart all the same.
    let run = mount(InkMotion::new(), false);
    assert_eq!(shown(&run, start), [(circle(8.0), 1.0, None)]);
    assert_eq!(after(&run), 0);
}

/// A painter's ink follows a track until it rests, from the origin of the box whatever transform
/// the painter left; then the painter is told and draws in the resting colour, though it states the
/// same track. Where a painter panics as it is told, the other is told and both paint again. A
/// bounded drawing and a canvas apart from a scene take the resting colour at once.
///
/// Red-check: leave the report out of a paint, and the tint stays.
/// ```diff
/// src/painter_part.rs
/// -            CustomPaintContext::paint_with(ctx, part.painter.as_ref(), self.settled, language);
/// +            CustomPaintContext::paint_with(ctx, part.painter.as_ref(), None, language);
/// ```
/// Red-check: take the save and the restore out of `CustomPaintContext::draw_apart`, and the ink
/// after the settled one stands at 5.
/// ```diff
/// /crates/flui-rendering/src/delegates/custom_paint_context.rs
/// -        canvas.save();
///          let count = canvas.save_count();
/// @@
///              count,
///              "a painter must pair every canvas.save()/save_layer() with a matching restore() \
///               before it ends drawing apart",
///          );
/// -        canvas.restore();
/// ```
/// Red-check: leave out the mark a panic would lose, and the painters are not painted again.
/// ```diff
/// /crates/flui-rendering/src/layout/mounted.rs
/// -        if sampling.failure.is_held() {
/// +        if false {
/// ```
fn harness_custom_paint_states_the_track_of_a_painters_colour() {
    use flui_layer::testing::inspect::tints_at;
    use flui_layer::{ColorTrack, CubicBezier, CubicBezierTrack, TrackTime};

    const INK: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 10.0, 10.0);

    type Told = Rc<std::cell::RefCell<Vec<TrackTime>>>;
    #[derive(Debug)]
    struct Lamp {
        track: ColorTrack,
        bounded: bool,
        told: Told,
        fails: bool,
    }
    impl CustomPainter for Lamp {
        fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
            let ink = |canvas: &mut Canvas, color| canvas.draw_rect(INK, &Paint::fill(color));
            if self.bounded {
                ctx.draw_within(INK, |ctx| ctx.draw_in_moving_color(&self.track, ink));
            } else {
                ctx.canvas().translate(5.0, 0.0);
                ctx.draw_in_moving_color(&self.track, |canvas, color| {
                    ink(canvas, color);
                    canvas.translate(5.0, 0.0);
                });
                // Nothing of the above is left for what the painter draws next.
                ctx.canvas().draw_rect(INK, &Paint::fill(Color::RED));
            }
        }
        fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
            false
        }
        fn motion_settled(&self, at: TrackTime) {
            self.told.borrow_mut().push(at);
            assert!(!self.fails, "a painter fails as it is told");
        }
    }

    let start = TrackTime::from_nanos(2_000_000_000);
    let whole = Duration::from_millis(100);
    let way = |from, to| {
        CubicBezierTrack::try_new(CubicBezier::LINEAR, start, whole, from, to)
            .expect("a track")
            .into()
    };
    let dims = ColorTrack::new([way(1.0, 0.0), way(0.0, 0.0), way(0.0, 0.0), way(1.0, 1.0)]);
    let (half, end) = (start.saturating_add(whole / 2), start.saturating_add(whole));
    let lamp = |bounded, fails, told: &Told| {
        Rc::new(Lamp {
            track: dims.clone(),
            bounded,
            told: Rc::clone(told),
            fails,
        })
    };
    let mount = |bounded: bool, fails: bool| {
        let told = Told::default();
        let object = custom_paint(
            Some(lamp(bounded, fails, &told)),
            Some(lamp(bounded, false, &told)),
            Size::new(20.0, 20.0),
        );
        let run = RenderTester::mount(
            box_node(Mounted::new(RenderRepaintBoundary)).child(box_node(object).label("lamps")),
        )
        .with_constraints(loose(200.0))
        .run_frame();
        (run, told)
    };
    let tints = |run: &FrameRun| tints_at(run.layer_tree().expect("a painted frame"), half);
    let ink = |run: &FrameRun| {
        (run.draw_list().iter())
            .filter_map(|command| match &command.op {
                DrawOp::Rect { rect, paint } => {
                    let shown = command.transform.transform_rect(rect);
                    Some((shown.left(), paint.color))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    for fails in [false, true] {
        let (mut run, told) = mount(false, fails);
        assert_eq!(tints(&run), [dims.color_at(half); 2]);
        let beside = |ink| [(0.0, ink), (0.0, Color::RED), (0.0, ink), (0.0, Color::RED)];
        assert_eq!(ink(&run), beside(Color::WHITE));
        assert_eq!(run.owner_mut().settle_tracks(half), 0, "on its way");
        let settled = flui_foundation::panic::catch(|| run.owner_mut().settle_tracks(end));
        assert_eq!(settled.is_err(), fails);
        assert_eq!(*told.borrow(), [end; 2]);
        run.pump();
        assert_eq!(tints(&run), [], "the colour alone");
        assert_eq!(ink(&run), beside(Color::BLACK));
        assert_eq!(run.owner_mut().settle_tracks(end), 0, "told once");

        // A painter in its place takes the report over, and its track is not stated again.
        let root = run.id("lamps");
        show_painters(&mut run, root, Some(lamp(false, false, &told)), None);
        assert!(run.pump().painted);
        assert_eq!(tints(&run), [], "at rest behind the new painter");
        // So does one that comes where there was none.
        for painter in [None, Some(lamp(false, false, &told))] {
            show_painters(
                &mut run,
                root,
                painter.map(|painter| painter as Rc<dyn CustomPainter>),
                None,
            );
            assert!(run.pump().painted);
        }
        assert_eq!(tints(&run), [], "at rest where no painter was");
    }

    let (run, _) = mount(true, false);
    assert_eq!(tints(&run), []);
    assert_eq!(ink(&run), [(0.0, Color::BLACK); 2]);
}

/// The colour of a container follows a track in its place until it rests, through two paints, one
/// that states it and one that takes it off; without a colour there is nothing to draw it on.
fn harness_container_states_the_track_of_its_colour() {
    use flui_layer::{ColorTrack, CubicBezier, CubicBezierTrack, Layer, TrackTime};
    use flui_rendering::RenderUpdateImpact as Impact;

    fn change(run: &mut FrameRun, of: impl Fn(RenderContainer) -> RenderContainer) -> Impact {
        let id = run.id("container");
        let impact = Cell::new(Impact::NONE);
        update_render_object::<Mounted<RenderContainer>>(run.owner_mut(), id, |node| {
            impact.set(node.update(&mut of(node.configuration().clone())));
            impact.get()
        });
        run.pump();
        impact.get()
    }
    let start = TrackTime::from_nanos(2_000_000_000);
    let whole = Duration::from_millis(100);
    let dims = |from: f64| {
        let way = |from, to| {
            CubicBezierTrack::try_new(CubicBezier::LINEAR, start, whole, from, to)
                .expect("a track")
                .into()
        };
        ColorTrack::new([way(from, 0.0), way(0.0, 0.0), way(0.0, 0.0), way(1.0, 1.0)])
    };
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderFlex::row())).child(
            box_node(Mounted::new(RenderRepaintBoundary)).child(
                box_node(Mounted::new(
                    RenderContainer::new().with_color(Color::BLACK),
                ))
                .label("container")
                .child(box_node(RenderColoredBox::red(40.0, 30.0)).label("child")),
            ),
        ),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    let tints = |run: &FrameRun| {
        let tree = run.layer_tree().expect("a painted frame");
        (tree.iter())
            .filter_map(|(_, node)| match node.layer() {
                Layer::ColorFilter(filter) => filter.track().cloned(),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(tints(&run), []);
    let state = |track: Option<ColorTrack>| {
        move |node: RenderContainer| node.with_color_track(track.clone())
    };
    assert_eq!(change(&mut run, state(Some(dims(1.0)))), Impact::PAINT);
    assert_eq!(tints(&run), [dims(1.0)]);
    assert_eq!(change(&mut run, state(Some(dims(1.0)))), Impact::NONE);
    assert_eq!(
        change(&mut run, |node| node.with_color(None)),
        Impact::PAINT
    );
    assert_eq!(tints(&run), [], "no colour, no ink");
    assert_eq!(change(&mut run, state(Some(dims(0.5)))), Impact::NONE);
    let _ = change(&mut run, |node| node.with_color(Some(Color::BLACK)));
    assert_eq!(tints(&run), [dims(0.5)]);

    let half = start.saturating_add(whole / 2);
    assert_eq!(run.owner_mut().settle_tracks(half), 0, "on its way");
    assert_eq!(
        run.owner_mut().settle_tracks(start.saturating_add(whole)),
        1
    );
    run.pump();
    assert_eq!(tints(&run), [], "the colour alone");
    assert_eq!(
        change(&mut run, state(Some(dims(0.5)))),
        Impact::NONE,
        "the settled track stated again"
    );
    assert_eq!(change(&mut run, state(None)), Impact::NONE);
}

/// Glass follows its animation, or a track in its place until it rests, through paints of its
/// boundary; at zero no backdrop is read but in a group, and the group is the one stated last.
fn harness_animated_backdrop_blur_states_its_sample_and_its_track() {
    use flui_layer::{
        BackdropGroupKey, CubicBezier, CubicBezierTrack, Layer, MotionTrack, TrackTime,
    };
    use flui_painting::paint::{FilterLength, ImageFilter, TileMode};
    use flui_rendering::RenderUpdateImpact as Impact;
    use flui_rendering::testing::inspect::backdrop_filters_at;

    type Glass = RenderAnimatedBackdropBlur;
    fn change(run: &mut FrameRun, of: impl Fn(&mut Mounted<Glass>) -> Impact) -> Impact {
        let id = run.id("glass");
        let impact = Cell::new(Impact::NONE);
        update_render_object::<Mounted<Glass>>(run.owner_mut(), id, |node| {
            impact.set(of(node));
            impact.get()
        });
        run.pump();
        impact.get()
    }
    let blur = |sigma| {
        let sigma = FilterLength::new(sigma);
        ImageFilter::blur_with_tile_mode(sigma, sigma, TileMode::Mirror)
    };
    let start = TrackTime::from_nanos(2_000_000_000);
    let whole = Duration::from_millis(100);
    let controller = AnimationController::builder(whole)
        .bounds(flui_animation::ValueRange::try_new(-100.0, 100.0).expect("a range"))
        .build();
    controller.set_value(3.0).expect("no build is running");
    let sigma = Rc::new(animation_from(&controller));
    let stated = |track: Option<MotionTrack>, group: Option<&BackdropGroupKey>| {
        Glass::new(sigma.clone())
            .with_track(track)
            .with_group(group.cloned())
    };
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderFlex::row())).child(
            box_node(Mounted::new(RenderRepaintBoundary)).child(
                box_node(Mounted::new(stated(None, None)))
                    .label("glass")
                    .child(box_node(RenderColoredBox::red(40.0, 30.0)).label("child")),
            ),
        ),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    let filters =
        |run: &FrameRun, at| backdrop_filters_at(run.layer_tree().expect("a painted frame"), at);
    assert_eq!(run.box_geometry(run.id("glass")), Size::new(40.0, 30.0));
    assert_eq!(filters(&run, start), [blur(3.0)]);
    for (sigma, shown) in [(-1.0, vec![]), (5.0, vec![blur(5.0)]), (0.0, vec![])] {
        controller.set_value(sigma).expect("no build is running");
        run.pump();
        assert_eq!(filters(&run, start), shown, "a sample of {sigma}");
    }
    let child = run.id("child");
    assert!(run.hit(39.0, 29.0).contains(&child));
    assert!(!run.hit(41.0, 29.0).contains(&child));

    let clears = CubicBezierTrack::try_new(CubicBezier::LINEAR, start, whole, 8.0, 0.0);
    let clears = Some(clears.expect("a track").into());
    assert_eq!(
        change(&mut run, |node| node.update(&mut stated(clears, None))),
        Impact::PAINT
    );
    let half = start.saturating_add(whole / 2);
    assert_eq!(
        filters(&run, half),
        [blur(4.0)],
        "the layer carries the track"
    );

    let key = BackdropGroupKey::new();
    let grouped = |node: &mut Mounted<Glass>| node.update(&mut stated(clears, Some(&key)));
    assert_eq!(change(&mut run, grouped), Impact::PAINT);
    let tree = run.layer_tree().expect("a painted frame");
    assert!(tree.iter().any(|(_, node)| match node.layer() {
        Layer::BackdropFilter(glass) => glass.group() == Some(&key),
        _ => false,
    }));
    assert_eq!(change(&mut run, grouped), Impact::NONE, "the same group");

    assert_eq!(
        change(&mut run, |node| settled_at(node, start)),
        Impact::NONE
    );
    assert_eq!(
        run.owner_mut().settle_tracks(start.saturating_add(whole)),
        1
    );
    run.pump();
    assert_eq!(
        filters(&run, start),
        [blur(0.0)],
        "clear at rest, and the group still reads its backdrop here"
    );
    assert_eq!(
        change(&mut run, |node| node.update(&mut stated(clears, None))),
        Impact::PAINT
    );
    assert!(filters(&run, start).is_empty(), "alone, it reads none");
    assert_eq!(
        change(&mut run, |node| node.update(&mut stated(clears, None))),
        Impact::NONE,
        "the settled track stated again"
    );

    let later = start.saturating_add(whole * 2);
    let frosts = CubicBezierTrack::try_new(CubicBezier::LINEAR, later, whole, 0.0, 8.0);
    let frosts = Some(frosts.expect("a track").into());
    assert_eq!(
        change(&mut run, |node| node.update(&mut stated(frosts, None))),
        Impact::PAINT
    );
    assert_eq!(filters(&run, later.saturating_add(whole)), [blur(8.0)]);
    assert_eq!(
        change(&mut run, |node| node.update(&mut stated(None, None))),
        Impact::PAINT
    );
    assert!(
        filters(&run, later.saturating_add(whole)).is_empty(),
        "a track taken off leaves the sample"
    );

    // A motion that never blurs is no track to wait for the rest of.
    let clear = CubicBezierTrack::try_new(CubicBezier::LINEAR, start, whole, -5.0, 0.0);
    let clear = Some(clear.expect("a track").into());
    assert_eq!(
        change(&mut run, |node| node.update(&mut stated(clear, None))),
        Impact::NONE
    );
    controller.set_value(5.0).expect("no build is running");
    run.pump();
    assert_eq!(filters(&run, start), [blur(5.0)]);
}

fn harness_animated_opacity_semantics_follow_accepted_visibility() {
    for sliver in [false, true] {
        for always_include in [false, true] {
            let controller = ticking_controller(100, 0.0);
            let child = annotated(
                RenderSemanticsAnnotations::from_configuration(labelled("Fade content"))
                    .with_container(true),
            )
            .child(box_node(RenderSizedBox::new(Some(40.0), Some(20.0))));
            let opacity = if sliver {
                viewport(
                    sliver_node(fading(animation_from(&controller), always_include))
                        .child(sliver_node(RenderSliverToBoxAdapter::new()).child(child)),
                )
            } else {
                box_node(fading(animation_from(&controller), always_include)).child(child)
            };
            let mut run = RenderTester::mount(opacity)
                .with_size(Size::new(100.0, 100.0))
                .with_semantics_enabled()
                .run_frame();
            for alpha in [0.0, 0.0025, 0.005, 0.0, 1.0, 0.0] {
                controller.set_value(alpha).expect("no build is running");
                run.pump();
                let included = run
                    .owner()
                    .semantics_owner()
                    .expect("semantics enabled")
                    .tree()
                    .iter()
                    .any(|(_, node)| node.label() == Some("Fade content"));
                assert_eq!(
                    included,
                    always_include || alpha > 0.0,
                    "sliver={sliver}, always_include={always_include}, alpha={alpha}"
                );
            }
        }
    }
}

/// The impact of moving a mounted opacity from `(alpha, flag)` to `(alpha, flag)`, with the
/// configuration it holds afterwards checked against the one it was given.
fn opacity_change(from: (f64, bool), to: (f64, bool)) -> flui_rendering::RenderUpdateImpact {
    let of = |(alpha, always)| RenderOpacity::new(alpha).with_always_include_semantics(always);
    let mut mounted = Mounted::new(of(from));
    let impact = mounted.update(&mut of(to));
    let held = mounted.configuration();
    assert_eq!(
        (held.opacity(), held.always_include_semantics()),
        to,
        "{from:?} -> {to:?} is held"
    );
    impact
}

/// Each static opacity change reports what it needs: the flag
/// republishes semantics only when it changes what is visited, and an alpha
/// asks for a paint only when it adds or removes the layer or the subtree.
fn harness_static_opacity_changes_report_their_exact_impact() {
    use flui_rendering::RenderUpdateImpact as Impact;
    // (alpha, flag before, flag after, impact of the flag change)
    let flag_cases = [
        (0.0, false, true, Impact::SEMANTICS),
        (0.0, true, false, Impact::SEMANTICS),
        (0.5, false, true, Impact::NONE),
        (1.0, true, false, Impact::NONE),
        (0.0, true, true, Impact::NONE),
    ];
    for (alpha, before, after, expected) in flag_cases {
        assert_eq!(
            opacity_change((alpha, before), (alpha, after)),
            expected,
            "alpha={alpha}, flag {before}->{after}"
        );
    }
    // Between the ends only the layer changes; at 0 there is no subtree and at 1 no layer.
    let layer = Impact::COMPOSITED_LAYER_UPDATE;
    for (from, to, expected) in [
        (0.5, 0.5, Impact::NONE),
        (0.25, 0.5, layer),
        (0.5, 1.0, layer | Impact::PAINT),
        (1.0, 0.5, layer | Impact::PAINT),
        (0.5, 0.0, layer | Impact::PAINT | Impact::SEMANTICS),
        (0.0, 0.5, layer | Impact::PAINT | Impact::SEMANTICS),
        (0.0, 1.0, layer | Impact::PAINT | Impact::SEMANTICS),
        (1.0, 0.0, layer | Impact::PAINT | Impact::SEMANTICS),
    ] {
        assert_eq!(
            opacity_change((from, false), (to, false)),
            expected,
            "{from}->{to}"
        );
    }
    // An opacity crossing zero republishes semantics only without the flag.
    for always in [false, true] {
        assert_eq!(
            opacity_change((0.0, always), (1.0, always)).needs_semantics_update(),
            !always,
            "0->1, flag={always}"
        );
    }
}

/// Every pair of configurations over a hidden, two translucent and an opaque alpha and both
/// values of the flag: the impact is the alpha's change judged under the flag held before, then
/// the flag's change judged at the alpha held after.
///
/// Fails if one of the 64 changes asks for more or for less.
fn harness_static_opacity_impact_holds_for_every_pair_of_configurations() {
    use flui_rendering::RenderUpdateImpact as Impact;
    const NONE: Impact = Impact::NONE;
    const SEM: Impact = Impact::SEMANTICS;
    const LAYER: Impact = Impact::COMPOSITED_LAYER_UPDATE;
    let repaint = LAYER | Impact::PAINT;
    let appear = repaint | SEM;

    // (alphas before, alphas after, the impact per (flag before, flag after)):
    // off to off, off to on, on to off, on to on.
    let table: [(&[f64], &[f64], [Impact; 4]); 6] = [
        (&[0.0], &[0.0], [NONE, SEM, SEM, NONE]),
        (&[0.0], &[0.3, 0.7, 1.0], [appear, appear, repaint, repaint]),
        (&[0.3, 0.7, 1.0], &[0.0], [appear, appear, appear, repaint]),
        (&[0.3, 0.7], &[1.0], [repaint; 4]),
        (&[1.0], &[0.3, 0.7], [repaint; 4]),
        // A pair of equal alphas in this row asks for nothing.
        (&[0.3, 0.7], &[0.3, 0.7], [LAYER; 4]),
    ];
    let mut checked = 0;
    for (before, after, impacts) in table {
        for (&from, &to) in before
            .iter()
            .flat_map(|from| after.iter().map(move |to| (from, to)))
        {
            let flags = [(false, false), (false, true), (true, false), (true, true)];
            for ((was, is), changed) in flags.into_iter().zip(impacts) {
                let expected = if from == to && from > 0.0 {
                    NONE
                } else {
                    changed
                };
                assert_eq!(
                    opacity_change((from, was), (to, is)),
                    expected,
                    "({from}, {was}) -> ({to}, {is})"
                );
                checked += 1;
            }
        }
    }
    for (was, is) in [(false, false), (false, true), (true, false), (true, true)] {
        assert_eq!(
            opacity_change((1.0, was), (1.0, is)),
            NONE,
            "(1, {was}) -> (1, {is})"
        );
        checked += 1;
    }
    assert_eq!(checked, 64, "every pair is checked once");
}

/// Hands the wrapper at `id` its next configuration, as an element's update does.
fn configure<T: Render>(run: &mut FrameRun, id: flui_foundation::RenderId, mut next: T) {
    update_render_object::<Mounted<T>>(run.owner_mut(), id, |held| held.update(&mut next));
}

fn harness_static_opacity_visibility_controls_semantics_and_actions() {
    use flui_semantics::{
        AccessibilityNodeId, ActionCall, SemanticsAction, SemanticsActionRequest,
    };
    let mut failures = Vec::new();
    for sliver in [false, true] {
        for always in [false, true] {
            let mut config = labelled("Static fade content");
            config.set_role(SemanticsRole::Button);
            config.add_action(SemanticsAction::Click, SemanticsActionHandler::new(|_| {}));
            let child = annotated(
                RenderSemanticsAnnotations::from_configuration(config).with_container(true),
            )
            .label("content")
            .child(box_node(RenderColoredBox::red(40.0, 20.0)).label("leaf"));
            let at = |alpha| RenderOpacity::new(alpha).with_always_include_semantics(always);
            let opacity = Mounted::new(at(0.0));
            let spec = if sliver {
                viewport(
                    sliver_node(opacity)
                        .label("opacity")
                        .child(sliver_node(RenderSliverToBoxAdapter::new()).child(child)),
                )
            } else {
                box_node(opacity).label("opacity").child(child)
            };
            let mut run = RenderTester::mount(spec)
                .with_size(Size::new(100.0, 100.0))
                .with_semantics_enabled()
                .run_frame();
            let target = AccessibilityNodeId::from(run.id("content"));
            for alpha in [0.0, 0.0025, 1.0, 0.0, 0.5, 0.0] {
                let id = run.id("opacity");
                configure(&mut run, id, at(alpha));
                run.pump();
                let owner = run.owner().semantics_owner().unwrap();
                let included = owner
                    .tree()
                    .iter()
                    .any(|(_, node)| node.label() == Some("Static fade content"));
                let actionable = owner
                    .resolve_action(SemanticsActionRequest::new(target, ActionCall::click()))
                    .is_ok();
                let expected = always || alpha > 0.0;
                if included != expected || actionable != expected {
                    failures.push((sliver, always, alpha, included, actionable));
                }
                if !sliver {
                    assert_eq!(
                        run.hit_first(1.0, 1.0),
                        Some(run.id("leaf")),
                        "opacity preserves pointer hit-testing even at zero"
                    );
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "static opacity semantics (sliver, always include, alpha, included, actionable): {failures:?}"
    );
}

fn harness_sliver_offstage_removes_hidden_semantics_and_stale_actions() {
    use flui_semantics::{
        AccessibilityNodeId, ActionCall, SemanticsAction, SemanticsActionRequest,
    };
    let mut config = labelled("Offstage sliver content");
    config.set_role(SemanticsRole::Button);
    config.add_action(SemanticsAction::Click, SemanticsActionHandler::new(|_| {}));
    let mut run = RenderTester::mount(viewport(
        sliver_node(Mounted::new(RenderOffstage::hidden()))
            .label("offstage")
            .child(
                sliver_node(RenderSliverToBoxAdapter::new()).child(
                    annotated(
                        RenderSemanticsAnnotations::from_configuration(config).with_container(true),
                    )
                    .label("content")
                    .child(box_node(RenderSizedBox::fixed(40.0, 20.0))),
                ),
            ),
    ))
    .with_size(Size::new(100.0, 100.0))
    .with_semantics_enabled()
    .run_frame();
    let target = AccessibilityNodeId::from(run.id("content"));
    let mut failures = Vec::new();
    for offstage in [true, false, true, false, true] {
        let id = run.id("offstage");
        configure(&mut run, id, RenderOffstage::new(offstage));
        run.pump();
        let owner = run.owner().semantics_owner().unwrap();
        let included = owner
            .tree()
            .iter()
            .any(|(_, node)| node.label() == Some("Offstage sliver content"));
        let actionable = owner
            .resolve_action(SemanticsActionRequest::new(target, ActionCall::click()))
            .is_ok();
        if included == offstage || actionable == offstage {
            failures.push((offstage, included, actionable));
        }
    }
    assert!(
        failures.is_empty(),
        "sliver offstage semantics (offstage, included, actionable): {failures:?}"
    );
}

fn harness_animated_opacity_completion_survives_dirty_backpressure() {
    exercise_opacity_completion(false, false);
}

fn harness_animated_opacity_completion_survives_wake_failure() {
    exercise_opacity_completion(true, false);
}

fn harness_sliver_animated_opacity_completion_survives_dirty_backpressure() {
    exercise_opacity_completion(false, true);
}

fn harness_sliver_animated_opacity_completion_survives_wake_failure() {
    exercise_opacity_completion(true, true);
}

fn exercise_opacity_completion(wake_failure: bool, sliver: bool) {
    for reverse in [false, true] {
        let controller = ticking_controller(100, 0.5);
        let content = annotated(
            RenderSemanticsAnnotations::from_configuration(labelled("Completing fade"))
                .with_container(true),
        )
        .child(box_node(RenderColoredBox::red(100.0, 40.0)));
        let opacity = if sliver {
            box_node(Mounted::new(RenderConstrainedBox::new(
                BoxConstraints::tight(Size::new(100.0, 100.0)),
            )))
            .child(viewport(
                sliver_node(fading(animation_from(&controller), false))
                    .child(fixed_extent_list(40.0, vec![content])),
            ))
        } else {
            box_node(fading(animation_from(&controller), false)).child(content)
        };
        let mut run = RenderTester::mount(
            box_node(Mounted::new(RenderFlex::row()))
                .child(box_node(RenderColoredBox::green(10.0, 10.0)).label("other"))
                .child(box_node(Mounted::new(RenderRepaintBoundary)).child(opacity)),
        )
        .with_constraints(loose(200.0))
        .with_semantics_enabled()
        .run_frame();
        assert_ne!(run.paint().opacities(), Vec::<f64>::new());
        assert!(
            run.owner()
                .semantics_owner()
                .expect("semantics enabled")
                .tree()
                .iter()
                .any(|(_, node)| node.label() == Some("Completing fade"))
        );
        if reverse {
            controller.reverse()
        } else {
            controller.forward()
        }
        .expect("start the actual opacity run");
        controller.tick_at(Duration::ZERO);
        // The first tick asks for a read of its own, which must not stand in for the last.
        run.pump();
        if wake_failure {
            let fail = Arc::new(std::sync::atomic::AtomicBool::new(true));
            run.owner_mut().set_on_need_visual_update(move || {
                assert!(
                    !fail.swap(false, std::sync::atomic::Ordering::Relaxed),
                    "first opacity wake"
                );
            });
            let failed = flui_foundation::panic::catch(|| {
                controller.tick_at(Duration::from_millis(100));
            });
            assert!(failed.is_err(), "the authored wake failure propagates");
        } else {
            let handle = run
                .owner()
                .render_invalidation_handle(run.id("other"))
                .expect("independent mounted sibling's invalidation capability");
            let mut queued = 0;
            loop {
                match handle.mark_needs_paint() {
                    Ok(()) => queued += 1,
                    Err(flui_rendering::pipeline::DirtySendError::ChannelFull { .. }) => break,
                    Err(error) => panic!("unexpected invalidation failure: {error}"),
                }
            }
            assert!(queued > 0, "real accepted work fills the bounded channel");
            controller.tick_at(Duration::from_millis(100));
        }
        assert_eq!(controller.value(), if reverse { 0.0 } else { 1.0 });
        assert!(!controller.is_animating(), "no subsequent sample can retry");
        run.pump();
        assert!(
            run.paint().pictures() > 0,
            "the completed fade produces its final visible frame"
        );
        assert!(
            run.paint().opacities().is_empty(),
            "the completed fade must remove its partial-opacity layer after backpressure"
        );
        let included = run
            .owner()
            .semantics_owner()
            .expect("semantics enabled")
            .tree()
            .iter()
            .any(|(_, node)| node.label() == Some("Completing fade"));
        assert_eq!(
            included, !reverse,
            "completion must deliver semantics after failure: sliver={sliver}, wake_failure={wake_failure}, reverse={reverse}"
        );
    }
}

// ── RenderAnimatedTransform ──────────────────────────────────────────────

/// A scale transition node over a 40×40 red child, centred in nothing: the
/// node takes the child's size under loose constraints.
fn animated_scale(controller: &AnimationController) -> FrameRun {
    // A boundary below the root: its retained capture is what a layer update
    // patches.
    RenderTester::mount(
        box_node(Mounted::new(RenderFlex::row())).child(
            box_node(Mounted::new(RenderRepaintBoundary)).child(
                box_node(Mounted::new(RenderAnimatedTransform::<Scaling>::new(
                    Rc::new(animation_from(controller)),
                )))
                .label("transform")
                .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
            ),
        ),
    )
    .with_constraints(loose(200.0))
    .run_frame()
}

/// Sets `value`, pumps one frame and returns `(nodes painted, structure)`.
fn tick_to(
    run: &mut FrameRun,
    controller: &AnimationController,
    value: f64,
) -> (u64, Vec<&'static str>) {
    let before = run.owner().counters().nodes_painted;
    controller.set_value(value).expect("no build is running");
    run.pump();
    let painted = run.owner().counters().nodes_painted - before;
    (painted, run.structure())
}

/// Nodes a composited-layer update repaints in the [`animated_scale`] shape:
/// the root row, which re-records around the boundary's patched capture. A
/// repaint of the boundary's subtree paints at least the boundary, the
/// transform and the child on top of it. `RenderAnimatedOpacity` measures the
/// same in this shape.
const PATCH_REPAINTS: u64 = 1;

fn harness_animated_transform_tick_dirty_marking() {
    let controller = ticking_controller(100, 1.0);
    let mut run = animated_scale(&controller);
    assert!(
        !run.structure().contains(&"Transform"),
        "at rest on the identity there is no transform layer: {:?}",
        run.structure()
    );

    let (crossing, structure) = tick_to(&mut run, &controller, 0.5);
    assert!(
        structure.contains(&"Transform"),
        "a layered matrix pushes a layer: {structure:?}"
    );
    assert!(
        crossing > PATCH_REPAINTS,
        "identity -> layered adds the layer, so the boundary's subtree repaints"
    );

    let (patched, structure) = tick_to(&mut run, &controller, 0.75);
    assert!(structure.contains(&"Transform"), "{structure:?}");
    assert!(
        patched <= PATCH_REPAINTS,
        "a tick that stays layered patches the layer instead of repainting the subtree: \
         {patched} painted, {crossing} on the crossing"
    );

    for _ in 0..4 {
        let (painted, _) = tick_to(&mut run, &controller, 0.75);
        assert_eq!(painted, 0, "repeated unchanged values mark nothing");
    }

    let (painted, structure) = tick_to(&mut run, &controller, 0.0);
    assert!(
        painted > 0,
        "layered -> degenerate removes the layer, so it repaints"
    );
    assert!(!structure.contains(&"Transform"), "{structure:?}");

    // The same rule for a pure translation: it is layered too.
    let slide = ticking_controller(100, 0.0);
    let offset = ProxyAnimation::new(std::rc::Rc::new(flui_animation::Animatable::animate(
        flui_animation::Tween::new(
            TranslationFraction::ZERO,
            TranslationFraction::new(1.0, 0.0),
        ),
        std::rc::Rc::new(slide.clone()) as std::rc::Rc<dyn Animation<f64>>,
    )) as std::rc::Rc<dyn Animation<TranslationFraction>>);
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderFlex::row())).child(
            box_node(Mounted::new(RenderRepaintBoundary)).child(
                box_node(Mounted::new(RenderAnimatedTransform::<Sliding>::new(
                    Rc::new(offset),
                )))
                .child(box_node(RenderColoredBox::red(40.0, 40.0))),
            ),
        ),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    let (crossing, structure) = tick_to(&mut run, &slide, 0.25);
    assert!(structure.contains(&"Transform"), "{structure:?}");
    let (patched, _) = tick_to(&mut run, &slide, 0.5);
    assert!(
        patched <= PATCH_REPAINTS && patched < crossing,
        "a translation set with no run patches its layer: {patched} painted, {crossing} on the crossing"
    );
}

/// A translation fraction rests within 0.001 of its target, a unitless
/// distance that no display ratio scales: a critically damped spring at
/// `ω = 10` from 0 to 1 stays within it from about 920 ms, so its run
/// completes a rest transition (`1/ω`) later on a ratio-3 presentation too.
#[test]
fn a_translation_fraction_rests_within_a_thousandth() {
    let driver = VsyncDriver::new();
    driver.set_device_pixel_ratio(
        flui_foundation::geometry::DevicePixelRatio::try_new(3.0).expect("a ratio in range"),
    );
    let mut clock = MotionClock::new();
    let spring = flui_animation::SpringDescription::with_damping_ratio(1.0, 100.0, 1.0)
        .expect("admitted spring");
    let mut value = flui_animation::AnimatedValue::try_new(
        TranslationFraction::ZERO,
        MotionSpec::Spring(spring),
        Some(driver.vsync()),
    )
    .expect("finite value");
    let run = value
        .animate_to(TranslationFraction::new(1.0, 0.0))
        .expect("admitted spring");
    let complete = (0..=3_000_u64)
        .find(|&millis| {
            driver.tick_all(&clock.frame(Duration::from_millis(millis)));
            run.is_complete()
        })
        .expect("the spring completes within three seconds");
    assert!(
        (1_000..=1_050).contains(&complete),
        "the run completes {complete} ms after admission"
    );
}

/// A pixel translation moves the child by its offset in logical pixels,
/// whatever the child's size, and hit-testing follows it; a moving one
/// patches its layer like any other.
fn harness_animated_transform_translates_by_logical_pixels() {
    let controller = ticking_controller(100, 0.0);
    let offset = ProxyAnimation::new(std::rc::Rc::new(flui_animation::Animatable::animate(
        flui_animation::Tween::new(Offset::ZERO, Offset::new(60.0, 10.0)),
        std::rc::Rc::new(controller.clone()) as std::rc::Rc<dyn Animation<f64>>,
    )) as std::rc::Rc<dyn Animation<Offset>>);
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderFlex::row())).child(
            box_node(Mounted::new(RenderRepaintBoundary)).child(
                box_node(Mounted::new(RenderAnimatedTransform::<Shifting>::new(
                    Rc::new(offset),
                )))
                .label("transform")
                .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
            ),
        ),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    assert!(run.hit(20.0, 20.0).contains(&run.id("child")), "at rest");
    let (crossing, structure) = tick_to(&mut run, &controller, 0.5);
    assert!(structure.contains(&"Transform"), "{structure:?}");
    assert!(
        run.hit(35.0, 20.0).contains(&run.id("child"))
            && !run.hit(20.0, 20.0).contains(&run.id("child")),
        "30 px right, 5 px down: within the node, the child is hit where it moved"
    );
    assert_eq!(
        run.pipeline()
            .transform_to(run.id("child"), run.id("transform"))
            .map(|matrix| matrix.transform_point(0.0, 0.0)),
        Some((30.0, 5.0)),
        "the offset is logical pixels, not a fraction of the 40 px child"
    );
    let (patched, _) = tick_to(&mut run, &controller, 1.0);
    assert!(
        patched <= PATCH_REPAINTS && patched < crossing,
        "a translation set with no run patches its layer: {patched} painted, {crossing} on the crossing"
    );
}

fn harness_animated_transform_singular_paints_and_hits_nothing() {
    let controller = ticking_controller(100, 0.0);
    let run = animated_scale(&controller);
    assert!(
        !run.structure().contains(&"Picture"),
        "a child scaled to zero paints nothing: {:?}",
        run.structure()
    );
    assert!(
        !run.hit(20.0, 20.0).contains(&run.id("child")),
        "a child scaled to zero is not hit"
    );
    let mut run = run;
    run.update::<Mounted<RenderAnimatedTransform<Scaling>>>(run.id("transform"), |node| {
        let mut next = RenderAnimatedTransform::new(Rc::new(controller.clone()))
            .with_transform_hit_tests(false);
        assert_eq!(
            node.update(&mut next),
            flui_rendering::RenderUpdateImpact::NONE
        );
    });
    assert!(
        run.hit(20.0, 20.0).contains(&run.id("child")),
        "with transformed hit-testing off, a singular matrix still hits the child where it \
         was laid out"
    );

    let controller = ticking_controller(100, 0.5);
    let run = animated_scale(&controller);
    assert!(
        run.hit(15.0, 15.0).contains(&run.id("child")),
        "inside the painted square"
    );
    assert!(
        !run.hit(2.0, 2.0).contains(&run.id("child")),
        "outside the painted square"
    );
}

fn harness_animated_transform_completion_keeps_semantics_after_wake_failure() {
    fn mount(controller: &AnimationController) -> FrameRun {
        RenderTester::mount(
            annotated(
                RenderSemanticsAnnotations::from_configuration(labelled("Root"))
                    .with_container(true),
            )
            .child(
                box_node(Mounted::new(RenderRepaintBoundary)).child(
                    box_node(Mounted::new(RenderAnimatedTransform::<Scaling>::new(
                        Rc::new(animation_from(controller)),
                    )))
                    .child(
                        annotated(
                            RenderSemanticsAnnotations::from_configuration(labelled(
                                "Animated target",
                            ))
                            .with_container(true),
                        )
                        .child(box_node(RenderColoredBox::red(40.0, 40.0))),
                    ),
                ),
            ),
        )
        .with_constraints(loose(200.0))
        .with_semantics_enabled()
        .run_frame()
    }
    fn geometry(run: &FrameRun) -> Option<flui_foundation::geometry::Rect<f64>> {
        let owner = run.owner().semantics_owner().expect("semantics enabled");
        let (id, _) = owner
            .tree()
            .iter()
            .find(|(_, node)| node.label() == Some("Animated target"))
            .expect("accessible target");
        owner.tree().window_rect(id)
    }
    let controller = ticking_controller(100, 0.5);
    let mut run = mount(&controller);
    let reference = mount(&ticking_controller(100, 1.0));
    assert_ne!(
        geometry(&run),
        geometry(&reference),
        "samples have distinguishable accessible geometry"
    );
    controller.forward().expect("actual transform run");
    controller.tick_at(Duration::ZERO);
    // The start of the run states a moving layer (ADR-0425 §2): serve that
    // update before the completion's first wake is made to fail.
    run.pump();
    let fail = Arc::new(std::sync::atomic::AtomicBool::new(true));
    run.owner_mut().set_on_need_visual_update(move || {
        assert!(
            !fail.swap(false, std::sync::atomic::Ordering::Relaxed),
            "first transform wake"
        );
    });
    assert!(
        flui_foundation::panic::catch(|| {
            controller.tick_at(Duration::from_millis(100));
        })
        .is_err()
    );
    assert!(!controller.is_animating());
    run.pump();
    assert_eq!(
        geometry(&run),
        geometry(&reference),
        "completed transform publishes final accessible geometry without another tick"
    );
}

/// An animation whose value the test scripts directly (a controller clamps
/// to its bounds, so it cannot produce NaN or 1e300); `controller` supplies
/// the listener channel, and [`ScriptedAnimation::set`] fires it.
#[derive(Debug, Clone)]
struct ScriptedAnimation {
    controller: AnimationController,
    value: Rc<Cell<f64>>,
}

impl ScriptedAnimation {
    fn new(value: f64) -> Self {
        Self {
            controller: ticking_controller(100, 0.0),
            value: Rc::new(Cell::new(value)),
        }
    }

    fn set(&self, value: f64) {
        self.value.set(value);
        let poke = if self.controller.value() == 0.0 {
            1.0
        } else {
            0.0
        };
        self.controller
            .set_value(poke)
            .expect("no build is running");
    }
}

impl flui_foundation::Listenable for ScriptedAnimation {
    fn listen(&self, listener: flui_foundation::ListenerCallback) -> flui_foundation::Subscription {
        self.controller.listen(listener)
    }
    fn listen_with_recovery(
        &self,
        relay: flui_foundation::ListenerObserver,
    ) -> flui_foundation::Subscription {
        self.controller.listen_with_recovery(relay)
    }
}

impl Animation<f64> for ScriptedAnimation {
    fn is_animating(&self) -> bool {
        self.controller.is_animating()
    }

    fn listen_status_with_recovery(
        &self,
        observer: flui_animation::StatusObserver,
    ) -> flui_foundation::Subscription {
        self.controller.listen_status_with_recovery(observer)
    }
    fn value(&self) -> f64 {
        self.value.get()
    }
    fn status(&self) -> flui_animation::AnimationStatus {
        self.controller.status()
    }
}

fn harness_animated_transform_non_finite_sample_keeps_the_last_matrix() {
    let controller = ScriptedAnimation::new(0.5);
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderRepaintBoundary)).child(
            box_node(Mounted::new(RenderAnimatedTransform::<Scaling>::new(
                Rc::new(ProxyAnimation::new(
                    std::rc::Rc::new(controller.clone()) as std::rc::Rc<dyn Animation<f64>>
                )),
            )))
            .label("transform")
            .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
        ),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    let at_half = run
        .pipeline()
        .transform_to(run.id("child"), run.id("transform"));
    controller.set(f64::NAN);
    run.pump();
    assert_eq!(
        run.pipeline()
            .transform_to(run.id("child"), run.id("transform")),
        at_half,
        "a NaN sample keeps the last finite matrix"
    );
    controller.set(1e300);
    run.pump();
    assert!(
        !run.structure().contains(&"Transform") && !run.structure().contains(&"Picture"),
        "a finite scale whose matrix overflows is degenerate: {:?}",
        run.structure()
    );
    controller.set(0.25);
    run.pump();
    assert!(
        run.structure().contains(&"Transform"),
        "the next finite value resumes"
    );

    // A finite slide fraction whose product with the size overflows: the
    // coordinate conversion falls back to the untransformed position instead
    // of publishing infinities.
    let slide = ticking_controller(100, 1.0);
    let offset = ProxyAnimation::new(std::rc::Rc::new(flui_animation::Animatable::animate(
        flui_animation::Tween::new(
            TranslationFraction::ZERO,
            TranslationFraction::new(f64::MAX, 0.0),
        ),
        std::rc::Rc::new(slide) as std::rc::Rc<dyn Animation<f64>>,
    )) as std::rc::Rc<dyn Animation<TranslationFraction>>);
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderAnimatedTransform::<Sliding>::new(
            Rc::new(offset),
        )))
        .label("transform")
        .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    assert_eq!(
        run.pipeline()
            .transform_to(run.id("child"), run.id("transform")),
        Some(Matrix4::IDENTITY),
        "an overflowed matrix is not composed into coordinate conversion"
    );
}

/// An animation whose `value()` calls are counted.
#[derive(Debug, Clone)]
struct CountingAnimation {
    controller: AnimationController,
    reads: Arc<std::sync::atomic::AtomicUsize>,
}

impl flui_foundation::Listenable for CountingAnimation {
    fn listen(&self, listener: flui_foundation::ListenerCallback) -> flui_foundation::Subscription {
        self.controller.listen(listener)
    }
    fn listen_with_recovery(
        &self,
        relay: flui_foundation::ListenerObserver,
    ) -> flui_foundation::Subscription {
        self.controller.listen_with_recovery(relay)
    }
}

impl Animation<f64> for CountingAnimation {
    fn is_animating(&self) -> bool {
        self.controller.is_animating()
    }

    fn listen_status_with_recovery(
        &self,
        observer: flui_animation::StatusObserver,
    ) -> flui_foundation::Subscription {
        self.controller.listen_status_with_recovery(observer)
    }
    fn value(&self) -> f64 {
        self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.controller.value()
    }
    fn status(&self) -> flui_animation::AnimationStatus {
        self.controller.status()
    }
}

fn harness_animated_transform_reads_only_its_cached_sample() {
    let controller = ticking_controller(100, 0.5);
    let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counting = CountingAnimation {
        controller: controller.clone(),
        reads: Arc::clone(&reads),
    };
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderAnimatedTransform::<Turning>::new(
            Rc::new(ProxyAnimation::new(
                std::rc::Rc::new(counting) as std::rc::Rc<dyn Animation<f64>>
            )),
        )))
        .label("transform")
        .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_frame();

    let after_mount = reads.load(std::sync::atomic::Ordering::SeqCst);
    let _ = run.hit(20.0, 20.0);
    let _ = run
        .pipeline()
        .transform_to(run.id("child"), run.id("transform"));
    run.mark_needs_paint(run.id("transform"));
    run.pump();
    assert_eq!(
        reads.load(std::sync::atomic::Ordering::SeqCst),
        after_mount,
        "paint, hit-testing and coordinate mapping must read the cached sample, not the animation"
    );
    controller.set_value(0.25).expect("no build is running");
    assert_eq!(
        reads.load(std::sync::atomic::Ordering::SeqCst),
        after_mount,
        "a tick only asks for a frame"
    );
    run.pump();
    assert_eq!(
        reads.load(std::sync::atomic::Ordering::SeqCst),
        after_mount + 1,
        "the frame reads the animation once"
    );
}

fn harness_animated_transform_releases_proxy_after_tree_drop() {
    let controller = ticking_controller(100, 0.5);
    let parent: std::rc::Rc<dyn Animation<f64>> = std::rc::Rc::new(controller);
    let weak = std::rc::Rc::downgrade(&parent);
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderAnimatedTransform::<Scaling>::new(
            Rc::new(ProxyAnimation::new(parent)),
        )))
        .child(box_node(RenderColoredBox::red(40.0, 40.0))),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    assert!(
        weak.upgrade().is_some(),
        "the mounted node keeps its animation"
    );
    drop(run);
    assert!(
        weak.upgrade().is_none(),
        "dropping the tree without a detach must release the animation: the tick listener \
         names the node alone"
    );
}

// ── RenderAnimatedAlign / RenderAnimatedSizeFactor / RenderAnimatedInset / RenderAnimatedDecoratedBox ──

/// `controller` mapped through `Tween::new(begin, end)`, as the proxy a
/// transition node takes.
fn tweened<T>(controller: &AnimationController, begin: T, end: T) -> ProxyAnimation<T>
where
    T: flui_foundation::geometry::Lerp + std::fmt::Debug + 'static,
{
    let parent: std::rc::Rc<dyn Animation<f64>> = std::rc::Rc::new(controller.clone());
    let mapped =
        flui_animation::Animatable::animate(flui_animation::Tween::new(begin, end), parent);
    ProxyAnimation::new(std::rc::Rc::new(mapped) as std::rc::Rc<dyn Animation<T>>)
}

/// An align that goes from `begin` to `end` with `controller`.
fn moving_align(
    controller: &AnimationController,
    begin: Alignment,
    end: Alignment,
) -> Mounted<RenderAnimatedAlign> {
    Mounted::new(RenderAnimatedAlign::new(std::rc::Rc::new(tweened(
        controller, begin, end,
    ))))
}

/// An inset that goes from `begin` to `end` with `controller`, and cuts what leaves it.
fn moving_inset(
    controller: &AnimationController,
    begin: RelativeRect,
    end: RelativeRect,
) -> Mounted<RenderAnimatedInset> {
    let rect = std::rc::Rc::new(tweened(controller, begin, end));
    Mounted::new(RenderAnimatedInset::new(rect, Clip::HardEdge))
}

/// Replaces the clip of the inset at the root.
fn set_inset_clip(run: &mut FrameRun, clip: Clip) {
    let root = run.root();
    flui_rendering::testing::update_render_object::<Mounted<RenderAnimatedInset>>(
        run.owner_mut(),
        root,
        |inset| {
            let rect = std::rc::Rc::new(held(inset.configuration().rect()));
            inset.update(&mut RenderAnimatedInset::new(rect, clip))
        },
    );
}

/// Sets `value`, pumps one frame and returns `(nodes laid out, nodes painted)`.
fn tick_counts(run: &mut FrameRun, controller: &AnimationController, value: f64) -> (u64, u64) {
    let before = run.owner().counters();
    controller.set_value(value).expect("no build is running");
    run.pump();
    let after = run.owner().counters();
    (
        after.nodes_laid_out - before.nodes_laid_out,
        after.nodes_painted - before.nodes_painted,
    )
}

fn harness_animated_align_tick_moves_the_child() {
    let controller = ticking_controller(100, 0.0);
    let mut run = RenderTester::mount(
        box_node(moving_align(
            &controller,
            Alignment::TOP_LEFT,
            Alignment::BOTTOM_RIGHT,
        ))
        .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_size(Size::new(100.0, 100.0))
    .run_frame();
    let child = run.id("child");
    assert_eq!(run.offset(child), Offset::ZERO);

    let (laid_out, _) = tick_counts(&mut run, &controller, 0.5);
    assert!(laid_out > 0, "a moved alignment relays out the node");
    assert_eq!(run.offset(child), Offset::new(30.0, 30.0));
    assert!(run.hit(50.0, 50.0).contains(&child));
    assert!(!run.hit(10.0, 10.0).contains(&child));

    let (laid_out, painted) = tick_counts(&mut run, &controller, 0.5);
    assert_eq!(
        (laid_out, painted),
        (0, 0),
        "an unchanged sample marks nothing"
    );
}

fn harness_animated_size_factor_sizes_the_box_and_answers_queries() {
    let controller = ticking_controller(100, 0.0);
    // 1.0 → -1.0 overshoots below zero past the midpoint; NaN is refused.
    let node = RenderAnimatedSizeFactor::new(
        Axis::Vertical,
        std::rc::Rc::new(tweened(&controller, 1.0, -1.0)),
        Alignment::BOTTOM_LEFT,
    )
    .with_cross_factor(1.0);
    let mut run = RenderTester::mount(
        box_node(Mounted::new(node))
            .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    let (root, child) = (run.root(), run.id("child"));
    assert_eq!(run.box_geometry(root), Size::new(40.0, 40.0));

    controller.set_value(0.25).expect("no build is running");
    run.pump();
    assert_eq!(run.box_geometry(root), Size::new(40.0, 20.0));
    assert_eq!(
        run.offset(child),
        Offset::new(0.0, -20.0),
        "bottom-aligned: the child's top overflows the shrunken box"
    );
    assert_eq!(run.max_intrinsic_height(root, f64::INFINITY), 20.0);
    assert_eq!(run.dry_layout(root, loose(200.0)), Size::new(40.0, 20.0));

    controller.set_value(0.75).expect("no build is running");
    run.pump();
    assert_eq!(
        run.box_geometry(root),
        Size::new(40.0, 0.0),
        "a negative factor collapses the axis"
    );
}

fn harness_animated_align_refuses_a_non_finite_sample() {
    let controller = ticking_controller(100, 0.0);
    let mut run = RenderTester::mount(
        box_node(moving_align(
            &controller,
            Alignment::TOP_LEFT,
            Alignment::new(f64::NAN, 0.0),
        ))
        .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_size(Size::new(100.0, 100.0))
    .run_frame();
    let (laid_out, _) = tick_counts(&mut run, &controller, 0.5);
    assert_eq!(laid_out, 0, "a refused sample marks nothing");
    assert_eq!(
        run.offset(run.id("child")),
        Offset::ZERO,
        "the last finite alignment stays"
    );
}

fn harness_animated_inset_tick_places_the_child_at_the_rect() {
    let controller = ticking_controller(100, 0.0);
    let mut run = RenderTester::mount(
        box_node(moving_inset(
            &controller,
            RelativeRect::from_ltrb(0.0, 0.0, 0.0, 0.0),
            RelativeRect::from_ltrb(10.0, 20.0, 30.0, 40.0),
        ))
        .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_size(Size::new(100.0, 100.0))
    .run_frame();
    let (root, child) = (run.root(), run.id("child"));
    assert_eq!(run.box_geometry(child), Size::new(100.0, 100.0));

    let (laid_out, _) = tick_counts(&mut run, &controller, 0.5);
    assert!(laid_out > 0, "a moved rect relays out the node");
    assert_eq!(run.box_geometry(root), Size::new(100.0, 100.0));
    assert_eq!(run.offset(child), Offset::new(5.0, 10.0));
    assert_eq!(run.box_geometry(child), Size::new(80.0, 70.0));
    assert!(run.hit(6.0, 11.0).contains(&child));
    assert!(!run.hit(2.0, 2.0).contains(&child));
    assert_eq!(run.max_intrinsic_width(root, f64::INFINITY), 60.0);
    assert_eq!(
        run.dry_layout(root, BoxConstraints::tight(Size::new(100.0, 100.0))),
        Size::new(100.0, 100.0)
    );

    let (laid_out, painted) = tick_counts(&mut run, &controller, 0.5);
    assert_eq!(
        (laid_out, painted),
        (0, 0),
        "an unchanged sample marks nothing"
    );
}

/// Whether the last frame recorded a clip, as a canvas command or a layer.
fn records_a_clip(run: &FrameRun) -> bool {
    run.draw_list().clips() > 0 || run.structure().iter().any(|layer| layer.contains("Clip"))
}

/// The node fills its stack slot exactly, so a stack never sees an inset child
/// overflow: the node clips the child to its own bounds itself, unless told
/// not to.
fn harness_animated_inset_clips_a_child_outside_its_box() {
    let controller = ticking_controller(100, 0.0);
    let mut run = RenderTester::mount(
        box_node(moving_inset(
            &controller,
            RelativeRect::from_ltrb(0.0, 0.0, 0.0, 0.0),
            RelativeRect::from_ltrb(-10.0, -10.0, 10.0, 10.0),
        ))
        .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_size(Size::new(100.0, 100.0))
    .run_frame();
    assert!(
        !records_a_clip(&run),
        "a child inside the box is not clipped"
    );

    controller.set_value(1.0).expect("no build is running");
    run.pump();
    assert_eq!(run.offset(run.id("child")), Offset::new(-10.0, -10.0));
    assert!(
        records_a_clip(&run),
        "a child outside the box is clipped to it"
    );

    set_inset_clip(&mut run, Clip::None);
    run.pump();
    assert!(!records_a_clip(&run), "Clip::None lets the child overflow");
}

/// The live baseline is the child's, moved down by the animated top inset,
/// and agrees with the dry baseline.
fn harness_animated_inset_live_baseline_matches_dry() {
    let controller = ticking_controller(100, 0.5);
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderBaseline::new(
            TextBaseline::Alphabetic,
            100.0,
        )))
        .child(
            box_node(moving_inset(
                &controller,
                RelativeRect::from_ltrb(0.0, 0.0, 0.0, 0.0),
                RelativeRect::from_ltrb(0.0, 20.0, 0.0, 0.0),
            ))
            .label("inset")
            .child(box_node(SizedBaselineProbe {
                box_size: Size::new(40.0, 50.0),
                alphabetic_offset: Some(40.0),
            })),
        ),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    let inset = run.id("inset");
    assert_eq!(
        run.offset(inset).dy,
        50.0,
        "the live baseline 40 + 10 sits on the parent's baseline at 100"
    );
    assert_eq!(
        run.dry_baseline(inset, loose(200.0), TextBaseline::Alphabetic),
        Some(50.0)
    );
}

/// Finite insets whose totals overflow are refused; an admitted rectangle
/// whose sum with the child saturates still lays out finite.
fn harness_animated_inset_overflowing_insets_keep_finite_geometry() {
    let unbounded_width = BoxConstraints::new(0.0, f64::INFINITY, 0.0, 100.0);
    let controller = ticking_controller(100, 0.0);
    let mut run = RenderTester::mount(
        box_node(moving_inset(
            &controller,
            RelativeRect::from_ltrb(0.0, 0.0, 0.0, 0.0),
            RelativeRect::from_ltrb(f64::MAX, 0.0, f64::MAX, 0.0),
        ))
        .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_constraints(unbounded_width)
    .run_frame();
    let root = run.root();
    controller.set_value(1.0).expect("no build is running");
    run.pump();
    assert_eq!(
        run.box_geometry(root),
        Size::new(40.0, 40.0),
        "a rectangle whose horizontal total overflows is refused"
    );

    let controller = ticking_controller(100, 1.0);
    let run = RenderTester::mount(
        box_node(moving_inset(
            &controller,
            RelativeRect::from_ltrb(0.0, 0.0, 0.0, 0.0),
            RelativeRect::from_ltrb(f64::MAX, 0.0, 0.0, 0.0),
        ))
        // A child half as wide as `f64::MAX` overflows the sum with the inset.
        .child(box_node(RenderColoredBox::red(f64::MAX / 2.0, 40.0))),
    )
    .with_constraints(unbounded_width)
    .run_frame();
    let size = run.box_geometry(run.root());
    assert!(size.width.is_finite(), "saturated, not infinite: {size:?}");
}

/// A finite factor over a finite extent can overflow the product; the box
/// saturates instead of publishing an infinite size.
fn harness_animated_size_factor_overflowing_factor_keeps_finite_geometry() {
    let controller = ticking_controller(100, 1.0);
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderAnimatedSizeFactor::new(
            Axis::Vertical,
            std::rc::Rc::new(tweened(&controller, 1.0, f64::MAX)),
            Alignment::CENTER,
        )))
        .child(box_node(RenderColoredBox::red(40.0, 40.0))),
    )
    .with_constraints(BoxConstraints::new(0.0, 200.0, 0.0, f64::INFINITY))
    .run_frame();
    let size = run.box_geometry(run.root());
    assert!(size.height.is_finite(), "saturated, not infinite: {size:?}");
}

/// A finite alignment far outside `-1..=1` over a large free space overflows
/// the offset product; the child offset saturates instead.
fn harness_animated_align_extreme_alignment_keeps_a_finite_offset() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderAnimatedAlign::new(std::rc::Rc::new(
            held(Alignment::new(f64::MAX, -f64::MAX)),
        ))))
        .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_size(Size::new(100.0, 100.0))
    .run_frame();
    let offset = run.offset(run.id("child"));
    assert!(
        offset.dx.is_finite() && offset.dy.is_finite(),
        "saturated, not infinite: {offset:?}"
    );
}

/// Maps the controller's progress through `t.min(cap)`, so two controller
/// values can produce the same sample.
#[derive(Debug, Clone, Copy)]
struct CappedAt(f64);

impl flui_animation::Animatable for CappedAt {
    type Value = f64;

    fn transform(&self, t: f64) -> f64 {
        t.min(self.0)
    }
}

/// The phase the skeleton at the root of `run` shows.
fn skeleton_phase(run: &FrameRun) -> f64 {
    run.owner()
        .render_object::<Mounted<RenderSkeleton>>(run.root())
        .expect("the root is a skeleton")
        .configuration()
        .phase()
}

/// A tick whose wake unwinds stays owed: the next
/// notification, even of the same phase, asks for a frame again.
fn harness_skeleton_retries_a_delivery_whose_wake_failed() {
    let controller = ticking_controller(100, 0.0);
    let parent: std::rc::Rc<dyn Animation<f64>> = std::rc::Rc::new(controller.clone());
    let factor = ProxyAnimation::new(std::rc::Rc::new(flui_animation::Animatable::animate(
        CappedAt(0.5),
        parent,
    )) as std::rc::Rc<dyn Animation<f64>>);
    let mut run = RenderTester::mount(box_node(skeleton(BONE, None, factor)))
        .with_constraints(loose(200.0))
        .run_frame();
    let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = Arc::clone(&wakes);
    run.owner_mut().set_on_need_visual_update(move || {
        assert_ne!(
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
            0,
            "the first wake fails"
        );
    });
    let failed = flui_foundation::panic::catch(|| {
        controller.set_value(0.6).expect("no build is running");
    });
    assert!(failed.is_err(), "the authored wake failure propagates");
    controller.set_value(0.7).expect("no build is running");
    assert_eq!(
        wakes.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "the same sample requests the delivery its failed wake still owes"
    );
    run.pump();
    assert_eq!(skeleton_phase(&run), 0.5);
}

/// Extreme finite alignments in nested boxes: the offsets compose along the
/// paint and semantics walks, so each stays far enough below `f64::MAX` that
/// their sum is finite, and the descendant stays painted and accessible.
fn harness_nested_extreme_alignments_keep_paint_and_semantics_finite() {
    let extreme = Alignment::new(0.0, f64::MAX);
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderAlign::new(extreme))).child(
            box_node(Mounted::new(
                RenderAlign::new(extreme).with_height_factor(2.0),
            ))
            .child(
                annotated(
                    RenderSemanticsAnnotations::from_configuration(labelled("Deep"))
                        .with_container(true),
                )
                .child(box_node(RenderColoredBox::red(40.0, 40.0))),
            ),
        ),
    )
    .with_constraints(loose(200.0))
    .with_semantics_enabled()
    .run_frame();
    assert!(placed_finitely(&run), "{:#?}", run.draw_list());
    let owner = run.owner().semantics_owner().expect("semantics enabled");
    let (_, node) = owner
        .tree()
        .iter()
        .find(|(_, node)| node.label() == Some("Deep"))
        .expect("the nested descendant stays accessible");
    let rect = node.rect();
    assert!(
        rect.left().is_finite() && rect.top().is_finite(),
        "finite semantics bounds: {rect:?}"
    );
}

/// Whether every command of the last frame is placed by a finite transform. A canvas records no
/// command whose own geometry is not finite (ADR-0306 §4), so where the layers place a command is
/// what a tree can still leave non-finite.
fn placed_finitely(run: &FrameRun) -> bool {
    run.draw_list()
        .iter()
        .all(|command| command.transform.m.iter().all(|value| value.is_finite()))
}

/// A child as wide as `f64::MAX` leaves no room for an offset in the same
/// direction: its far edge (`offset + width`) must stay finite, so paint and
/// semantics keep finite geometry.
fn harness_oversized_child_keeps_paint_and_semantics_finite() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderConstraintsTransformBox::new(
            Alignment::new(-f64::MAX, 0.0),
            None,
            Clip::None,
        )))
        .child(
            annotated(
                RenderSemanticsAnnotations::from_configuration(labelled("Wide"))
                    .with_container(true),
            )
            .child(box_node(SizedBaselineProbe {
                box_size: Size::new(f64::MAX, 40.0),
                alphabetic_offset: None,
            })),
        ),
    )
    .with_constraints(loose(200.0))
    .with_semantics_enabled()
    .run_frame();
    assert!(placed_finitely(&run), "{:#?}", run.draw_list());
    let owner = run.owner().semantics_owner().expect("semantics enabled");
    let (_, node) = owner
        .tree()
        .iter()
        .find(|(_, node)| node.label() == Some("Wide"))
        .expect("the oversized child stays accessible");
    let rect = node.rect();
    assert!(
        rect.right().is_finite() && rect.left().is_finite(),
        "finite semantics bounds: {rect:?}"
    );
}

/// A child as wide as `f64::MAX` still aligns toward the near edge: the
/// negative offsets of centre and right alignment keep their direction, only
/// bounded, since they move the far edge inward.
fn harness_oversized_child_keeps_centre_and_right_alignment() {
    for (name, alignment) in [
        ("centre", Alignment::CENTER),
        ("right", Alignment::CENTER_RIGHT),
    ] {
        let run = RenderTester::mount(
            box_node(Mounted::new(RenderConstraintsTransformBox::new(
                alignment,
                None,
                Clip::None,
            )))
            .child(
                box_node(SizedBaselineProbe {
                    box_size: Size::new(f64::MAX, 40.0),
                    alphabetic_offset: None,
                })
                .label("wide"),
            ),
        )
        .with_constraints(loose(200.0))
        .run_frame();
        let offset = run.offset(run.id("wide"));
        assert!(
            offset.dx.is_finite() && offset.dx < 0.0,
            "{name}: the oversized child shifts toward the near edge: {offset:?}"
        );
    }
}

/// A wake that ticks the animation again asks for no second frame, and a frame that reads the phase it
/// shows already paints nothing.
fn harness_skeleton_repaints_nothing_for_a_tick_of_the_same_phase() {
    thread_local! {
        #[cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local, reason = "Const initializer; Android std macro false positive: https://github.com/rust-lang/rust-clippy/issues/13422"))]
        static NOTIFIED: std::cell::RefCell<Option<AnimationController>> =
            const { std::cell::RefCell::new(None) };
    }
    let controller = ticking_controller(100, 0.0);
    let parent: std::rc::Rc<dyn Animation<f64>> = std::rc::Rc::new(controller.clone());
    let factor = ProxyAnimation::new(std::rc::Rc::new(flui_animation::Animatable::animate(
        CappedAt(0.5),
        parent,
    )) as std::rc::Rc<dyn Animation<f64>>);
    let mut run = RenderTester::mount(box_node(skeleton(BONE, None, factor)))
        .with_constraints(loose(200.0))
        .run_frame();
    NOTIFIED.with(|slot| *slot.borrow_mut() = Some(controller.clone()));
    let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = Arc::clone(&wakes);
    run.owner_mut().set_on_need_visual_update(move || {
        if counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
            NOTIFIED.with(|slot| {
                if let Some(controller) = slot.borrow().as_ref() {
                    controller.set_value(0.7).expect("no build is running");
                }
            });
        }
    });
    controller.set_value(0.6).expect("no build is running");
    controller.set_value(0.8).expect("no build is running");
    NOTIFIED.with(|slot| slot.borrow_mut().take());
    assert_eq!(
        wakes.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "one for each tick no wake made"
    );
    run.pump();
    assert_eq!(skeleton_phase(&run), 0.5);
    controller.set_value(0.9).expect("no build is running");
    assert!(!run.pump().painted);
}

/// A wake that notifies the animation again with the same sample while the
/// retry of an owed delivery is running must not retry it again: the retry
/// would recurse through the wake without bound.
fn harness_skeleton_does_not_retry_a_delivery_already_running() {
    thread_local! {
        #[cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local, reason = "Const initializer; Android std macro false positive: https://github.com/rust-lang/rust-clippy/issues/13422"))]
        static TOGGLED: std::cell::RefCell<Option<AnimationController>> =
            const { std::cell::RefCell::new(None) };
    }
    let controller = ticking_controller(100, 0.0);
    let parent: std::rc::Rc<dyn Animation<f64>> = std::rc::Rc::new(controller.clone());
    let factor = ProxyAnimation::new(std::rc::Rc::new(flui_animation::Animatable::animate(
        CappedAt(0.5),
        parent,
    )) as std::rc::Rc<dyn Animation<f64>>);
    let mut run = RenderTester::mount(box_node(skeleton(BONE, None, factor)))
        .with_constraints(loose(200.0))
        .run_frame();
    TOGGLED.with(|slot| *slot.borrow_mut() = Some(controller.clone()));
    // Bounded so a regression fails by count instead of overflowing the stack.
    const LIMIT: usize = 50;
    let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = Arc::clone(&wakes);
    run.owner_mut().set_on_need_visual_update(move || {
        let count = counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        assert_ne!(count, 0, "the first wake fails");
        if count < LIMIT {
            let next = if count.is_multiple_of(2) { 0.7 } else { 0.6 };
            TOGGLED.with(|slot| {
                if let Some(controller) = slot.borrow().as_ref() {
                    controller.set_value(next).expect("no build is running");
                }
            });
        }
    });
    let failed = flui_foundation::panic::catch(|| {
        controller.set_value(0.4).expect("no build is running");
    });
    assert!(failed.is_err(), "the authored wake failure propagates");
    controller.set_value(0.6).expect("no build is running");
    TOGGLED.with(|slot| slot.borrow_mut().take());
    assert!(
        wakes.load(std::sync::atomic::Ordering::SeqCst) <= 3,
        "the retry does not recurse through its own wake: {} wakes",
        wakes.load(std::sync::atomic::Ordering::SeqCst)
    );
    run.pump();
    assert_eq!(skeleton_phase(&run), 0.5);
}

/// A wake that changes the animation to a different sample on every call
/// publishes each sample without requesting again while its own request runs:
/// the running request's frame reads the newest one, and nothing recurses.
fn harness_skeleton_nested_publication_rides_the_running_request() {
    thread_local! {
        #[cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local, reason = "Const initializer; Android std macro false positive: https://github.com/rust-lang/rust-clippy/issues/13422"))]
        static REENTERED: std::cell::RefCell<Option<AnimationController>> =
            const { std::cell::RefCell::new(None) };
    }
    let controller = ticking_controller(100, 0.0);
    let factor = ProxyAnimation::new(
        std::rc::Rc::new(controller.clone()) as std::rc::Rc<dyn Animation<f64>>
    );
    let mut run = RenderTester::mount(box_node(skeleton(BONE, None, factor)))
        .with_constraints(loose(200.0))
        .run_frame();
    REENTERED.with(|slot| *slot.borrow_mut() = Some(controller.clone()));
    let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = Arc::clone(&wakes);
    // Bounded so a regression fails by count instead of overflowing the stack.
    const LIMIT: usize = 50;
    run.owner_mut().set_on_need_visual_update(move || {
        let count = counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if count < LIMIT {
            REENTERED.with(|slot| {
                if let Some(controller) = slot.borrow().as_ref() {
                    controller
                        .set_value(0.3 + 0.001 * count as f64)
                        .expect("no build is running");
                }
            });
        }
    });
    controller.set_value(0.2).expect("no build is running");
    REENTERED.with(|slot| slot.borrow_mut().take());
    assert_eq!(
        wakes.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the nested samples ride the request already running"
    );
    run.pump();
    assert_eq!(skeleton_phase(&run), 0.3);
}

/// Where the node clips its child's paint it clips the child's accessible
/// bounds too, and a clip change reaches the assembled semantics.
fn harness_animated_inset_clips_its_child_semantics() {
    fn moving_rect(run: &FrameRun) -> Rect {
        let owner = run.owner().semantics_owner().expect("semantics enabled");
        let (id, _) = owner
            .tree()
            .iter()
            .find(|(_, node)| node.label() == Some("Moving"))
            .expect("the inset child is accessible");
        owner
            .tree()
            .window_rect(id)
            .expect("a live node has a rect")
    }
    let controller = ticking_controller(100, 0.0);
    let mut run = RenderTester::mount(
        box_node(moving_inset(
            &controller,
            RelativeRect::from_ltrb(0.0, 0.0, 0.0, 0.0),
            RelativeRect::from_ltrb(-20.0, -20.0, 20.0, 20.0),
        ))
        .child(
            annotated(
                RenderSemanticsAnnotations::from_configuration(labelled("Moving"))
                    .with_container(true),
            )
            .child(box_node(RenderColoredBox::red(40.0, 40.0))),
        ),
    )
    .with_size(Size::new(100.0, 100.0))
    .with_semantics_enabled()
    .run_frame();
    let unclipped = moving_rect(&run);
    assert_eq!(unclipped.size(), Size::new(100.0, 100.0));

    controller.set_value(1.0).expect("no build is running");
    run.pump();
    let clipped = moving_rect(&run);
    assert_eq!(
        clipped.size(),
        Size::new(80.0, 80.0),
        "only the part inside the box is accessible: {clipped:?}"
    );

    set_inset_clip(&mut run, Clip::None);
    run.pump();
    assert_eq!(
        moving_rect(&run).size(),
        Size::new(100.0, 100.0),
        "an unclipped child is accessible in full"
    );
}

/// A finite top inset and a finite child baseline can overflow their sum; the
/// live and dry baselines saturate alike.
fn harness_animated_inset_extreme_baseline_stays_finite() {
    let controller = ticking_controller(100, 1.0);
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderBaseline::new(
            TextBaseline::Alphabetic,
            0.0,
        )))
        .child(
            box_node(moving_inset(
                &controller,
                RelativeRect::from_ltrb(0.0, 0.0, 0.0, 0.0),
                RelativeRect::from_ltrb(0.0, f64::MAX, 0.0, 0.0),
            ))
            .label("inset")
            .child(box_node(SizedBaselineProbe {
                box_size: Size::new(40.0, 50.0),
                alphabetic_offset: Some(f64::MAX),
            })),
        ),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    let inset = run.id("inset");
    assert!(
        run.offset(inset).dy.is_finite(),
        "live placement on a saturated baseline: {:?}",
        run.offset(inset)
    );
    let dry = run.dry_baseline(inset, loose(200.0), TextBaseline::Alphabetic);
    assert_eq!(dry, Some(f64::MAX), "the dry baseline saturates alike");
}

/// A baseline box's other baseline kind saturates, live and dry, when the
/// child's value overflows once shifted by the box's own extreme offset, so a
/// box aligning to it keeps a finite placement.
fn harness_baseline_saturates_an_overflowing_alternate_baseline() {
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderBaseline::new(
            TextBaseline::Alphabetic,
            0.0,
        )))
        .child(
            // Positions by ideographic, which the probe lacks: the child sits
            // `f64::MAX - 10` down and its alphabetic `f64::MAX` overflows.
            box_node(Mounted::new(RenderBaseline::new(
                TextBaseline::Ideographic,
                f64::MAX,
            )))
            .label("inner")
            .child(box_node(SizedBaselineProbe {
                box_size: Size::new(10.0, 10.0),
                alphabetic_offset: Some(f64::MAX),
            })),
        ),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    let inner = run.id("inner");
    assert!(
        run.offset(inner).dy.is_finite(),
        "live placement: {:?}",
        run.offset(inner)
    );
    assert_eq!(
        run.dry_baseline(inner, loose(200.0), TextBaseline::Alphabetic),
        Some(f64::MAX)
    );
}

/// Every aligning box saturates its dry baseline as its live one does: a
/// finite child baseline plus a finite, saturated offset overflows the sum.
fn harness_aligning_boxes_saturate_an_overflowing_dry_baseline() {
    // Offsets the child by `f64::MAX` along y over any free space.
    let extreme = Alignment::new(0.0, f64::MAX);
    let tight = BoxConstraints::tight(Size::new(100.0, 100.0));
    let (owner, _driver, _clock) = animated_size_motion();
    let rows: [(&str, TreeNode, BoxConstraints); 6] = [
        (
            "center",
            box_node(Mounted::new(RenderAlign::new(Alignment::CENTER))),
            loose(f64::MAX),
        ),
        (
            "align",
            box_node(Mounted::new(RenderAlign::new(extreme))),
            loose(200.0),
        ),
        (
            "animated_size",
            box_node(Mounted::new(
                RenderAnimatedSize::new(owner.handle(), linear_run())
                    .with_alignment(extreme)
                    .with_clip_behavior(Clip::None),
            )),
            loose(200.0),
        ),
        (
            "constraints_transform_box",
            box_node(Mounted::new(RenderConstraintsTransformBox::new(
                extreme,
                None,
                Clip::None,
            ))),
            tight,
        ),
        (
            "constrained_overflow_box",
            box_node(Mounted::new(RenderConstrainedOverflowBox::new(
                extreme,
                Some(0.0),
                Some(40.0),
                Some(0.0),
                Some(50.0),
                OverflowBoxFit::Max,
            ))),
            loose(200.0),
        ),
        (
            "sized_overflow_box",
            box_node(Mounted::new(RenderSizedOverflowBox::new(
                extreme,
                Size::new(100.0, 100.0),
            ))),
            loose(200.0),
        ),
    ];
    let mut overflowed = Vec::new();
    for (name, parent, dry_constraints) in rows {
        let mut run = RenderTester::mount(
            parent.label("parent").child(
                box_node(SizedBaselineProbe {
                    box_size: Size::new(40.0, 50.0),
                    alphabetic_offset: Some(f64::MAX),
                })
                .label("probe"),
            ),
        )
        .with_constraints(loose(200.0))
        .run_frame();
        // The child shrinks after the live frame: an animated size still
        // holds the old size around it, which leaves free space to align in.
        let probe = run.id("probe");
        run.update::<SizedBaselineProbe>(probe, |probe| probe.box_size = Size::new(20.0, 20.0));
        let parent = run.id("parent");
        let dry = run.dry_baseline(parent, dry_constraints, TextBaseline::Alphabetic);
        if dry != Some(f64::MAX) {
            overflowed.push((name, dry));
        }
    }
    assert!(
        overflowed.is_empty(),
        "dry baselines that did not saturate: {overflowed:?}"
    );
}

fn harness_animated_decorated_box_tick_repaints_without_layout() {
    let controller = ticking_controller(100, 0.0);
    let mut run = RenderTester::mount(box_node(Mounted::new(RenderAnimatedDecoratedBox::new(
        Rc::new(tweened(
            &controller,
            BoxDecoration::with_color(Color::RED),
            BoxDecoration::with_color(Color::BLUE),
        )),
    ))))
    .with_size(Size::new(40.0, 40.0))
    .run_frame();
    let fill = |run: &FrameRun| {
        let (_, color) = *run
            .draw_list()
            .rects()
            .first()
            .expect("the decoration fills its box");
        color
    };
    assert_eq!(fill(&run), Color::RED);

    let (laid_out, painted) = tick_counts(&mut run, &controller, 0.5);
    assert_eq!(laid_out, 0, "a decoration tick is paint-only");
    assert!(painted > 0, "a changed decoration repaints");
    let mid = fill(&run);
    assert!(
        mid != Color::RED && mid != Color::BLUE,
        "half way the fill is between red and blue: {mid:?}"
    );
    assert_eq!(run.hit_first(20.0, 20.0), Some(run.root()));

    let (laid_out, painted) = tick_counts(&mut run, &controller, 0.5);
    assert_eq!(
        (laid_out, painted),
        (0, 0),
        "an unchanged sample marks nothing"
    );
}

fn harness_animated_decorated_box_states_its_track_until_it_settles() {
    use flui_layer::{CubicBezier, CubicBezierTrack, DecorationTrack, Layer, TrackTime};
    use flui_objects::RenderRepaintBoundary;

    let start = TrackTime::from_nanos(2_000_000_000);
    let whole = Duration::from_millis(100);
    let [red, blue] = [Color::RED, Color::BLUE].map(BoxDecoration::with_color);
    let fade = CubicBezierTrack::try_new(CubicBezier::LINEAR, start, whole, 1.0, 0.0);
    let track = DecorationTrack::still(red)
        .try_sent(blue.clone(), start, fade.expect("a track"))
        .expect("a fade");
    let source = Rc::new(flui_animation::ConstantAnimation::new(blue));
    let stated = |track| RenderAnimatedDecoratedBox::new(Rc::clone(&source) as _).with_track(track);
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderRepaintBoundary))
            .child(box_node(Mounted::new(stated(Some(track.clone())))).label("box")),
    )
    .with_size(Size::new(40.0, 40.0))
    .run_frame();
    let tracks = |run: &FrameRun| {
        let tree = run.layer_tree().expect("a painted frame");
        tree.iter()
            .filter_map(|(_, node)| match node.layer() {
                Layer::PictureMotion(layer) => match layer.picture() {
                    flui_layer::MovingPicture::Decoration(moving) => Some(moving.track().clone()),
                    _ => None,
                },
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let boxed = run.id("box");
    assert_eq!(tracks(&run), std::slice::from_ref(&track));
    assert!(run.hit(20.0, 20.0).contains(&boxed));

    let change =
        |run: &mut FrameRun,
         of: &dyn Fn(&mut Mounted<RenderAnimatedDecoratedBox>) -> RenderUpdateImpact| {
            let mut asked = RenderUpdateImpact::NONE;
            let owner = run.owner_mut();
            update_render_object::<Mounted<RenderAnimatedDecoratedBox>>(owner, boxed, |node| {
                asked = of(node);
                asked
            });
            run.pump();
            asked
        };
    let asked = change(&mut run, &|node| settled_at(node, start));
    assert_eq!(asked, RenderUpdateImpact::NONE, "on its way");
    let asked = change(&mut run, &|node| settled_at(node, TrackTime::REST));
    assert_eq!(asked, RenderUpdateImpact::PAINT);
    assert_eq!(tracks(&run), []);
    let fills = run.draw_list().rects();
    assert_eq!(
        fills.iter().map(|(_, color)| *color).collect::<Vec<_>>(),
        [Color::BLUE]
    );
    let again = change(&mut run, &|node| {
        node.update(&mut stated(Some(track.clone())))
    });
    assert_eq!(again, RenderUpdateImpact::NONE, "drawn to its end once");
}

fn harness_animated_decorated_box_releases_proxy_after_tree_drop() {
    let controller = ticking_controller(100, 0.5);
    let parent: std::rc::Rc<dyn Animation<f64>> = std::rc::Rc::new(controller);
    let weak = std::rc::Rc::downgrade(&parent);
    let decoration = ProxyAnimation::new(std::rc::Rc::new(flui_animation::Animatable::animate(
        flui_animation::Tween::new(
            BoxDecoration::with_color(Color::RED),
            BoxDecoration::with_color(Color::BLUE),
        ),
        parent,
    )) as std::rc::Rc<dyn Animation<BoxDecoration>>);
    let run = RenderTester::mount(box_node(Mounted::new(RenderAnimatedDecoratedBox::new(
        Rc::new(decoration),
    ))))
    .with_size(Size::new(40.0, 40.0))
    .run_frame();
    assert!(
        weak.upgrade().is_some(),
        "the mounted node keeps its animation"
    );
    drop(run);
    assert!(
        weak.upgrade().is_none(),
        "the tick listener holds the proxy weakly"
    );
}

// ── RenderPaintAnchor / RenderSkeleton / RenderShimmerMask ──

/// The highlight every shimmer row sweeps.
const HIGHLIGHT: Color = Color::rgb(250, 250, 250);
/// The flat skeleton colour.
const BONE: Color = Color::rgb(200, 200, 200);

/// A constant phase, as the proxy a skeleton or mask takes.
fn held<T: Clone + 'static>(value: T) -> ProxyAnimation<T> {
    ProxyAnimation::new(
        std::rc::Rc::new(flui_animation::ConstantAnimation::new(value))
            as std::rc::Rc<dyn Animation<T>>,
    )
}

/// A placeholder whose band is where `phase` says.
fn skeleton(
    base: Color,
    band: Option<ShimmerBand>,
    phase: ProxyAnimation<f64>,
) -> Mounted<RenderSkeleton> {
    Mounted::new(RenderSkeleton::new(base, band, Rc::new(phase)))
}

/// Every rounded rectangle painted in the frame, in paint order, with the
/// `from`/`to` points of its linear gradient (`None` for a flat fill).
fn rrect_fills(run: &FrameRun) -> Vec<(Color, Option<(Offset, Offset)>)> {
    use flui_layer::Layer;
    use flui_painting::DrawOp;
    let tree = run.layer_tree().expect("a painted frame");
    let mut fills = Vec::new();
    for (_, node) in tree.iter() {
        if let Layer::Picture(picture) = node.layer() {
            for command in picture.picture() {
                if let DrawOp::RRect { paint, .. } = &command.op {
                    let gradient = match &paint.shader {
                        Some(Shader::LinearGradient { from, to, .. }) => Some((*from, *to)),
                        _ => None,
                    };
                    fills.push((paint.color, gradient));
                }
            }
        }
    }
    fills
}

fn harness_paint_anchor_passes_layout_hits_and_splits_a_layer() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderPaintAnchor))
            .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    assert_eq!(run.box_geometry(run.root()), Size::new(40.0, 40.0));
    assert_eq!(run.hit_first(20.0, 20.0), Some(run.id("child")));
    assert_eq!(run.hit_first(60.0, 20.0), None);
    assert_eq!(
        run.structure(),
        vec!["Offset", "Picture"],
        "an anchor is a repaint boundary"
    );
}

/// Two skeletons 80 px apart, the second behind a repaint boundary, cut
/// their windows out of one band laid across the 200 px anchor: their
/// gradients differ by exactly their offset.
fn harness_skeleton_band_spans_its_paint_anchor() {
    let band = ShimmerBand::new(HIGHLIGHT);
    let bone = || box_node(skeleton(BONE, Some(band), held(0.5)));
    let sized = || {
        box_node(Mounted::new(RenderConstrainedBox::new(
            BoxConstraints::tight(Size::new(50.0, 20.0)),
        )))
    };
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderPaintAnchor)).child(
            box_node(Mounted::new(RenderFlex::row()))
                .child(sized().child(bone()))
                .child(box_node(RenderSizedBox::new(Some(30.0), Some(20.0))))
                .child(sized().child(box_node(Mounted::new(RenderRepaintBoundary)).child(bone()))),
        ),
    )
    .with_size(Size::new(200.0, 20.0))
    .run_frame();
    let fills = rrect_fills(&run);
    assert_eq!(fills.len(), 2, "{fills:?}");
    let (first, second) = (
        fills[0].1.expect("the first skeleton shimmers"),
        fills[1].1.expect("the second skeleton shimmers"),
    );
    // Half way, the 80 px band (0.4 of 200) leads at 0.5 × 280 − 80 = 60.
    assert_eq!(first, (Offset::new(60.0, 0.0), Offset::new(140.0, 0.0)));
    assert_eq!(first.0.dx - second.0.dx, 80.0, "{first:?} vs {second:?}");
    assert_eq!(first.1.dx - second.1.dx, 80.0, "{first:?} vs {second:?}");
}

/// A translucent skeleton's band carries the base's alpha in its colours and
/// draws under an opaque paint, whose alpha would scale the band a second
/// time: the band reads at the base's alpha, not its square.
fn harness_skeleton_band_draws_at_the_base_alpha_once() {
    use flui_painting::DrawOp;
    let translucent = Color::rgba(200, 200, 200, 128);
    let run = RenderTester::mount(box_node(Mounted::new(RenderPaintAnchor)).child(box_node(
        skeleton(translucent, Some(ShimmerBand::new(HIGHLIGHT)), held(0.5)),
    )))
    .with_size(Size::new(200.0, 20.0))
    .run_frame();
    let commands = run.draw_list();
    let paints: Vec<_> = (&commands)
        .into_iter()
        .filter_map(|command| match &command.op {
            DrawOp::RRect { paint, .. } => Some(paint.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(paints.len(), 1, "{paints:?}");
    let Some(Shader::LinearGradient { ramp, .. }) = &paints[0].shader else {
        panic!("the skeleton shimmers: {:?}", paints[0]);
    };
    assert_eq!(
        ramp.stops()[0].color.alpha_f32(),
        translucent.alpha_f32(),
        "{ramp:?}"
    );
    assert_eq!(
        paints[0].color.alpha_f32(),
        1.0,
        "the paint's alpha scales the band again"
    );
}

/// Without an anchor above it, or without a band, a skeleton is flat.
fn harness_skeleton_paints_flat_without_anchor_or_band() {
    let alone = RenderTester::mount(box_node(skeleton(
        BONE,
        Some(ShimmerBand::new(HIGHLIGHT)),
        held(0.5),
    )))
    .with_size(Size::new(40.0, 10.0))
    .run_frame();
    assert_eq!(rrect_fills(&alone), vec![(BONE, None)]);

    let still = RenderTester::mount(
        box_node(Mounted::new(RenderPaintAnchor)).child(box_node(skeleton(BONE, None, held(0.5)))),
    )
    .with_size(Size::new(40.0, 10.0))
    .run_frame();
    assert_eq!(rrect_fills(&still), vec![(BONE, None)]);
}

/// The width factor takes its share of a bounded width; an unbounded width
/// collapses to the minimum. Corners clamp to half the shorter side.
fn harness_skeleton_sizes_by_width_factor_and_clamps_corners() {
    let bone = RenderSkeleton::new(BONE, None, Rc::new(held(0.0)))
        .with_width_factor(0.5)
        .with_corner_radius(f64::INFINITY);
    let run = RenderTester::mount(box_node(Mounted::new(bone)))
        .with_constraints(BoxConstraints::new(0.0, 200.0, 0.0, 12.0))
        .run_frame();
    assert_eq!(run.box_geometry(run.root()), Size::new(100.0, 12.0));
    let rrect = run
        .layer_tree()
        .expect("a painted frame")
        .iter()
        .find_map(|(_, node)| match node.layer() {
            flui_layer::Layer::Picture(picture) => {
                picture
                    .picture()
                    .iter()
                    .find_map(|command| match &command.op {
                        flui_painting::DrawOp::RRect { rrect, .. } => {
                            Some(*command.payload(*rrect))
                        }
                        _ => None,
                    })
            }
            _ => None,
        })
        .expect("the skeleton paints a rounded rectangle");
    assert_eq!(rrect.top_left.x, 6.0, "half the 12 px height");

    let unbounded = RenderTester::mount(box_node(skeleton(BONE, None, held(0.0))))
        .with_constraints(BoxConstraints::new(0.0, f64::INFINITY, 0.0, 12.0))
        .run_layout();
    assert_eq!(
        unbounded.box_geometry(unbounded.root()),
        Size::new(0.0, 12.0)
    );
}

/// A phase tick repaints the skeleton without relayout and moves its band.
fn harness_skeleton_tick_repaints_without_layout() {
    let controller = ticking_controller(100, 0.25);
    let mut run = RenderTester::mount(box_node(Mounted::new(RenderPaintAnchor)).child(box_node(
        skeleton(
            BONE,
            Some(ShimmerBand::new(HIGHLIGHT)),
            animation_from(&controller),
        ),
    )))
    .with_size(Size::new(100.0, 10.0))
    .run_frame();
    let band = |run: &FrameRun| rrect_fills(run)[0].1.expect("shimmering");
    let before = band(&run);
    let (laid_out, painted) = tick_counts(&mut run, &controller, 0.75);
    assert_eq!(laid_out, 0, "a phase tick is paint-only");
    assert!(painted > 0, "a new phase repaints");
    // The 40 px band leads at 0.25 × 140 − 40 = −5, then at 0.75 × 140 − 40 = 65.
    assert_eq!(before.0.dx, -5.0);
    assert_eq!(band(&run).0.dx, 65.0);
}

/// A skeleton given a sweep paints its band once, and at each time of it shows the picture the phase of
/// that time paints: the same gradient at the same place, over all of the skeleton's shape and
/// nothing past it, in each direction. Without an anchor it is flat.
///
/// Red-check: paint the band at the phase, over the shape alone or with no clip, or answer the
/// way of `LeftToRight` for each direction in `ShimmerBand::travel`.
/// ```diff
/// src/proxy/skeleton.rs
/// -            let phase = if swept.is_some() { 0.0 } else { self.phase() };
/// +            let phase = self.phase();
/// ```
/// ```diff
/// src/proxy/skeleton.rs
/// -        Some((motion, shape.rect.union(&start)))
/// +        Some((motion, shape.rect))
/// ```
/// ```diff
/// src/proxy/skeleton.rs
/// -        let motion = InkMotion::new().transformed(moves).clipped(shape);
/// +        let motion = InkMotion::new().transformed(moves);
/// ```
/// ```diff
/// src/shimmer.rs
/// -        match self.direction {
/// +        match AxisDirection::LeftToRight {
/// ```
fn harness_skeleton_sweep_shows_what_the_phase_paints() {
    use flui_layer::{RepeatTrack, SceneVersion, TrackTime};
    use flui_painting::DrawOp;
    use flui_rendering::testing::frame::shown_commands;
    const BONE_AT: Rect<f64> = Rect::from_ltrb(60.0, 10.0, 110.0, 30.0);
    let start = TrackTime::from_nanos(1_000);
    let round = Duration::from_secs(1);
    let track = RepeatTrack::try_new(start, round, 0.0, 1.0).expect("a track");
    let mount = |direction, sweep: Option<RepeatTrack>, phase: f64| {
        let band = ShimmerBand::new(HIGHLIGHT).with_direction(direction);
        let bone = RenderSkeleton::new(BONE, Some(band), Rc::new(held(phase)))
            .with_corner_radius(4.0)
            .with_sweep(sweep);
        let padding = EdgeInsets::new(10.0, 90.0, 10.0, 60.0);
        let placed =
            box_node(Mounted::new(RenderPadding::new(padding))).child(box_node(Mounted::new(bone)));
        RenderTester::mount(box_node(Mounted::new(RenderPaintAnchor)).child(placed))
            .with_size(Size::new(200.0, 40.0))
            .run_frame()
    };
    // What is filled, where its gradient begins and ends, and what the clip layers leave.
    let shown = |run: &FrameRun, at: TrackTime| {
        let version = SceneVersion::from_tree(run.layer_tree().expect("a painted frame"));
        let commands = shown_commands(&version, version.root(), at, |_| true);
        let [shown] = commands.as_slice() else {
            panic!("one fill: {commands:?}");
        };
        let (rect, paint) = match &shown.command.op {
            DrawOp::RRect { rrect, paint } => (shown.command.payload(*rrect).rect, paint),
            DrawOp::Rect { rect, paint } => (*rect, paint),
            other => panic!("a fill: {other:?}"),
        };
        let Some(Shader::LinearGradient { from, to, .. }) = &paint.shader else {
            panic!("the skeleton shimmers: {paint:?}");
        };
        let place = |at: Offset| shown.command.transform.transform_point(at.dx, at.dy);
        let filled = shown.command.transform.transform_rect(&rect);
        (filled, [place(*from), place(*to)], shown.clip)
    };
    for direction in [
        AxisDirection::LeftToRight,
        AxisDirection::RightToLeft,
        AxisDirection::TopToBottom,
        AxisDirection::BottomToTop,
    ] {
        let swept = mount(direction, Some(track), 0.7);
        for eighth in 0..8_u32 {
            let phase = f64::from(eighth) / 8.0;
            let at = start.saturating_add(round * 3 + round * eighth / 8);
            let (filled, band, clip) = shown(&swept, at);
            let (painted, expected, _) = shown(&mount(direction, None, phase), at);
            assert_eq!((painted, clip), (BONE_AT, Some(BONE_AT)), "{direction:?}");
            assert_eq!(filled.intersect(&BONE_AT), Some(BONE_AT), "covers it all");
            for (place, expected) in band.iter().zip(expected) {
                assert!(
                    (place.0 - expected.0).abs() < 1e-9 && (place.1 - expected.1).abs() < 1e-9,
                    "{direction:?} at {phase}: {band:?}, painted {expected:?}"
                );
            }
        }
    }

    let band = Some(ShimmerBand::new(HIGHLIGHT));
    let alone = RenderSkeleton::new(BONE, band, Rc::new(held(0.5))).with_sweep(Some(track));
    let alone = RenderTester::mount(box_node(Mounted::new(alone)))
        .with_size(Size::new(40.0, 10.0))
        .run_frame();
    assert_eq!(rrect_fills(&alone), [(BONE, None)]);
}

/// Mid-sweep the mask wraps the child in a shader-mask layer; at rest the
/// child paints without one. Hits pass through to the child either way.
fn harness_shimmer_mask_masks_only_mid_sweep() {
    let sweep = |progress: f64| {
        held(Some(ShimmerSweep {
            band: ShimmerBand::new(HIGHLIGHT),
            progress,
        }))
    };
    let masked = |proxy| {
        RenderTester::mount(
            box_node(Mounted::new(RenderShimmerMask::new(Rc::new(proxy))))
                .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
        )
        .with_constraints(loose(200.0))
        .run_frame()
    };
    let mid = masked(sweep(0.5));
    assert!(
        mid.structure().contains(&"ShaderMask"),
        "{:?}",
        mid.structure()
    );
    assert_eq!(mid.hit_first(20.0, 20.0), Some(mid.id("child")));
    for proxy in [sweep(0.0), sweep(1.0), held(None)] {
        let rest = masked(proxy);
        assert!(
            !rest.structure().contains(&"ShaderMask"),
            "{:?}",
            rest.structure()
        );
    }
}

fn harness_sliver_constrained_cross_axis_limits_actual_layout_and_refuses_invalid_updates() {
    for horizontal in [false, true] {
        let child = if horizontal {
            RenderColoredBox::red(30.0, 200.0)
        } else {
            RenderColoredBox::red(200.0, 30.0)
        };
        let axis = if horizontal {
            AxisDirection::LeftToRight
        } else {
            AxisDirection::TopToBottom
        };
        let mut run = RenderTester::mount(
            box_node(RenderViewport::new(axis)).child(
                sliver_node(RenderSliverConstrainedCrossAxis::try_new(40.0).unwrap())
                    .label("limit")
                    .child(
                        sliver_node(RenderSliverToBoxAdapter::new())
                            .label("adapter")
                            .child(box_node(child).label("content")),
                    ),
            ),
        )
        .with_size(Size::new(100.0, 100.0))
        .run_frame();
        let id = run.id("limit");
        for extent in [40.0, 15.5, 0.0, 200.0] {
            flui_rendering::testing::update_render_object::<RenderSliverConstrainedCrossAxis>(
                run.owner_mut(),
                id,
                |object| object.set_max_extent(extent).unwrap(),
            );
            run.pump();
            let actual = extent.min(100.0);
            let size = run.box_geometry(run.id("content"));
            assert_eq!(if horizontal { size.height } else { size.width }, actual);
            let mut expected = run.sliver_geometry(run.id("adapter"));
            expected.cross_axis_extent = Some(actual);
            assert_eq!(run.sliver_geometry(id), expected);
            assert_eq!(
                run.hit_first(5.0, 5.0),
                (actual > 5.0).then(|| run.id("content"))
            );
        }
        for invalid in [-1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(RenderSliverConstrainedCrossAxis::try_new(invalid).is_err());
            run.update::<RenderSliverConstrainedCrossAxis>(id, |object| {
                assert!(object.set_max_extent(invalid).is_err());
            });
            run.pump();
            assert_eq!(run.sliver_geometry(id).cross_axis_extent, Some(100.0));
        }
    }
}

fn harness_sliver_semantics_annotations_preserves_geometry_paint_and_hits() {
    let mut configuration = labelled("sliver region");
    configuration.set_semantics_boundary(true);
    let run = RenderTester::mount(viewport_multi([sliver_node(Mounted::new(
        RenderSliverSemanticsAnnotations::from_configuration(configuration),
    ))
    .label("annotation")
    .child(
        sliver_node(RenderSliverToBoxAdapter::new())
            .label("adapter")
            .child(box_node(RenderColoredBox::green(40.0, 30.0)).label("content")),
    )]))
    .with_size(Size::new(100.0, 100.0))
    .with_semantics_enabled()
    .run_frame();
    assert_eq!(
        run.sliver_geometry(run.id("annotation")),
        run.sliver_geometry(run.id("adapter"))
    );
    assert_eq!(
        run.sliver_geometry(run.id("annotation")).scroll_extent,
        30.0
    );
    assert!(run.painted());
    assert!(run.hit(10.0, 10.0).contains(&run.id("content")));
    assert!(
        run.owner()
            .semantics_owner()
            .expect("enabled semantics")
            .tree()
            .iter()
            .any(|(_, node)| node.label() == Some("sliver region"))
    );
}

fn harness_semantics_annotations_builds_semantics_node_and_passes_layout() {
    let mut configuration = labelled("Submit");
    configuration.set_role(SemanticsRole::Button);
    configuration.set_enabled(Some(true));
    configuration.set_toggled(Some(Toggled::Off));

    let run = RenderTester::mount(
        annotated(
            RenderSemanticsAnnotations::from_configuration(configuration).with_container(true),
        )
        .label("semantics")
        .child(box_node(RenderSizedBox::new(Some(40.0), Some(20.0)))),
    )
    .with_constraints(loose(200.0))
    .with_semantics_enabled()
    .run_to_semantics();

    assert_eq!(run.box_geometry(run.id("semantics")), Size::new(40.0, 20.0),);
    assert_eq!(
        run.node_snapshot(run.id("semantics"))
            .get::<bool>("container"),
        Ok(true),
    );

    let owner = run.semantics_owner().expect("semantics enabled");
    let root_id = owner.root().expect("root semantics node");
    let node = owner.get(root_id).expect("root id must resolve");

    assert_eq!(owner.tree().len(), 1);
    assert_eq!(node.label(), Some("Submit"));
    assert_eq!(node.config().role(), SemanticsRole::Button);
    assert_eq!(node.config().is_enabled(), Some(true));
    assert_eq!(node.config().toggled(), Some(Toggled::Off));
}

/// Its scroll position marks it: neither a scroll nor new extents touch the node otherwise. One it
/// no longer describes does not.
#[test]
fn harness_semantics_annotations_are_published_with_their_scroll_position() {
    let described =
        |position: &ScrollPosition| Some((position.clone(), AxisDirection::TopToBottom));
    let (mut first, writes_first) = ScrollPosition::with_writer(0.0);
    let (second, writes_second) = ScrollPosition::with_writer(5.0);
    let list = |position: &ScrollPosition| {
        RenderSemanticsAnnotations::from_configuration(labelled("List"))
            .with_container(true)
            .with_scroll_source(described(position))
    };
    let mut run = RenderTester::mount(
        annotated(list(&first))
            .label("semantics")
            .child(box_node(RenderSizedBox::new(Some(40.0), Some(20.0)))),
    )
    .with_constraints(loose(200.0))
    .with_semantics_enabled()
    .run_frame();
    let published = |run: &FrameRun| {
        let owner = run.owner().semantics_owner().expect("semantics enabled");
        let root = owner.root().expect("root semantics node");
        let config = owner.get(root).expect("root id must resolve").config();
        (config.scroll_position(), config.scroll_extent_max())
    };

    first.apply_content_dimensions(0.0, 300.0);
    run.pump();
    assert_eq!(published(&run), (Some(0.0), Some(300.0)));
    writes_first.set_pixels(40.0, OffsetWriteCause::UserInput);
    run.pump();
    assert_eq!(published(&run), (Some(40.0), Some(300.0)));

    let node = run.id("semantics");
    update_render_object::<Mounted<RenderSemanticsAnnotations>>(run.owner_mut(), node, |shown| {
        shown.update(&mut list(&second))
    });
    run.pump();
    assert_eq!(published(&run).0, Some(5.0));
    writes_first.set_pixels(60.0, OffsetWriteCause::UserInput);
    assert!(
        !run.owner().has_dirty_nodes(),
        "a position it no longer describes marks nothing"
    );
    writes_second.set_pixels(9.0, OffsetWriteCause::UserInput);
    run.pump();
    assert_eq!(published(&run).0, Some(9.0));
}

#[derive(Debug)]
struct RegionPainter {
    regions: Rc<std::cell::RefCell<Vec<flui_semantics::SemanticsRegion>>>,
    size: Rc<Cell<Size>>,
}

impl CustomPainter for RegionPainter {
    fn paint(&self, _ctx: &mut CustomPaintContext<'_>) {}
    fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
        false
    }
    fn semantics_regions(&self, size: Size) -> Vec<flui_semantics::SemanticsRegion> {
        self.size.set(size);
        self.regions.borrow().clone()
    }
}

fn semantic_region(key: u64, label: &str, x: f64) -> flui_semantics::SemanticsRegion {
    flui_semantics::SemanticsRegion::new(
        flui_semantics::SemanticsRegionKey(key),
        Rect::from_origin_size(Point::new(x, 2.0), Size::new(8.0, 6.0)),
        labelled(label),
    )
}

#[derive(Debug)]
struct RepaintingRegions {
    source: Rc<flui_foundation::ChangeNotifier>,
    regions: Rc<std::cell::RefCell<Vec<flui_semantics::SemanticsRegion>>>,
}

impl CustomPainter for RepaintingRegions {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let canvas = ctx.canvas();
        for region in self.regions.borrow().iter() {
            canvas.draw_rect(region.rect, &Paint::fill(Color::RED));
        }
    }
    fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
        true
    }
    fn repaint(&self) -> Option<Rc<dyn flui_foundation::Listenable>> {
        Some(self.source.clone())
    }
    fn semantics_regions(&self, _size: Size) -> Vec<flui_semantics::SemanticsRegion> {
        self.regions.borrow().clone()
    }
}

fn harness_custom_paint_repaint_refreshes_region_geometry_identity_and_actions() {
    use flui_semantics::{ActionCall, SemanticsAction, SemanticsActionRequest};
    use std::sync::atomic::{AtomicUsize, Ordering};
    for foreground in [false, true] {
        let old_calls = Arc::new(AtomicUsize::new(0));
        let new_calls = Arc::new(AtomicUsize::new(0));
        let authored = |label, x, calls: Arc<AtomicUsize>| {
            let mut region = semantic_region(1, label, x);
            region.config.set_role(SemanticsRole::Button);
            region.config.add_action(
                SemanticsAction::Click,
                SemanticsActionHandler::new(move |_| {
                    calls.fetch_add(1, Ordering::Relaxed);
                }),
            );
            region
        };
        let source = Rc::new(flui_foundation::ChangeNotifier::new());
        let regions = Rc::new(std::cell::RefCell::new(vec![authored(
            "Old region",
            1.0,
            old_calls.clone(),
        )]));
        let painter: Rc<dyn CustomPainter> = Rc::new(RepaintingRegions {
            source: source.clone(),
            regions: regions.clone(),
        });
        let object = if foreground {
            custom_paint(None, Some(painter), Size::new(40.0, 40.0))
        } else {
            custom_paint(Some(painter), None, Size::new(40.0, 40.0))
        };
        let mut run = RenderTester::mount(box_node(object))
            .with_size(Size::new(40.0, 40.0))
            .with_semantics_enabled()
            .run_frame();
        let initial = semantics_content(&run);
        assert_eq!(initial.len(), 1);
        let id = initial[0].1;
        *regions.borrow_mut() = vec![authored("New region", 11.0, new_calls.clone())];
        source.notify_listeners();
        run.pump();
        assert_eq!(
            semantics_content(&run),
            vec![(
                "New region".to_owned(),
                id,
                Rect::from_xywh(11.0, 2.0, 8.0, 6.0)
            )],
            "a repainting region keeps identity but refreshes accessible content: foreground={foreground}"
        );
        click(&run, id);
        assert_eq!(
            (
                old_calls.load(Ordering::Relaxed),
                new_calls.load(Ordering::Relaxed)
            ),
            (0, 1)
        );
        regions.borrow_mut().clear();
        source.notify_listeners();
        run.pump();
        assert_eq!(semantics_content(&run), []);
        assert!(
            run.owner()
                .semantics_owner()
                .unwrap()
                .resolve_action(SemanticsActionRequest::new(id, ActionCall::click()))
                .is_err()
        );
    }
}

fn harness_custom_paint_region_barriers_follow_painter_placement_and_updates() {
    let annotation = |label| {
        annotated(
            RenderSemanticsAnnotations::from_configuration(labelled(label)).with_container(true),
        )
        .child(box_node(RenderSizedBox::new(Some(40.0), Some(40.0))))
    };
    for foreground in [false, true] {
        let source = Rc::new(flui_foundation::ChangeNotifier::new());
        let regions = Rc::new(std::cell::RefCell::new(vec![
            semantic_region(1, "earlier region", 1.0),
            semantic_region(2, "mask control", 12.0),
            semantic_region(3, "later region", 23.0),
        ]));
        let painter: Rc<dyn CustomPainter> = Rc::new(RepaintingRegions {
            source: source.clone(),
            regions: regions.clone(),
        });
        let object = if foreground {
            custom_paint(None, Some(painter), Size::new(40.0, 40.0))
        } else {
            custom_paint(Some(painter), None, Size::new(40.0, 40.0))
        };
        let mut run = RenderTester::mount(
            box_node(Mounted::new(RenderFlex::row()))
                .child(annotation("earlier sibling"))
                .child(box_node(object).child(annotation("render child")))
                .child(annotation("later sibling")),
        )
        .with_size(Size::new(200.0, 100.0))
        .with_semantics_enabled()
        .run_frame();
        for blocking in [false, true, false] {
            regions.borrow_mut()[1]
                .config
                .set_blocks_previous_siblings(blocking);
            source.notify_listeners();
            run.pump();
            let labels: Vec<_> = semantics_content(&run)
                .into_iter()
                .map(|(label, _, _)| label)
                .collect();
            let expected = match (foreground, blocking) {
                (false, false) => vec![
                    "earlier sibling",
                    "earlier region",
                    "mask control",
                    "later region",
                    "render child",
                    "later sibling",
                ],
                (true, false) => vec![
                    "earlier sibling",
                    "render child",
                    "earlier region",
                    "mask control",
                    "later region",
                    "later sibling",
                ],
                (false, true) => vec![
                    "mask control",
                    "later region",
                    "render child",
                    "later sibling",
                ],
                (true, true) => vec!["mask control", "later region", "later sibling"],
            };
            assert_eq!(
                labels, expected,
                "foreground={foreground}, blocking={blocking}"
            );
        }
    }
}

fn semantics_content(
    run: &FrameRun,
) -> Vec<(String, flui_semantics::AccessibilityNodeId, Rect<f64>)> {
    fn walk(
        owner: &flui_semantics::SemanticsOwner,
        id: flui_foundation::SemanticsId,
        out: &mut Vec<(String, flui_semantics::AccessibilityNodeId, Rect<f64>)>,
    ) {
        let node = owner.get(id).expect("rooted semantics node");
        if let Some(label) = node.label() {
            out.push((
                label.to_owned(),
                node.accessibility_id().expect("addressable content"),
                owner
                    .tree()
                    .window_rect(id)
                    .expect("a live node has a rect"),
            ));
        }
        for &child in node.children() {
            walk(owner, child, out);
        }
    }
    let owner = run.owner().semantics_owner().expect("semantics enabled");
    let mut out = Vec::new();
    walk(owner, owner.root().expect("root semantics"), &mut out);
    out
}

#[derive(Debug)]
struct RegionCaptureDrop {
    dropped: Arc<std::sync::atomic::AtomicUsize>,
    fails: bool,
}

impl Drop for RegionCaptureDrop {
    fn drop(&mut self) {
        self.dropped
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        assert!(!self.fails, "rejected region capture retirement");
    }
}

#[derive(Debug)]
struct CapturingRegionPainter {
    invalid: Rc<Cell<bool>>,
    dropped: [Arc<std::sync::atomic::AtomicUsize>; 2],
    fails: [bool; 2],
    custom: bool,
    blocked: bool,
    duplicate: bool,
}

impl CustomPainter for CapturingRegionPainter {
    fn paint(&self, _ctx: &mut CustomPaintContext<'_>) {}
    fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
        false
    }
    fn semantics_regions(&self, _size: Size) -> Vec<flui_semantics::SemanticsRegion> {
        if !self.invalid.get() {
            return vec![semantic_region(1, "Retained presentation", 1.0)];
        }
        (0..2)
            .map(|index| {
                let capture = RegionCaptureDrop {
                    dropped: self.dropped[index].clone(),
                    fails: self.fails[index],
                };
                let key = if self.duplicate { 1 } else { index as u64 + 1 };
                let mut region = semantic_region(key, "Draft region", index as f64);
                let handler = SemanticsActionHandler::new(move |_| {
                    std::hint::black_box(&capture);
                });
                if self.custom {
                    region.config.add_custom_action("Inspect region", handler);
                } else {
                    region
                        .config
                        .add_action(flui_semantics::SemanticsAction::Click, handler);
                }
                region.config.set_blocks_user_actions(self.blocked);
                region
            })
            .collect()
    }
}

#[derive(Debug)]
struct CapturingSemanticsMerge {
    invalid: Rc<Cell<bool>>,
    dropped: Arc<std::sync::atomic::AtomicUsize>,
}

inspect_nothing!(CapturingSemanticsMerge);

impl RenderBox for CapturingSemanticsMerge {
    type Arity = flui_foundation::Single;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        ctx.layout_child(0, *ctx.constraints())
    }

    fn describe_semantics_configuration(&self, config: &mut SemanticsConfiguration) {
        config.set_merging_semantics_of_descendants(true);
        if self.invalid.get() {
            let capture = RegionCaptureDrop {
                dropped: self.dropped.clone(),
                fails: true,
            };
            config.add_action(
                flui_semantics::SemanticsAction::Click,
                SemanticsActionHandler::new(move |_| {
                    std::hint::black_box(&capture);
                }),
            );
        }
    }
}

fn harness_rejected_semantics_drafts_preserve_the_error_and_destroy_the_callbacks() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    #[derive(Clone, Copy, Debug)]
    enum Host {
        Merge,
        AuthoredMerge,
        Direct,
    }
    let policies = [(false, false), (false, true), (true, false), (true, true)];
    for (host, custom, blocked, fails) in [Host::Merge, Host::AuthoredMerge, Host::Direct]
        .into_iter()
        .flat_map(|host| {
            policies.into_iter().flat_map(move |(custom, blocked)| {
                [[false, false]].map(|fails| (host, custom, blocked, fails))
            })
        })
    {
        let invalid = Rc::new(Cell::new(false));
        let dropped = [Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0))];
        let parent_dropped = Arc::new(AtomicUsize::new(0));
        let paint = box_node(custom_paint(
            Some(Rc::new(CapturingRegionPainter {
                invalid: invalid.clone(),
                dropped: dropped.clone(),
                fails,
                custom,
                blocked,
                duplicate: true,
            })),
            None,
            Size::new(40.0, 40.0),
        ));
        let root = match host {
            Host::Merge => box_node(Mounted::new(RenderMergeSemantics::default())).child(paint),
            Host::AuthoredMerge => box_node(CapturingSemanticsMerge {
                invalid: invalid.clone(),
                dropped: parent_dropped.clone(),
            })
            .child(paint),
            Host::Direct => paint,
        };
        let mut run = RenderTester::mount(root)
            .with_size(Size::new(40.0, 40.0))
            .with_semantics_enabled()
            .run_frame();
        let original = semantics_content(&run);
        invalid.set(true);
        let root = run.root();
        run.owner_mut().mark_needs_semantics(root);
        let outcome = flui_foundation::panic::catch(|| run.try_pump());
        assert!(
            outcome.is_ok(),
            "rejected callbacks replace the primary semantics error: host={host:?}, custom={custom}, blocked={blocked}, fails={fails:?}"
        );
        let error = outcome
            .unwrap()
            .expect_err("duplicate keys reject the draft");
        assert!(
            error.to_string().contains("duplicate semantics region key"),
            "{error}"
        );
        assert_eq!(
            dropped
                .iter()
                .map(|counter| counter.load(Ordering::Relaxed))
                .collect::<Vec<_>>(),
            [1, 1],
            "rejected callbacks are destroyed with the draft"
        );
        assert_eq!(
            parent_dropped.load(Ordering::Relaxed),
            usize::from(matches!(host, Host::AuthoredMerge)),
            "overwritten receiver callbacks are destroyed too"
        );
        assert_eq!(semantics_content(&run), original);
        assert!(!run.owner().is_assembling_semantics());
        invalid.set(false);
        run.pump();
        assert_eq!(
            semantics_content(&run),
            original,
            "the accepted marks remain retryable without a new invalidation"
        );
    }
}

fn harness_a_moved_region_painter_retires_the_handlers_it_replaces_after_the_phase() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let invalid = Rc::new(Cell::new(false));
    let dropped = [Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0))];
    let paint = box_node(custom_paint(
        Some(Rc::new(CapturingRegionPainter {
            invalid: invalid.clone(),
            dropped: dropped.clone(),
            fails: [true, false],
            custom: false,
            blocked: false,
            duplicate: false,
        })),
        None,
        Size::new(40.0, 40.0),
    ));
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderPadding::new(EdgeInsets::new(
            0.0, 0.0, 0.0, 0.0,
        ))))
        .child(
            box_node(Mounted::new(RenderTransform::new(Matrix4::IDENTITY)))
                .label("transform")
                .child(paint),
        ),
    )
    .with_size(Size::new(80.0, 80.0))
    .with_semantics_enabled()
    .run_frame();
    // From here on every call of `semantics_regions` hands out handlers whose
    // captures panic when they are destroyed.
    invalid.set(true);
    let transform = run.id("transform");
    let move_to = |run: &mut flui_rendering::testing::FrameRun, x| {
        flui_rendering::testing::update_render_object::<Mounted<RenderTransform>>(
            run.owner_mut(),
            transform,
            |node| node.update(&mut RenderTransform::new(Matrix4::translation(x, 0.0, 0.0))),
        );
        flui_foundation::panic::catch(|| run.try_pump())
    };
    let published = |run: &flui_rendering::testing::FrameRun| {
        semantics_content(run)
            .into_iter()
            .filter(|(label, _, _)| label == "Draft region")
            .map(|(_, _, rect)| rect.left())
            .collect::<Vec<_>>()
    };
    assert!(
        matches!(move_to(&mut run, 10.0), Ok(Ok(_))),
        "the painter is asked once, so no handler is left over"
    );
    assert_eq!(published(&run), [10.0, 11.0]);
    assert_eq!(dropped[0].load(Ordering::Relaxed), 0);

    assert!(
        move_to(&mut run, 20.0).is_err(),
        "the destroyed capture's panic reaches the caller"
    );
    assert!(
        !run.owner().is_assembling_semantics(),
        "the phase closed before any capture was destroyed"
    );
    assert_eq!(
        published(&run),
        [20.0, 21.0],
        "the move published the regions before the ones they replace retired"
    );
    assert_eq!(dropped[0].load(Ordering::Relaxed), 1);
    // The published handlers carry panicking captures too; they retire with
    // the owner.
    let _ = flui_foundation::panic::catch(move || drop(run));
}

fn harness_accepted_semantics_drafts_retire_filtered_callbacks() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    // Both regions register Click under one forced merge and neither declares
    // a state Click changes, so the first in fold order keeps it (ADR-0392)
    // and the second region's handler is the one the fold leaves behind and
    // retires after the phase.
    for (custom, blocked, expected) in [
        (false, false, [0, 1]),
        (false, true, [1, 1]),
        (true, false, [0, 0]),
        (true, true, [1, 1]),
    ] {
        let dropped = [Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0))];
        let paint = box_node(custom_paint(
            Some(Rc::new(CapturingRegionPainter {
                invalid: Rc::new(Cell::new(true)),
                dropped: dropped.clone(),
                fails: [false, false],
                custom,
                blocked,
                duplicate: false,
            })),
            None,
            Size::new(40.0, 40.0),
        ));
        let run = RenderTester::mount(
            box_node(Mounted::new(RenderMergeSemantics::default())).child(paint),
        )
        .with_size(Size::new(40.0, 40.0))
        .with_semantics_enabled()
        .run_frame();
        let counts = || {
            dropped
                .each_ref()
                .map(|count| count.load(Ordering::Relaxed))
        };
        assert_eq!(
            counts(),
            expected,
            "accepted filtered handlers retire normally: custom={custom}, blocked={blocked}"
        );
        drop(run);
        assert_eq!(
            counts(),
            [1, 1],
            "published handlers retire with their owner"
        );
    }
}

fn harness_custom_paint_semantic_regions_keep_order_geometry_identity_and_actions() {
    use flui_semantics::{ActionCall, SemanticsAction, SemanticsActionRequest};
    use std::sync::atomic::{AtomicUsize, Ordering};
    let calls = Arc::new(AtomicUsize::new(0));
    let mut first = semantic_region(1, "first", 1.0);
    let count = calls.clone();
    first.config.set_role(SemanticsRole::Button);
    first.config.add_action(
        SemanticsAction::Click,
        SemanticsActionHandler::new(move |_| {
            count.fetch_add(1, Ordering::Relaxed);
        }),
    );
    let authored = Rc::new(std::cell::RefCell::new(vec![
        first,
        semantic_region(2, "second", 12.0),
    ]));
    let size = Rc::new(Cell::new(Size::ZERO));
    let background = Rc::new(RegionPainter {
        regions: authored.clone(),
        size: size.clone(),
    });
    let foreground = Rc::new(RegionPainter {
        regions: Rc::new(std::cell::RefCell::new(vec![semantic_region(
            1, "front", 24.0,
        )])),
        size: size.clone(),
    });
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderPadding::new(EdgeInsets::new(
            5.0, 0.0, 0.0, 10.0,
        ))))
        .child(
            box_node(custom_paint(Some(background), Some(foreground), Size::ZERO))
                .label("paint")
                .child(
                    annotated(
                        RenderSemanticsAnnotations::from_configuration(labelled("real child"))
                            .with_container(true),
                    )
                    .child(box_node(RenderSizedBox::fixed(40.0, 20.0))),
                ),
        ),
    )
    .with_constraints(loose(100.0))
    .with_semantics_enabled()
    .run_frame();
    let original = semantics_content(&run);
    assert_eq!(size.get(), Size::new(40.0, 20.0));
    assert_eq!(
        original
            .iter()
            .map(|entry| entry.0.as_str())
            .collect::<Vec<_>>(),
        ["first", "second", "real child", "front"]
    );
    assert_eq!(
        original[0].2,
        Rect::from_origin_size(Point::new(11.0, 7.0), Size::new(8.0, 6.0))
    );
    assert_ne!(
        original[0].1, original[3].1,
        "background and foreground have separate namespaces"
    );
    assert_eq!(
        original[0].1.as_u64() & flui_foundation::generation::DOMAIN_BIT,
        flui_foundation::generation::DOMAIN_BIT,
        "an authored region publishes the synthetic domain bit, which no render id carries"
    );
    let target = original[0].1;
    click(&run, target);
    assert_eq!(calls.load(Ordering::Relaxed), 1);

    authored.borrow_mut().swap(0, 1);
    authored.borrow_mut()[1].rect.min.x = 3.0;
    let host = run.id("paint");
    run.owner_mut().mark_needs_semantics(host);
    run.pump();
    let reordered = semantics_content(&run);
    assert_eq!(reordered[0].1, original[1].1);
    assert_eq!(reordered[1].1, target);
    assert_eq!(reordered[1].2.min.x, 13.0);
    let root = run.root();
    run.owner_mut().mark_needs_semantics(root);
    run.pump();
    assert_eq!(
        semantics_content(&run),
        reordered,
        "full rebuild retains authored identities"
    );

    let removed = authored.borrow_mut().remove(1);
    run.owner_mut().mark_needs_semantics(host);
    run.pump();
    assert!(
        run.owner()
            .semantics_owner()
            .unwrap()
            .resolve_action(SemanticsActionRequest::new(target, ActionCall::click()))
            .is_err()
    );
    authored.borrow_mut().push(removed);
    run.owner_mut().mark_needs_semantics(host);
    run.pump();
    assert_ne!(
        semantics_content(&run)[1].1,
        target,
        "a retired key gets a fresh identity"
    );
    assert_eq!(
        semantics_content(&run)[1].1.as_u64() & 0xFFFF_FFFF,
        target.as_u64() & 0xFFFF_FFFF,
        "the retired key's released slot is taken again, under its next generation"
    );
    assert_eq!(
        calls.load(Ordering::Relaxed),
        1,
        "stale action reached no handler"
    );

    let retained = semantics_content(&run)[1].1;
    run.owner_mut().set_semantics_enabled(false);
    run.owner_mut().set_semantics_enabled(true);
    run.pump();
    assert_eq!(
        semantics_content(&run)[1].1,
        retained,
        "accessibility toggle retains mounted keys"
    );
}

fn harness_custom_paint_regions_obey_merge_exclude_and_action_blocking() {
    use flui_semantics::{ActionCall, SemanticsAction, SemanticsActionRequest};
    for policy in ["merge", "exclude", "blocked"] {
        let mut region = semantic_region(1, "painted", 1.0);
        region.config.set_role(SemanticsRole::Button);
        region
            .config
            .add_action(SemanticsAction::Click, SemanticsActionHandler::new(|_| {}));
        let painter = Rc::new(RegionPainter {
            regions: Rc::new(std::cell::RefCell::new(vec![region])),
            size: Rc::new(Cell::new(Size::ZERO)),
        });
        let child = box_node(custom_paint(Some(painter), None, Size::new(40.0, 20.0)));
        let spec = match policy {
            "merge" => box_node(Mounted::new(RenderMergeSemantics::default())).child(child),
            "exclude" => box_node(Mounted::new(RenderExcludeSemantics::new(true))).child(child),
            _ => annotated(RenderSemanticsAnnotations::default().with_block_user_actions(true))
                .child(child),
        };
        let run = RenderTester::mount(spec)
            .with_constraints(loose(100.0))
            .with_semantics_enabled()
            .run_frame();
        let owner = run.owner().semantics_owner().unwrap();
        if policy == "exclude" {
            assert_eq!(semantics_content(&run), []);
        } else if policy == "merge" {
            assert_eq!(owner.tree().len(), 1);
            assert_eq!(semantics_content(&run)[0].0, "painted");
        } else {
            let target = semantics_content(&run)[0].1;
            assert!(
                owner
                    .resolve_action(SemanticsActionRequest::new(target, ActionCall::click()))
                    .is_err(),
                "inherited semantics policy blocks region actions"
            );
        }
    }
}

fn harness_custom_paint_region_failure_keeps_all_anchors_and_retries() {
    let lists: Vec<_> = ["left", "right"]
        .into_iter()
        .map(|label| {
            Rc::new(std::cell::RefCell::new(vec![semantic_region(
                1, label, 1.0,
            )]))
        })
        .collect();
    let mut spec = box_node(Mounted::new(RenderFlex::row()));
    for (index, regions) in lists.iter().enumerate() {
        spec = spec.child(
            annotated(RenderSemanticsAnnotations::default().with_container(true)).child(
                box_node(custom_paint(
                    Some(Rc::new(RegionPainter {
                        regions: regions.clone(),
                        size: Rc::new(Cell::new(Size::ZERO)),
                    })),
                    None,
                    Size::new(40.0, 20.0),
                ))
                .label(if index == 0 {
                    "left paint"
                } else {
                    "right paint"
                }),
            ),
        );
    }
    let mut run = RenderTester::mount(spec)
        .with_constraints(loose(200.0))
        .with_semantics_enabled()
        .run_frame();
    let original = semantics_content(&run);
    lists[0].borrow_mut()[0].config.set_label("updated left");
    lists[1]
        .borrow_mut()
        .push(semantic_region(1, "duplicate right", 12.0));
    for label in ["left paint", "right paint"] {
        let id = run.id(label);
        run.owner_mut().mark_needs_semantics(id);
    }
    // Use the fallible public frame entry instead of the harness's success-only pump.
    let result = run.try_pump();
    let error = result.expect_err("duplicate keys refuse the complete pass");
    assert!(
        error.to_string().contains("duplicate semantics region key"),
        "{error}"
    );
    assert_eq!(
        semantics_content(&run),
        original,
        "no anchor was partially committed"
    );
    assert!(!run.owner().is_assembling_semantics());
    lists[1].borrow_mut().pop();
    // No new invalidation: the refused pass still owes the accepted marks.
    run.pump();
    let updated = semantics_content(&run);
    assert_eq!(updated[0].0, "updated left");
    assert_eq!(updated[0].1, original[0].1);
    assert_eq!(updated[1].1, original[1].1);

    // Repeat with the failure on the other anchor. Neither iteration order may
    // let the healthy anchor commit before a competing invalid contribution.
    lists[1].borrow_mut()[0].config.set_label("updated right");
    lists[0]
        .borrow_mut()
        .push(semantic_region(1, "duplicate left", 12.0));
    for label in ["left paint", "right paint"] {
        let id = run.id(label);
        run.owner_mut().mark_needs_semantics(id);
    }
    let result = run.try_pump();
    assert!(result.is_err());
    assert_eq!(semantics_content(&run), updated);
    lists[0].borrow_mut().pop();
    run.pump();
    assert_eq!(semantics_content(&run)[1].0, "updated right");
}

fn harness_custom_paint_regions_project_clip_and_rebind_owner() {
    use flui_semantics::{SemanticsIdentitySource, SemanticsNode, SemanticsOwner};
    let mut region = semantic_region(1, "projected", 2.0);
    region.transform = Matrix4::translation(3.0, 4.0, 0.0);
    let regions = Rc::new(std::cell::RefCell::new(vec![region]));
    let painter = Rc::new(RegionPainter {
        regions: regions.clone(),
        size: Rc::new(Cell::new(Size::ZERO)),
    });
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderClipRect::new(Clip::HardEdge))).child(
            box_node(custom_paint(Some(painter), None, Size::new(10.0, 10.0))).label("paint"),
        ),
    )
    .with_constraints(loose(100.0))
    .with_semantics_enabled()
    .run_frame();
    let original = semantics_content(&run);
    assert_eq!(original[0].2, Rect::from_xywh(5.0, 6.0, 5.0, 4.0));
    // An incoming owner allocated under another source may reuse an existing raw
    // region ID. The pipeline must discard that foreign tree before publication.
    let mut foreign_source = SemanticsIdentitySource::default();
    let foreign_id = foreign_source.allocate(1).unwrap()[0];
    let updates = Rc::new(std::cell::RefCell::new(Vec::new()));
    let delivered = updates.clone();
    let mut owner = SemanticsOwner::new(Rc::new(move |update| {
        delivered.borrow_mut().push(update.clone());
    }));
    let node = owner.insert(
        SemanticsNode::new()
            .with_region(foreign_id, run.root(), None)
            .with_config(labelled("foreign")),
    );
    owner.set_root(Some(node));
    owner.flush();
    run.owner_mut().set_semantics_owner(Some(owner));
    run.pump();
    assert_eq!(
        semantics_content(&run),
        original,
        "owner replacement rebuilds under the pipeline authority"
    );
    {
        let published = updates.borrow();
        assert_eq!(
            published.len(),
            2,
            "foreign and rebound trees both reached the adapter"
        );
        let rebound = &published[1];
        assert!(
            rebound.tree.is_some(),
            "root identity replacement requires a self-contained update"
        );
        assert!(
            rebound
                .nodes
                .iter()
                .all(|(_, node)| node.label() != Some("foreign"))
        );
        let (id, node) = rebound
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("projected"))
            .expect("region published");
        assert_eq!(id.0, original[0].1.as_u64());
        let bounds = node.bounds().expect("published bounds");
        assert_eq!(
            (bounds.x0, bounds.y0, bounds.x1, bounds.y1),
            (5.0, 6.0, 10.0, 10.0)
        );
    }
    regions.borrow_mut()[0].transform = Matrix4::scaling(f64::MAX, f64::MAX, 1.0);
    let paint = run.id("paint");
    run.owner_mut().mark_needs_semantics(paint);
    run.pump();
    assert!(
        semantics_content(&run).is_empty(),
        "unrepresentable region bounds are not published"
    );
    regions.borrow_mut()[0].transform = Matrix4::translation(3.0, 4.0, 0.0);
    run.owner_mut().mark_needs_semantics(paint);
    run.pump();
    assert_eq!(
        semantics_content(&run),
        original,
        "still-authored clipped or unrepresentable regions retain identity"
    );
}

fn harness_indexed_semantics_reports_its_index_and_only_republishes_on_change() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderIndexedSemantics::new(11)))
            .label("indexed")
            .child(annotated(RenderSemanticsAnnotations::from_configuration(
                labelled("Row"),
            ))),
    )
    .with_constraints(loose(200.0))
    .with_semantics_enabled()
    .run_to_semantics();

    let owner = run.semantics_owner().expect("semantics enabled");
    let root_id = owner.root().expect("indexed semantics root");
    let node = owner.get(root_id).expect("root id must resolve");
    assert_eq!(
        node.config().position_in_set(),
        Some(11),
        "the index reaches the semantics configuration zero-based, as the \
         reference carries it",
    );

    // An item's wrapper is rebuilt every time the band moves, so an update that always
    // marked would republish the subtree's semantics on every frame of a scroll.
    let mut object = Mounted::new(RenderIndexedSemantics::new(11));
    assert_eq!(
        object.update(&mut RenderIndexedSemantics::new(11)),
        flui_rendering::RenderUpdateImpact::NONE,
        "an unchanged index must not request a semantics update",
    );
    assert_eq!(
        object.update(&mut RenderIndexedSemantics::new(12)),
        flui_rendering::RenderUpdateImpact::SEMANTICS,
    );
}

fn harness_merge_semantics_collapses_descendant_boundaries() {
    let alpha = labelled("Alpha");
    let mut beta = labelled("Beta");
    beta.set_role(SemanticsRole::Button);

    let run = RenderTester::mount(
        box_node(Mounted::new(RenderMergeSemantics::default()))
            .label("merge")
            .child(
                box_node(Mounted::new(RenderStack::new()))
                    .child(annotated(RenderSemanticsAnnotations::from_configuration(
                        alpha,
                    )))
                    .child(annotated(
                        RenderSemanticsAnnotations::from_configuration(beta).with_container(true),
                    )),
            ),
    )
    .with_constraints(loose(200.0))
    .with_semantics_enabled()
    .run_to_semantics();

    let owner = run.semantics_owner().expect("semantics enabled");
    let root_id = owner.root().expect("merge semantics root");
    let node = owner.get(root_id).expect("root id must resolve");

    assert_eq!(
        owner.tree().len(),
        1,
        "RenderMergeSemantics must collapse both descendants into one node",
    );
    assert_eq!(node.children(), []);
    assert_eq!(node.config().role(), SemanticsRole::Button);
    let label = node.label().expect("merged label");
    assert!(label.contains("Alpha") && label.contains("Beta"));
}

fn harness_exclude_semantics_drops_descendant_content_but_keeps_layout() {
    let hidden = labelled("Hidden");

    let run = RenderTester::mount(
        box_node(Mounted::new(RenderExcludeSemantics::new(true)))
            .label("exclude")
            .child(
                annotated(RenderSemanticsAnnotations::from_configuration(hidden))
                    .child(box_node(RenderSizedBox::new(Some(24.0), Some(16.0)))),
            ),
    )
    .with_constraints(loose(200.0))
    .with_semantics_enabled()
    .run_to_semantics();

    assert_eq!(run.box_geometry(run.id("exclude")), Size::new(24.0, 16.0),);
    assert_eq!(
        run.node_snapshot(run.id("exclude"))
            .get::<bool>("excluding"),
        Ok(true),
    );

    let owner = run.semantics_owner().expect("semantics enabled");
    let root_id = owner.root().expect("root semantics node");
    let node = owner.get(root_id).expect("root id must resolve");

    assert_eq!(owner.tree().len(), 1);
    assert!(
        node.label().is_none(),
        "excluded descendant label must not merge into the root semantics node",
    );
}

fn harness_transform_paints_with_transform_layer() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderTransform::uniform_scale(2.0)))
            .child(box_node(RenderColoredBox::red(20.0, 20.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_frame();

    assert!(run.painted());
    assert!(run.structure().contains(&"Transform"));
}

fn harness_fitted_box_preserves_aspect_ratio_when_sizing_box() {
    // child 100×50 (aspect 2.0); under maxW=60 with loose height, Contain sizes
    // the BOX preserving aspect → (60, 30), not a plain clamp (60, 50). Before
    // the fix perform_layout used a plain constrain → (60, 50), disagreeing with
    // compute_dry_layout.
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderFittedBox::new(
            BoxFit::Contain,
            Alignment::CENTER,
            Clip::None,
        )))
        .child(box_node(RenderColoredBox::red(100.0, 50.0)).label("child")),
    )
    .with_constraints(BoxConstraints::new(0.0, 60.0, 0.0, f64::INFINITY))
    .run_layout();
    assert_eq!(run.box_geometry(run.root()), Size::new(60.0, 30.0));
}

fn harness_fractionally_sized_box_applies_width_factor() {
    let run = RenderTester::mount(
        box_node(Mounted::new(
            RenderFractionallySizedBox::new().with_width_factor(FractionFactor::HALF),
        ))
        .child(box_node(RenderColoredBox::red(10.0, 10.0)).label("child")),
    )
    .with_size(Size::new(200.0, 100.0))
    .run_layout();

    assert_eq!(run.box_geometry(run.id("child")).width, 100.0);
}

/// A box half the size of its tight 100×100 box each way centres its 50×50 child at (25, 25), and is
/// hit where the child is and nowhere else, with the child's entry moved by the offset its layout
/// committed.
///
/// Fails where the box answers for its whole size, answers for nothing, tests no child or the
/// wrong one, or hands the child a point its offset did not move.
fn harness_fractionally_sized_box_hits_its_child_where_layout_put_it() {
    let run = RenderTester::mount(
        box_node(Mounted::new(
            RenderFractionallySizedBox::new()
                .with_width_factor(FractionFactor::HALF)
                .with_height_factor(FractionFactor::HALF),
        ))
        .child(box_node(RenderColoredBox::red(10.0, 10.0)).label("child")),
    )
    .with_size(Size::new(100.0, 100.0))
    .run_frame();
    let child = run.id("child");

    assert_eq!(run.box_geometry(child), Size::new(50.0, 50.0));
    for (x, y) in [(25.5, 25.5), (50.0, 50.0), (74.5, 74.5)] {
        assert_eq!(
            run.hit(x, y),
            vec![child, run.root()],
            "on the child at ({x}, {y})"
        );
    }
    for (x, y) in [(24.5, 50.0), (75.5, 50.0), (50.0, 24.5), (50.0, 75.5)] {
        assert!(run.hit(x, y).is_empty(), "beside the child at ({x}, {y})");
    }
    let path = run.hit_with_transforms(50.0, 50.0);
    let (_, transform) = path
        .iter()
        .find(|(id, _)| *id == child)
        .expect("the child is on the hit path");
    let local = flui_rendering::testing::inspect::localize_hit_point(
        transform.expect("the child's entry records a transform"),
        50.0,
        50.0,
    );
    assert_eq!(
        local,
        Some(Offset::new(25.0, 25.0)),
        "the child's local point"
    );
}

fn harness_fractional_translation_hits_shifted_child_outside_own_bounds() {
    // translation (1.0, 0.0) shifts the 40×40 child to visual x ∈ [40, 80). A
    // pointer at (50, 20) is OUTSIDE the box's own [0,40) bounds but inside the
    // shifted child → must hit (child-local (10, 20)). The own-bounds check
    // is skipped; the prior `is_within_own_size` gate returned no hit here.
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderFractionalTranslation::translated(
            TranslationFraction::new(1.0, 0.0),
        )))
        .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_frame();

    assert_eq!(run.hit_first(50.0, 20.0), Some(run.id("child")));
}

fn harness_decorated_box_circle_shape_hit_test_misses_the_corner() {
    // BoxShape::Circle inscribes the circle in the shorter side (here: the
    // full 100x100 square, r=50, centered at (50,50)). (4,4) is inside the
    // 100x100 bounding rect but far outside the inscribed circle
    // (distance from center ~= 65 > 50), so it must MISS -- there is no
    // child to fall back to, so a hit at (4,4) means the decoration's own
    // shape (a plain rect fallback) wrongly claimed the corner.
    let run = RenderTester::mount(box_node(Mounted::new(RenderDecoratedBox::new(
        BoxDecoration::with_color(Color::RED).set_shape(BoxShape::Circle),
    ))))
    .with_size(Size::new(100.0, 100.0))
    .run_frame();

    assert_eq!(
        run.hit_first(4.0, 4.0),
        None,
        "a BoxShape::Circle decoration must not claim its corners as hits"
    );

    // Paired positive assertion: without this, `hit_test_self` returning
    // `false` unconditionally (never testing the circle at all, just
    // rejecting everything) would also make the corner-miss assertion
    // above pass.
    assert!(
        run.hit_first(50.0, 50.0).is_some(),
        "the center of a BoxShape::Circle decoration must still hit"
    );
}

/// A decoration whose radius is far past its height hit-tests the pill the
/// engine draws (radii fitted 100 → 10 on a 200x20 box, the readback row
/// `a_drawn_rrect_matches_hit_testing_with_oversized_radii`): the straight run
/// takes hits right up to its edges, and only the rounded ends cut.
fn harness_decorated_box_pill_hits_the_painted_radius() {
    use flui_painting::styling::{BorderRadius, BorderRadiusExt as _};

    let run = RenderTester::mount(box_node(Mounted::new(RenderDecoratedBox::new(
        BoxDecoration::with_color(Color::RED)
            .set_border_radius(Some(BorderRadius::circular(100.0))),
    ))))
    .with_size(Size::new(200.0, 20.0))
    .run_frame();

    for (x, y) in [(50.0, 2.0), (150.0, 18.0), (100.0, 10.0)] {
        assert!(
            run.hit_first(x, y).is_some(),
            "({x}, {y}) is on the painted pill"
        );
    }
    for (x, y) in [(0.5, 0.5), (199.5, 19.5)] {
        assert_eq!(
            run.hit_first(x, y),
            None,
            "({x}, {y}) is outside the pill's rounded end"
        );
    }
}

fn harness_decorated_box_paints_background_before_child() {
    // With the default `DecorationPosition::Background`, the decoration's fill must
    // land on the canvas BEFORE the child's. `run.painted()` (a layer tree
    // exists somewhere) would stay green even if the decoration painted the
    // wrong color or after the child instead of before it. Assert the actual
    // draw commands and their order, mirroring
    // `harness_custom_paint_orders_background_child_foreground`.
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderDecoratedBox::new(
            BoxDecoration::with_color(Color::RED),
        )))
        .child(box_node(RenderColoredBox::blue(40.0, 40.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_frame();

    // Layout stays a passthrough to the child even though paint now does
    // real work: the decorated box must not claim any size of its own.
    assert_eq!(run.box_geometry(run.root()), Size::new(40.0, 40.0));

    assert_eq!(
        run.draw_list().colors(),
        [Color::RED, Color::BLUE],
        "the decoration's background fill, then the child's fill"
    );
    let front = RenderDecoratedBox::new(BoxDecoration::with_color(Color::RED))
        .with_position(DecorationPosition::Foreground);
    let run = RenderTester::mount(
        box_node(Mounted::new(front))
            .child(box_node(RenderColoredBox::blue(40.0, 40.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    assert_eq!(run.draw_list().colors(), [Color::BLUE, Color::RED]);
}

/// A container fills its box with its decoration, its colour over that, and its child in front.
fn harness_container_paints_its_colours_behind_its_child() {
    let container = RenderContainer::new()
        .with_decoration(BoxDecoration::with_color(Color::RED))
        .with_color(Color::GREEN)
        .with_margin(EdgeInsets::all(2.0))
        .with_padding(EdgeInsets::all(3.0));
    let run = RenderTester::mount(
        box_node(Mounted::new(container))
            .child(box_node(RenderColoredBox::blue(40.0, 40.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    let drawn = run.draw_list();
    assert_eq!(drawn.colors(), [Color::RED, Color::GREEN, Color::BLUE]);
    let filled = drawn.iter().filter_map(|command| match &command.op {
        DrawOp::Rect { rect, .. } => Some(command.transform.transform_rect(rect)),
        _ => None,
    });
    let own = Rect::from_ltrb(2.0, 2.0, 48.0, 48.0);
    let child = Rect::from_ltrb(5.0, 5.0, 45.0, 45.0);
    assert_eq!(filled.collect::<Vec<_>>(), [own, own, child]);
}

fn harness_clip_rect_self_describes() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderClipRect::new(Clip::HardEdge)))
            .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_layout();

    assert_descendant_properties(&run.render_snapshot(), "RenderClipRect", &["clip_behavior"]);
    assert_eq!(run.box_geometry(run.root()), Size::new(40.0, 40.0));
}

fn harness_clip_rrect_wraps_child() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderClipRRect::new(Clip::AntiAlias)))
            .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_layout();

    assert_descendant_properties(
        &run.render_snapshot(),
        "RenderClipRRect",
        &["clip_behavior"],
    );
    assert_eq!(run.box_geometry(run.root()), Size::new(40.0, 40.0));
}

/// A pill whose radius is far past its height hit-tests the pill it paints:
/// the radii shrink to fit (100 → 10 on a 200x20 box), so the whole straight
/// run takes hits and only the rounded ends cut. Taken literally, the radius
/// would leave nothing but the centre column hittable.
///
/// At `Clip::None` the clip neither paints nor clips semantics, so it does not
/// clip hits either: the corner a clip would cut reaches the child.
fn harness_clip_rrect_pill_hit_tests_the_painted_radius() {
    use flui_painting::styling::{BorderRadius, BorderRadiusExt as _};

    let pill = |behavior| {
        RenderTester::mount(
            box_node(Mounted::new(RenderClipRRect::of(
                RRectClip(BorderRadius::circular(100.0)),
                behavior,
            )))
            .child(box_node(RenderColoredBox::red(200.0, 20.0)).label("child")),
        )
        .with_constraints(loose(400.0))
        .run_frame()
    };

    let run = pill(Clip::AntiAlias);
    assert_eq!(run.box_geometry(run.root()), Size::new(200.0, 20.0));
    let child = run.id("child");
    for (x, y) in [(50.0, 10.0), (150.0, 2.0), (100.0, 18.0), (5.0, 10.0)] {
        assert!(
            run.hit(x, y).contains(&child),
            "({x}, {y}) is inside the painted pill"
        );
    }
    for (x, y) in [(0.5, 0.5), (199.5, 19.5), (1.0, 3.0)] {
        assert!(
            !run.hit(x, y).contains(&child),
            "({x}, {y}) is outside the pill's rounded end"
        );
    }

    let run = pill(Clip::None);
    assert!(
        run.hit(0.5, 0.5).contains(&run.id("child")),
        "an unclipped pill's child takes the corner it paints"
    );
}

/// A superellipse clip paints its own layer and hit-tests the drawn curve,
/// which is fuller than a circular corner of the same radius: (4.5, 4.5) is
/// kept, though a rounded rectangle would cut it, and (1, 1) is cut.
fn harness_clip_rsuperellipse_hit_tests_the_drawn_curve() {
    use flui_foundation::geometry::{RSuperellipse, Radius};
    use flui_painting::styling::BorderRadius;

    let corner = Radius::circular(20.0);
    let radius = BorderRadius {
        top_left: corner,
        top_right: corner,
        bottom_right: corner,
        bottom_left: corner,
    };
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderClipRSuperellipse::of(
            RSuperellipseClip(radius),
            Clip::AntiAlias,
        )))
        .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_frame();

    assert_eq!(run.box_geometry(run.root()), Size::new(40.0, 40.0));
    let clips: Vec<RSuperellipse> = run
        .layer_tree()
        .expect("a painted frame")
        .iter()
        .filter_map(|(_, node)| match node.layer() {
            flui_layer::Layer::ClipSuperellipse(layer) => Some(layer.clip_superellipse()),
            _ => None,
        })
        .collect();
    assert_eq!(
        clips,
        [RSuperellipse::from_rect_circular(
            Rect::from_xywh(0.0, 0.0, 40.0, 40.0),
            20.0
        )]
    );
    let child = run.id("child");
    assert!(run.hit(20.0, 20.0).contains(&child));
    assert!(
        run.hit(4.5, 4.5).contains(&child),
        "inside the superellipse corner, outside a circular one"
    );
    assert!(
        !run.hit(1.0, 1.0).contains(&child),
        "outside the corner curve"
    );
}

fn harness_clip_oval_wraps_child() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderClipOval::new(Clip::AntiAlias)))
            .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_layout();

    assert_descendant_properties(&run.render_snapshot(), "RenderClipOval", &["clip_behavior"]);
    assert_eq!(run.box_geometry(run.root()), Size::new(40.0, 40.0));
}

fn harness_clip_path_wraps_child() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderClipPath::new(Clip::AntiAlias)))
            .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_layout();

    assert_descendant_properties(&run.render_snapshot(), "RenderClipPath", &["clip_behavior"]);
    assert_eq!(run.box_geometry(run.root()), Size::new(40.0, 40.0));
}

// ============================================================================
// RenderShaderMask / RenderBackdropFilter
// ============================================================================

/// A trivial shader for tests that don't care about the produced shader itself,
/// only that the mask machinery ran.
fn solid_white_shader() -> Shader {
    Shader::solid(Color::WHITE)
}

fn harness_shader_mask_paints_with_shader_mask_layer() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderShaderMask::new(solid_white_shader())))
            .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_frame();

    assert!(run.painted());
    assert!(run.structure().contains(&"ShaderMask"));
}

/// An annotated region covers its laid-out box at its painted position, and
/// the composited scene finds its value there and nowhere else; replacing
/// the value is paint-only, and the same `Arc` is no change.
fn harness_annotated_region_is_found_in_the_scene_over_its_box() {
    use std::sync::Arc;

    let value = Arc::new("toolbar");
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderPadding::new(EdgeInsets::new(
            20.0, 0.0, 0.0, 10.0,
        ))))
        .child(
            box_node(Mounted::new(RenderAnnotatedRegion::new(Arc::clone(&value))))
                .child(box_node(RenderColoredBox::red(40.0, 30.0)).label("child")),
        ),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    let tree = run.layer_tree().expect("a painted frame");
    let at = |x: f64, y: f64| tree.find_annotation::<&str>(Point::new(x, y)).map(|v| *v);
    assert_eq!(at(15.0, 25.0), Some("toolbar"));
    assert_eq!(at(49.0, 49.0), Some("toolbar"));
    assert_eq!(at(5.0, 25.0), None, "left of the box");
    assert_eq!(at(15.0, 55.0), None, "below the box");
    assert!(run.hit(15.0, 25.0).contains(&run.id("child")));

    let mut region = Mounted::new(RenderAnnotatedRegion::new(Arc::clone(&value)));
    assert_eq!(
        region.update(&mut RenderAnnotatedRegion::new(value)),
        flui_rendering::RenderUpdateImpact::NONE
    );
    assert_eq!(
        region.update(&mut RenderAnnotatedRegion::new(Arc::new("toolbar"))),
        flui_rendering::RenderUpdateImpact::PAINT
    );
}
fn harness_backdrop_filter_paints_with_backdrop_filter_layer() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderBackdropFilter::new(ImageFilter::blur(
            FilterLength::new(5.0),
        ))))
        .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_frame();

    assert!(run.painted());
    assert!(run.structure().contains(&"BackdropFilter"));
}

/// A grouped backdrop filter carries its group onto the layer it paints;
/// joining or leaving the group is paint-only.
fn harness_backdrop_filter_carries_its_group_to_the_layer() {
    use flui_layer::BackdropGroupKey;

    let group = BackdropGroupKey::new();
    let run = RenderTester::mount(
        box_node(Mounted::new(
            RenderBackdropFilter::new(ImageFilter::blur(FilterLength::new(5.0)))
                .with_group(group.clone()),
        ))
        .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    let groups: Vec<_> = run
        .layer_tree()
        .expect("a painted frame")
        .iter()
        .filter_map(|(_, node)| match node.layer() {
            flui_layer::Layer::BackdropFilter(layer) => Some(layer.group().cloned()),
            _ => None,
        })
        .collect();
    assert_eq!(groups, [Some(group.clone())]);

    let grouped = |group: Option<BackdropGroupKey>| {
        RenderBackdropFilter::new(ImageFilter::blur(FilterLength::new(5.0))).with_group(group)
    };
    let mut filter = Mounted::new(grouped(Some(group.clone())));
    assert_eq!(
        filter.update(&mut grouped(Some(group))),
        flui_rendering::RenderUpdateImpact::NONE
    );
    assert_eq!(
        filter.update(&mut grouped(None)),
        flui_rendering::RenderUpdateImpact::PAINT
    );
}

/// A magnifying backdrop filter keeps its focal point where its node put
/// it: the layer's transform, a node's padding away from the layer's origin,
/// still holds the node's own point still, under a composed filter too.
fn harness_backdrop_filter_transform_follows_its_node() {
    let focal = Point::new(20.0, 15.0);
    let magnify = ImageFilter::try_magnify(focal, 2.0).expect("a valid scale");
    for filter in [
        magnify.clone(),
        ImageFilter::Compose(vec![ImageFilter::blur(FilterLength::new(1.0)), magnify]),
    ] {
        let run = RenderTester::mount(
            box_node(Mounted::new(RenderPadding::new(EdgeInsets::new(
                20.0, 0.0, 0.0, 10.0,
            ))))
            .child(
                box_node(Mounted::new(RenderBackdropFilter::new(filter)))
                    .child(box_node(RenderColoredBox::red(40.0, 30.0))),
            ),
        )
        .with_constraints(loose(200.0))
        .run_frame();
        let transforms: Vec<[f64; 6]> = run
            .layer_tree()
            .expect("a painted frame")
            .iter()
            .filter_map(|(_, node)| match node.layer() {
                flui_layer::Layer::BackdropFilter(layer) => Some(layer.filter().clone()),
                _ => None,
            })
            .filter_map(|filter| match filter {
                ImageFilter::Compose(filters) => filters.into_iter().last(),
                other => Some(other),
            })
            .filter_map(|filter| match filter {
                ImageFilter::Transform { transform, .. } => Some(transform.inverse_coefficients()),
                _ => None,
            })
            .collect::<Vec<[f64; 6]>>();
        assert_eq!(transforms.len(), 1, "one transform filter: {transforms:?}");
        let [xx, yx, xy, yy, x0, y0] = transforms[0];
        // The node sits at (10, 20), so its focal point is (30, 35) in the
        // layer: the transform there must leave it in place.
        let (x, y) = (30.0, 35.0);
        let shows = (xx * x + xy * y + x0, yx * x + yy * y + y0);
        assert_eq!(shows, (x, y), "the focal point moved");
    }
}

// ============================================================================
// RenderLeaderLayer / RenderFollowerLayer
// ============================================================================

fn harness_leader_layer_always_pushes_layer_even_with_zero_children() {
    // Regression test for the highest-risk trap in the design research
    // plan: unlike ShaderMask/BackdropFilter's OWN no-child
    // test (which asserts the layer is ABSENT), `RenderLeaderLayer::paint`
    // pushes its `LeaderLayer` UNCONDITIONALLY — a childless leader is still
    // a coordinate anchor and must still appear in the structure.
    let run = RenderTester::mount(box_node(Mounted::new(RenderLeaderLayer::new(
        LayerLink::new(),
    ))))
    .with_constraints(loose(200.0))
    .run_frame();

    assert!(
        run.structure().contains(&"Leader"),
        "a childless Leader MUST still push its layer (unconditional push, \
         unlike ShaderMask/BackdropFilter): {:?}",
        run.structure(),
    );
}

/// A child is painted where it is laid out with a leader around it, and a follower's child at the
/// leader, however far from the origin of its own content the follower stands. A follower in what
/// another one shows is on its own leader.
fn harness_leader_and_follower_children_are_painted_in_their_places() {
    let (link, inner) = (LayerLink::new(), LayerLink::new());
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderStack::new()))
            .child(
                box_node(Mounted::new(RenderPadding::all(20.0))).child(
                    box_node(Mounted::new(RenderLeaderLayer::new(link)))
                        .child(box_node(RenderColoredBox::red(30.0, 30.0))),
                ),
            )
            .child(
                box_node(Mounted::new(RenderPadding::all(120.0)))
                    .child(box_node(Mounted::new(RenderLeaderLayer::new(inner)))),
            )
            .child(
                box_node(Mounted::new(RenderPadding::all(70.0))).child(
                    box_node(Mounted::new(RenderFollowerLayer::new(link))).child(
                        box_node(Mounted::new(RenderStack::new()))
                            .child(box_node(RenderColoredBox::red(10.0, 10.0)))
                            .child(
                                box_node(Mounted::new(RenderPadding::all(5.0))).child(
                                    box_node(Mounted::new(RenderFollowerLayer::new(inner)))
                                        .child(box_node(RenderColoredBox::red(6.0, 6.0))),
                                ),
                            ),
                    ),
                ),
            ),
    )
    .with_constraints(loose(300.0))
    .run_frame();
    let painted: Vec<Rect> = run
        .draw_list()
        .rects()
        .into_iter()
        .map(|(place, _)| place)
        .collect();
    assert_eq!(
        painted,
        [
            Rect::from_ltwh(20.0, 20.0, 30.0, 30.0),
            Rect::from_ltwh(20.0, 20.0, 10.0, 10.0),
            Rect::from_ltwh(120.0, 120.0, 6.0, 6.0),
        ]
    );
}

/// a leader+follower pair under two DIFFERENT
/// `Stack`-positioned `RenderRepaintBoundary` branches — the
/// cross-repaint-boundary case that motivated the whole render-time
/// resolution design — must hit-test the follower's child at the
/// follower's RESOLVED on-screen position, NOT at its plain tree-relative
/// position.
///
/// Tree (both branches are repaint boundaries, so paint.rs wraps each in
/// its own `Layer::Offset`):
///
/// ```text
/// RenderStack (300x300)
///  ├─ "branch_a" @ Stack(top:60, left:50) = RenderRepaintBoundary
///  │     └─ RenderLeaderLayer(link)         (no child — a pure anchor)
///  └─ "branch_b" @ Stack(top:0, left:0, width:300, height:300) = RenderRepaintBoundary
///        └─ RenderFollowerLayer(link)
///              └─ RenderAlign(TOP_LEFT)       (the `Positioned.fill` + `Align`
///                    └─ "follower_child"       idiom for a follower whose
///                       = RenderColoredBox      resolved position can land
///                         (30x30)               anywhere in the overlay)
/// ```
///
/// `branch_b` is given an explicit large size (rather than sizing tightly to
/// its own small content) for the SAME reason a real `CompositedTransformFollower`
/// is conventionally wrapped in `Positioned.fill`: the hit-test walk's
/// ancestor chain gates on each node's OWN untransformed bounds before the
/// follower's resolved-offset shift ever applies, so an ancestor sized only
/// to the follower's natural content could never geometrically reach a
/// resolved position that lands elsewhere. `RenderAlign` then hands the
/// small child loose constraints again, so `follower_child` keeps its
/// natural 30x30 size and precise position within the (now large) follower.
///
/// With default TOP_LEFT/TOP_LEFT anchors and zero target offset, the
/// resolved offset is exactly `branch_a`'s own Stack offset (50,60) —
/// `resolve_follower_transform` must walk BOTH ancestor chains to their common
/// ancestor (summing `branch_a`'s (50,60) and subtracting `branch_b`'s
/// (0,0)) rather than assuming a shared parent or a same-numbered offset.
fn harness_follower_layer_hit_tests_at_resolved_position_across_repaint_boundaries() {
    let link = LayerLink::new();

    let branch_a = box_node(Mounted::new(RenderRepaintBoundary))
        .label("branch_a")
        .with_stack_parent_data(StackParentData::new().with_top(60.0).with_left(50.0))
        .child(box_node(Mounted::new(RenderLeaderLayer::new(link))).label("leader"));

    let branch_b = box_node(Mounted::new(RenderRepaintBoundary))
        .label("branch_b")
        .with_stack_parent_data(
            StackParentData::new()
                .with_top(0.0)
                .with_left(0.0)
                .with_width(300.0)
                .with_height(300.0),
        )
        .child(
            box_node(Mounted::new(RenderFollowerLayer::new(link)))
                .label("follower")
                .child(
                    box_node(Mounted::new(RenderAlign::new(Alignment::TOP_LEFT)))
                        .child(box_node(RenderColoredBox::red(30.0, 30.0)).label("follower_child")),
                ),
        );

    let run = RenderTester::mount(
        box_node(Mounted::new(RenderStack::new()))
            .child(branch_a)
            .child(branch_b),
    )
    .with_size(Size::new(300.0, 300.0))
    .run_frame();

    // (a) A hit at the follower's RESOLVED on-screen position — the
    // leader's absolute anchor at `branch_a`'s Stack offset (50,60), well
    // inside the follower_child's resolved (50,60)-(80,90) rect — reaches
    // the follower's child.
    assert_eq!(
        run.hit_first(60.0, 70.0),
        Some(run.id("follower_child")),
        "a hit at the follower's RESOLVED on-screen position must reach \
         its child — this is the whole point of follower hit-testing"
    );

    // (b) A hit at the follower's plain TREE-RELATIVE position (inside
    // `follower_child`'s NATURAL (0,0)-(30,30) rect, where `branch_b` and
    // the follower itself sit) does NOT reach the child — a naive
    // structural-only forward (the older behavior) would have hit
    // it here instead, exactly backwards.
    assert_eq!(
        run.hit_first(10.0, 10.0),
        None,
        "a hit at the follower's plain TREE-RELATIVE position must NOT \
         reach its child — this is the regression proof that the fix is \
         real, not a no-op (a naive structural-only forward hits here)"
    );
}

/// A follower in a full-size overlay branch with a 30x30 child at its
/// resolved origin, the shape the rows below share.
fn follower_overlay(follower: RenderFollowerLayer) -> TreeNode {
    box_node(Mounted::new(RenderRepaintBoundary))
        .label("overlay")
        .with_stack_parent_data(
            StackParentData::new()
                .with_top(0.0)
                .with_left(0.0)
                .with_width(300.0)
                .with_height(300.0),
        )
        .child(
            box_node(Mounted::new(follower)).label("follower").child(
                box_node(Mounted::new(RenderAlign::new(Alignment::TOP_LEFT)))
                    .child(box_node(RenderColoredBox::red(30.0, 30.0)).label("follower_child")),
            ),
        )
}

/// A leader under a scale of 2 places its follower at the scaled anchor and
/// scales it: the leader sits at (25, 30) under the scale, (50, 60) on
/// screen, so the 30x30 child covers (50, 60)-(110, 120). A translation-only
/// resolution puts the child at (25, 30)-(55, 60) instead.
fn harness_follower_layer_hit_tests_under_a_scaled_leader() {
    let link = LayerLink::new();
    let scaled = box_node(Mounted::new(RenderTransform::new(Matrix4::scaling(
        2.0, 2.0, 1.0,
    ))))
    .with_stack_parent_data(
        StackParentData::new()
            .with_top(0.0)
            .with_left(0.0)
            .with_width(150.0)
            .with_height(150.0),
    )
    .child(
        box_node(Mounted::new(RenderPadding::new(EdgeInsets::new(
            30.0, 0.0, 0.0, 25.0,
        ))))
        .child(box_node(Mounted::new(RenderLeaderLayer::new(link))).label("leader")),
    );

    let run = RenderTester::mount(
        box_node(Mounted::new(RenderStack::new()))
            .child(scaled)
            .child(follower_overlay(RenderFollowerLayer::new(link))),
    )
    .with_size(Size::new(300.0, 300.0))
    .run_frame();

    assert_eq!(
        run.hit_first(100.0, 110.0),
        Some(run.id("follower_child")),
        "the scaled half of the follower's child takes the hit"
    );
    assert_eq!(
        run.hit_first(40.0, 40.0),
        None,
        "nothing of the follower is left at the leader's unscaled position"
    );
}

/// A follower laid out 10 px into its repaint boundary goes to its leader
/// whole, so under a scale of 2 its 10x10 child covers x = 0-20, and is hit
/// there: the 10 px are no part of the way to the leader.
fn harness_follower_layer_hit_tests_where_its_offset_content_paints() {
    let link = LayerLink::new();
    let scaled = box_node(Mounted::new(RenderTransform::new(Matrix4::scaling(
        2.0, 2.0, 1.0,
    ))))
    .with_stack_parent_data(
        StackParentData::new()
            .with_top(0.0)
            .with_left(0.0)
            .with_width(150.0)
            .with_height(150.0),
    )
    .child(box_node(Mounted::new(RenderLeaderLayer::new(link))).label("leader"));
    let overlay = box_node(Mounted::new(RenderRepaintBoundary))
        .with_stack_parent_data(
            StackParentData::new()
                .with_top(0.0)
                .with_left(0.0)
                .with_width(300.0)
                .with_height(300.0),
        )
        .child(
            box_node(Mounted::new(RenderPadding::new(EdgeInsets::new(
                0.0, 0.0, 0.0, 10.0,
            ))))
            .child(
                box_node(Mounted::new(RenderFollowerLayer::new(link))).child(
                    box_node(Mounted::new(RenderAlign::new(Alignment::TOP_LEFT)))
                        .child(box_node(RenderColoredBox::red(10.0, 10.0)).label("follower_child")),
                ),
            ),
        );

    let run = RenderTester::mount(
        box_node(Mounted::new(RenderStack::new()))
            .child(scaled)
            .child(overlay),
    )
    .with_size(Size::new(300.0, 300.0))
    .run_frame();

    assert_eq!(run.hit_first(15.0, 5.0), Some(run.id("follower_child")));
    assert_eq!(run.hit_first(25.0, 5.0), None);
}

/// A mounted follower of a name takes the link of the newest leader that claims it: a claim that is
/// made or dropped marks it for paint, with no change of its configuration.
///
/// Fails where the claims do not mark the follower, an older claim does not come back, or a follower
/// given another name listens to the one before.
fn harness_follower_layer_follows_the_newest_claim() {
    let claims = LinkClaims::new();
    let follower = Mounted::new(RenderFollowerLayer::of_claims(claims.clone()));
    let mut run = RenderTester::mount(box_node(follower).label("follower"))
        .with_size(Size::new(300.0, 300.0))
        .run_frame();
    let followed = |run: &FrameRun| {
        let tree = run.layer_tree().expect("the follower is painted");
        tree.iter().find_map(|(_, node)| match node.layer() {
            Layer::Follower(follower) => Some(follower.link()),
            _ => None,
        })
    };
    let vacant = followed(&run);
    let older = claims.claim();
    run.pump();
    assert_eq!(followed(&run), Some(older.link()));
    let newer = claims.claim();
    run.pump();
    assert_eq!(followed(&run), Some(newer.link()));
    drop(newer);
    run.pump();
    assert_eq!(followed(&run), Some(older.link()), "the older stands");
    drop(older);
    run.pump();
    assert_eq!(followed(&run), vacant, "nothing claims the name");

    // Given another name, it hears of the leaders of that one.
    let renamed = LinkClaims::new();
    let id = run.id("follower");
    let mut next = RenderFollowerLayer::of_claims(renamed.clone());
    update_render_object::<Mounted<RenderFollowerLayer>>(run.owner_mut(), id, |follower| {
        follower.update(&mut next)
    });
    run.pump();
    let first = renamed.claim();
    run.pump();
    assert_eq!(followed(&run), Some(first.link()), "the other name");
}

/// A listener that panics when a name is claimed leaves it to the claim before, and the panic
/// reaches the one that claims.
///
/// Fails where the refused claim stands, or tells the listener again while the panic unwinds, which
/// aborts.
fn harness_follower_layer_a_claim_a_listener_refuses_does_not_stand() {
    let claims = LinkClaims::new();
    let older = claims.claim();
    let heard = Rc::new(Cell::new(0));
    let listening = claims.listen(Rc::new({
        let heard = Rc::clone(&heard);
        move || {
            heard.set(heard.get() + 1);
            panic!("the listener refuses");
        }
    }));
    let refused = flui_foundation::panic::catch(|| drop(claims.claim()));
    assert!(refused.is_err(), "the panic reaches the caller");
    assert_eq!(heard.get(), 1, "told once");
    assert_eq!(claims.followed(), older.link());

    drop(listening);
    let newer = claims.claim();
    assert_eq!(claims.followed(), newer.link(), "the next claim stands");
}

/// Under `LeaderClip::Hide` a follower whose leader is scrolled out of the
/// clip around it takes no hit, and takes hits again once the leader is
/// back inside; `Escape` keeps it wherever the leader is.
fn harness_follower_layer_hides_with_a_clipped_leader() {
    for (leader_clip, scroll, visible) in [
        (LeaderClip::Hide, 150.0, false),
        (LeaderClip::Escape, 150.0, true),
        (LeaderClip::Hide, 50.0, true),
    ] {
        let link = LayerLink::new();
        let viewport = box_node(Mounted::new(RenderClipRect::new(Clip::HardEdge)))
            .with_stack_parent_data(
                StackParentData::new()
                    .with_top(0.0)
                    .with_left(0.0)
                    .with_width(100.0)
                    .with_height(100.0),
            )
            .child(
                box_node(Mounted::new(RenderTransform::new(Matrix4::translation(
                    0.0, scroll, 0.0,
                ))))
                .child(box_node(Mounted::new(RenderLeaderLayer::new(link))).label("leader")),
            );

        let run = RenderTester::mount(
            box_node(Mounted::new(RenderStack::new()))
                .child(viewport)
                .child(follower_overlay(
                    RenderFollowerLayer::new(link).with_leader_clip(leader_clip),
                )),
        )
        .with_size(Size::new(300.0, 300.0))
        .run_frame();

        assert_eq!(
            run.hit_first(10.0, scroll + 10.0),
            visible.then(|| run.id("follower_child")),
            "{leader_clip:?} with the leader at {scroll}"
        );
    }
}

/// An anchor of no size makes the mask around it a box whose clip holds nothing. The leader in it is
/// recorded all the same, and a follower that escapes the clip stands at it.
///
/// Red-check:
/// ```diff
/// /crates/flui-rendering/src/layout/node.rs
/// -                Some(clip) if clip.is_empty() && self.laid().is_some() => {}
/// +                Some(clip) if clip.is_empty() => {}
/// ```
fn harness_a_leader_in_a_mask_of_no_size_still_leads() {
    let link = LayerLink::new();
    let anchor = box_node(Mounted::new(RenderMask))
        .with_stack_parent_data(
            StackParentData::new()
                .with_top(50.0)
                .with_left(50.0)
                .with_width(0.0)
                .with_height(0.0),
        )
        .child(box_node(Mounted::new(RenderLeaderLayer::new(link))));

    let run = RenderTester::mount(
        box_node(Mounted::new(RenderStack::new()))
            .child(anchor)
            .child(follower_overlay(
                RenderFollowerLayer::new(link)
                    .with_leader_clip(LeaderClip::Escape)
                    .with_show_when_unlinked(false),
            )),
    )
    .with_size(Size::new(300.0, 300.0))
    .run_frame();

    assert_eq!(run.hit_first(60.0, 60.0), Some(run.id("follower_child")));
}

// ============================================================================
// RenderPhysicalModel / RenderPhysicalShape
// ============================================================================

/// Hands the node `id` its next configuration, and answers what that marks.
fn reconfigure<T: Render>(
    run: &mut FrameRun,
    id: flui_foundation::RenderId,
    mut next: T,
) -> flui_rendering::RenderUpdateImpact {
    run.owner_mut()
        .update_render_object::<Mounted<T>>(id, |node| node.update(&mut next))
        .expect("the node holds a configuration of this type")
}

/// A white surface with rounded corners, whose fill no child's rectangle is taken for.
fn rounded_surface() -> RenderPhysicalModel {
    use flui_painting::styling::{BorderRadius, BorderRadiusExt as _};
    RenderPhysicalModel::new(Color::WHITE)
        .with_outline(SurfaceOutline::Rounded(BorderRadius::circular(4.0)))
}

fn harness_physical_model_elevation_casts_shadow_before_fill_and_child() {
    let run = RenderTester::mount(
        box_node(Mounted::new(rounded_surface().with_elevation(4.0)))
            .child(box_node(RenderColoredBox::red(40.0, 40.0))),
    )
    .with_constraints(loose(200.0))
    .run_frame();

    let commands = run.draw_list();
    assert_eq!(
        commands.count(|op| matches!(op, DrawOp::Shadow { .. })),
        1,
        "elevation != 0.0 must cast exactly one shadow; commands:\n{commands:#?}",
    );
    let shadow_idx = commands
        .position(|op| matches!(op, DrawOp::Shadow { .. }))
        .expect("shadow must be present");
    let fill_idx = commands
        .position(|op| matches!(op, DrawOp::RRect { .. }))
        .expect("fill must be present");
    let child_idx = commands
        .position(|op| matches!(op, DrawOp::Rect { .. }))
        .expect("child paint must be present");
    assert!(
        shadow_idx < fill_idx,
        "shadow must paint before the fill; commands:\n{commands:#?}",
    );
    assert!(
        fill_idx < child_idx,
        "fill must paint before the child; commands:\n{commands:#?}",
    );
}

/// A physical model or shape with no child is a surface of the size its
/// constraints give it: it casts its shadow and paints its fill there, and at
/// zero size it draws nothing.
fn harness_physical_model_without_child_paints_its_surface() {
    let surfaces = |clip: Clip| -> [(&'static str, TreeNode); 3] {
        [
            (
                "rectangle model",
                box_node(Mounted::new(
                    RenderPhysicalModel::new(Color::WHITE)
                        .with_elevation(6.0)
                        .with_clip_behavior(clip),
                )),
            ),
            (
                "circle model",
                box_node(Mounted::new(
                    RenderPhysicalModel::new(Color::WHITE)
                        .with_elevation(6.0)
                        .with_outline(SurfaceOutline::Oval)
                        .with_clip_behavior(clip),
                )),
            ),
            (
                "shape",
                box_node(Mounted::new(
                    RenderPhysicalShape::new(Color::WHITE)
                        .with_elevation(6.0)
                        .with_clip_behavior(clip),
                )),
            ),
        ]
    };
    let fills = |op: &DrawOp| {
        matches!(
            op,
            DrawOp::Rect { .. } | DrawOp::RRect { .. } | DrawOp::Path { .. }
        )
    };

    for clip in [
        Clip::None,
        Clip::HardEdge,
        Clip::AntiAlias,
        Clip::AntiAliasWithSaveLayer,
    ] {
        for (name, node) in surfaces(clip) {
            let run = RenderTester::mount(node)
                .with_size(Size::new(96.0, 64.0))
                .run_frame();
            let commands = run.draw_list();
            assert_eq!(
                commands.count(|op| matches!(op, DrawOp::Shadow { .. })),
                1,
                "a childless {name} under {clip:?} casts its shadow; commands:\n{commands:#?}",
            );
            assert_eq!(
                commands.count(fills),
                1,
                "a childless {name} under {clip:?} fills its shape once; commands:\n{commands:#?}",
            );
            assert_eq!(
                commands.count(|op| matches!(op, DrawOp::Paint { .. })),
                0,
                "a childless {name} under {clip:?} fills its shape, not the canvas; commands:\n{commands:#?}",
            );
            let shadow_idx = commands
                .position(|op| matches!(op, DrawOp::Shadow { .. }))
                .expect("shadow counted above");
            let fill_idx = commands.position(fills).expect("fill counted above");
            assert!(
                shadow_idx < fill_idx,
                "a childless {name} casts its shadow before the fill; commands:\n{commands:#?}",
            );
            let clip_layers = run
                .layer_tree()
                .expect("a painted frame")
                .iter()
                .filter(|(_, node)| {
                    matches!(
                        node.layer(),
                        flui_layer::Layer::ClipRect(_)
                            | flui_layer::Layer::ClipRRect(_)
                            | flui_layer::Layer::ClipPath(_)
                            | flui_layer::Layer::ClipSuperellipse(_)
                    )
                })
                .count();
            assert_eq!(
                clip_layers, 0,
                "a childless {name} under {clip:?} has nothing to clip"
            );
        }

        for (name, node) in surfaces(clip) {
            let run = RenderTester::mount(node)
                .with_constraints(loose(200.0))
                .run_frame();
            let commands = run.draw_list();
            assert_eq!(
                commands.count(|op| matches!(op, DrawOp::Shadow { .. }) || fills(op)),
                0,
                "a childless {name} of zero size draws nothing; commands:\n{commands:#?}",
            );
        }
    }
}

/// A surface with sharp corners fills and clips by a rectangle, which the engine draws for less
/// than a rounded one, and one with corners by a rounded rectangle: no surface that is data
/// builds a path to fill or to clip.
fn harness_physical_model_draws_each_outline_as_the_simplest_shape() {
    use flui_layer::Layer;
    use flui_painting::styling::{BorderRadius, BorderRadiusExt as _};

    for (outline, sharp) in [
        (SurfaceOutline::RECTANGLE, true),
        (SurfaceOutline::Rounded(BorderRadius::circular(8.0)), false),
        (SurfaceOutline::Stadium, false),
        (SurfaceOutline::Oval, false),
    ] {
        let run = RenderTester::mount(
            box_node(Mounted::new(
                RenderPhysicalModel::new(Color::WHITE)
                    .with_outline(outline)
                    .with_clip_behavior(Clip::AntiAlias),
            ))
            .child(box_node(RenderSizedBox::new(Some(40.0), Some(40.0)))),
        )
        .with_size(Size::new(40.0, 40.0))
        .run_frame();
        let commands = run.draw_list();
        let fills = [
            commands.count(|op| matches!(op, DrawOp::Rect { .. })),
            commands.count(|op| matches!(op, DrawOp::RRect { .. })),
            commands.count(|op| matches!(op, DrawOp::Path { .. })),
        ];
        assert_eq!(
            fills,
            [usize::from(sharp), usize::from(!sharp), 0],
            "{outline:?}"
        );
        let clips = run
            .layer_tree()
            .expect("a painted frame")
            .iter()
            .filter_map(|(_, node)| match node.layer() {
                Layer::ClipRect(_) => Some("rect"),
                Layer::ClipRRect(_) => Some("rounded"),
                Layer::ClipPath(_) => Some("path"),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            clips,
            [if sharp { "rect" } else { "rounded" }],
            "{outline:?}"
        );
    }
}

/// The shapes a frame fills: rounded rectangles, and the ring of a line, in the order painted.
fn shapes_painted(run: &FrameRun) -> Vec<(Color, RRect)> {
    let commands = run.draw_list();
    commands
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::Rect { rect, paint } => Some((paint.color, RRect::from_rect(*rect))),
            DrawOp::RRect { rrect, paint } => Some((paint.color, *command.payload(*rrect))),
            DrawOp::DRRect { rrects, paint } => Some((paint.color, command.payload(*rrects).outer)),
            _ => None,
        })
        .collect()
}

/// The side of a surface is painted along its outline between the fill and the child, and one that shows nothing records
/// nothing. A side read from a source is painted anew when the source changes, with no layout.
///
/// Red-check:
/// ```diff
/// src/proxy/surface_paint.rs
/// -            self.side.listenable(),
/// ```
fn harness_physical_model_paints_its_side_along_its_outline() {
    let line = |color| BorderSide::new(color, 2.0, BorderStyle::Solid);
    let side = one_value(line(Color::RED));
    let mut run = RenderTester::mount(
        box_node(Mounted::new(
            RenderPhysicalModel::new(Color::WHITE)
                .with_outline(SurfaceOutline::Stadium)
                .with_side(live(&side)),
        ))
        .child(box_node(RenderColoredBox::blue(80.0, 40.0))),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    let stadium = SurfaceOutline::Stadium.resolve(Size::new(80.0, 40.0));
    let child = RRect::from_rect(stadium.rect);
    let shown = |color| {
        vec![
            (Color::WHITE, stadium),
            (color, stadium),
            (Color::BLUE, child),
        ]
    };
    assert_eq!(shapes_painted(&run), shown(Color::RED));

    set(&side, line(Color::GREEN));
    assert_eq!(run.owner_mut().drain_pending_dirty(), 1);
    run.pump();
    assert_eq!(shapes_painted(&run), shown(Color::GREEN));

    for hidden in [BorderSide::NONE, line(Color::TRANSPARENT)] {
        set(&side, hidden);
        run.pump();
        assert_eq!(
            shapes_painted(&run),
            [(Color::WHITE, stadium), (Color::BLUE, child)],
            "{hidden:?}"
        );
    }
}

/// No clip of the child cuts a line that reaches out of the outline, and the fill stays under it. A line within the outline
/// joins the fill inside the layer.
///
/// Red-check:
/// ```diff
/// src/proxy/physical_model.rs
/// -        has_child && node.clip_behavior == Clip::AntiAliasWithSaveLayer && !reaches_out;
/// +        has_child && node.clip_behavior == Clip::AntiAliasWithSaveLayer;
/// ```
fn harness_physical_model_clip_leaves_a_side_outside_whole() {
    for (align, clip, outside) in [
        (0.0, Clip::AntiAliasWithSaveLayer, false),
        (0.5, Clip::AntiAliasWithSaveLayer, true),
        (1.0, Clip::AntiAliasWithSaveLayer, true),
        (1.0, Clip::AntiAlias, true),
    ] {
        let side = BorderSide::new(Color::RED, 2.0, BorderStyle::Solid).with_stroke_align(align);
        let run = RenderTester::mount(
            box_node(Mounted::new(
                RenderPhysicalModel::new(Color::WHITE)
                    .with_outline(SurfaceOutline::Stadium)
                    .with_clip_behavior(clip)
                    .with_side(side),
            ))
            .child(box_node(RenderColoredBox::blue(80.0, 40.0))),
        )
        .with_constraints(loose(200.0))
        .run_frame();
        let commands = run.draw_list();
        let line = commands
            .iter()
            .position(|command| matches!(command.op, DrawOp::DRRect { .. }))
            .expect("the line is painted");
        let filled = commands
            .iter()
            .position(|command| matches!(&command.op, DrawOp::RRect { paint, .. } if paint.color == Color::WHITE));
        assert_eq!(
            filled.is_some_and(|fill| fill < line),
            outside,
            "{align} {clip:?}"
        );
    }
}

/// A raised surface whose shadow is transparent records no shadow, however its color channels are
/// set, and still paints its fill; a shadow barely there is recorded.
fn harness_physical_model_transparent_shadow_records_nothing() {
    for (shadow, recorded) in [
        (Color::TRANSPARENT, 0),
        (Color::rgba(255, 0, 0, 0), 0),
        (Color::rgba(255, 0, 0, 1), 1),
    ] {
        let run = RenderTester::mount(box_node(Mounted::new(
            rounded_surface()
                .with_elevation(4.0)
                .with_shadow_color(shadow),
        )))
        .with_size(Size::new(96.0, 64.0))
        .run_frame();
        let commands = run.draw_list();
        assert_eq!(
            commands.count(|op| matches!(op, DrawOp::Shadow { .. })),
            recorded,
            "{shadow:?}; commands:\n{commands:#?}",
        );
        assert_eq!(
            commands.count(|op| matches!(op, DrawOp::RRect { .. })),
            1,
            "{shadow:?}; commands:\n{commands:#?}",
        );
    }
}

/// A negative, NaN or infinite elevation, whether built in or set on a live
/// model, is stored as `0.0`: the model casts no shadow and still paints its
/// fill and child.
fn harness_physical_model_unusable_elevation_casts_no_shadow() {
    for requested in [-4.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let built = RenderPhysicalModel::new(Color::WHITE).with_elevation(requested);
        assert_eq!(built.elevation(), 0.0, "built with {requested}");

        let mut run = RenderTester::mount(
            box_node(Mounted::new(rounded_surface().with_elevation(4.0)))
                .child(box_node(RenderColoredBox::red(40.0, 40.0))),
        )
        .with_constraints(loose(200.0))
        .run_frame();
        let root = run.root();
        let next = rounded_surface().with_elevation(requested);
        let _ = reconfigure(&mut run, root, next);
        let painted = run
            .owner()
            .render_object::<Mounted<RenderPhysicalModel>>(root)
            .expect("one physical model")
            .configuration()
            .elevation();
        assert_eq!(painted, 0.0, "set to {requested}");
        run.pump();

        let commands = run.draw_list();
        assert_eq!(
            commands.count(|op| matches!(op, DrawOp::Shadow { .. })),
            0,
            "elevation {requested} must cast no shadow; commands:\n{commands:#?}",
        );
        assert!(
            commands.count(|op| matches!(op, DrawOp::RRect { .. })) > 0
                && commands.count(|op| matches!(op, DrawOp::Rect { .. })) > 0,
            "elevation {requested} still paints the fill and the child; commands:\n{commands:#?}",
        );

        // A live elevation is normalized where it is read: its source keeps
        // what its owner wrote, and the model paints no shadow for it.
        let source = one_value(4.0);
        let mut run = RenderTester::mount(
            box_node(Mounted::new(
                RenderPhysicalShape::new(Color::WHITE).with_elevation(live(&source)),
            ))
            .child(box_node(RenderColoredBox::red(40.0, 40.0))),
        )
        .with_constraints(loose(200.0))
        .run_frame();
        assert_eq!(
            run.draw_list()
                .count(|op| matches!(op, DrawOp::Shadow { .. })),
            1,
            "a live elevation of 4 casts a shadow"
        );
        set(&source, requested);
        run.pump();
        let commands = run.draw_list();
        assert_eq!(
            flui_rendering::testing::RenderReads::read::<Mounted<RenderPhysicalShape>, f64>(
                &run,
                run.root(),
                |shape| shape.configuration().elevation(),
            )
            .expect("one physical shape"),
            0.0,
            "a live elevation of {requested} reads as zero"
        );
        assert_eq!(
            commands.count(|op| matches!(op, DrawOp::Shadow { .. })),
            0,
            "a live elevation of {requested} casts no shadow; commands:\n{commands:#?}",
        );
        assert!(
            commands.count(|op| matches!(op, DrawOp::Path { .. })) > 0,
            "a live elevation of {requested} still paints the fill; commands:\n{commands:#?}",
        );
    }
}

/// The fill a physical shape painted last, read from its path draw.
fn shape_fill(run: &FrameRun) -> Option<Color> {
    run.draw_list()
        .iter()
        .find_map(|command| match &command.op {
            DrawOp::Path { paint, .. } => Some(paint.color),
            _ => None,
        })
}

/// A shape whose fill and shadow colors and elevation are read from three
/// sources, over a red child.
fn live_shape(
    color: &Rc<OneValue<Color>>,
    shadow: &Rc<OneValue<Color>>,
    elevation: &Rc<OneValue<f64>>,
) -> FrameRun {
    RenderTester::mount(
        box_node(Mounted::new(
            RenderPhysicalShape::new(live(color))
                .with_shadow_color(live(shadow))
                .with_elevation(live(elevation)),
        ))
        .child(box_node(RenderColoredBox::red(40.0, 40.0))),
    )
    .with_constraints(loose(200.0))
    .run_frame()
}

/// A live fill color, shadow color or elevation that changes repaints the
/// shape with the new value and lays nothing out (ADR-0423 §3).
fn harness_physical_shape_live_values_repaint_without_layout() {
    let color = one_value(Color::WHITE);
    let shadow = one_value(Color::BLACK);
    let elevation = one_value(2.0);
    let mut run = live_shape(&color, &shadow, &elevation);
    assert_eq!(shape_fill(&run), Some(Color::WHITE));

    let blue = Color::rgb(0, 0, 255);
    let green = Color::rgb(0, 255, 0);
    for name in ["color", "shadow", "elevation"] {
        let before = run.owner().counters();
        let changed = match name {
            "color" => set(&color, blue),
            "shadow" => set(&shadow, green),
            _ => set(&elevation, 6.0),
        };
        assert!(changed, "the {name} source changed");
        run.pump();
        let after = run.owner().counters();
        assert_eq!(
            after.nodes_laid_out, before.nodes_laid_out,
            "a live {name} lays nothing out"
        );
        assert!(
            after.nodes_painted > before.nodes_painted,
            "a live {name} repaints the shape"
        );
    }
    assert_eq!(shape_fill(&run), Some(blue));
    let shadows = run
        .draw_list()
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::Shadow {
                color, elevation, ..
            } => Some((*color, *elevation)),
            _ => None,
        })
        .collect::<Vec<(Color, f64)>>();
    assert_eq!(shadows, [(green, 6.0)]);

    // An equal value notifies nothing, so the next frame is idle.
    assert!(!set(&color, blue));
    assert_eq!(run.owner_mut().drain_pending_dirty(), 0);
}

/// Values that read one source subscribe it once: a surface whose fill,
/// shadow color and elevation one record holds is one listener of it, and
/// a change of the record repaints all three with one mark.
///
/// Red-check: subscribe each live value for itself, and the record holds three listeners.
/// ```diff
/// src/proxy/surface_paint.rs
/// -                    .any(|earlier| Rc::ptr_eq(earlier, source))
/// +                    .any(|earlier| Rc::ptr_eq(earlier, source) && false)
/// ```
fn harness_physical_shape_values_of_one_source_subscribe_once() {
    let blue = Color::rgb(0, 0, 255);
    let green = Color::rgb(0, 255, 0);
    let surface: Rc<SurfaceSource> = flui_painting::PaintRecord::source(
        SurfacePaint {
            fill: Color::WHITE,
            shadow: Color::BLACK,
            elevation: 2.0,
        }
        .record(),
        (),
    );
    let mut run = RenderTester::mount(
        box_node(Mounted::new(
            RenderPhysicalShape::new(PaintValue::live(Rc::clone(&surface), FILL))
                .with_shadow_color(PaintValue::live(Rc::clone(&surface), SHADOW))
                .with_elevation(PaintValue::live(Rc::clone(&surface), ELEVATION)),
        ))
        .child(box_node(RenderColoredBox::red(40.0, 40.0))),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    assert_eq!(surface.listeners(), 1, "one subscription for three values");

    let _: bool = surface.write(
        SurfacePaint {
            fill: blue,
            shadow: green,
            elevation: 5.0,
        }
        .record(),
    );
    assert_eq!(
        run.owner_mut().drain_pending_dirty(),
        1,
        "one change of the record marks the shape once"
    );
    run.pump();
    assert_eq!(shape_fill(&run), Some(blue));
    assert_eq!(
        run.draw_list()
            .iter()
            .filter_map(|command| match &command.op {
                DrawOp::Shadow {
                    color, elevation, ..
                } => Some((*color, *elevation)),
                _ => None,
            })
            .collect::<Vec<(Color, f64)>>(),
        [(green, 5.0)]
    );

    // The fill takes a fixed color: the record still feeds the other two,
    // so its subscription stays.
    let root = run.root();
    let fixed_fill = RenderPhysicalShape::new(Color::WHITE)
        .with_shadow_color(PaintValue::live(Rc::clone(&surface), SHADOW))
        .with_elevation(PaintValue::live(Rc::clone(&surface), ELEVATION));
    let _ = reconfigure(&mut run, root, fixed_fill);
    assert_eq!(
        surface.listeners(),
        1,
        "the values left on the source keep its subscription"
    );
    // A fill of another source beside them: each source is subscribed once, and marks.
    let fill = one_value(green);
    let of_two = RenderPhysicalShape::new(live(&fill))
        .with_shadow_color(PaintValue::live(Rc::clone(&surface), SHADOW))
        .with_elevation(PaintValue::live(Rc::clone(&surface), ELEVATION));
    let _ = reconfigure(&mut run, root, of_two);
    assert_eq!([fill.listeners(), surface.listeners()], [1, 1]);
    run.pump();
    set(&fill, blue);
    assert_eq!(run.owner_mut().drain_pending_dirty(), 1, "the fill's");
    let _: bool = surface.write(
        SurfacePaint {
            fill: Color::WHITE,
            shadow: Color::BLACK,
            elevation: 3.0,
        }
        .record(),
    );
    assert_eq!(run.owner_mut().drain_pending_dirty(), 1, "the others'");
    // The values take fixed ones: nothing reads the sources, so their subscriptions go.
    let fixed = RenderPhysicalShape::new(Color::WHITE).with_elevation(1.0);
    let _ = reconfigure(&mut run, root, fixed);
    assert_eq!(
        [fill.listeners(), surface.listeners()],
        [0, 0],
        "a source nothing reads is let go"
    );
}

/// A shape detached while it stays alive, as a relocation under a
/// `GlobalKey` detaches it, withdraws every live value's subscription; an
/// update that brings another source while it is detached subscribes nothing,
/// and attaching it back subscribes each source it holds once.
///
/// Red-check: leave the subscriptions in place at the unmount, and each source keeps its listener.
/// ```diff
/// /crates/flui-rendering/src/layout/mounted.rs
/// -            .visit_watched(&mut |field| field.silence(&mut failure));
/// +            .visit_watched(&mut |_| {});
/// ```
/// Red-check: keep the handle at the unmount, and the update subscribes the new source while the
/// shape is detached.
/// ```diff
/// /crates/flui-rendering/src/layout/mounted.rs
/// -        if let Some(node) = self.node.take()
/// +        if let Some(node) = self.node.clone()
/// ```
/// Red-check: mount with the handle of the first mount, which no update uses in between, and the
/// owner drops the marks.
/// ```diff
/// /crates/flui-rendering/src/layout/mounted.rs
/// -        self.listen(impact, failure)
/// +        impact
/// @@
/// -        self.node = Some(node);
/// +        let _ = self.node.get_or_insert(node);
/// @@
/// -        if let Some(node) = self.node.take()
/// +        if let Some(node) = self.node.clone()
/// ```
fn harness_physical_shape_detached_live_values_mark_nothing() {
    let color = one_value(Color::WHITE);
    let shadow = one_value(Color::BLACK);
    let elevation = one_value(2.0);
    let counts = || [color.listeners(), shadow.listeners(), elevation.listeners()];
    let mut run = live_shape(&color, &shadow, &elevation);
    assert_eq!(
        counts(),
        [1, 1, 1],
        "an attached shape subscribes each source"
    );
    set(&color, Color::rgb(1, 2, 3));
    assert_eq!(
        run.owner_mut().drain_pending_dirty(),
        1,
        "an attached shape is marked once per change"
    );

    let root = run.root();
    let detached = run
        .owner_mut()
        .detach_render_subtrees(&[root])
        .expect("the attached shape detaches");
    assert_eq!(
        counts(),
        [0, 0, 0],
        "detach withdraws the subscription of every live value and keeps the values"
    );
    // The owner withdrew the shape's attachment at detach and admits no
    // mark for it, so this holds with the subscriptions left in place too:
    // the listener counts above pin their withdrawal.
    set(&color, Color::rgb(4, 5, 6));
    set(&shadow, Color::rgb(7, 8, 9));
    set(&elevation, 9.0);
    assert_eq!(
        run.owner_mut().drain_pending_dirty(),
        0,
        "the owner admits no mark for a detached shape"
    );

    let fresh = one_value(Color::rgb(20, 20, 20));
    let of_fresh = RenderPhysicalShape::new(live(&fresh))
        .with_shadow_color(live(&shadow))
        .with_elevation(live(&elevation));
    let _ = reconfigure(&mut run, root, of_fresh);
    assert_eq!(
        [Rc::strong_count(&color), fresh.listeners()],
        [1, 0],
        "a detached shape stores the new source, lets the old one go and subscribes nothing"
    );

    // The source the setter stored while the shape was detached is the one
    // attach subscribes; the first attach above pins that it subscribes.
    run.owner_mut()
        .attach_render_subtrees(detached)
        .expect("the detached shape attaches again");
    assert_eq!(
        [fresh.listeners(), shadow.listeners(), elevation.listeners()],
        [1, 1, 1],
        "attach subscribes each source the shape holds once, the one set while detached included"
    );
    set(&fresh, Color::rgb(10, 11, 12));
    assert_eq!(
        run.owner_mut().drain_pending_dirty(),
        1,
        "the attached shape is marked through the source it was given while detached"
    );
}

/// An update that brings the source field the shape already reads changes nothing; one that brings
/// another source lets the old one go and subscribes the new one once.
///
/// Red-check: take every surface for the one shown, or subscribe a source twice, and the sources'
/// listeners show it.
/// ```diff
/// src/proxy/surface_paint.rs
/// -        self == other
/// +        self == other || true
/// ```
/// ```diff
/// src/proxy/surface_paint.rs
/// -            source.listen(Rc::new(move || {
/// +            source.listen(Rc::new(|| {})).forget();
/// +            source.listen(Rc::new(move || {
/// ```
fn harness_physical_shape_swapped_live_value_resubscribes_once() {
    let first = one_value(Color::WHITE);
    let second = one_value(Color::BLACK);
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderPhysicalShape::new(live(&first))))
            .child(box_node(RenderColoredBox::red(40.0, 40.0))),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    let root = run.root();
    let set = |run: &mut FrameRun, source: &Rc<OneValue<Color>>| {
        reconfigure(run, root, RenderPhysicalShape::new(live(source)))
    };
    assert_eq!(first.listeners(), 1, "the shape subscribes its source");
    assert!(
        set(&mut run, &first).is_none(),
        "the same field of the same source, compared by its Rc, changes nothing"
    );
    assert_eq!(
        first.listeners(),
        1,
        "the same source is not subscribed again"
    );
    assert_eq!(
        set(&mut run, &second),
        flui_rendering::RenderUpdateImpact::PAINT
    );
    assert_eq!(
        [first.listeners(), second.listeners()],
        [0, 1],
        "the replaced source is let go and the new one subscribed once"
    );
    assert_eq!(
        Rc::strong_count(&first),
        1,
        "the shape holds the replaced source no more"
    );
    run.pump();
    assert_eq!(shape_fill(&run), Some(Color::BLACK));

    live_paint::set(&first, Color::rgb(1, 1, 1));
    assert_eq!(
        run.owner_mut().drain_pending_dirty(),
        0,
        "the replaced source is no longer subscribed"
    );
    live_paint::set(&second, Color::rgb(2, 2, 2));
    assert_eq!(
        run.owner_mut().drain_pending_dirty(),
        1,
        "the new source marks the shape"
    );
    run.pump();
    assert_eq!(shape_fill(&run), Some(Color::rgb(2, 2, 2)));
}

// The `usesSaveLayer` fork (research plan trap) — controls WHERE the
// fill is drawn, not just whether. These two tests are the direct check
// that a naive port didn't collapse the fork into "always fill outside"
// or "always fill inside" (either would double-paint or bleed an edge).
//

fn harness_physical_shape_hit_test_triangular_clipper() {
    let lane = InteractionLane::try_new().expect("interaction lane");
    let handle = lane.dispatch_handle();
    let run = lane.enter(|| {
        let target = handle
            .register_path_clipper(|size: Size| {
                let mut p = Path::new();
                p.move_to(Point::new(size.width * 0.5, 0.0));
                p.line_to(Point::new(size.width, size.height));
                p.line_to(Point::new(0.0, size.height));
                p.close();
                p
            })
            .expect("register triangle path target");
        RenderTester::mount(
            box_node(Mounted::new(
                RenderPhysicalShape::new(Color::WHITE).with_path_clip(PathClip::new(target)),
            ))
            .child(box_node(RenderColoredBox::red(100.0, 100.0)).label("child")),
        )
        .with_size(Size::new(100.0, 100.0))
        .run_layout()
    });

    // Gating on a custom clipper and the "always test shape" convention
    // already agree for `RenderPhysicalShape` (it always has a clipper), so
    // this is a plain shape hit-test, not a divergence test.
    assert_eq!(
        lane.enter(|| run.hit_first(1.0, 1.0)),
        None,
        "top-left bounding-box corner is outside the triangle"
    );
    assert_eq!(
        lane.enter(|| run.hit_first(50.0, 90.0)),
        Some(run.id("child")),
        "near the base midpoint must be inside the triangle"
    );
}

/// A surface and a clip with an outline of the application's own.
type Outlined = (&'static str, fn(PathClipTarget) -> TreeNode);

/// The function that makes an outline runs once at most for all the hits of one size, and anew for a
/// paint, which may follow a change of what the function reads.
///
/// Fails if a hit runs the function again, or if a paint draws the outline a hit kept.
fn harness_clip_path_function_runs_once_for_the_hits_of_a_size() {
    let outlined: [Outlined; 2] = [
        ("RenderClipPath", |target| {
            box_node(Mounted::new(RenderClipPath::of(
                PathClip::new(target),
                Clip::AntiAlias,
            )))
        }),
        ("RenderPhysicalShape", |target| {
            box_node(Mounted::new(
                RenderPhysicalShape::new(Color::WHITE).with_path_clip(PathClip::new(target)),
            ))
        }),
    ];
    for (name, build) in outlined {
        let lane = InteractionLane::try_new().expect("interaction lane");
        let calls = Rc::new(Cell::new(0));
        let width = Rc::new(Cell::new(1.0));
        let outline = {
            let (calls, width) = (Rc::clone(&calls), Rc::clone(&width));
            move |size: Size| {
                calls.set(calls.get() + 1);
                Path::rectangle(Rect::from_xywh(
                    0.0,
                    0.0,
                    size.width * width.get(),
                    size.height,
                ))
            }
        };
        let handle = lane.dispatch_handle();
        lane.enter(|| {
            let target = handle
                .register_path_clipper(outline)
                .expect("register an outline");
            let mut run = RenderTester::mount(
                build(target).child(box_node(RenderColoredBox::red(100.0, 100.0)).label("child")),
            )
            .with_size(Size::new(100.0, 100.0))
            .run_frame();
            let child = run.id("child");
            calls.set(0);
            let root = run.root();
            for x in [10.0, 40.0, 90.0] {
                assert_eq!(run.hit_first(x, 50.0), Some(child), "{name}: at x {x}");
                assert!(run.owner().transform_to(child, root).is_some());
            }
            assert!(
                calls.get() <= 1,
                "{name}: three hits and coordinate queries between them ask for one outline at most, not {}",
                calls.get()
            );

            calls.set(0);
            width.set(0.5);
            run.mark_needs_paint(root);
            run.pump();
            assert_eq!(calls.get(), 1, "{name}: a paint asks anew");
            assert_eq!(
                run.hit_first(90.0, 50.0),
                None,
                "{name}: a hit after the paint sees the outline that was painted"
            );
        });
    }
}

fn harness_physical_shape_clips_accessible_bounds_and_updates_without_layout() {
    let lane = InteractionLane::try_new().expect("interaction lane");
    let handle = lane.dispatch_handle();
    lane.enter(|| {
        let target = handle
            .register_path_clipper(|size: Size| {
                let mut path = Path::new();
                path.move_to(Point::new(0.0, 0.0));
                path.line_to(Point::new(size.width * 0.5, 0.0));
                path.line_to(Point::new(size.width * 0.5, size.height));
                path.line_to(Point::new(0.0, size.height));
                path.close();
                path
            })
            .expect("register half-width path target");
        for initial in [Clip::None, Clip::HardEdge, Clip::AntiAliasWithSaveLayer] {
            let mut run = RenderTester::mount(
                box_node(Mounted::new(
                    RenderPhysicalShape::new(Color::WHITE)
                        .with_path_clip(PathClip::new(target.clone()))
                        .with_clip_behavior(initial),
                ))
                .child(
                    annotated(
                        RenderSemanticsAnnotations::from_configuration(labelled("Surface child"))
                            .with_container(true),
                    )
                    .child(box_node(RenderColoredBox::red(100.0, 100.0))),
                ),
            )
            .with_size(Size::new(100.0, 100.0))
            .with_semantics_enabled()
            .run_frame();
            for clip in [
                initial,
                Clip::None,
                Clip::HardEdge,
                Clip::AntiAlias,
                Clip::None,
            ] {
                let root = run.root();
                let clipped = RenderPhysicalShape::new(Color::WHITE)
                    .with_path_clip(PathClip::new(target.clone()))
                    .with_clip_behavior(clip);
                let _ = reconfigure(&mut run, root, clipped);
                run.pump();
                let owner = run.owner().semantics_owner().expect("semantics enabled");
                let (_, node) = owner
                    .tree()
                    .iter()
                    .find(|(_, node)| node.label() == Some("Surface child"))
                    .expect("surface child remains accessible");
                let width = if clip == Clip::None { 100.0 } else { 50.0 };
                assert_eq!(
                    node.rect().size(),
                    Size::new(width, 100.0),
                    "initial={initial:?}, clip={clip:?}"
                );
            }
        }
    });
}

fn harness_repaint_boundary_splits_layer_tree() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderRepaintBoundary))
            .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_frame();

    assert_eq!(run.structure(), vec!["Offset", "Picture"]);
}

fn harness_metadata_with_payload() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderMetadata::new(
            Some(HitMetadata::new(42u32)),
            HitTestBehavior::DeferToChild,
        )))
        .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_layout();

    assert_eq!(run.box_geometry(run.root()), Size::new(40.0, 40.0));
    assert_descendant_properties(
        &run.render_snapshot(),
        "RenderMetadata",
        &["has_metadata", "behavior"],
    );
}

// ============================================================================
// Multi-child box objects
// ============================================================================

fn harness_flex_vertical_direction_positions_and_reports_baselines() {
    for (direction, text_direction, vertical_direction, first, second, baseline) in [
        (
            FlexDirection::Horizontal,
            TextDirection::Ltr,
            VerticalDirection::Down,
            (0.0, 0.0),
            (20.0, 0.0),
            8.0,
        ),
        (
            FlexDirection::Horizontal,
            TextDirection::Rtl,
            VerticalDirection::Down,
            (80.0, 0.0),
            (50.0, 0.0),
            8.0,
        ),
        (
            FlexDirection::Horizontal,
            TextDirection::Ltr,
            VerticalDirection::Up,
            (0.0, 90.0),
            (20.0, 80.0),
            92.0,
        ),
        (
            FlexDirection::Horizontal,
            TextDirection::Rtl,
            VerticalDirection::Up,
            (80.0, 90.0),
            (50.0, 80.0),
            92.0,
        ),
        (
            FlexDirection::Vertical,
            TextDirection::Ltr,
            VerticalDirection::Down,
            (0.0, 0.0),
            (0.0, 10.0),
            8.0,
        ),
        (
            FlexDirection::Vertical,
            TextDirection::Rtl,
            VerticalDirection::Down,
            (80.0, 0.0),
            (70.0, 10.0),
            8.0,
        ),
        (
            FlexDirection::Vertical,
            TextDirection::Ltr,
            VerticalDirection::Up,
            (0.0, 90.0),
            (0.0, 70.0),
            98.0,
        ),
        (
            FlexDirection::Vertical,
            TextDirection::Rtl,
            VerticalDirection::Up,
            (80.0, 90.0),
            (70.0, 70.0),
            98.0,
        ),
    ] {
        let constraints = BoxConstraints::tight(Size::new(100.0, 100.0));
        let flex = match direction {
            FlexDirection::Horizontal => RenderFlex::row(),
            FlexDirection::Vertical => RenderFlex::column(),
        }
        .with_text_direction(text_direction)
        .with_vertical_direction(vertical_direction);
        // A baseline parent observes the committed baseline through the layout
        // protocol, independently of the dry query below.
        let mut run = RenderTester::mount(
            box_node(Mounted::new(RenderBaseline::new(
                TextBaseline::Alphabetic,
                120.0,
            )))
            .child(
                box_node(Mounted::new(RenderConstrainedBox::new(constraints)))
                    .label("candidate")
                    .child(
                        box_node(Mounted::new(flex))
                            .child(
                                box_node(SizedBaselineProbe {
                                    box_size: Size::new(20.0, 10.0),
                                    alphabetic_offset: Some(8.0),
                                })
                                .label("first"),
                            )
                            .child(
                                box_node(SizedBaselineProbe {
                                    box_size: Size::new(30.0, 20.0),
                                    alphabetic_offset: Some(12.0),
                                })
                                .label("second"),
                            ),
                    ),
            ),
        )
        .with_constraints(loose(200.0))
        .run_frame();
        let candidate = run.id("candidate");
        assert_eq!(
            run.offset(run.id("first")),
            Offset::new(first.0, first.1),
            "{direction:?}/{text_direction:?}/{vertical_direction:?}"
        );
        assert_eq!(
            run.offset(run.id("second")),
            Offset::new(second.0, second.1)
        );
        assert_eq!(120.0 - run.offset(candidate).dy, baseline);
        assert_eq!(
            run.dry_baseline(candidate, loose(200.0), TextBaseline::Alphabetic),
            Some(baseline)
        );
    }
}

/// A child baseline that overflows once offset to the child's finite position is the
/// largest finite one, live and dry, so a baseline-aligned sibling keeps a finite placement.
fn harness_flex_holds_an_overflowing_child_baseline_finite() {
    let tall = BoxConstraints::tight(Size::new(100.0, f64::MAX));
    let mut run = RenderTester::mount(
        box_node(Mounted::new(
            RenderFlex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Baseline)
                .with_text_baseline(TextBaseline::Alphabetic),
        ))
        .child(
            box_node(Mounted::new(RenderConstrainedBox::new(tall)))
                .label("candidate")
                .child(
                    box_node(Mounted::new(
                        RenderFlex::row().with_cross_axis_alignment(CrossAxisAlignment::End),
                    ))
                    .child(box_node(SizedBaselineProbe {
                        box_size: Size::new(20.0, 10.0),
                        alphabetic_offset: Some(f64::MAX),
                    })),
                ),
        )
        .child(
            box_node(SizedBaselineProbe {
                box_size: Size::new(20.0, 10.0),
                alphabetic_offset: Some(8.0),
            })
            .label("sibling"),
        ),
    )
    .with_constraints(BoxConstraints::loose(Size::new(200.0, f64::MAX)))
    .run_frame();
    let candidate = run.id("candidate");
    let sibling = run.offset(run.id("sibling"));
    assert!(sibling.dy.is_finite(), "live placement: {sibling:?}");
    assert_eq!(
        run.dry_baseline(
            candidate,
            BoxConstraints::loose(Size::new(200.0, f64::MAX)),
            TextBaseline::Alphabetic
        ),
        Some(f64::MAX)
    );
}

fn harness_flex_row_positions_children_on_main_axis() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderFlex::row()))
            .child(box_node(RenderColoredBox::red(30.0, 20.0)).label("a"))
            .child(box_node(RenderColoredBox::green(50.0, 20.0)).label("b")),
    )
    .with_size(Size::new(200.0, 100.0))
    .run_layout();

    assert_eq!(run.offset(run.id("a")), Offset::ZERO);
    assert_eq!(run.offset(run.id("b")), Offset::new(30.0, 0.0));
    let tree = run.render_snapshot();
    let flex = tree.find_by_kind("RenderFlex").unique().expect("flex");
    assert_eq!(
        flex.get::<Variant<'_>>("direction")
            .map(|direction| direction.name),
        Ok("Horizontal"),
    );
}

fn harness_stack_intrinsic_sizing_ignores_positioned_overlays() {
    for (parent_data, expected) in [
        (StackParentData::new(), Size::new(200.0, 300.0)),
        (
            StackParentData::new().with_left(0.0).with_top(0.0),
            Size::new(20.0, 30.0),
        ),
        (
            StackParentData::new().with_right(0.0).with_bottom(0.0),
            Size::new(20.0, 30.0),
        ),
        (
            StackParentData::new().with_width(200.0).with_height(300.0),
            Size::new(20.0, 30.0),
        ),
    ] {
        for width in [true, false] {
            let stack = box_node(Mounted::new(RenderStack::new()))
                .label("stack")
                .child(box_node(RenderSizedBox::new(Some(20.0), Some(30.0))))
                .child(
                    box_node(RenderSizedBox::new(Some(200.0), Some(300.0)))
                        .with_stack_parent_data(parent_data.clone()),
                );
            let root = if width {
                box_node(Mounted::new(RenderIntrinsicWidth::unconstrained())).child(stack)
            } else {
                box_node(Mounted::new(RenderIntrinsicHeight::new())).child(stack)
            };
            let mut run = RenderTester::mount(root)
                .with_constraints(loose(500.0))
                .run_layout();
            assert_eq!(
                run.box_geometry(run.root()),
                expected,
                "intrinsic wrapper uses content, width={width}"
            );
            let stack = run.id("stack");
            for extent in [0.0, 100.0, f64::INFINITY] {
                assert_eq!(run.min_intrinsic_width(stack, extent), expected.width);
                assert_eq!(run.max_intrinsic_width(stack, extent), expected.width);
                assert_eq!(run.min_intrinsic_height(stack, extent), expected.height);
                assert_eq!(run.max_intrinsic_height(stack, extent), expected.height);
            }
        }
    }
}

fn harness_stack_positioned_child_layout_and_hit_test() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderStack::new()))
            .child(box_node(RenderColoredBox::red(60.0, 60.0)).label("base"))
            .child(
                box_node(RenderColoredBox::green(20.0, 20.0))
                    .with_stack_parent_data(StackParentData::new().with_top(8.0).with_left(16.0))
                    .label("badge"),
            ),
    )
    .with_size(Size::new(100.0, 100.0))
    .run_frame();

    assert_eq!(run.offset(run.id("badge")), Offset::new(16.0, 8.0));
    assert_eq!(run.hit_first(20.0, 12.0), Some(run.id("badge")));
    assert_eq!(run.hit_first(5.0, 5.0), Some(run.id("base")));
}

/// A stack resolves a child's directional insets against its text direction:
/// `start` is the left inset in left-to-right text and the right one in
/// right-to-left text, `end` the opposite, and both together stretch the child.
/// Physical insets ignore the direction.
fn harness_stack_resolves_directional_insets_against_its_text_direction() {
    let directional = |start, end| HorizontalInsets::Directional { start, end };
    let physical = |left, right| HorizontalInsets::Physical { left, right };
    let mut failures = Vec::new();
    for (name, horizontal, direction, expected_x, expected_width) in [
        (
            "start, ltr",
            directional(Some(16.0), None),
            TextDirection::Ltr,
            16.0,
            20.0,
        ),
        (
            "start, rtl",
            directional(Some(16.0), None),
            TextDirection::Rtl,
            64.0,
            20.0,
        ),
        (
            "end, ltr",
            directional(None, Some(10.0)),
            TextDirection::Ltr,
            70.0,
            20.0,
        ),
        (
            "end, rtl",
            directional(None, Some(10.0)),
            TextDirection::Rtl,
            10.0,
            20.0,
        ),
        (
            "both, ltr",
            directional(Some(10.0), Some(30.0)),
            TextDirection::Ltr,
            10.0,
            60.0,
        ),
        (
            "both, rtl",
            directional(Some(10.0), Some(30.0)),
            TextDirection::Rtl,
            30.0,
            60.0,
        ),
        (
            "left, rtl",
            physical(Some(16.0), None),
            TextDirection::Rtl,
            16.0,
            20.0,
        ),
        (
            "right, rtl",
            physical(None, Some(10.0)),
            TextDirection::Rtl,
            70.0,
            20.0,
        ),
    ] {
        for indexed in [false, true] {
            let child = box_node(RenderColoredBox::green(20.0, 20.0))
                .with_stack_parent_data(
                    StackParentData::new()
                        .with_top(8.0)
                        .with_horizontal(horizontal),
                )
                .label("badge");
            let stack = if indexed {
                box_node(Mounted::new(RenderIndexedStack::of(
                    RenderStack::new().with_text_direction(direction),
                )))
            } else {
                box_node(Mounted::new(
                    RenderStack::new().with_text_direction(direction),
                ))
            };
            let run = RenderTester::mount(stack.child(child))
                .with_size(Size::new(100.0, 100.0))
                .run_frame();
            let badge = run.id("badge");
            let got = (run.offset(badge), run.box_geometry(badge).width);
            let want = (Offset::new(expected_x, 8.0), expected_width);
            if got != want {
                failures.push(format!(
                    "{name} (indexed={indexed}): got {got:?}, want {want:?}"
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

fn harness_stack_baselines_include_positioned_and_aligned_children() {
    let mut failures = Vec::new();
    for (name, parent_data, size, baseline, expected) in [
        (
            "top positioned",
            StackParentData::new().with_top(10.0),
            Size::new(20.0, 20.0),
            5.0,
            15.0,
        ),
        (
            "bottom positioned",
            StackParentData::new().with_bottom(8.0),
            Size::new(20.0, 30.0),
            20.0,
            62.0,
        ),
        (
            "overflowing above",
            StackParentData::new().with_top(-20.0),
            Size::new(20.0, 20.0),
            5.0,
            -15.0,
        ),
        (
            "non positioned",
            StackParentData::new(),
            Size::new(20.0, 30.0),
            20.0,
            70.0,
        ),
    ] {
        let constraints = BoxConstraints::tight(Size::new(100.0, 80.0));
        let mut run = RenderTester::mount(
            box_node(Mounted::new(RenderBaseline::new(
                TextBaseline::Alphabetic,
                100.0,
            )))
            .child(
                box_node(Mounted::new(RenderConstrainedBox::new(constraints)))
                    .label("candidate")
                    .child(
                        box_node(Mounted::new(
                            RenderStack::new().with_alignment(Alignment::BOTTOM_RIGHT),
                        ))
                        .child(
                            box_node(SizedBaselineProbe {
                                box_size: Size::new(50.0, 20.0),
                                alphabetic_offset: Some(15.0),
                            })
                            .label("first"),
                        )
                        .child(
                            box_node(SizedBaselineProbe {
                                box_size: size,
                                alphabetic_offset: Some(baseline),
                            })
                            .with_stack_parent_data(parent_data)
                            .label("second"),
                        ),
                    ),
            ),
        )
        .with_constraints(loose(200.0))
        .run_frame();
        let candidate = run.id("candidate");
        let live = 100.0 - run.offset(candidate).dy;
        let dry = run.dry_baseline(candidate, loose(200.0), TextBaseline::Alphabetic);
        if live != expected || dry != Some(expected) {
            failures.push((name, live, dry, expected));
        }
        for label in ["first", "second"] {
            let id = run.id(label);
            run.update::<SizedBaselineProbe>(id, |child| child.alphabetic_offset = None);
        }
        run.pump();
        assert_eq!(
            run.offset(candidate).dy,
            20.0,
            "{name}: no natural line uses child height fallback"
        );
        assert_eq!(
            run.dry_baseline(candidate, loose(200.0), TextBaseline::Alphabetic),
            None
        );
    }
    assert!(
        failures.is_empty(),
        "stack positioned baselines (case, live, dry, expected): {failures:?}"
    );
}

fn harness_indexed_stack_sizes_like_stack_but_only_paints_and_hits_selected_child() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderIndexedStack::new().with_index(Some(1))))
            .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("bottom"))
            .child(box_node(RenderColoredBox::green(80.0, 60.0)).label("selected"))
            .child(box_node(RenderColoredBox::blue(30.0, 30.0)).label("hidden_top")),
    )
    .with_constraints(loose(200.0))
    .run_frame();

    assert_eq!(
        run.box_geometry(run.root()),
        Size::new(80.0, 60.0),
        "indexed stack must size with the same all-child Stack layout pass",
    );
    assert_eq!(
        run.hit_first(10.0, 10.0),
        Some(run.id("selected")),
        "hit testing must visit only the selected child, not the later hidden child",
    );

    assert_eq!(
        run.draw_list().colors(),
        [Color::GREEN],
        "the selected green child paints, the hidden red and blue children do not"
    );
    assert_descendant_properties(
        &run.render_snapshot(),
        "RenderIndexedStack",
        &["fit", "clip_behavior", "index"],
    );
}

/// Three 30-wide items and a 10-wide overflow button. In 70 the row holds
/// two items and the button, and the third is not hit or announced;
/// expanded, the button and the third stand in a column; in 200 every item
/// shows and the button does not. Live and dry layout agree, and the
/// intrinsics follow the split the layout makes.
fn harness_toolbar_items_hide_what_does_not_fit_behind_the_button() {
    const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
    const GREEN: [f32; 4] = [0.0, 1.0, 0.0, 1.0];
    const BLUE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
    let painted = |run: &FrameRun| run.draw_list().colors();
    let item = |label: &'static str, inner: &'static str, color: [f32; 4], width: f64| {
        annotated(
            RenderSemanticsAnnotations::from_configuration(labelled(label)).with_container(true),
        )
        .label(label)
        .child(box_node(RenderColoredBox::new(color, Size::new(width, 20.0))).label(inner))
    };
    let tester = |split: &ToolbarItemsSplit, expanded: bool, max_width: f64| {
        RenderTester::mount(
            box_node(RenderToolbarItems::new(split.clone()).with_expanded(expanded))
                .child(item("a", "a_box", RED, 30.0))
                .child(item("b", "b_box", RED, 30.0))
                .child(item("c", "c_box", BLUE, 30.0))
                .child(item("more", "more_box", GREEN, 10.0)),
        )
        .with_constraints(BoxConstraints::new(0.0, max_width, 0.0, 100.0))
    };
    let announced = |split: &ToolbarItemsSplit, expanded: bool, max_width: f64| {
        let run = tester(split, expanded, max_width)
            .with_semantics_enabled()
            .run_to_semantics();
        let mut labels = run
            .semantics_owner()
            .expect("semantics enabled")
            .tree()
            .iter()
            .filter_map(|(_, node)| node.label().map(ToString::to_string))
            .collect::<Vec<String>>();
        labels.sort();
        labels
    };
    let narrow = BoxConstraints::new(0.0, 70.0, 0.0, 100.0);

    let split = ToolbarItemsSplit::new();
    assert_eq!(split.row_len(), None, "nothing is laid out yet");
    assert_eq!(split.hidden(), 0..0);
    let mut run = tester(&split, false, 70.0).run_frame();
    let root = run.root();
    assert_eq!(run.box_geometry(root), Size::new(70.0, 20.0));
    assert_eq!(run.dry_layout(root, narrow), Size::new(70.0, 20.0));
    assert_eq!(split.row_len(), Some(2));
    assert_eq!(split.hidden(), 2..3);
    assert_eq!(run.offset(run.id("more")), Offset::new(60.0, 0.0));
    assert_eq!(run.hit_first(65.0, 10.0), Some(run.id("more_box")));
    assert_eq!(run.hit_first(35.0, 10.0), Some(run.id("b_box")));
    assert_eq!(
        run.hit_first(5.0, 10.0),
        Some(run.id("a_box")),
        "a hidden item is not hit where it was left"
    );
    assert_eq!(run.min_intrinsic_width(root, 100.0), 40.0);
    assert_eq!(run.max_intrinsic_width(root, 100.0), 90.0);
    assert_eq!(run.max_intrinsic_height(root, 70.0), 20.0);
    assert_eq!(announced(&split, false, 70.0), ["a", "b", "more"]);
    let commands = painted(&run);
    assert!(
        commands.contains(&Color::RED) && !commands.contains(&Color::BLUE),
        "the row paints its items, not the left-over one; commands:\n{commands:?}"
    );

    flui_rendering::testing::update_render_object::<RenderToolbarItems>(
        run.owner_mut(),
        root,
        |object| object.set_expanded(true),
    );
    run.pump();
    assert_eq!(run.box_geometry(root), Size::new(30.0, 40.0));
    assert_eq!(run.dry_layout(root, narrow), Size::new(30.0, 40.0));
    assert_eq!(run.offset(run.id("c")), Offset::new(0.0, 20.0));
    assert_eq!(
        run.box_geometry(run.id("more")),
        Size::new(30.0, 20.0),
        "a column's children span its width"
    );
    assert_eq!(run.hit_first(5.0, 25.0), Some(run.id("c_box")));
    assert_eq!(run.hit_first(5.0, 5.0), Some(run.id("more_box")));
    assert_eq!(run.max_intrinsic_height(root, 70.0), 40.0);
    assert_eq!(announced(&split, true, 70.0), ["c", "more"]);
    let commands = painted(&run);
    assert!(
        commands.contains(&Color::BLUE) && !commands.contains(&Color::RED),
        "the column paints the left-over item, not the row's; commands:\n{commands:?}"
    );

    let wide = ToolbarItemsSplit::new();
    let run = tester(&wide, false, 200.0).run_frame();
    assert_eq!(run.box_geometry(run.root()), Size::new(90.0, 20.0));
    assert_eq!(wide.row_len(), Some(3));
    assert_eq!(wide.hidden(), 3..3);
    assert_eq!(run.hit_first(85.0, 10.0), Some(run.id("c_box")));
    assert_eq!(announced(&wide, true, 200.0), ["a", "b", "c"]);
    assert_descendant_properties(
        &run.render_snapshot(),
        "RenderToolbarItems",
        &["expanded", "text_direction", "row_height"],
    );
    assert_eq!(
        run.render_snapshot()
            .find_by_kind("RenderToolbarItems")
            .unique()
            .expect("one toolbar")
            .fact_as::<u64>("row_len"),
        Ok(3),
        "how many items the layout put in the row is a fact of the node"
    );
}

/// The row's height caps its children, whatever they ask for; the column gives them all of it,
/// and an expanded toolbar whose items all fit is still a row.
fn harness_toolbar_items_a_row_is_capped_and_a_column_is_not() {
    let asks = |label: &'static str, width: f64| {
        box_node(Mounted::new(RenderConstrainedBox::new(
            BoxConstraints::new(width, f64::INFINITY, 48.0, f64::INFINITY),
        )))
        .label(label)
    };
    let tester = |row_height: f64, expanded: bool, max_width: f64| {
        RenderTester::mount(
            box_node(
                RenderToolbarItems::new(ToolbarItemsSplit::new())
                    .with_row_height(row_height)
                    .with_expanded(expanded),
            )
            .child(asks("a", 30.0))
            .child(asks("b", 30.0))
            .child(asks("c", 30.0))
            .child(asks("more", 10.0)),
        )
        .with_constraints(BoxConstraints::new(0.0, max_width, 0.0, 200.0))
    };
    // The cap, whether expanded, the room, and the height of the toolbar.
    for (row_height, expanded, max_width, height) in [
        (44.0, false, 70.0, 44.0),
        (44.0, false, 200.0, 44.0),
        (44.0, true, 70.0, 96.0),
        (44.0, true, 200.0, 44.0),
        (60.0, false, 70.0, 48.0),
        (f64::INFINITY, false, 70.0, 48.0),
        (f64::NAN, false, 70.0, 48.0),
        (-1.0, false, 70.0, 48.0),
        // The first item gives up the button's room, and keeps the row's height.
        (44.0, false, 35.0, 44.0),
    ] {
        let mut run = tester(row_height, expanded, max_width).run_frame();
        let case = format!("a row of {row_height}, expanded {expanded}, in {max_width}");
        let root = run.root();
        assert_eq!(run.box_geometry(root).height, height, "{case}");
        let constraints = BoxConstraints::new(0.0, max_width, 0.0, 200.0);
        assert_eq!(run.dry_layout(root, constraints).height, height, "{case}");
        assert_eq!(run.max_intrinsic_height(root, max_width), height, "{case}");
    }

    let mut run = tester(f64::INFINITY, false, 70.0).run_frame();
    let root = run.root();
    flui_rendering::testing::update_render_object::<RenderToolbarItems>(
        run.owner_mut(),
        root,
        |object| object.set_row_height(44.0),
    );
    run.pump();
    assert_eq!(run.box_geometry(root).height, 44.0, "a new cap lays out");
}

/// Every command stays reachable: a first item too wide beside the button
/// gives up the button's room; a column taller than the room continues in
/// another column beside it, or in runs across the room when the columns
/// are wider than it too; and a back button narrower than "more" moves
/// no item into a row that does not show.
fn harness_toolbar_items_keep_every_command_reachable() {
    let sized =
        |label: &'static str, width: f64| box_node(RenderSizedBox::fixed(width, 20.0)).label(label);
    let toolbar = |expanded: bool, children: Vec<(&'static str, f64)>| {
        let mut node =
            box_node(RenderToolbarItems::new(ToolbarItemsSplit::new()).with_expanded(expanded));
        for (label, width) in children {
            node = node.child(sized(label, width));
        }
        node
    };

    // 100 + 40 in 100 beside a 20 button: the first item takes 80.
    let run = RenderTester::mount(toolbar(
        false,
        vec![("wide", 100.0), ("b", 40.0), ("more", 20.0)],
    ))
    .with_constraints(BoxConstraints::new(0.0, 100.0, 0.0, 100.0))
    .run_frame();
    assert_eq!(run.box_geometry(run.id("wide")).width, 80.0);
    assert_eq!(run.offset(run.id("more")), Offset::new(80.0, 0.0));
    assert_eq!(run.hit_first(90.0, 10.0), Some(run.id("more")));

    // Six 40-wide items in 100 × 60: two in the row, and expanded, the
    // button and four items in columns of three and two.
    let six = vec![
        ("a", 40.0),
        ("b", 40.0),
        ("c", 40.0),
        ("d", 40.0),
        ("e", 40.0),
        ("f", 40.0),
        ("more", 20.0),
    ];
    let short = BoxConstraints::new(0.0, 100.0, 0.0, 60.0);
    let mut run = RenderTester::mount(toolbar(true, six))
        .with_constraints(short)
        .run_frame();
    let root = run.root();
    assert_eq!(run.box_geometry(root), Size::new(80.0, 60.0));
    assert_eq!(run.dry_layout(root, short), Size::new(80.0, 60.0));
    assert_eq!(run.offset(run.id("more")), Offset::new(0.0, 0.0));
    assert_eq!(run.offset(run.id("d")), Offset::new(0.0, 40.0));
    assert_eq!(run.offset(run.id("f")), Offset::new(40.0, 20.0));
    assert_eq!(run.hit_first(60.0, 30.0), Some(run.id("f")));
    flui_rendering::testing::update_render_object::<RenderToolbarItems>(
        run.owner_mut(),
        root,
        |object| object.set_text_direction(TextDirection::Rtl),
    );
    run.pump();
    assert_eq!(
        run.offset(run.id("f")),
        Offset::new(0.0, 20.0),
        "columns follow the reading direction"
    );

    // Columns wider than the room as well: the expanded items run across
    // it instead, in rows of the button and b, then c and d, then e to h.
    let mixed = vec![
        ("a", 60.0),
        ("b", 40.0),
        ("c", 60.0),
        ("d", 40.0),
        ("e", 60.0),
        ("f", 10.0),
        ("g", 10.0),
        ("h", 10.0),
        ("more", 20.0),
    ];
    let mut run = RenderTester::mount(toolbar(true, mixed))
        .with_constraints(short)
        .run_frame();
    assert_eq!(run.box_geometry(run.root()), Size::new(100.0, 60.0));
    assert_eq!(run.dry_layout(run.root(), short), Size::new(100.0, 60.0));
    assert_eq!(run.offset(run.id("b")), Offset::new(20.0, 0.0));
    assert_eq!(run.offset(run.id("h")), Offset::new(80.0, 40.0));
    assert_eq!(run.hit_first(85.0, 50.0), Some(run.id("h")));

    // Three 40-wide items in 100 beside a 30 "more" leave one in the row;
    // expanded with a 20 "back", the column still starts at the second.
    let mut run = RenderTester::mount(toolbar(
        false,
        vec![("a", 40.0), ("b", 40.0), ("c", 40.0), ("button", 30.0)],
    ))
    .with_constraints(BoxConstraints::new(0.0, 100.0, 0.0, 100.0))
    .run_frame();
    let root = run.root();
    assert_eq!(run.offset(run.id("button")), Offset::new(40.0, 0.0));
    let button = run.id("button");
    flui_rendering::testing::update_render_object::<RenderSizedBox>(
        run.owner_mut(),
        button,
        |object| object.set_size(Some(20.0), Some(20.0)),
    );
    flui_rendering::testing::update_render_object::<RenderToolbarItems>(
        run.owner_mut(),
        root,
        |object| object.set_expanded(true),
    );
    run.pump();
    assert_eq!(
        run.offset(run.id("b")),
        Offset::new(0.0, 20.0),
        "b is in the column"
    );
    assert_eq!(run.hit_first(10.0, 30.0), Some(run.id("b")));
}

// ── RenderStack dry layout ────────────────────────────────────────────────────

// ============================================================================
// Pointer semantics
// ============================================================================

/// A hidden `RenderVisibility` keeps its child's geometry — that is the whole
/// contract `Visibility::maintain_size` rests on, so it is asserted as
/// geometry rather than inferred from the flag.
fn harness_visibility_keeps_child_geometry_while_hidden() {
    for visible in [true, false] {
        let run = RenderTester::mount(
            box_node(Mounted::new(RenderVisibility::new(visible)))
                .child(box_node(RenderColoredBox::red(40.0, 24.0)).label("child")),
        )
        .with_constraints(loose(200.0))
        .run_layout();

        assert_eq!(
            run.box_geometry(run.root()),
            Size::new(40.0, 24.0),
            "visible={visible}: the child's size must survive being hidden"
        );
        assert_eq!(
            run.box_geometry(run.id("child")),
            Size::new(40.0, 24.0),
            "visible={visible}: the child itself is still laid out"
        );
    }
}

/// What a change of a visibility gate asks for, over every pair of its two flags: a
/// repaint when `visible` changes, and new semantics where the child leaves the
/// accessibility tree or comes back to it. Hiding a gate and keeping its semantics in one
/// change asks for new semantics too, though the child stays announced.
fn harness_visibility_reports_effective_semantics_changes() {
    use flui_rendering::RenderUpdateImpact as Impact;
    const NONE: Impact = Impact::NONE;
    const PAINT: Impact = Impact::PAINT;
    const SEM: Impact = Impact::SEMANTICS;
    let both = PAINT | SEM;

    // (visible, maintain semantics), in rows by the state before and in columns by the
    // state after, both in this order.
    let states = [(true, false), (true, true), (false, false), (false, true)];
    let table: [[Impact; 4]; 4] = [
        [NONE, NONE, both, PAINT],
        [NONE, NONE, both, PAINT],
        [both, both, NONE, SEM],
        [PAINT, PAINT, SEM, NONE],
    ];
    let gate = |(visible, maintain): (bool, bool)| {
        RenderVisibility::new(visible).with_maintain_semantics(maintain)
    };
    for (before, row) in states.into_iter().zip(table) {
        for (after, expected) in states.into_iter().zip(row) {
            assert_eq!(
                Mounted::new(gate(before)).update(&mut gate(after)),
                expected,
                "{before:?} -> {after:?}"
            );
        }
    }
}

fn harness_absorb_pointer_blocks_child_hits() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderStack::new()))
            .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("below"))
            .child(
                box_node(Mounted::new(RenderAbsorbPointer::new(true)))
                    .child(box_node(RenderColoredBox::green(40.0, 40.0)).label("inner"))
                    .label("absorb"),
            ),
    )
    .with_size(Size::new(100.0, 100.0))
    .run_frame();

    let path = run.hit(20.0, 20.0);
    assert!(path.contains(&run.id("absorb")));
    assert!(!path.contains(&run.id("inner")));
}

fn harness_ignore_pointer_lets_hits_pass_to_sibling_below() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderStack::new()))
            .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("below"))
            .child(
                box_node(Mounted::new(RenderIgnorePointer::new(true)))
                    .child(box_node(RenderColoredBox::green(40.0, 40.0)).label("inner"))
                    .label("ignore"),
            ),
    )
    .with_size(Size::new(100.0, 100.0))
    .run_frame();

    assert_eq!(run.hit_first(20.0, 20.0), Some(run.id("below")));
}

/// A subtree the pointer cannot reach is announced and offers no action to an assistive
/// technology either; it offers them again once the pointer reaches it.
fn harness_pointer_blockers_withhold_the_actions_of_their_subtree() {
    use flui_semantics::{SemanticsAction, SemanticsActionHandler};
    let button = || {
        let mut config = labelled("Button");
        config.add_action(SemanticsAction::Click, SemanticsActionHandler::new(|_| {}));
        annotated(RenderSemanticsAnnotations::from_configuration(config).with_container(true))
            .child(box_node(RenderColoredBox::red(40.0, 20.0)))
    };
    let offers_click = |run: &FrameRun| {
        let owner = run.owner().semantics_owner().expect("semantics enabled");
        let (_, node) = owner
            .tree()
            .iter()
            .find(|(_, node)| node.label() == Some("Button"))
            .expect("the subtree stays announced");
        node.config().effective_actions_as_bits() & SemanticsAction::Click.value() != 0
    };
    type Block = fn(&mut FrameRun, bool);
    let ignore: Block = |run, blocks| {
        let id = run.id("blocker");
        configure(run, id, RenderIgnorePointer::new(blocks));
    };
    let cases: [(&str, TreeNode, Block); 3] = [
        (
            "absorb",
            box_node(Mounted::new(RenderAbsorbPointer::new(true))).child(button()),
            |run, blocks| {
                let id = run.id("blocker");
                configure(run, id, RenderAbsorbPointer::new(blocks));
            },
        ),
        (
            "ignore",
            box_node(Mounted::new(RenderIgnorePointer::new(true))).child(button()),
            ignore,
        ),
        (
            "sliver ignore",
            sliver_node(Mounted::new(RenderIgnorePointer::new(true)))
                .child(sliver_node(RenderSliverToBoxAdapter::new()).child(button())),
            ignore,
        ),
    ];
    for (name, blocker, set) in cases {
        let blocker = blocker.label("blocker");
        let root = if name == "sliver ignore" {
            viewport(blocker)
        } else {
            blocker
        };
        let mut run = RenderTester::mount(root)
            .with_size(Size::new(300.0, 100.0))
            .with_semantics_enabled()
            .run_frame();
        assert!(!offers_click(&run), "{name}: blocked");
        set(&mut run, false);
        run.pump();
        assert!(offers_click(&run), "{name}: reached again");
        set(&mut run, true);
        run.pump();
        assert!(!offers_click(&run), "{name}: blocked again");
    }
}

/// A circle's bounding-box corners are not part of it: a hit there falls
/// through to what is painted below, while the centre reaches the child.
fn harness_content_shape_oval_rejects_the_corners_of_its_box() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderStack::new()))
            .child(box_node(RenderColoredBox::red(100.0, 100.0)).label("below"))
            .child(
                box_node(Mounted::new(RenderContentShape::new(HitShape::Oval)))
                    .child(box_node(RenderColoredBox::green(100.0, 100.0)).label("inner"))
                    .label("shape"),
            ),
    )
    .with_size(Size::new(100.0, 100.0))
    .run_frame();

    assert_eq!(run.hit_first(50.0, 50.0), Some(run.id("inner")));
    // (8, 8) is inside the 100×100 box and ~59 px from the centre: outside
    // the radius-50 circle.
    assert_eq!(run.hit_first(8.0, 8.0), Some(run.id("below")));
    assert!(!run.hit(8.0, 8.0).contains(&run.id("shape")));
    // On the circle's edge band, still inside it.
    assert_eq!(run.hit_first(50.0, 2.0), Some(run.id("inner")));
    assert_descendant_properties(&run.render_snapshot(), "RenderContentShape", &["shape"]);
}

/// The far edge of a content shape belongs to what lies beyond it, as with every box, whatever the
/// shape itself counts as inside.
fn harness_content_shape_leaves_its_far_edge_to_the_next_box() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderAlign::new(Alignment::TOP_LEFT))).child(
            box_node(Mounted::new(RenderContentShape::new(HitShape::Rect)))
                .child(box_node(RenderColoredBox::green(40.0, 40.0)))
                .label("shape"),
        ),
    )
    .with_size(Size::new(100.0, 100.0))
    .run_frame();

    assert!(run.hit(39.5, 20.0).contains(&run.id("shape")));
    assert!(!run.hit(40.0, 20.0).contains(&run.id("shape")));
    assert!(!run.hit(20.0, 40.0).contains(&run.id("shape")));
}

/// A rounded rectangle rejects only its rounded-off corners, and the shape,
/// not the child's content, is the hit area: a child that never takes a hit
/// still leaves the shape itself on the path, blocking what is below.
fn harness_content_shape_rounded_rect_is_the_hit_area() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderStack::new()))
            .child(box_node(RenderColoredBox::red(100.0, 100.0)).label("below"))
            .child(
                box_node(Mounted::new(RenderContentShape::new(HitShape::RoundedRect(
                    <flui_painting::styling::BorderRadius as flui_painting::styling::BorderRadiusExt>::circular(30.0),
                ))))
                .child(
                    box_node(Mounted::new(RenderIgnorePointer::new(true)))
                        .child(box_node(RenderColoredBox::green(100.0, 100.0))),
                )
                .label("shape"),
            ),
    )
    .with_size(Size::new(100.0, 100.0))
    .run_frame();

    assert_eq!(run.hit_first(50.0, 50.0), Some(run.id("shape")));
    assert_eq!(run.hit_first(50.0, 1.0), Some(run.id("shape")));
    assert_eq!(run.hit_first(2.0, 2.0), Some(run.id("below")));
}

/// The slop area takes a hit outside the child's bounds and routes it to the
/// child; beyond the area the hit falls to what is below.
fn harness_hit_slop_extends_the_child_hit_area() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderStack::new()))
            .child(box_node(RenderColoredBox::red(200.0, 200.0)).label("base"))
            .child(
                box_node(Mounted::new(RenderHitSlop::new(EdgeInsets::all(10.0), 0.0)))
                    .child(box_node(RenderColoredBox::green(20.0, 20.0)).label("target"))
                    .with_stack_parent_data(StackParentData::new().with_top(90.0).with_left(90.0))
                    .label("slop"),
            ),
    )
    .with_size(Size::new(200.0, 200.0))
    .run_frame();

    assert_eq!(run.hit_first(100.0, 100.0), Some(run.id("target")));
    assert_eq!(run.hit_first(82.0, 100.0), Some(run.id("target")));
    assert_eq!(run.hit_first(100.0, 118.0), Some(run.id("target")));
    assert_eq!(run.hit_first(78.0, 100.0), Some(run.id("base")));
    assert_descendant_properties(
        &run.render_snapshot(),
        "RenderHitSlop",
        &["slop", "min_target"],
    );
}

/// `min_target` grows a small target to that side, centred on it, without
/// changing its layout size.
fn harness_hit_slop_min_target_centres_on_the_child() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderStack::new()))
            .child(box_node(RenderColoredBox::red(200.0, 200.0)).label("base"))
            .child(
                box_node(Mounted::new(RenderHitSlop::new(EdgeInsets::ZERO, 44.0)))
                    .child(box_node(RenderColoredBox::green(20.0, 20.0)).label("target"))
                    .with_stack_parent_data(StackParentData::new().with_top(90.0).with_left(90.0))
                    .label("slop"),
            ),
    )
    .with_size(Size::new(200.0, 200.0))
    .run_frame();

    assert_eq!(run.box_geometry(run.id("slop")), Size::new(20.0, 20.0));
    // 44 − 20 = 24 extra, 12 per side.
    assert_eq!(run.hit_first(79.0, 100.0), Some(run.id("target")));
    assert_eq!(run.hit_first(100.0, 121.0), Some(run.id("target")));
    assert_eq!(run.hit_first(77.0, 100.0), Some(run.id("base")));
    assert_eq!(run.hit_first(100.0, 123.0), Some(run.id("base")));
}

/// An enabled region reports its own box in window coordinates; a disabled one
/// reports nothing. Layout and hit-testing are the child's.
fn harness_input_regions() {
    use flui_rendering::input_regions::{InputRegion, InputRegionKind};
    let exclusion = InputRegionKind::SystemGestureExclusion;
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderStack::new()))
            .child(box_node(RenderColoredBox::red(200.0, 200.0)).label("base"))
            .child(
                box_node(Mounted::new(RenderInputRegion::new(exclusion)))
                    .child(box_node(RenderColoredBox::green(20.0, 30.0)).label("target"))
                    .with_stack_parent_data(StackParentData::new().with_top(40.0).with_left(10.0))
                    .label("region"),
            ),
    )
    .with_size(Size::new(200.0, 200.0))
    .run_frame();

    assert_eq!(run.box_geometry(run.id("region")), Size::new(20.0, 30.0));
    assert_eq!(run.hit_first(15.0, 45.0), Some(run.id("target")));
    assert_eq!(
        run.owner().input_regions(),
        vec![InputRegion::new(
            exclusion,
            Rect::from_ltrb(10.0, 40.0, 30.0, 70.0)
        )],
    );
    assert_descendant_properties(&run.render_snapshot(), "RenderInputRegion", &["kind"]);

    let disabled = Mounted::new(RenderInputRegion::new(exclusion).with_enabled(false));
    let run = RenderTester::mount(
        box_node(disabled).child(box_node(RenderColoredBox::green(20.0, 30.0))),
    )
    .with_size(Size::new(200.0, 200.0))
    .run_frame();
    assert_eq!(run.owner().input_regions(), Vec::new());
}

/// A child kept offstage reports no input region, in either tree: a hidden caption button must not
/// take the press of what is shown in its place.
fn harness_offstage_reports_no_input_region() {
    use flui_rendering::input_regions::{CaptionButton, InputRegion, InputRegionKind};
    let close = InputRegionKind::CaptionButton(CaptionButton::Close);
    let button = || {
        box_node(Mounted::new(RenderInputRegion::new(close)))
            .child(box_node(RenderColoredBox::red(100.0, 40.0)))
    };
    let regions = |root: TreeNode| {
        RenderTester::mount(root)
            .with_size(Size::new(100.0, 200.0))
            .run_frame()
            .owner()
            .input_regions()
    };
    for (offstage, expected) in [
        (true, vec![]),
        (
            false,
            vec![InputRegion::new(
                close,
                Rect::from_ltrb(0.0, 0.0, 100.0, 40.0),
            )],
        ),
    ] {
        let in_boxes = box_node(Mounted::new(RenderAlign::new(Alignment::TOP_LEFT)))
            .child(box_node(Mounted::new(RenderOffstage::new(offstage))).child(button()));
        let in_slivers = viewport(
            sliver_node(Mounted::new(RenderOffstage::new(offstage)))
                .child(sliver_node(RenderSliverToBoxAdapter::new()).child(button())),
        );
        assert_eq!(regions(in_boxes), expected, "box, offstage={offstage}");
        assert_eq!(regions(in_slivers), expected, "sliver, offstage={offstage}");
    }
}

/// A viewport whose first sliver is on top paints its slivers last to first, and its
/// regions come out in that order, so a region painted over another follows it; when the
/// viewport turns to painting first to last, the regions turn with it.
fn harness_input_regions_follow_the_order_a_parent_paints_in() {
    use flui_rendering::input_regions::{CaptionButton, InputRegion, InputRegionKind};
    let close = InputRegionKind::CaptionButton(CaptionButton::Close);
    let region = |kind: InputRegionKind| {
        sliver_node(RenderSliverToBoxAdapter::new()).child(
            box_node(Mounted::new(RenderInputRegion::new(kind)))
                .child(box_node(RenderColoredBox::red(100.0, 40.0))),
        )
    };
    let mut run = RenderTester::mount(viewport_multi([
        region(InputRegionKind::WindowMove),
        region(close),
    ]))
    .with_size(Size::new(100.0, 200.0))
    .run_frame();
    let move_area = InputRegion::new(
        InputRegionKind::WindowMove,
        Rect::from_ltrb(0.0, 0.0, 100.0, 40.0),
    );
    let button = InputRegion::new(close, Rect::from_ltrb(0.0, 40.0, 100.0, 80.0));
    assert_eq!(run.owner().input_regions(), vec![button, move_area]);

    let viewport = run.id("viewport");
    run.update_paint::<RenderViewport>(viewport, |viewport| {
        let _ = viewport.set_paint_order(flui_rendering::view::SliverPaintOrder::LastIsTop);
    });
    run.pump();
    assert_eq!(run.owner().input_regions(), vec![move_area, button]);
}

/// Under a move area a listener that takes presses is cut out of it as window content,
/// in paint order after the area; a hover-only listener is not, nor is a press-taking one
/// a pass-through wraps, until a move area below the pass-through starts again, nor one a
/// caption button draws. A listener
/// outside any move area reports nothing.
fn harness_input_regions_cut_press_takers_out_of_a_move_area() {
    use flui_rendering::input_regions::{CaptionButton, InputRegion, InputRegionKind};
    let at = |left: f64, top: f64| StackParentData::new().with_top(top).with_left(left);
    let listener = |claims: bool| {
        let listener =
            RenderListener::new(HitTestBehavior::DeferToChild).with_claims_presses(claims);
        box_node(Mounted::new(listener)).child(box_node(RenderColoredBox::green(20.0, 20.0)))
    };
    let bar = box_node(Mounted::new(RenderInputRegion::new(
        InputRegionKind::WindowMove,
    )))
    .child(
        box_node(Mounted::new(RenderStack::new()))
            .child(box_node(RenderColoredBox::red(200.0, 32.0)))
            .child(listener(true).with_stack_parent_data(at(10.0, 6.0)))
            .child(listener(false).with_stack_parent_data(at(40.0, 6.0)))
            .child(
                box_node(Mounted::new(RenderPressPassThrough::new(true)))
                    .child(listener(true))
                    .with_stack_parent_data(at(70.0, 6.0)),
            )
            .child(
                box_node(Mounted::new(RenderPressPassThrough::new(true)))
                    .child(
                        box_node(Mounted::new(RenderInputRegion::new(
                            InputRegionKind::WindowMove,
                        )))
                        .child(listener(true)),
                    )
                    .with_stack_parent_data(at(100.0, 6.0)),
            )
            .child(
                box_node(Mounted::new(RenderInputRegion::new(
                    InputRegionKind::CaptionButton(CaptionButton::Close),
                )))
                .child(listener(true))
                .with_stack_parent_data(at(170.0, 6.0)),
            ),
    );
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderStack::new()))
            .child(bar)
            .child(listener(true).with_stack_parent_data(at(10.0, 100.0))),
    )
    .with_size(Size::new(200.0, 200.0))
    .run_frame();

    assert_eq!(
        run.owner().input_regions(),
        vec![
            InputRegion::new(
                InputRegionKind::WindowMove,
                Rect::from_ltrb(0.0, 0.0, 200.0, 32.0)
            ),
            InputRegion::new(
                InputRegionKind::WindowContent,
                Rect::from_ltrb(10.0, 6.0, 30.0, 26.0)
            ),
            InputRegion::new(
                InputRegionKind::WindowMove,
                Rect::from_ltrb(100.0, 6.0, 120.0, 26.0)
            ),
            InputRegion::new(
                InputRegionKind::WindowContent,
                Rect::from_ltrb(100.0, 6.0, 120.0, 26.0)
            ),
            InputRegion::new(
                InputRegionKind::CaptionButton(CaptionButton::Close),
                Rect::from_ltrb(170.0, 6.0, 190.0, 26.0)
            ),
        ],
    );
}

/// A disabled pass-through lets the walk cut its press-taking listener out again.
fn harness_press_pass_through_disabled_cuts_out_again() {
    use flui_rendering::input_regions::{InputRegion, InputRegionKind};
    let listener = RenderListener::new(HitTestBehavior::DeferToChild).with_claims_presses(true);
    let pass_through = Mounted::new(RenderPressPassThrough::new(false));
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderStack::new())).child(
            box_node(Mounted::new(RenderInputRegion::new(
                InputRegionKind::WindowMove,
            )))
            .child(
                box_node(pass_through)
                    .child(
                        box_node(Mounted::new(listener))
                            .child(box_node(RenderColoredBox::green(20.0, 20.0))),
                    )
                    .label("pass_through"),
            ),
        ),
    )
    .with_size(Size::new(200.0, 200.0))
    .run_frame();
    assert_eq!(
        run.box_geometry(run.id("pass_through")),
        Size::new(20.0, 20.0)
    );
    assert_eq!(
        run.owner().input_regions(),
        vec![
            InputRegion::new(
                InputRegionKind::WindowMove,
                Rect::from_ltrb(0.0, 0.0, 20.0, 20.0)
            ),
            InputRegion::new(
                InputRegionKind::WindowContent,
                Rect::from_ltrb(0.0, 0.0, 20.0, 20.0)
            ),
        ],
    );
    assert_descendant_properties(
        &run.render_snapshot(),
        "RenderPressPassThrough",
        &["disabled"],
    );
}

/// A press that reaches no press taker moves the window again: a pass-through inside a
/// press-taking listener marks its own box a move area over the listener's cut-out, and a
/// listener under an ignoring `IgnorePointer` is not cut out, until it stops ignoring.
fn harness_input_regions_give_back_presses_no_press_taker_receives() {
    use flui_rendering::input_regions::{InputRegion, InputRegionKind};
    let at = |left: f64, top: f64| StackParentData::new().with_top(top).with_left(left);
    let claiming = |child| {
        let listener = RenderListener::new(HitTestBehavior::DeferToChild).with_claims_presses(true);
        box_node(Mounted::new(listener)).child(child)
    };
    let button_with_handle = claiming(
        box_node(Mounted::new(RenderStack::new()))
            .child(box_node(RenderColoredBox::green(40.0, 20.0)))
            .child(
                box_node(Mounted::new(RenderPressPassThrough::new(true)))
                    .child(box_node(RenderColoredBox::red(20.0, 20.0)))
                    .with_stack_parent_data(at(20.0, 0.0)),
            ),
    );
    let ignored = box_node(Mounted::new(RenderIgnorePointer::new(true)))
        .child(claiming(box_node(RenderColoredBox::green(20.0, 20.0))))
        .label("ignore");
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderStack::new())).child(
            box_node(Mounted::new(RenderInputRegion::new(
                InputRegionKind::WindowMove,
            )))
            .child(
                box_node(Mounted::new(RenderStack::new()))
                    .child(box_node(RenderColoredBox::red(200.0, 32.0)))
                    .child(button_with_handle.with_stack_parent_data(at(10.0, 6.0)))
                    .child(ignored.with_stack_parent_data(at(100.0, 6.0))),
            ),
        ),
    )
    .with_size(Size::new(200.0, 200.0))
    .run_frame();
    let bar = InputRegion::new(
        InputRegionKind::WindowMove,
        Rect::from_ltrb(0.0, 0.0, 200.0, 32.0),
    );
    let button = InputRegion::new(
        InputRegionKind::WindowContent,
        Rect::from_ltrb(10.0, 6.0, 50.0, 26.0),
    );
    let handle = InputRegion::new(
        InputRegionKind::WindowMove,
        Rect::from_ltrb(30.0, 6.0, 50.0, 26.0),
    );
    assert_eq!(run.owner().input_regions(), vec![bar, button, handle]);

    let ignore = run.id("ignore");
    run.update_paint::<Mounted<RenderIgnorePointer>>(ignore, |ignore| {
        assert!(
            ignore
                .update(&mut RenderIgnorePointer::new(false))
                .needs_paint(),
            "the regions are collected on composited frames"
        );
    });
    run.pump();
    assert_eq!(
        run.owner().input_regions(),
        vec![
            bar,
            button,
            handle,
            InputRegion::new(
                InputRegionKind::WindowContent,
                Rect::from_ltrb(100.0, 6.0, 120.0, 26.0),
            ),
        ]
    );
}

/// A routed link in a move area is cut out over its glyphs, as hit testing routes presses
/// there to it; the rest of the paragraph moves the window, and an unrouted link does too.
fn harness_input_regions_cut_routed_links_out_of_a_move_area() {
    use flui_objects::{SemanticsActionRoute, TextLinkKey, TextLinkRoute};
    use flui_rendering::input_regions::{InputRegion, InputRegionKind};
    let lane = flui_interaction::pointer::InteractionLane::try_new().expect("interaction lane");
    let route = lane.enter(|| {
        let handle = lane.dispatch_handle();
        let pointer = handle
            .register_pointer(|_event| {})
            .expect("register no-op pointer target");
        let actions = handle
            .register_local_payload(std::rc::Rc::new(()))
            .expect("register no-op action table");
        let handler = SemanticsActionHandler::new(|_call| {});
        TextLinkRoute::new(
            TextLinkKey(1),
            pointer,
            SemanticsActionRoute::new(actions, handler),
        )
    });
    let text =
        TextSpan::new("drag ").with_child(TextSpan::new("link").with_link("https://flui.dev"));
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderStack::new())).child(
            box_node(Mounted::new(RenderInputRegion::new(
                InputRegionKind::WindowMove,
            )))
            .child(
                box_node(Mounted::new(RenderStack::new()))
                    .child(box_node(RenderColoredBox::red(200.0, 32.0)))
                    .child(
                        box_node(RenderParagraph::new(text, TextDirection::Ltr))
                            .label("paragraph")
                            .with_stack_parent_data(
                                StackParentData::new().with_top(6.0).with_left(10.0),
                            ),
                    ),
            ),
        ),
    )
    .with_size(Size::new(200.0, 200.0))
    .run_frame();
    let bar = InputRegion::new(
        InputRegionKind::WindowMove,
        Rect::from_ltrb(0.0, 0.0, 200.0, 32.0),
    );
    assert_eq!(
        run.owner().input_regions(),
        vec![bar],
        "an unrouted link moves the window"
    );

    let paragraph = run.id("paragraph");
    let mut glyphs = None;
    run.update_paint::<RenderParagraph>(paragraph, |paragraph| {
        assert!(
            paragraph.set_link_routes(vec![route]).needs_paint(),
            "the regions are collected on composited frames"
        );
        glyphs = paragraph.link_bounds(0, Size::new(200.0, 200.0));
    });
    run.pump();
    let glyphs = glyphs.expect("the link has glyphs");
    assert!(glyphs.left() > 0.0, "the link starts after the plain text");
    assert_eq!(
        run.owner().input_regions(),
        vec![
            bar,
            InputRegion::new(
                InputRegionKind::WindowContent,
                glyphs.translate_offset(Offset::new(10.0, 6.0)),
            ),
        ]
    );
}
/// A region under a follower is reported at the follower's composite-resolved
/// position (its leader's anchor), where it is painted and hit-tested, not at
/// its tree-relative position.
fn harness_input_regions_follow_a_follower_to_its_resolved_position() {
    use flui_rendering::input_regions::{InputRegion, InputRegionKind};
    let exclusion = InputRegionKind::SystemGestureExclusion;
    let link = LayerLink::new();
    let leader = box_node(Mounted::new(RenderRepaintBoundary))
        .with_stack_parent_data(StackParentData::new().with_top(60.0).with_left(50.0))
        .child(box_node(Mounted::new(RenderLeaderLayer::new(link))));
    let follower = box_node(Mounted::new(RenderRepaintBoundary))
        .with_stack_parent_data(
            StackParentData::new()
                .with_top(0.0)
                .with_left(0.0)
                .with_width(300.0)
                .with_height(300.0),
        )
        .child(
            box_node(Mounted::new(RenderFollowerLayer::new(link))).child(
                box_node(Mounted::new(RenderAlign::new(Alignment::TOP_LEFT))).child(
                    box_node(Mounted::new(RenderInputRegion::new(exclusion)))
                        .child(box_node(RenderColoredBox::red(30.0, 30.0))),
                ),
            ),
        );

    let run = RenderTester::mount(
        box_node(Mounted::new(RenderStack::new()))
            .child(leader)
            .child(follower),
    )
    .with_size(Size::new(300.0, 300.0))
    .run_frame();

    assert_eq!(
        run.owner().input_regions(),
        vec![InputRegion::new(
            exclusion,
            Rect::from_ltrb(50.0, 60.0, 80.0, 90.0)
        )],
    );
}

// ============================================================================
// Sliver objects (via viewport host)
// ============================================================================

fn harness_sliver_fixed_extent_list_geometry() {
    let run = RenderTester::mount(viewport(
        fixed_extent_list(
            25.0,
            vec![
                box_node(RenderColoredBox::red(300.0, 1000.0)).label("item0"),
                box_node(RenderColoredBox::green(300.0, 1000.0)),
            ],
        )
        .label("list"),
    ))
    .with_size(Size::new(300.0, 100.0))
    .run_layout();

    assert_eq!(run.sliver_geometry(run.id("list")).scroll_extent, 50.0);
    assert_eq!(run.box_geometry(run.id("item0")).height, 25.0);
    assert_descendant_properties(
        &run.render_snapshot(),
        "RenderSliverFixedExtentList",
        &["item_extent"],
    );
    let tree = run.render_snapshot();
    let sliver = tree
        .find_by_kind("RenderSliverFixedExtentList")
        .unique()
        .unwrap();
    assert_has_committed_geometry(sliver);
}

// The index-helper cases (max child index for a scroll offset, item-extent
// references and the rounding-error layout) are unit tests on the index
// helpers inside
// `crates/flui-objects/src/sliver/sliver_fixed_extent_list.rs` (the tolerance
// nudges are `f64`-scaled there, see that module's mapping decisions).
// Child-manager residency is covered by the pins above through the demand
// the walk commits.
//
// Non-finite scroll-window edges (`NaN` / `±∞`) cannot be injected through a
// healthy viewport host; the finite-domain contract and empty-band fallback
// are proven on `window` / the index helpers in that same unit-test module.

// ── RenderSliverCarousel ─────────────────────────────────────────────────────

/// Five 100 px uncontained items over a 300 px horizontal viewport: the strip
/// scrolls 200 px, the shown items are laid out tight at the item extent and
/// published to the frames.
fn harness_sliver_carousel_geometry_and_frames() {
    let frames = CarouselItemFrames::new();
    let layout = CarouselLayout::uncontained(100.0).unwrap();
    let mut sliver = sliver_node(RenderSliverCarousel::new(
        CarouselConfig::new(layout, 0.0),
        5,
        frames.clone(),
    ))
    .label("carousel");
    for index in 0..5 {
        sliver = sliver.child(
            box_node(RenderColoredBox::red(10.0, 10.0))
                .label(["item0", "item1", "item2", "item3", "item4"][index])
                .with_parent_data_seed(ParentDataSeed::SliverMultiBoxAdaptor(
                    SliverMultiBoxAdaptorParentData::new(index),
                )),
        );
    }
    let run = RenderTester::mount(
        box_node(RenderViewport::new(AxisDirection::LeftToRight))
            .label("viewport")
            .child(sliver),
    )
    .with_size(Size::new(300.0, 100.0))
    .run_layout();

    let geometry = run.sliver_geometry(run.id("carousel"));
    assert_eq!(
        geometry.scroll_extent, 500.0,
        "the 200 px range plus the viewport"
    );
    assert_eq!(geometry.paint_extent, 300.0);
    assert_eq!(run.box_geometry(run.id("item0")).width, 100.0);
    assert_eq!(
        frames.mask(0).map(|mask| mask.width()),
        Some(100.0),
        "an uncontained item shows whole"
    );
    assert_descendant_properties(
        &run.render_snapshot(),
        "RenderSliverCarousel",
        &["item_count"],
    );
    let tree = run.render_snapshot();
    assert_has_committed_geometry(tree.find_by_kind("RenderSliverCarousel").unique().unwrap());
}

/// The record's listeners hear a layout that changed it, after the record is
/// written, and not a layout that wrote the same frames again.
fn harness_sliver_carousel_frames_listeners_hear_each_changed_layout() {
    let frames = CarouselItemFrames::new();
    let heard = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = std::rc::Rc::clone(&heard);
    let reader = frames.clone();
    let _listening = frames.listen(std::rc::Rc::new(move || {
        log.borrow_mut()
            .push(reader.mask(0).map(|mask| mask.width()));
    }));
    let config =
        |extent: f64| CarouselConfig::new(CarouselLayout::uncontained(extent).unwrap(), 0.0);
    let mut sliver =
        sliver_node(RenderSliverCarousel::new(config(100.0), 3, frames)).label("carousel");
    for index in 0..3 {
        sliver = sliver.child(
            box_node(RenderColoredBox::red(10.0, 10.0))
                .label(["item0", "item1", "item2"][index])
                .with_parent_data_seed(ParentDataSeed::SliverMultiBoxAdaptor(
                    SliverMultiBoxAdaptorParentData::new(index),
                )),
        );
    }
    let mut run = RenderTester::mount(
        box_node(RenderViewport::new(AxisDirection::LeftToRight))
            .label("viewport")
            .child(sliver),
    )
    .with_size(Size::new(300.0, 100.0))
    .run_layout();
    assert_eq!(*heard.borrow(), [Some(100.0)], "the first layout");

    let carousel = run.id("carousel");
    run.update::<RenderSliverCarousel>(carousel, |sliver| {
        let _ = sliver.set_config(config(100.0));
    });
    run.relayout();
    assert_eq!(*heard.borrow(), [Some(100.0)], "the same frames again");

    run.update::<RenderSliverCarousel>(carousel, |sliver| {
        let _ = sliver.set_config(config(150.0));
    });
    run.relayout();
    assert_eq!(
        *heard.borrow(),
        [Some(100.0), Some(150.0)],
        "wider items, read once the record is written"
    );
}

// ── RenderSliverGrid ─────────────────────────────────────────────────────────

// The two former stale-out-of-band `hit_test`/`paint` pins
// (`hit_test_ignores_stale_out_of_band_offset`, `paint_ignores_stale_out_of_band_tile`)
// pinned an object-level `laid_out_band` gate that only the now-deleted eager
// grid carried — this render object keeps no such band, and cannot: `PaintContext`
// exposes neither parent data nor a child's logical index. The hazard is
// closed at the PIPELINE instead, and structurally rather than by discipline:
// a layout stamps its own generation onto the children it laid out, and the
// paint driver skips any child carrying a different one. Every multi-child
// object gets the property for free, not just the ones that remembered to
// track a band. No test pins the paint-side skip;
// `harness_placed_generation_gate_excludes_a_dropped_child_from_semantics`
// pins the same stamp on the semantics walk.

// Not covered here: a grid scroll scenario that asserts which of 60 children are
// attached at each of four offsets of one mounted viewport. A lazy object states
// the keys it wants and the region it keeps, and detaches nothing itself: the
// element tree evicts a child, and this harness mounts none. The keys and the
// region are read in `harness/lazy_demand.rs`, the eviction in flui-view's tests.

fn harness_sliver_padding_insets_geometry() {
    let run = RenderTester::mount(viewport(
        sliver_node(RenderSliverPadding::symmetric(10.0, 0.0))
            .label("pad")
            .child(fixed_extent_list(
                20.0,
                vec![box_node(RenderColoredBox::red(300.0, 1000.0))],
            )),
    ))
    .with_size(Size::new(300.0, 100.0))
    .run_layout();

    assert_descendant_properties(&run.render_snapshot(), "RenderSliverPadding", &["padding"]);
    assert!(run.sliver_geometry(run.id("pad")).scroll_extent > 0.0);
    let tree = run.render_snapshot();
    assert_has_committed_geometry(
        tree.find_by_kind("RenderSliverPadding")
            .unique()
            .expect("padding"),
    );
}

fn harness_sliver_to_box_adapter_scroll_extent_matches_child() {
    let run = RenderTester::mount(viewport(
        sliver_node(RenderSliverToBoxAdapter::new())
            .label("adapter")
            .child(box_node(RenderSizedBox::fixed(300.0, 42.0)).label("box")),
    ))
    .with_size(Size::new(300.0, 100.0))
    .run_layout();

    assert_eq!(run.sliver_geometry(run.id("adapter")).scroll_extent, 42.0);
    let tree = run.render_snapshot();
    assert_has_committed_geometry(
        tree.find_by_kind("RenderSliverToBoxAdapter")
            .unique()
            .expect("adapter"),
    );
}

fn harness_sliver_fill_viewport_fraction() {
    let run = RenderTester::mount(viewport(
        sliver_node(RenderSliverFillViewport::new(0.5))
            .label("fill")
            .child(box_node(RenderColoredBox::red(300.0, 1000.0)).label("page")),
    ))
    .with_size(Size::new(300.0, 100.0))
    .run_layout();

    assert_eq!(run.sliver_geometry(run.id("fill")).scroll_extent, 50.0);
    assert_eq!(run.box_geometry(run.id("page")).height, 50.0);
    assert_descendant_properties(
        &run.render_snapshot(),
        "RenderSliverFillViewport",
        &["viewport_fraction"],
    );
}

fn harness_sliver_fill_remaining_uses_viewport_remainder() {
    let run = RenderTester::mount(viewport(
        sliver_node(RenderSliverFillRemaining::new())
            .label("fill")
            .child(box_node(RenderColoredBox::red(300.0, 10.0)).label("child")),
    ))
    .with_size(Size::new(300.0, 100.0))
    .run_layout();

    assert_eq!(run.sliver_geometry(run.id("fill")).scroll_extent, 100.0);
    let tree = run.render_snapshot();
    let node = tree
        .find_by_kind("RenderSliverFillRemaining")
        .unique()
        .unwrap();
    assert_has_committed_geometry(node);
}

fn harness_sliver_fill_remaining_and_overscroll_fills_viewport() {
    let run = RenderTester::mount(viewport(
        sliver_node(RenderSliverFillRemainingAndOverscroll::new())
            .label("fill")
            .child(box_node(RenderColoredBox::red(300.0, 10.0)).label("child")),
    ))
    .with_size(Size::new(300.0, 100.0))
    .run_layout();

    assert_eq!(run.sliver_geometry(run.id("fill")).scroll_extent, 100.0);
    assert_eq!(run.box_geometry(run.id("child")).height, 100.0);
    let tree = run.render_snapshot();
    let node = tree
        .find_by_kind("RenderSliverFillRemainingAndOverscroll")
        .unique()
        .unwrap();
    assert_has_committed_geometry(node);
}

fn harness_sliver_fill_remaining_with_scrollable_reports_full_scroll_extent() {
    let run = RenderTester::mount(viewport(
        sliver_node(RenderSliverFillRemainingWithScrollable::new())
            .label("fill")
            .child(box_node(RenderColoredBox::red(300.0, 10.0)).label("child")),
    ))
    .with_size(Size::new(300.0, 100.0))
    .run_layout();

    assert_eq!(run.sliver_geometry(run.id("fill")).scroll_extent, 100.0);
    assert_eq!(run.box_geometry(run.id("child")).height, 100.0);
    let tree = run.render_snapshot();
    let node = tree
        .find_by_kind("RenderSliverFillRemainingWithScrollable")
        .unique()
        .unwrap();
    assert_has_committed_geometry(node);
}

fn harness_sliver_ignore_pointer_blocks_hits_when_active() {
    let run = RenderTester::mount(viewport(
        sliver_node(Mounted::new(RenderIgnorePointer::new(true)))
            .label("ignore")
            .child(fixed_extent_list(
                30.0,
                vec![box_node(RenderColoredBox::red(300.0, 1000.0)).label("item")],
            )),
    ))
    .with_size(Size::new(300.0, 100.0))
    .run_frame();

    assert_eq!(run.hit(20.0, 20.0), [] as [flui_foundation::RenderId; 0]);
    assert_descendant_properties(&run.render_snapshot(), "RenderIgnorePointer", &["ignoring"]);
}

/// The sliver anchor publishes its own id while mounted and is transparent:
/// it commits its child's geometry whole and passes hits through to it.
fn harness_sliver_subtree_anchor_publishes_its_id_and_the_child_geometry() {
    let anchor = SubtreeAnchor::new();
    let run = RenderTester::mount(viewport(
        sliver_node(Mounted::new(RenderSubtreeAnchor::new(anchor.clone())))
            .label("anchor")
            .child(
                sliver_node(RenderSliverToBoxAdapter::new())
                    .label("adapter")
                    .child(box_node(RenderColoredBox::red(300.0, 60.0)).label("item")),
            ),
    ))
    .with_size(Size::new(300.0, 100.0))
    .run_frame();

    assert_eq!(anchor.get(), Some(run.id("anchor")));
    assert_eq!(
        run.sliver_geometry(run.id("anchor")),
        run.sliver_geometry(run.id("adapter"))
    );
    assert_eq!(run.sliver_geometry(run.id("anchor")).paint_extent, 60.0);
    assert!(run.hit(20.0, 20.0).contains(&run.id("item")));
    assert!(!run.hit(20.0, 80.0).contains(&run.id("item")));
}

// ─── RenderSliverList (request seam — INERT without a child manager) ─────────

fn harness_sliver_list_seeded_residents_laid_out_at_expected_offsets() {
    // Pre-seed 2 arena-resident children at logical indices 0 and 1 (48 px
    // each).  With no scrolling and a 3-item list, items 0 and 1 are present
    // in the tree; the band walk lays them out by their stamped keys and only
    // emits a request for the absent index 2.
    //
    // Fails before SliverMultiBoxAdaptor seeding is wired: without the seed the
    // parent-data index is never stamped, no child is found at its key, and the
    // walk fires requests for ALL 3 indices instead of just index 2.
    let mut run = RenderTester::mount(viewport(
        sliver_node(RenderSliverList::new(3, 48.0))
            .label("list")
            .child(
                box_node(RenderColoredBox::red(300.0, 48.0))
                    .label("item0")
                    .with_parent_data_seed(ParentDataSeed::SliverMultiBoxAdaptor(
                        SliverMultiBoxAdaptorParentData::new(0),
                    )),
            )
            .child(
                box_node(RenderColoredBox::red(300.0, 48.0))
                    .label("item1")
                    .with_parent_data_seed(ParentDataSeed::SliverMultiBoxAdaptor(
                        SliverMultiBoxAdaptorParentData::new(1),
                    )),
            ),
    ))
    .with_size(Size::new(300.0, 400.0))
    .run_layout();

    // Items 0 and 1 are in the tree and laid out: offsets must reflect their
    // virtualizer-assigned layout offsets (0 and 48 px) minus scroll_offset=0.
    assert_eq!(
        run.offset(run.id("item0")).dy,
        0.0,
        "resident at logical index 0 must be positioned at dy=0"
    );
    assert_eq!(
        run.offset(run.id("item1")).dy,
        48.0,
        "resident at logical index 1 must be positioned at dy=48 (one estimate below index 0)"
    );

    // Only the absent item — index 2 — should be requested.
    let list = run.id("list");
    let indices = lazy_demand::take_wanted::<RenderSliverList>(run.owner_mut(), list);
    assert_eq!(
        indices,
        &[2],
        "only logical index 2 should be requested; got {indices:?}"
    );
}

/// The lazy multi-box slivers, which share the pinned-child contract.
#[derive(Clone, Copy, Debug)]
enum LazySliver {
    List,
    FixedExtentList,
    Grid,
    Carousel,
    VariedExtentList,
    Tree,
    /// Stands alone in its viewport, its first item at the centre.
    Wheel,
}

/// The node of `sliver` with the residents at `pinned` kept outside its band.
fn pinning<R>(mut sliver: R, pinned: &[usize]) -> TreeNode
where
    R: lazy_demand::LazySliverObject + flui_rendering::traits::RenderObject<SliverProtocol>,
{
    let _impact = sliver.set_pinned(pinned);
    sliver_node(sliver)
}

impl LazySliver {
    const ALL: [Self; 7] = [
        Self::List,
        Self::FixedExtentList,
        Self::Grid,
        Self::Carousel,
        Self::VariedExtentList,
        Self::Tree,
        Self::Wheel,
    ];

    /// A sliver of `count` items 50 px long, none of them mounted.
    fn empty(self, count: usize, pinned: &[usize]) -> TreeNode {
        match self {
            Self::List => pinning(RenderSliverList::new(count, 50.0), pinned),
            Self::FixedExtentList => pinning(RenderSliverFixedExtentList::new(50.0, count), pinned),
            // Six 50 px columns across the 300 px viewport.
            Self::Grid => pinning(
                RenderSliverGrid::new(SliverGridDelegateWithFixedCrossAxisCount::new(6), count),
                pinned,
            ),
            // Uncontained 50 px items, one after another like a list.
            Self::Carousel => {
                let layout = CarouselLayout::uncontained(50.0).expect("a positive extent");
                let config = CarouselConfig::new(layout, 0.0);
                pinning(
                    RenderSliverCarousel::new(config, count, CarouselItemFrames::new()),
                    pinned,
                )
            }
            Self::VariedExtentList => {
                let extents = Rc::new(varied_extent::Extents::fixed(50.0));
                pinning(RenderSliverVariedExtentList::new(extents, count), pinned)
            }
            Self::Tree => {
                let rows = tree_sliver::Tree::flat(count, 50.0).revision();
                pinning(
                    RenderTreeSliver::new(rows, TreeIndentation::STANDARD),
                    pinned,
                )
            }
            Self::Wheel => {
                let extent = WheelItemExtent::try_new(50.0).expect("an extent in range");
                pinning(
                    RenderSliverWheel::new(WheelConfig::new(extent), count),
                    pinned,
                )
            }
        }
        .label("sliver")
    }

    /// A sliver over `count` resident 50 px children seeded with their
    /// logical indices, each announced as `row{index}`; row 0 paints blue and
    /// every other row red.
    fn mount(self, count: usize, pinned: &[usize]) -> TreeNode {
        let mut node = self.empty(count, pinned);
        for index in 0..count {
            let paint = if index == 0 {
                RenderColoredBox::blue(300.0, 50.0)
            } else {
                RenderColoredBox::red(300.0, 50.0)
            };
            let mut row = annotated(
                RenderSemanticsAnnotations::from_configuration(labelled(&format!("row{index}")))
                    .with_container(true),
            )
            .child(box_node(paint))
            .with_parent_data_seed(ParentDataSeed::SliverMultiBoxAdaptor(
                SliverMultiBoxAdaptorParentData::new(index),
            ));
            if index == 0 {
                row = row.label("item0");
            }
            node = node.child(row);
        }
        node
    }

    fn set_pinned(self, run: &mut FrameRun, pinned: &[usize]) {
        fn pin<R: lazy_demand::LazySliverObject>(run: &mut FrameRun, pinned: &[usize]) {
            let sliver = run.id("sliver");
            run.update::<R>(sliver, |sliver| {
                let _impact = sliver.set_pinned(pinned);
            });
        }
        match self {
            Self::List => pin::<RenderSliverList>(run, pinned),
            Self::FixedExtentList => pin::<RenderSliverFixedExtentList>(run, pinned),
            Self::Grid => pin::<RenderSliverGrid>(run, pinned),
            Self::Carousel => pin::<RenderSliverCarousel>(run, pinned),
            Self::VariedExtentList => pin::<RenderSliverVariedExtentList>(run, pinned),
            Self::Tree => pin::<RenderTreeSliver>(run, pinned),
            Self::Wheel => pin::<RenderSliverWheel>(run, pinned),
        }
    }

    /// Where item 0 lies in an unscrolled viewport of `viewport`.
    fn first_item_at(self, viewport: f64) -> f64 {
        match self {
            Self::Wheel => (viewport - 50.0) / 2.0,
            _ => 0.0,
        }
    }

    /// Takes the sliver's demand, as [`lazy_demand::take_demand`] does.
    fn take_demand(self, run: &mut FrameRun) -> Option<(Vec<usize>, IndexBand)> {
        use lazy_demand::take_demand;

        let sliver = run.id("sliver");
        let owner = run.owner_mut();
        match self {
            Self::List => take_demand::<RenderSliverList>(owner, sliver),
            Self::FixedExtentList => take_demand::<RenderSliverFixedExtentList>(owner, sliver),
            Self::Grid => take_demand::<RenderSliverGrid>(owner, sliver),
            Self::Carousel => take_demand::<RenderSliverCarousel>(owner, sliver),
            Self::VariedExtentList => take_demand::<RenderSliverVariedExtentList>(owner, sliver),
            Self::Tree => take_demand::<RenderTreeSliver>(owner, sliver),
            Self::Wheel => take_demand::<RenderSliverWheel>(owner, sliver),
        }
    }
}

/// The labels a frame announces.
fn announced_labels(run: &FrameRun) -> Vec<String> {
    run.pipeline()
        .semantics_owner()
        .expect("semantics enabled")
        .tree()
        .iter()
        .filter_map(|(_, node)| node.label().map(ToString::to_string))
        .collect()
}

/// A pinned child the band has left is laid out where it belongs and kept in
/// the semantics tree, never painted, and adds nothing to the sliver's
/// geometry; unpinned, it drops out of the tree without a scroll. The same
/// on every lazy multi-box sliver and under either viewport clip, since a
/// clip is no reason a child is not painted.
fn harness_lazy_slivers_keep_a_pinned_child_out_of_band() {
    // Rows of 50 px; the band at a 1000 px scroll offset starts well past
    // row 0 (the cache extent reaches back 250 px).
    const SCROLLED: f64 = 1000.0;
    let pinned = [0];
    for sliver in LazySliver::ALL {
        // The grid fits six tiles a row; give it as many rows as a list.
        let count = match sliver {
            LazySliver::Grid => 240,
            _ => 40,
        };
        for clip in [Clip::HardEdge, Clip::None] {
            let frame = |pins: &[usize]| {
                // A scrollable answers `ScrollIntoView` above its viewport,
                // which keeps a laid-out row past the cache addressable.
                let mut revealing = SemanticsConfiguration::new();
                revealing.add_action(
                    flui_semantics::SemanticsAction::ScrollIntoView,
                    SemanticsActionHandler::new(|_| {}),
                );
                let scrollable =
                    annotated(RenderSemanticsAnnotations::from_configuration(revealing))
                        .child(viewport_with_scroll(0.0, sliver.mount(count, pins)));
                let mut run = RenderTester::mount(scrollable)
                    .with_size(Size::new(300.0, 100.0))
                    .with_semantics_enabled()
                    .run_frame();
                let viewport = run.id("viewport");
                run.update::<RenderViewport<ScrollPosition>>(viewport, |viewport| {
                    let _ = viewport.set_clip_behavior(clip);
                    let _ = viewport.set_offset(ScrollPosition::fixed(SCROLLED));
                });
                run.pump();
                run
            };
            let case = format!("{sliver:?} under {clip:?}");
            let unpinned = frame(&[]);
            let mut run = frame(&pinned);
            let row = run.id("item0");

            assert!(
                announced_labels(&unpinned)
                    .iter()
                    .all(|label| label != "row0"),
                "{case}: precondition: an unpinned row the band left is not announced"
            );
            assert_eq!(
                run.offset(row).dy,
                sliver.first_item_at(100.0) - SCROLLED,
                "{case}: the pinned row is laid out at its own place, scrolled away"
            );
            assert!(
                announced_labels(&run).iter().any(|label| label == "row0"),
                "{case}: the pinned row stays in the semantics tree; got {:?}",
                announced_labels(&run)
            );
            assert!(
                !run.draw_list().colors().contains(&Color::BLUE),
                "{case}: the pinned row is not painted"
            );
            assert_eq!(
                run.sliver_geometry(run.id("sliver")),
                unpinned.sliver_geometry(unpinned.id("sliver")),
                "{case}: a pinned row adds nothing to the geometry"
            );

            sliver.set_pinned(&mut run, &[]);
            run.pump();
            assert!(
                announced_labels(&run).iter().all(|label| label != "row0"),
                "{case}: an unpinned row drops out of the tree without a scroll"
            );
        }
    }
}

/// A pinned child stays laid out and announced when the whole sliver is behind the cache band,
/// with another sliver filling the viewport. The same on every lazy multi-box sliver but the wheel, which
/// stands alone in its viewport and always fills it.
fn harness_lazy_slivers_keep_a_pinned_child_once_scrolled_fully_past() {
    // 2 000 px of rows; the band starts 250 px before the offset, past the last of them.
    const SCROLLED: f64 = 2500.0;
    let beside_others = |sliver: &LazySliver| !matches!(sliver, LazySliver::Wheel);
    for sliver in LazySliver::ALL.into_iter().filter(beside_others) {
        let count = match sliver {
            LazySliver::Grid => 240,
            _ => 40,
        };
        let mut revealing = SemanticsConfiguration::new();
        revealing.add_action(
            flui_semantics::SemanticsAction::ScrollIntoView,
            flui_semantics::SemanticsActionHandler::new(|_| {}),
        );
        let slivers = [sliver.mount(count, &[0]), filler_sliver()];
        let mut run = RenderTester::mount(
            annotated(RenderSemanticsAnnotations::from_configuration(revealing))
                .child(viewport_multi_with_scroll(0.0, slivers)),
        )
        .with_size(Size::new(300.0, 100.0))
        .with_semantics_enabled()
        .run_frame();
        let viewport = run.id("viewport");
        run.update::<RenderViewport<ScrollPosition>>(viewport, |viewport| {
            let _ = viewport.set_offset(ScrollPosition::fixed(SCROLLED));
        });
        run.pump();

        assert_eq!(
            run.sliver_geometry(run.id("sliver")).paint_extent,
            0.0,
            "{sliver:?}: precondition: the sliver is behind the viewport"
        );
        assert_eq!(
            run.offset(run.id("item0")).dy,
            -SCROLLED,
            "{sliver:?}: the pinned row is laid out at its own place"
        );
        assert!(
            announced_labels(&run).iter().any(|label| label == "row0"),
            "{sliver:?}: the pinned row stays in the semantics tree; got {:?}",
            announced_labels(&run)
        );
    }
}

fn harness_sliver_list_anchor_correction_emits_in_both_scroll_directions() {
    // Two-pass test for the anchor-correction state machine.
    //
    // Setup: 10-item list (48 px seed estimate), item 0 pre-seeded at 60 px.
    // With scroll=100 the viewport tight-visible range starts at item 2
    // (estimated start 96 px < 100 < 144 px = its end) → anchor=(2, 0).
    // Item 0 is in the cache-above band (cache_before = 100 px, cache
    // starts at 0).  set_measured(0, 60, (2,0)) accumulates pending=12.
    // The band's only measured child is 60 px, so the hint for the nine
    // unmeasured items adapts 48 → 60; item 1 sits above the anchor, so the
    // anchor's offset moves 108 → 120 and that +12 joins the accumulator:
    // pending=24.  Forward scroll (last=0 → current=100) → correction EMITTED.
    //
    // The viewport absorbs the correction in its correction loop:
    //   Pass 1 (scroll=100): correction=24 fires → correct_by(24) → pixels=124.
    //   Pass 2 (scroll=124): no new correction; total_extent is now
    //     60 + 9 × 60 = 600, max_scroll = 600 − 400 = 200 ≥ 124, so
    //     apply_content_dimensions accepts; last_scroll_offset finalised to 124.
    // Observable: item 0's paint dy = layout_offset(0) − scroll(124) = −124 px.
    //
    // Pass 2 of this test: grow item 0 to 84 px, scroll BACKWARD to 72 px.
    // Virtualizer item 0 is now Measured at 60 px.  With scroll=72 and the
    // 60 px hint, visible range starts at item 1 (item 0 ends at 60 < 72) →
    // anchor=(1,0).  set_measured(0, 84, (1,0)) accumulates pending=24; the
    // hint adapts 60 → 84 but nothing unmeasured sits above the anchor, so no
    // further correction.  The correction is emitted regardless of scroll
    // direction (ADR-0051 — the old backward suppression was itself a
    // one-frame jump): correct_by(24) → pixels=96, accepted (max_scroll =
    // 840 − 400 = 440).  Item 1 (the anchor, at 84) keeps its screen position
    // 84 − 96 = −12 = 60 − 72; item 0 paint dy = 0 − 96 = −96 px.
    //
    // Fails when anchor-correction is not wired, when a backward scroll
    // withholds the correction (the anchor would drift by the 24 px growth),
    // when the adaptive hint stops feeding the accumulator, or when the
    // viewport's correction loop is broken.
    let mut run = RenderTester::mount(viewport_with_scroll(
        100.0,
        sliver_node(RenderSliverList::new(10, 48.0))
            .label("list")
            .child(
                box_node(RenderColoredBox::red(300.0, 60.0))
                    .label("item0")
                    .with_parent_data_seed(ParentDataSeed::SliverMultiBoxAdaptor(
                        SliverMultiBoxAdaptorParentData::new(0),
                    )),
            ),
    ))
    .with_size(Size::new(300.0, 400.0))
    .run_layout();

    let item0_id = run.id("item0");
    let vp_id = run.id("viewport");

    // Pass 1 check: the 24 px forward correction (12 px remeasure + 12 px
    // adaptive re-hint of item 1) was absorbed by the viewport: scroll
    // 100→124 (correct_by), accepted (max_scroll = 600 − 400 = 200).
    // Item 0 at layout_offset=0 with final scroll=124 gets paint dy = -124 px.
    assert_eq!(
        run.offset(item0_id).dy,
        -124.0,
        "forward correction loop: scroll 100→124 (remeasure + adaptive hint); \
         item 0 (layout_offset=0) must have dy=0-124=-124; got {:?}",
        run.offset(item0_id).dy,
    );

    // Pass 2: grow item 0 to 84 px, scroll backward to 72 px.
    run.update::<RenderColoredBox>(item0_id, |b| {
        assert_eq!(
            b.set_preferred_size(Size::new(300.0, 84.0)),
            flui_rendering::RenderUpdateImpact::LAYOUT
        );
    });
    run.update::<RenderViewport<ScrollPosition>>(vp_id, |vp| {
        let _ = vp.set_offset(ScrollPosition::fixed(72.0));
    });
    run.relayout();

    // Pass 2 check: the 24 px correction is emitted on the backward scroll
    // too → scroll 72→96.  Item 0 at layout_offset=0 gets paint dy = -96 px,
    // and the anchor (item 1) is exactly where it was on screen before the
    // remeasure.
    assert_eq!(
        run.offset(item0_id).dy,
        -96.0,
        "direction-independent correction: scroll 72→96; \
         item 0 (layout_offset=0) must have dy=0-96=-96; got {:?}",
        run.offset(item0_id).dy,
    );
}

/// The caller's estimate starts the list and nothing more: once the band has measured, the list
/// estimates from its own rows, so a changed configuration neither moves a row nor asks for a
/// layout, also when it names the very extent the list has adapted to.
fn harness_sliver_list_keeps_its_own_estimate_once_it_has_measured() {
    for estimate in [60.0, 200.0] {
        let row = |label, index| {
            box_node(RenderColoredBox::red(300.0, 60.0))
                .label(label)
                .with_parent_data_seed(ParentDataSeed::SliverMultiBoxAdaptor(
                    SliverMultiBoxAdaptorParentData::new(index),
                ))
        };
        let mut run = RenderTester::mount(viewport(
            sliver_node(RenderSliverList::new(10, 48.0))
                .label("list")
                .child(row("item0", 0))
                .child(row("item1", 1)),
        ))
        .with_size(Size::new(300.0, 400.0))
        .run_layout();
        let list = run.id("list");
        update_render_object::<RenderSliverList>(run.owner_mut(), list, |list| {
            assert_eq!(list.item_offset(9), Some(540.0), "adapted to 60 a row");
            let impact = list.set_default_extent_estimate(estimate);
            assert_eq!(impact, flui_rendering::RenderUpdateImpact::NONE);
            assert_eq!(list.item_offset(9), Some(540.0), "given {estimate}");
            impact
        });
    }
    let mut unmeasured = RenderSliverList::new(10, 48.0);
    assert_eq!(
        unmeasured.set_default_extent_estimate(60.0),
        flui_rendering::RenderUpdateImpact::LAYOUT
    );
    assert_eq!(unmeasured.item_offset(9), Some(540.0));
}

// ─── Placement (FLIP) on the lazy list and grid ──────────────────────────────

/// A linear 100 ms placement clock resting at its end, its driver, and the
/// motion that reads it.
fn placement_clock() -> (AnimationController, AnimationController, MotionSpec) {
    let clock = AnimationController::builder(Duration::from_millis(100)).build();
    clock.set_value(1.0).expect("no build is running");
    let driver = clock.clone();
    let motion = MotionSpec::default()
        .duration(Duration::from_millis(100))
        .curve(curves::LINEAR);
    (clock, driver, motion)
}

fn placement_slots(count: usize) -> Vec<Rc<PlacementSlot>> {
    (0..count).map(|_| Rc::new(PlacementSlot::new())).collect()
}

fn seeded(node: TreeNode, label: &'static str, index: usize) -> TreeNode {
    node.label(label)
        .with_parent_data_seed(ParentDataSeed::SliverMultiBoxAdaptor(
            SliverMultiBoxAdaptorParentData::new(index),
        ))
}

/// The list's FLIP placement: when the owner hands the two logical indices
/// each other's slots under a new generation, each child is painted where its
/// slot was and slides to where it is laid out; a later relayout under the
/// same generation (a child resizing) moves its follower at once.
///
/// Fails without the placement pass: both children would sit at their
/// laid-out offsets on every frame.
fn harness_sliver_list_placement_slides_moved_children_into_place() {
    let (clock, driver, motion) = placement_clock();
    let slots = placement_slots(2);
    let mut list = RenderSliverList::new(2, 48.0);
    let first = Placement::new(clock.clone(), motion.clone(), slots.clone().into(), 0);
    assert_eq!(
        list.set_placement(Some(&first)),
        flui_rendering::RenderUpdateImpact::LAYOUT
    );
    let mut run = RenderTester::mount(viewport(
        sliver_node(list)
            .label("list")
            .child(seeded(box_node(RenderColoredBox::red(300.0, 48.0)), "a", 0))
            .child(seeded(box_node(RenderColoredBox::red(300.0, 48.0)), "b", 1)),
    ))
    .with_size(Size::new(300.0, 400.0))
    .run_frame();
    let (a, b) = (run.id("a"), run.id("b"));
    assert_eq!((run.offset(a).dy, run.offset(b).dy), (0.0, 48.0));

    // The owner swaps the items: index 0 now shows the item that was at 48.
    let swapped = Placement::new(
        clock,
        motion,
        vec![Rc::clone(&slots[1]), Rc::clone(&slots[0])].into(),
        1,
    );
    run.update::<RenderSliverList>(run.id("list"), |list| {
        assert_eq!(
            list.set_placement(Some(&swapped)),
            flui_rendering::RenderUpdateImpact::LAYOUT
        );
        assert_eq!(
            list.set_placement(Some(&swapped)),
            flui_rendering::RenderUpdateImpact::NONE,
            "the same roster again is no change"
        );
    });
    run.pump();
    assert_eq!(
        (run.offset(a).dy, run.offset(b).dy),
        (48.0, 0.0),
        "the slide starts where each slot was"
    );
    driver.tick_at(Duration::from_millis(50));
    run.pump();
    assert_eq!(
        (run.offset(a).dy, run.offset(b).dy),
        (24.0, 24.0),
        "half way, both meet in the middle"
    );
    driver.tick_at(Duration::from_millis(100));
    run.pump();
    assert_eq!(
        (run.offset(a).dy, run.offset(b).dy),
        (0.0, 48.0),
        "landed at the laid-out offsets"
    );

    // Same generation: a resize moves the follower without a slide.
    run.update::<RenderColoredBox>(a, |item| {
        let _ = item.set_preferred_size(Size::new(300.0, 60.0));
    });
    run.pump();
    assert_eq!(run.offset(b).dy, 60.0, "an unarmed relayout places at once");
}

/// The grid slides a tile across both axes between cells.
fn harness_sliver_grid_placement_slides_tiles_between_cells() {
    let (clock, driver, motion) = placement_clock();
    let slots = placement_slots(2);
    let delegate = SliverGridDelegateWithFixedCrossAxisCount::new(2);
    let mut grid = RenderSliverGrid::new(delegate, 2);
    let _ = grid.set_placement(Some(&Placement::new(
        clock.clone(),
        motion.clone(),
        slots.clone().into(),
        0,
    )));
    let mut run = RenderTester::mount(viewport(
        sliver_node(grid)
            .label("grid")
            .child(seeded(box_node(RenderColoredBox::red(1.0, 1.0)), "a", 0))
            .child(seeded(box_node(RenderColoredBox::red(1.0, 1.0)), "b", 1)),
    ))
    .with_size(Size::new(200.0, 400.0))
    .run_frame();
    let (a, b) = (run.id("a"), run.id("b"));
    assert_eq!((run.offset(a).dx, run.offset(b).dx), (0.0, 100.0));

    let swapped = Placement::new(
        clock,
        motion,
        vec![Rc::clone(&slots[1]), Rc::clone(&slots[0])].into(),
        1,
    );
    run.update::<RenderSliverGrid>(run.id("grid"), |grid| {
        let _ = grid.set_placement(Some(&swapped));
    });
    run.pump();
    driver.tick_at(Duration::from_millis(50));
    run.pump();
    assert_eq!(
        (run.offset(a).dx, run.offset(b).dx),
        (50.0, 50.0),
        "half way across the columns"
    );
    driver.tick_at(Duration::from_millis(100));
    run.pump();
    assert_eq!((run.offset(a).dx, run.offset(b).dx), (0.0, 100.0));
}

/// An owner's push: under the generation it names, the item is painted the
/// push away, on both axes, and slides home on the run it starts; a push no
/// armed pass carries lands at once.
///
/// Fails without the push: the item would sit at its laid-out offset.
fn harness_sliver_list_placement_displace_slides_an_item_home() {
    let (clock, driver, motion) = placement_clock();
    let slots: Rc<[Rc<PlacementSlot>]> = placement_slots(2).into();
    let mut list = RenderSliverList::new(2, 48.0);
    let _ = list.set_placement(Some(&Placement::new(
        clock.clone(),
        motion.clone(),
        Rc::clone(&slots),
        0,
    )));
    let mut run = RenderTester::mount(viewport(
        sliver_node(list)
            .label("list")
            .child(seeded(box_node(RenderColoredBox::red(300.0, 48.0)), "a", 0))
            .child(seeded(box_node(RenderColoredBox::red(300.0, 48.0)), "b", 1)),
    ))
    .with_size(Size::new(300.0, 400.0))
    .run_frame();
    let (a, b) = (run.id("a"), run.id("b"));

    let band = Rc::new(PlacedBand::new());
    slots[1].displace(Offset::new(30.0, 20.0), 1);
    let pushed = Placement::new(clock, motion, Rc::clone(&slots), 1).band(Rc::clone(&band));
    run.update::<RenderSliverList>(run.id("list"), |list| {
        let _ = list.set_placement(Some(&pushed));
    });
    run.pump();
    assert_eq!(
        run.offset(b),
        Offset::new(30.0, 68.0),
        "painted the push away"
    );
    assert_eq!(
        run.offset(a),
        Offset::new(0.0, 0.0),
        "an item not pushed stays"
    );
    driver.tick_at(Duration::from_millis(50));
    run.pump();
    assert_eq!(run.offset(b), Offset::new(15.0, 58.0), "half way home");
    let away = [(0, Offset::ZERO), (1, Offset::new(15.0, 10.0))];
    assert_eq!([band.get(0), band.get(1)], away.map(Some), "off its rest");
    assert_eq!(band.get(2), None, "two are laid out");
    driver.tick_at(Duration::from_millis(100));
    run.pump();
    assert_eq!(run.offset(b), Offset::new(0.0, 48.0), "home");
    assert_eq!(band.get(1), Some((1, Offset::ZERO)), "at rest");

    // A push for a generation already applied lands at once.
    slots[0].displace(Offset::new(0.0, 40.0), 1);
    run.update::<RenderColoredBox>(b, |item| {
        let _ = item.set_preferred_size(Size::new(300.0, 50.0));
    });
    run.pump();
    assert_eq!(
        run.offset(a),
        Offset::new(0.0, 0.0),
        "no armed pass carries it"
    );
}

/// What the band says of a child is in the sliver's own space where the list runs against it too.
fn harness_sliver_list_placement_band_reads_right_in_a_reversed_list() {
    let (clock, driver, motion) = placement_clock();
    let slots: Rc<[Rc<PlacementSlot>]> = placement_slots(2).into();
    let band = Rc::new(PlacedBand::new());
    let placement = |generation| {
        let slots = Rc::clone(&slots);
        Placement::new(clock.clone(), motion.clone(), slots, generation).band(Rc::clone(&band))
    };
    let mut list = RenderSliverList::new(2, 48.0);
    let _ = list.set_placement(Some(&placement(0)));
    let mut run = RenderTester::mount(
        box_node(RenderViewport::new(AxisDirection::RightToLeft)).child(
            sliver_node(list)
                .label("list")
                .child(seeded(box_node(RenderColoredBox::red(48.0, 300.0)), "a", 0))
                .child(seeded(box_node(RenderColoredBox::red(48.0, 300.0)), "b", 1)),
        ),
    )
    .with_size(Size::new(400.0, 300.0))
    .run_frame();
    let rest = run.offset(run.id("b"));

    slots[1].displace(Offset::new(30.0, 20.0), 1);
    run.update::<RenderSliverList>(run.id("list"), |list| {
        let _ = list.set_placement(Some(&placement(1)));
    });
    run.pump();
    driver.tick_at(Duration::from_millis(50));
    run.pump();
    let shown = run.offset(run.id("b"));
    assert_eq!(shown, Offset::new(rest.dx + 15.0, 10.0), "half way home");
    assert_eq!(band.get(1), Some((1, Offset::new(15.0, 10.0))));
}

fn harness_sliver_offstage_hidden_reports_zero_geometry() {
    let run = RenderTester::mount(viewport(
        sliver_node(Mounted::new(RenderOffstage::hidden()))
            .label("off")
            .child(fixed_extent_list(
                30.0,
                vec![box_node(RenderColoredBox::red(300.0, 1000.0))],
            )),
    ))
    .with_size(Size::new(300.0, 100.0))
    .run_layout();

    assert_eq!(run.sliver_geometry(run.id("off")).scroll_extent, 0.0);
    assert_descendant_properties(&run.render_snapshot(), "RenderOffstage", &["offstage"]);
}

// An alpha=0 sliver must not emit an Opacity layer: alpha 0 → no layer
// painted. The defect this pins: reporting `Some(0)` through `paint_effects().opacity`
// makes the owner wrap the child in a 0-alpha OpacityLayer (present in
// structure); the correct answer at alpha=0 is `None`, no layer emitted.
fn harness_sliver_opacity_alpha_zero_emits_no_opacity_layer() {
    for alpha in [0.0, 1e-17, 0.0025, 0.005, 0.5, 1.0 - f64::EPSILON, 1.0] {
        let run = RenderTester::mount(viewport(
            sliver_node(Mounted::new(RenderOpacity::new(alpha)))
                .label("opacity")
                .child(fixed_extent_list(
                    30.0,
                    vec![box_node(RenderColoredBox::red(300.0, 1000.0))],
                )),
        ))
        .with_size(Size::new(300.0, 100.0))
        .run_frame();

        assert_eq!(
            run.paint().opacities(),
            (alpha > 0.0 && alpha < 1.0).then_some(alpha).as_slice()
        );
    }
    exercise_static_opacity_updates(true);
}

// ── RenderAnimatedOpacity in a sliver tree ─────────────────────────────────────────────────────────────────────────

fn harness_sliver_animated_opacity_paint_alpha_tracks_controller_value_at_0_partial_255() {
    for value in [0.0, 1e-17, 0.0025, 0.005, 0.5, 1.0 - f64::EPSILON, 1.0] {
        let expect_layer = value > 0.0 && value < 1.0;
        let controller = ticking_controller(100, value);
        let mut run = RenderTester::mount(viewport(
            sliver_node(fading(animation_from(&controller), false))
                .label("opacity")
                .child(fixed_extent_list(
                    30.0,
                    vec![box_node(RenderColoredBox::red(300.0, 1000.0))],
                )),
        ))
        .with_size(Size::new(300.0, 100.0))
        .run_frame();

        assert_eq!(
            run.paint().opacities(),
            expect_layer.then_some(value).as_slice()
        );
        assert_eq!(
            run.structure().contains(&"Opacity"),
            expect_layer,
            "opacity={value} must {}emit an OpacityLayer: {:?}",
            if expect_layer { "" } else { "NOT " },
            run.structure(),
        );
        for next in [0.0, 0.0025, 0.005, 1.0, 1e-17, 0.0] {
            controller.set_value(next).expect("no build is running");
            run.pump();
            assert_eq!(
                run.paint().opacities(),
                (next > 0.0 && next < 1.0).then_some(next).as_slice()
            );
        }
    }
}

/// The slivers before one are those between it and the center, whichever way it grows.
fn harness_viewport_names_the_slivers_laid_out_before_one() {
    let sliver = || {
        sliver_node(RenderSliverToBoxAdapter::new())
            .child(box_node(RenderSizedBox::fixed(10.0, 10.0)))
    };
    let mut viewport = RenderViewport::new(AxisDirection::TopToBottom);
    let _ = viewport.set_center(Some(2));
    let mut node = box_node(viewport).label("viewport");
    for _ in 0..5 {
        node = node.child(sliver());
    }
    let mut run = RenderTester::mount(node)
        .with_size(Size::new(100.0, 100.0))
        .run_layout();
    let viewport = run.id("viewport");
    run.update::<RenderViewport<ScrollPosition>>(viewport, |viewport| {
        let before: Vec<_> = (0..6).map(|at| viewport.laid_out_before(at)).collect();
        assert_eq!(
            before,
            [
                Some(1..2),
                Some(2..2),
                Some(2..2),
                Some(2..3),
                Some(2..4),
                None
            ]
        );
    });
}

fn harness_viewport_stacks_two_slivers() {
    let run = RenderTester::mount(viewport_multi([
        fixed_extent_list(20.0, vec![box_node(RenderColoredBox::red(300.0, 1000.0))])
            .label("header"),
        sliver_node(RenderSliverFillRemaining::new())
            .label("body")
            .child(box_node(RenderColoredBox::green(300.0, 10.0)).label("fill_child")),
    ]))
    .with_size(Size::new(300.0, 100.0))
    .run_layout();

    assert_eq!(run.sliver_geometry(run.id("header")).scroll_extent, 20.0);
    assert_eq!(run.sliver_geometry(run.id("body")).scroll_extent, 80.0);
}

/// A viewport is a repaint boundary (ADR-0441): a repaint beside it paints the
/// same nodes whatever the viewport holds, since its content records apart and
/// the repaint above only places its slot. Every viewport type, over 4 rows and
/// over 400.
fn harness_viewport_is_a_repaint_boundary() {
    let rows = |count: usize| -> Vec<TreeNode> {
        (0..count)
            .map(|_| box_node(RenderColoredBox::red(300.0, 20.0)))
            .collect()
    };
    let filling = |count: usize| viewport(fixed_extent_list(20.0, rows(count)));
    let shrink_wrapping =
        |count: usize| shrink_wrapping_viewport(fixed_extent_list(20.0, rows(count)));
    let single_child = |count: usize| {
        box_node(RenderSingleChildViewport::new(AxisDirection::TopToBottom)).child(
            rows(count).into_iter().fold(
                box_node(Mounted::new(RenderFlex::column())),
                TreeNode::child,
            ),
        )
    };
    let viewports: [(&str, &dyn Fn(usize) -> TreeNode); 3] = [
        ("viewport", &filling),
        ("shrink_wrapping_viewport", &shrink_wrapping),
        ("single_child_viewport", &single_child),
    ];
    for (kind, viewport) in viewports {
        let repainted_beside = |rows: usize| {
            let mut run = RenderTester::mount(
                box_node(Mounted::new(RenderFlex::column()))
                    .child(box_node(RenderColoredBox::green(300.0, 10.0)).label("beside"))
                    .child(
                        box_node(Mounted::new(RenderConstrainedBox::new(
                            BoxConstraints::tight(Size::new(300.0, 100.0)),
                        )))
                        .child(viewport(rows).label("scrolled")),
                    ),
            )
            .with_constraints(loose(400.0))
            .run_frame();
            assert!(
                run.owner()
                    .render_tree()
                    .get(run.id("scrolled"))
                    .is_some_and(flui_rendering::storage::RenderNode::is_repaint_boundary),
                "a {kind} is a repaint boundary"
            );
            let before = run.owner().counters().nodes_painted;
            run.mark_needs_paint(run.id("beside"));
            run.pump();
            run.owner().counters().nodes_painted - before
        };
        assert_eq!(
            repainted_beside(4),
            repainted_beside(400),
            "a repaint beside a {kind} paints none of its rows"
        );
    }
}

/// A viewport's dry layout is the size its layout takes, all its constraints allow, under a
/// loose window and a tight one, so a parent that sizes it dry lays it out where it lands.
fn harness_viewport_predicts_the_size_it_takes() {
    for constraints in [
        BoxConstraints::loose(Size::new(300.0, 100.0)),
        BoxConstraints::tight(Size::new(60.0, 45.0)),
    ] {
        let mut run = RenderTester::mount(viewport_multi([fixed_extent_list(
            20.0,
            vec![box_node(RenderColoredBox::red(300.0, 10.0))],
        )]))
        .with_constraints(constraints)
        .run_layout();
        let root = run.root();
        assert_eq!(run.box_geometry(root), constraints.biggest());
        assert_eq!(
            run.dry_layout(root, constraints),
            run.box_geometry(root),
            "the dry layout under {constraints:?} is the size the layout took"
        );
        let unbounded = BoxConstraints::new(0.0, 300.0, 0.0, f64::INFINITY);
        assert!(
            run.pipeline_mut().box_dry_layout(root, unbounded).is_err(),
            "an unbounded axis has no dry size"
        );
    }
    let unbounded = BoxConstraints::new(0.0, 300.0, 0.0, f64::INFINITY);
    assert!(
        RenderTester::mount(viewport_multi([fixed_extent_list(20.0, Vec::new())]))
            .with_constraints(unbounded)
            .try_run_layout()
            .is_err(),
        "nor does the layout take one"
    );
}

fn harness_shrink_wrapping_viewport_sizes_to_sliver_extent_under_unbounded_main_axis() {
    let run = RenderTester::mount(shrink_wrapping_viewport(
        fixed_extent_list(
            25.0,
            vec![
                box_node(RenderColoredBox::red(300.0, 1000.0)).label("item0"),
                box_node(RenderColoredBox::green(300.0, 1000.0)).label("item1"),
            ],
        )
        .label("list"),
    ))
    .with_constraints(BoxConstraints::new(300.0, 300.0, 0.0, f64::INFINITY))
    .run_layout();

    assert_eq!(
        run.box_geometry(run.root()),
        Size::new(300.0, 50.0),
        "shrink-wrapping viewport must take its main-axis size from child max_paint_extent"
    );
    assert_eq!(run.sliver_geometry(run.id("list")).scroll_extent, 50.0);
    assert_descendant_properties(
        &run.render_snapshot(),
        "RenderShrinkWrappingViewport",
        &["axis_direction"],
    );
    assert_eq!(
        run.render_snapshot()
            .find_by_kind("RenderShrinkWrappingViewport")
            .unique()
            .expect("one viewport")
            .fact_as::<f64>("shrink_wrap_extent"),
        Ok(50.0),
        "the extent the layout shrank to is a fact of the node"
    );
}

/// A shrink-wrapping viewport on a reverse axis positions its children from
/// the far edge of its FINAL size: two 25 px items under an unbounded main
/// axis make it 50 px tall, and on `BottomToTop` item 0 sits at y = 50 − 25
/// and item 1 at y = 0. The offsets are resolved once, from the accepted
/// pass, against that size — not from a provisional size the pass laid out
/// under.
/// A sliver that lays out cleanly `healthy_layouts` times and panics on
/// every layout after that, so a test can watch what a viewport does when a
/// descendant's layout fails mid-frame. The pipeline catches the panic in
/// the child's own walk frame and hands the parent `SliverGeometry::ZERO`,
/// which is exactly the stand-in a viewport must not publish scroll
/// dimensions from.
#[derive(Debug)]
struct PanicAfterNLayouts {
    extent: f64,
    layouts: Arc<std::sync::atomic::AtomicUsize>,
    healthy_layouts: usize,
}

impl flui_rendering::traits::RenderSliver for PanicAfterNLayouts {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::SliverLayoutContext<
            '_,
            flui_foundation::Leaf,
            Self::ParentData,
        >,
    ) -> flui_rendering::RenderResult<flui_rendering::constraints::SliverGeometry> {
        let nth = self
            .layouts
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        assert!(
            nth <= self.healthy_layouts,
            "deliberate test failure on layout {nth}"
        );
        let constraints = *ctx.constraints();
        let paint_extent = self.calculate_paint_offset(&constraints, 0.0, self.extent);
        Ok(
            flui_rendering::constraints::SliverGeometry::new(self.extent, paint_extent, 0.0)
                .with_max_paint_extent(self.extent)
                .with_cache_extent(self.calculate_cache_offset(&constraints, 0.0, self.extent)),
        )
    }
}

inspect_nothing!(PanicAfterNLayouts);

/// The box twin of [`PanicAfterNLayouts`], for the case that matters most:
/// the failure is two levels below the viewport (under a
/// `RenderSliverToBoxAdapter`), where a flag that only reports a direct
/// child's failure sees nothing.
#[derive(Debug)]
struct PanicAfterNBoxLayouts {
    size: Size,
    layouts: Arc<std::sync::atomic::AtomicUsize>,
    healthy_layouts: usize,
}

impl RenderBox for PanicAfterNBoxLayouts {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<
            '_,
            flui_foundation::Leaf,
            Self::ParentData,
        >,
    ) -> flui_rendering::RenderResult<Size> {
        Ok({
            let nth = self
                .layouts
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                + 1;
            assert!(
                nth <= self.healthy_layouts,
                "deliberate test failure on box layout {nth}"
            );
            ctx.constraints().constrain(self.size)
        })
    }
}

inspect_nothing!(PanicAfterNBoxLayouts);

fn harness_viewport_degraded_pass_does_not_move_the_scroll_position() {
    use flui_rendering::view::{ScrollPosition, ViewportOffset};

    let position = ScrollPosition::fixed(500.0);
    let layouts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let node = box_node(RenderViewport::with_offset(
        AxisDirection::TopToBottom,
        AxisDirection::LeftToRight,
        position.clone(),
    ))
    .label("viewport")
    .child(
        fixed_extent_list(
            400.0,
            vec![box_node(RenderColoredBox::red(300.0, 1000.0)).label("head")],
        )
        .label("first"),
    )
    .child(
        sliver_node(PanicAfterNLayouts {
            extent: 400.0,
            layouts: Arc::clone(&layouts),
            healthy_layouts: 1,
        })
        .label("fragile"),
    )
    .child(
        fixed_extent_list(
            400.0,
            vec![box_node(RenderColoredBox::green(300.0, 1000.0)).label("tail")],
        )
        .label("third"),
    );
    let mut run = RenderTester::mount(node)
        .with_size(Size::new(300.0, 400.0))
        .run_layout();
    assert_eq!(
        position.max_scroll_extent(),
        800.0,
        "the healthy pass publishes 1 200 px of content in a 400 px viewport"
    );
    assert_eq!(position.pixels(), 500.0);

    // Pass 2: the middle sliver panics. Both it and the viewport are marked
    // so the walk reaches the viewport's own `perform_layout` with a child
    // that must really lay out (a clean child would serve cached geometry).
    let fragile = run.id("fragile");
    let viewport = run.id("viewport");
    run.owner_mut().mark_needs_layout(fragile);
    run.owner_mut().mark_needs_layout(viewport);
    let _ = run.owner_mut().layout_pass().run_layout();
    assert!(
        layouts.load(std::sync::atomic::Ordering::SeqCst) >= 2,
        "the fragile sliver was laid out again and panicked"
    );
    assert_eq!(
        position.pixels(),
        500.0,
        "a degraded pass must not clamp the user's offset to the stand-in's \
         shorter content"
    );
    assert_eq!(
        position.max_scroll_extent(),
        800.0,
        "and must not publish the stand-in's content extent"
    );

    // Pass 3: the child is poisoned now, so the walk serves its stand-in
    // without recording a failure — the pass is still degraded.
    run.owner_mut().mark_needs_layout(viewport);
    let _ = run.owner_mut().layout_pass().run_layout();
    assert_eq!(
        position.pixels(),
        500.0,
        "the frame after the failure still reads a stand-in and still \
         publishes nothing"
    );
}

/// A sliver that returns a scroll offset correction of 10 from its first layout and panics in
/// every layout after it, so the geometry the walk keeps for it is the one with the correction.
#[derive(Debug)]
struct CorrectsThenPanics {
    layouts: Rc<Cell<usize>>,
}

inspect_nothing!(CorrectsThenPanics);

impl flui_rendering::traits::RenderSliver for CorrectsThenPanics {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        _ctx: &mut flui_rendering::context::SliverLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_rendering::constraints::SliverGeometry> {
        self.layouts.set(self.layouts.get() + 1);
        assert!(
            self.layouts.get() == 1,
            "the layout after the correction panics"
        );
        Ok(flui_rendering::constraints::SliverGeometry::scroll_offset_correction(10.0))
    }
}

/// A correction is applied once, also when the layout the viewport runs after it fails. The
/// sliver returns 10 and panics when laid out again at the corrected offset; the frames after
/// it serve the failed sliver the geometry the walk kept for it, the one with the correction,
/// as its stand-in, and the offset stays at 10 in either viewport.
fn harness_viewport_applies_a_correction_once_when_the_layout_after_it_fails() {
    use flui_rendering::view::{ScrollPosition, ViewportOffset};

    for shrink_wrapping in [false, true] {
        let position = ScrollPosition::fixed(0.0);
        let layouts = Rc::new(Cell::new(0));
        let viewport = if shrink_wrapping {
            box_node(RenderShrinkWrappingViewport::with_offset(
                AxisDirection::TopToBottom,
                AxisDirection::LeftToRight,
                position.clone(),
            ))
        } else {
            box_node(RenderViewport::with_offset(
                AxisDirection::TopToBottom,
                AxisDirection::LeftToRight,
                position.clone(),
            ))
        };
        let mut run = RenderTester::mount(
            viewport.label("viewport").child(
                sliver_node(CorrectsThenPanics {
                    layouts: Rc::clone(&layouts),
                })
                .label("fragile"),
            ),
        )
        .with_size(Size::new(300.0, 400.0))
        .run_layout();
        let (fragile, viewport) = (run.id("fragile"), run.id("viewport"));
        assert!(
            layouts.get() == 2 && run.owner().is_layout_poisoned(fragile),
            "shrink-wrapping {shrink_wrapping}: precondition, the layout after the correction \
             failed, of {} layouts",
            layouts.get()
        );
        for frame in 0..3 {
            assert_eq!(
                position.pixels(),
                10.0,
                "shrink-wrapping {shrink_wrapping}, frame {frame}: the correction is applied once"
            );
            run.owner_mut().mark_needs_layout(viewport);
            let _ = run.owner_mut().layout_pass().run_layout();
        }
    }
}

/// A sliver of `extent` that counts its layouts.
#[derive(Debug)]
struct CountedExtent {
    extent: f64,
    layouts: Rc<Cell<usize>>,
}

inspect_nothing!(CountedExtent);

impl flui_rendering::traits::RenderSliver for CountedExtent {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::SliverLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_rendering::constraints::SliverGeometry> {
        self.layouts.set(self.layouts.get() + 1);
        let shown = self.extent.min(ctx.constraints().remaining_paint_extent);
        Ok(flui_rendering::constraints::SliverGeometry::new(
            self.extent,
            shown,
            0.0,
        ))
    }
}

/// A viewport lays out again the slivers a change reaches: the one that asked, and those its new
/// geometry moves. The others in the window keep their settled geometry, in either viewport.
fn harness_viewport_lays_out_only_the_slivers_a_change_reaches() {
    for shrink_wrapping in [false, true] {
        let layouts: [Rc<Cell<usize>>; 3] = std::array::from_fn(|_| Rc::default());
        let viewport = if shrink_wrapping {
            box_node(RenderShrinkWrappingViewport::new(
                AxisDirection::TopToBottom,
            ))
        } else {
            box_node(RenderViewport::new(AxisDirection::TopToBottom))
        };
        let slivers = ["first", "second", "third"].into_iter().zip(&layouts);
        let mut run = RenderTester::mount(viewport.label("viewport").children(slivers.map(
            |(label, layouts)| {
                sliver_node(CountedExtent {
                    extent: 50.0,
                    layouts: Rc::clone(layouts),
                })
                .label(label)
            },
        )))
        .with_size(Size::new(300.0, 400.0))
        .run_frame();
        let counted = || layouts.each_ref().map(|layouts| layouts.replace(0));
        assert_eq!(counted(), [1, 1, 1], "shrink-wrapping {shrink_wrapping}");

        let (viewport, second, third) = (run.id("viewport"), run.id("second"), run.id("third"));
        run.owner_mut().mark_needs_layout(second);
        run.pump();
        assert_eq!(
            counted(),
            [0, 1, 0],
            "the second asked and answers the same"
        );

        run.owner_mut().mark_needs_layout(viewport);
        run.pump();
        assert_eq!(counted(), [0, 0, 0], "the viewport alone asked");

        run.update::<CountedExtent>(second, |sliver| sliver.extent = 80.0);
        run.owner_mut().mark_needs_layout(second);
        run.pump();
        assert_eq!(counted(), [0, 1, 1], "the second grew and moved the third");
        assert_eq!(run.offset(third).dy, 130.0);
    }
}

/// A viewport at 250 px over a lazy list of 100 px items, with `item1` built
/// from `fragile`. The anchor (the first visible item) is `item2`, painted at
/// -50.
fn lazy_list_over_a_fragile_item(
    position: &flui_rendering::view::ScrollPosition,
    fragile: PanicAfterNBoxLayouts,
    tail: bool,
) -> TreeNode {
    let item = |label: &'static str, index: usize| {
        seeded(box_node(RenderColoredBox::red(300.0, 100.0)), label, index)
    };
    let mut list = sliver_node(RenderSliverList::new(20, 100.0))
        .label("list")
        .child(item("item0", 0))
        .child(seeded(box_node(fragile), "item1", 1))
        .child(item("item2", 2))
        .child(item("item3", 3));
    if tail {
        list = list.child(item("item4", 4));
    }
    box_node(RenderViewport::with_offset(
        AxisDirection::TopToBottom,
        AxisDirection::LeftToRight,
        position.clone(),
    ))
    .label("viewport")
    .child(list)
}

/// A lazy list keeps a failed item's last real extent while the item fails and
/// when it recovers: the walk's stand-in is not recorded as the item's size.
///
/// Pass 2 fails `item1` and grows `item3` (below the anchor) to 130 px. The
/// anchor stays at -50 and `item4` moves by the growth alone. Pass 3 lets
/// `item1` recover: no correction, the anchor still at -50.
///
/// Fails without the fix: pass 2 records `item1` at 0 px, so the anchor jumps
/// to -150 and `item4` to 80; pass 3 re-measures it at 100 px against that 0,
/// and the correction scrolls to 350. Classifying by "a descendant degraded
/// since the pass began" fails too: `item3`, laid out after the failure, would
/// not be recorded and `item4` would stay at 150.
fn harness_sliver_list_failed_child_keeps_its_extent_through_recovery() {
    use flui_rendering::view::{ScrollPosition, ViewportOffset};
    use std::sync::atomic::Ordering::SeqCst;

    let position = ScrollPosition::fixed(250.0);
    let layouts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let fragile = PanicAfterNBoxLayouts {
        size: Size::new(300.0, 100.0),
        layouts: Arc::clone(&layouts),
        healthy_layouts: 1,
    };
    let mut run = RenderTester::mount(lazy_list_over_a_fragile_item(&position, fragile, true))
        .with_size(Size::new(300.0, 400.0))
        .run_layout();
    let (item1, item2, item3, item4, viewport) = (
        run.id("item1"),
        run.id("item2"),
        run.id("item3"),
        run.id("item4"),
        run.id("viewport"),
    );
    assert_eq!(position.pixels(), 250.0);
    assert_eq!(run.offset(item2).dy, -50.0, "precondition: the anchor");
    assert_eq!(run.offset(item4).dy, 150.0);

    // Pass 2: item1 fails; item3, below the anchor, grows by 30 px.
    run.update::<RenderColoredBox>(item3, |b| {
        assert_eq!(
            b.set_preferred_size(Size::new(300.0, 130.0)),
            flui_rendering::RenderUpdateImpact::LAYOUT
        );
    });
    run.owner_mut().mark_needs_layout(item1);
    run.owner_mut().mark_needs_layout(viewport);
    let _ = run.owner_mut().layout_pass().run_layout();
    assert!(
        layouts.load(SeqCst) >= 2,
        "item1 was laid out again and failed"
    );
    assert_eq!(position.pixels(), 250.0);
    assert_eq!(
        run.offset(item2).dy,
        -50.0,
        "the failed item keeps its last real extent, so the anchor stays"
    );
    assert_eq!(
        run.offset(item4).dy,
        180.0,
        "an item measured after the failure is still recorded"
    );

    // Pass 3: item1 recovers at the size it had.
    layouts.store(0, SeqCst);
    run.owner_mut().mark_needs_layout(item1);
    run.owner_mut().mark_needs_layout(viewport);
    let _ = run.owner_mut().layout_pass().run_layout();
    assert_eq!(
        position.pixels(),
        250.0,
        "a recovery to the size the item had owes no correction"
    );
    assert_eq!(run.offset(item2).dy, -50.0, "the anchor is where it was");
}

/// A lazy list keeps the estimate for an item that has never laid out and is
/// poisoned: the walk's stand-in is not recorded, on the failing pass or on a
/// later pass that serves the poisoned item without laying it out.
///
/// Fails without the fix: the first pass records `item1` at 0 px and the
/// anchor sits at -150. Classifying only a failed call as a stand-in fails the
/// second pass: the poisoned item's served stand-in is recorded at 0 px.
fn harness_sliver_list_poisoned_child_that_never_laid_out_keeps_its_estimate() {
    use flui_rendering::view::{ScrollPosition, ViewportOffset};

    let position = ScrollPosition::fixed(250.0);
    let layouts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let fragile = PanicAfterNBoxLayouts {
        size: Size::new(300.0, 100.0),
        layouts: Arc::clone(&layouts),
        healthy_layouts: 0,
    };
    let mut run = RenderTester::mount(lazy_list_over_a_fragile_item(&position, fragile, false))
        .with_size(Size::new(300.0, 400.0))
        .run_layout();
    let (item2, viewport) = (run.id("item2"), run.id("viewport"));
    assert!(
        layouts.load(std::sync::atomic::Ordering::SeqCst) >= 1,
        "item1 was laid out and failed"
    );
    assert_eq!(position.pixels(), 250.0);
    assert_eq!(
        run.offset(item2).dy,
        -50.0,
        "the failing item keeps its 100 px estimate"
    );

    run.owner_mut().mark_needs_layout(viewport);
    let _ = run.owner_mut().layout_pass().run_layout();
    assert_eq!(
        run.offset(item2).dy,
        -50.0,
        "a poisoned item served its stand-in keeps its estimate too"
    );
}

/// A resident laid out over a failed descendant is measured: its own layout
/// ran, and its size is the one it paints at. Only a size the walk substituted
/// for the resident's own layout is a stand-in.
///
/// Passes without the fix as well; it guards the classification. Treating any
/// degradation during the child's call as a stand-in fails it: the padded row
/// would keep its 100 px estimate and the rows after it would sit at 100 and
/// 200 instead of 40 and 140.
fn harness_sliver_list_measures_a_resident_laid_out_over_a_failed_descendant() {
    let layouts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let row = seeded(
        box_node(Mounted::new(RenderPadding::all(20.0))).child(box_node(PanicAfterNBoxLayouts {
            size: Size::new(300.0, 100.0),
            layouts: Arc::clone(&layouts),
            healthy_layouts: 0,
        })),
        "item0",
        0,
    );
    let mut run = RenderTester::mount(viewport_with_scroll(
        0.0,
        sliver_node(RenderSliverList::new(3, 100.0))
            .label("list")
            .child(row)
            .child(seeded(
                box_node(RenderColoredBox::red(300.0, 100.0)),
                "item1",
                1,
            ))
            .child(seeded(
                box_node(RenderColoredBox::red(300.0, 100.0)),
                "item2",
                2,
            )),
    ))
    .with_size(Size::new(300.0, 400.0))
    .run_layout();
    let (item0, item1, item2, viewport) = (
        run.id("item0"),
        run.id("item1"),
        run.id("item2"),
        run.id("viewport"),
    );
    assert_eq!(run.box_geometry(item0), Size::new(300.0, 40.0));
    assert_eq!(run.offset(item1).dy, 40.0);
    assert_eq!(run.offset(item2).dy, 140.0);

    // The poisoned descendant's skip, then a cache a degraded pass built.
    for pass in 2..=3 {
        run.owner_mut().mark_needs_layout(viewport);
        let _ = run.owner_mut().layout_pass().run_layout();
        assert_eq!(run.offset(item1).dy, 40.0, "pass {pass}");
    }
}

/// A viewport skips laying out a child that is entirely beyond its window and
/// serves that child's cached geometry instead. When the cache was built by a
/// degraded pass, serving it would hide the breakage: the broken descendant is
/// never walked, the pass looks healthy, and the collapsed content extent is
/// published.
///
/// Four 400 px children (1 600 px of content) in a 400 px viewport: the third
/// is an adapter over a box that panics after its first layout. The window
/// plus its 250 px cache reaches 650 px, so that adapter — at 800..1200 — is
/// beyond it and is exactly the child the cache path serves.
fn harness_viewport_does_not_serve_a_cache_built_by_a_degraded_pass() {
    use flui_rendering::view::ScrollPosition;

    let position = ScrollPosition::fixed(0.0);
    let layouts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let node = box_node(RenderViewport::with_offset(
        AxisDirection::TopToBottom,
        AxisDirection::LeftToRight,
        position.clone(),
    ))
    .label("viewport")
    .child(
        fixed_extent_list(
            400.0,
            vec![box_node(RenderColoredBox::red(300.0, 1000.0)).label("head")],
        )
        .label("first"),
    )
    .child(
        fixed_extent_list(
            400.0,
            vec![box_node(RenderColoredBox::blue(300.0, 1000.0)).label("second_cell")],
        )
        .label("second"),
    )
    .child(
        sliver_node(RenderSliverToBoxAdapter::new())
            .label("far_adapter")
            .child(
                box_node(PanicAfterNBoxLayouts {
                    size: Size::new(300.0, 400.0),
                    layouts: Arc::clone(&layouts),
                    healthy_layouts: 1,
                })
                .label("far_box"),
            ),
    )
    .child(
        fixed_extent_list(
            400.0,
            vec![box_node(RenderColoredBox::green(300.0, 1000.0)).label("tail")],
        )
        .label("fourth"),
    );
    let mut run = RenderTester::mount(node)
        .with_size(Size::new(300.0, 400.0))
        .run_layout();
    assert_eq!(
        position.max_scroll_extent(),
        1200.0,
        "the healthy mount publishes 1 600 px of content in a 400 px viewport"
    );

    // Pass 2: the far box panics. Its adapter returns a collapsed geometry
    // and is marked as having committed it in a degraded pass.
    let far_box = run.id("far_box");
    let viewport = run.id("viewport");
    run.owner_mut().mark_needs_layout(far_box);
    run.owner_mut().mark_needs_layout(viewport);
    let _ = run.owner_mut().layout_pass().run_layout();
    assert!(layouts.load(std::sync::atomic::Ordering::SeqCst) >= 2);
    assert_eq!(
        position.max_scroll_extent(),
        1200.0,
        "a degraded pass publishes nothing"
    );

    // Pass 3: only the viewport is marked. The adapter is clean, its
    // constraints are unchanged and it sits beyond the window, so the
    // viewport's own child-geometry cache would answer for it — collapsed —
    // without ever walking to the poisoned box.
    run.owner_mut().mark_needs_layout(viewport);
    let _ = run.owner_mut().layout_pass().run_layout();
    assert_eq!(
        position.max_scroll_extent(),
        1200.0,
        "a cache built by a degraded pass must not be served as healthy"
    );
}

// ============================================================================
// RenderAlign harness tests
// ============================================================================

// BOTTOM_RIGHT alignment: free space = 60×60 → offset = (60,60).
fn harness_align_bottom_right_places_child_at_free_space() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderAlign::new(Alignment::BOTTOM_RIGHT)))
            .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_size(Size::new(100.0, 100.0))
    .run_layout();

    assert_eq!(run.offset(run.id("child")), Offset::new(60.0, 60.0));
}

// ============================================================================
// Wrap
// ============================================================================

fn harness_single_child_layouts_preserve_live_and_dry_baselines() {
    type Wrapper = fn(TreeNode) -> TreeNode;
    let cases: &[(&str, Wrapper, f64)] = &[
        (
            "padding",
            |child| {
                box_node(Mounted::new(RenderPadding::new(EdgeInsets::new(
                    7.0, 0.0, 3.0, 0.0,
                ))))
                .child(child)
            },
            47.0,
        ),
        (
            "constraints",
            |child| {
                box_node(Mounted::new(RenderConstrainedBox::new(
                    BoxConstraints::loose(Size::new(100.0, 100.0)),
                )))
                .child(child)
            },
            40.0,
        ),
        (
            "limited",
            |child| {
                box_node(Mounted::new(RenderLimitedBox::new(
                    Some(100.0),
                    Some(100.0),
                )))
                .child(child)
            },
            40.0,
        ),
        (
            "aspect",
            |child| {
                box_node(Mounted::new(RenderAspectRatio::new(
                    AspectRatioFactor::SQUARE,
                )))
                .child(child)
            },
            40.0,
        ),
        (
            "intrinsic_width",
            |child| box_node(Mounted::new(RenderIntrinsicWidth::new(None, None))).child(child),
            40.0,
        ),
        (
            "intrinsic_height",
            |child| box_node(Mounted::new(RenderIntrinsicHeight::new())).child(child),
            40.0,
        ),
        (
            "listener",
            |child| {
                box_node(Mounted::new(RenderListener::new(
                    HitTestBehavior::DeferToChild,
                )))
                .child(child)
            },
            40.0,
        ),
        (
            "overflow",
            |child| {
                box_node(Mounted::new(RenderConstrainedBox::new(
                    BoxConstraints::loose(Size::new(200.0, 200.0)),
                )))
                .child(
                    box_node(Mounted::new(RenderConstrainedOverflowBox::centered())).child(child),
                )
            },
            115.0,
        ),
        (
            "sized_overflow",
            |child| {
                box_node(Mounted::new(RenderSizedOverflowBox::new(
                    Alignment::CENTER,
                    Size::new(80.0, 100.0),
                )))
                .child(child)
            },
            65.0,
        ),
        (
            "fractional",
            |child| {
                box_node(Mounted::new(
                    RenderFractionallySizedBox::new().with_height_factor(FractionFactor::HALF),
                ))
                .child(child)
            },
            40.0,
        ),
        (
            "fitted",
            |child| {
                box_node(Mounted::new(RenderFittedBox::new(
                    BoxFit::Contain,
                    Alignment::CENTER,
                    Clip::None,
                )))
                .child(child)
            },
            40.0,
        ),
    ];
    let mut failures = Vec::new();
    for &(name, wrap, expected) in cases {
        let mut run = RenderTester::mount(
            box_node(Mounted::new(
                RenderFlex::row()
                    .with_cross_axis_alignment(CrossAxisAlignment::Baseline)
                    .with_text_baseline(TextBaseline::Alphabetic),
            ))
            .child(
                wrap(box_node(SizedBaselineProbe {
                    box_size: Size::new(40.0, 50.0),
                    alphabetic_offset: Some(40.0),
                }))
                .label("wrapper"),
            )
            .child(
                box_node(SizedBaselineProbe {
                    box_size: Size::new(10.0, 20.0),
                    alphabetic_offset: Some(10.0),
                })
                .label("reference"),
            ),
        )
        .with_constraints(loose(200.0))
        .run_frame();
        let live = run.offset(run.id("reference")).dy + 10.0;
        let wrapper = run.id("wrapper");
        assert!(
            run.box_geometry(wrapper).is_finite(),
            "{name}: the baseline must belong to valid committed layout"
        );
        let dry = run.dry_baseline(wrapper, loose(200.0), TextBaseline::Alphabetic);
        if live != expected || dry != Some(expected) {
            failures.push((name, live, dry, expected));
        }
    }
    assert!(
        failures.is_empty(),
        "wrapper, live baseline, dry baseline, expected: {failures:?}"
    );
}

/// A wrap's description names both directions that flip its axes, and marks
/// only `VerticalDirection::Down` as the unremarkable vertical direction.
fn harness_wrap_describes_its_reading_and_vertical_directions() {
    for (vertical, text, vertical_name, text_name) in [
        (VerticalDirection::Up, TextDirection::Rtl, "Up", "Rtl"),
        (VerticalDirection::Down, TextDirection::Ltr, "Down", "Ltr"),
    ] {
        let run = RenderTester::mount(
            box_node(Mounted::new(
                RenderWrap::new()
                    .with_vertical_direction(vertical)
                    .with_text_direction(text),
            ))
            .child(box_node(RenderColoredBox::red(40.0, 40.0))),
        )
        .with_size(Size::new(100.0, 100.0))
        .run_layout();
        let tree = run.render_snapshot();
        let wrap = tree.find_by_kind("RenderWrap").unique().expect("wrap");
        assert_eq!(
            wrap.get::<Variant<'_>>("vertical_direction")
                .map(|direction| direction.name),
            Ok(vertical_name),
        );
        assert_eq!(
            wrap.get::<Variant<'_>>("text_direction")
                .map(|direction| direction.name),
            Ok(text_name),
        );
        assert_eq!(
            wrap.field("vertical_direction")
                .expect("described")
                .is_default(),
            vertical == VerticalDirection::Down,
            "{vertical_name}"
        );
    }
}

fn harness_wrap_reports_its_highest_positioned_baseline() {
    for (name, wrap, sizes, baselines, expected) in [
        (
            "two runs down",
            RenderWrap::new().with_run_spacing(10.0),
            [Size::new(60.0, 20.0), Size::new(50.0, 30.0)],
            [15.0, 18.0],
            15.0,
        ),
        (
            "two runs up",
            RenderWrap::new()
                .with_run_spacing(10.0)
                .with_vertical_direction(VerticalDirection::Up),
            [Size::new(60.0, 20.0), Size::new(50.0, 30.0)],
            [15.0, 18.0],
            38.0,
        ),
        (
            "unequal children at cross end",
            RenderWrap::new().with_cross_axis_alignment(WrapCrossAlignment::End),
            [Size::new(30.0, 20.0), Size::new(30.0, 50.0)],
            [5.0, 40.0],
            35.0,
        ),
    ] {
        let constraints = BoxConstraints::tight(Size::new(100.0, 80.0));
        let mut run = RenderTester::mount(
            box_node(Mounted::new(RenderBaseline::new(
                TextBaseline::Alphabetic,
                100.0,
            )))
            .child(
                box_node(Mounted::new(RenderConstrainedBox::new(constraints)))
                    .label("candidate")
                    .child(
                        box_node(Mounted::new(wrap))
                            .child(box_node(SizedBaselineProbe {
                                box_size: sizes[0],
                                alphabetic_offset: Some(baselines[0]),
                            }))
                            .child(box_node(SizedBaselineProbe {
                                box_size: sizes[1],
                                alphabetic_offset: Some(baselines[1]),
                            })),
                    ),
            ),
        )
        .with_constraints(loose(200.0))
        .run_frame();
        let candidate = run.id("candidate");
        assert_eq!(
            run.offset(candidate).dy,
            100.0 - expected,
            "{name}: live baseline"
        );
        assert_eq!(
            run.dry_baseline(candidate, loose(200.0), TextBaseline::Alphabetic),
            Some(expected),
            "{name}: dry baseline"
        );
    }
}

/// A line whose distance from the top is past what an `f64` holds is at the largest distance there is, and
/// no box answers an infinite one.
fn harness_positioned_baselines_answer_no_infinite_sum() {
    let constraints = BoxConstraints::tight(Size::new(100.0, f64::MAX));
    let stack = || RenderStack::new().with_alignment(Alignment::BOTTOM_LEFT);
    for (name, candidate) in [
        (
            "wrap",
            box_node(Mounted::new(
                RenderWrap::new().with_run_alignment(WrapAlignment::End),
            )),
        ),
        ("stack", box_node(Mounted::new(stack()))),
        (
            "indexed stack",
            box_node(Mounted::new(RenderIndexedStack::of(stack()))),
        ),
    ] {
        let mut run = RenderTester::mount(candidate.child(box_node(SizedBaselineProbe {
            box_size: Size::new(10.0, 20.0),
            alphabetic_offset: Some(f64::MAX),
        })))
        .with_constraints(constraints)
        .run_layout();
        let root = run.root();
        let answer = run.dry_baseline(root, constraints, TextBaseline::Alphabetic);
        assert_eq!(answer, Some(f64::MAX), "{name}");
        assert!(run.box_geometry(root).is_finite(), "{name}");
    }
}

fn harness_theater_baselines_follow_only_onstage_children() {
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderBaseline::new(
            TextBaseline::Alphabetic,
            100.0,
        )))
        .child(
            box_node(Mounted::new(RenderConstrainedBox::new(
                BoxConstraints::tight(Size::new(100.0, 80.0)),
            )))
            .label("candidate")
            .child(
                box_node(RenderTheater::new())
                    .label("theater")
                    .child(box_node(SizedBaselineProbe {
                        box_size: Size::new(50.0, 20.0),
                        alphabetic_offset: Some(5.0),
                    }))
                    .child(box_node(SizedBaselineProbe {
                        box_size: Size::new(30.0, 40.0),
                        alphabetic_offset: Some(25.0),
                    })),
            ),
        ),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    for (skip, expected) in [(0, Some(5.0)), (1, Some(25.0)), (2, None), (0, Some(5.0))] {
        let theater = run.id("theater");
        flui_rendering::testing::update_render_object::<RenderTheater>(
            run.owner_mut(),
            theater,
            |object| object.set_skip_count(skip),
        );
        run.pump();
        let candidate = run.id("candidate");
        assert_eq!(
            run.offset(candidate).dy,
            100.0 - expected.unwrap_or(80.0),
            "skip={skip}"
        );
        assert_eq!(
            run.dry_baseline(candidate, loose(200.0), TextBaseline::Alphabetic),
            expected,
            "skip={skip}"
        );
    }
}

fn harness_offstage_and_layout_builder_forward_live_baselines() {
    for candidate in [
        box_node(Mounted::new(RenderOffstage::visible())),
        box_node(RenderLayoutBuilder::new(Rc::new(
            LayoutConstraintsCell::new(),
        ))),
    ] {
        let run = RenderTester::mount(
            box_node(Mounted::new(RenderBaseline::new(
                TextBaseline::Alphabetic,
                100.0,
            )))
            .child(candidate.label("candidate").child(box_node(
                SizedBaselineProbe {
                    box_size: Size::new(40.0, 50.0),
                    alphabetic_offset: Some(40.0),
                },
            ))),
        )
        .with_constraints(loose(200.0))
        .run_frame();
        assert_eq!(run.offset(run.id("candidate")).dy, 60.0);
    }
}

fn harness_deep_proxy_nesting_preserves_live_baselines() {
    let mut child = box_node(SizedBaselineProbe {
        box_size: Size::new(40.0, 50.0),
        alphabetic_offset: Some(40.0),
    });
    for _ in 0..80 {
        child = box_node(Mounted::new(RenderOpacity::opaque())).child(child);
    }
    let run = RenderTester::mount(
        box_node(Mounted::new(
            RenderFlex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Baseline)
                .with_text_baseline(TextBaseline::Alphabetic),
        ))
        .child(child)
        .child(
            box_node(SizedBaselineProbe {
                box_size: Size::new(10.0, 20.0),
                alphabetic_offset: Some(10.0),
            })
            .label("reference"),
        ),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    assert_eq!(run.offset(run.id("reference")).dy, 30.0);
}

fn harness_mouse_region_preserves_child_baselines() {
    let constraints = loose(200.0);
    let mut run = RenderTester::mount(
        box_node(Mounted::new(
            RenderFlex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Baseline)
                .with_text_baseline(TextBaseline::Alphabetic),
        ))
        .child(
            box_node(Mounted::new(RenderMouseRegion::new()))
                .label("region")
                .child(box_node(SizedBaselineProbe {
                    box_size: Size::new(100.0, 50.0),
                    alphabetic_offset: Some(40.0),
                })),
        )
        .child(
            box_node(SizedBaselineProbe {
                box_size: Size::new(100.0, 60.0),
                alphabetic_offset: Some(10.0),
            })
            .label("peer"),
        ),
    )
    .with_constraints(constraints)
    .run_frame();
    assert_eq!(run.box_geometry(run.root()), Size::new(200.0, 90.0));
    assert_eq!(run.offset(run.id("peer")), Offset::new(100.0, 30.0));
    let region = run.id("region");
    assert_eq!(
        run.dry_baseline(region, constraints, TextBaseline::Alphabetic),
        Some(40.0)
    );
}

fn harness_baseline_dry_layout_matches_its_positioned_child() {
    for constraints in [loose(200.0), BoxConstraints::tight(Size::new(80.0, 70.0))] {
        let mut run = RenderTester::mount(
            box_node(Mounted::new(RenderBaseline::new(
                TextBaseline::Alphabetic,
                30.0,
            )))
            .child(box_node(SizedBaselineProbe {
                box_size: Size::new(40.0, 50.0),
                alphabetic_offset: Some(20.0),
            })),
        )
        .with_constraints(constraints)
        .run_frame();
        let root = run.root();
        assert_eq!(
            run.box_geometry(root),
            constraints.constrain(Size::new(40.0, 60.0))
        );
        assert_eq!(run.dry_layout(root, constraints), run.box_geometry(root));
    }
}

fn harness_skeleton_dry_layout_matches_its_width_factor() {
    for constraints in [
        loose(100.0),
        BoxConstraints::tight(Size::new(80.0, 70.0)),
        BoxConstraints::new(20.0, f64::INFINITY, 15.0, f64::INFINITY),
    ] {
        let bone = RenderSkeleton::new(BONE, None, Rc::new(held(0.0))).with_width_factor(0.5);
        let mut run = RenderTester::mount(box_node(Mounted::new(bone)))
            .with_constraints(constraints)
            .run_frame();
        let root = run.root();
        assert_eq!(run.dry_layout(root, constraints), run.box_geometry(root));
    }
}

fn harness_wrap_intrinsics_include_required_spacing() {
    for direction in [Axis::Horizontal, Axis::Vertical] {
        let (first, second, expected) = match direction {
            Axis::Horizontal => (
                Size::new(20.0, 10.0),
                Size::new(30.0, 15.0),
                Size::new(57.0, 15.0),
            ),
            Axis::Vertical => (
                Size::new(10.0, 20.0),
                Size::new(15.0, 30.0),
                Size::new(15.0, 57.0),
            ),
        };
        let mut run = RenderTester::mount(
            box_node(Mounted::new(
                RenderWrap::new()
                    .with_direction(direction)
                    .with_spacing(7.0),
            ))
            .child(box_node(RenderSizedBox::fixed(first.width, first.height)))
            .child(box_node(RenderSizedBox::fixed(second.width, second.height))),
        )
        .with_constraints(loose(100.0))
        .run_frame();
        let root = run.root();
        assert_eq!(run.box_geometry(root), expected);
        assert_eq!(run.dry_layout(root, loose(100.0)), expected);
        let intrinsic = match direction {
            Axis::Horizontal => run.max_intrinsic_width(root, f64::INFINITY),
            Axis::Vertical => run.max_intrinsic_height(root, f64::INFINITY),
        };
        assert_eq!(
            intrinsic, 57.0,
            "{direction:?}: a single run must include its mandatory gap"
        );
    }
}

fn harness_custom_paint_preserves_child_baselines() {
    let constraints = loose(200.0);
    let mut run = RenderTester::mount(
        box_node(Mounted::new(
            RenderFlex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Baseline)
                .with_text_baseline(TextBaseline::Alphabetic),
        ))
        .child(
            box_node(custom_paint(None, None, Size::ZERO))
                .label("paint")
                .child(box_node(SizedBaselineProbe {
                    box_size: Size::new(100.0, 50.0),
                    alphabetic_offset: Some(40.0),
                })),
        )
        .child(
            box_node(SizedBaselineProbe {
                box_size: Size::new(100.0, 60.0),
                alphabetic_offset: Some(10.0),
            })
            .label("peer"),
        ),
    )
    .with_constraints(constraints)
    .run_frame();
    assert_eq!(run.box_geometry(run.root()), Size::new(200.0, 90.0));
    assert_eq!(run.offset(run.id("peer")), Offset::new(100.0, 30.0));
    let paint = run.id("paint");
    assert_eq!(
        run.dry_baseline(paint, constraints, TextBaseline::Alphabetic),
        Some(40.0)
    );
    assert_eq!(
        run.dry_baseline(paint, constraints, TextBaseline::Ideographic),
        None
    );
}

fn harness_render_wrap_wraps_to_second_run() {
    // Three 40×40 boxes in a max-100-wide loose constraint.
    // Run 1: a(40) + b(40) = 80 ≤ 100. Run 2: c(40) wraps.
    // Container: constrain(80 main, 80 cross) within [0,100]×[0,100] = (80,80).
    //
    // This assertion FAILS if wrapping is not implemented — without wrapping,
    // c would be placed at main=80 instead of starting a new run at cross=40.
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderWrap::new()))
            .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("a"))
            .child(box_node(RenderColoredBox::green(40.0, 40.0)).label("b"))
            .child(box_node(RenderColoredBox::blue(40.0, 40.0)).label("c")),
    )
    .with_constraints(loose(100.0))
    .run_layout();

    assert_eq!(run.box_geometry(run.root()), Size::new(80.0, 80.0));
    assert_eq!(run.offset(run.id("a")), Offset::ZERO);
    assert_eq!(run.offset(run.id("b")), Offset::new(40.0, 0.0));
    // Wrap proof: c must be on a new row, not overflowing the first.
    assert_eq!(
        run.offset(run.id("c")),
        Offset::new(0.0, 40.0),
        "c must wrap to a second run, not overflow the first",
    );
}

// ── RenderWrap dry layout ─────────────────────────────────────────────────────

// ============================================================================
// RenderIntrinsicWidth
// ============================================================================

// ---- RenderIntrinsicWidth shrink-wrapping -----------------------------------

/// Shrink-wrapping width.
fn harness_intrinsic_width_shrink_wrapping_width_oracle() {
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderIntrinsicWidth::unconstrained()))
            .child(box_node(RenderTestBox::new(10.0, 100.0, 20.0, 200.0)).label("child")),
    )
    .with_constraints(BoxConstraints::new(5.0, 500.0, 8.0, 800.0))
    .run_layout();

    let root = run.root();
    let child = run.id("child");
    assert_eq!(run.box_geometry(root), Size::new(100.0, 110.0));
    assert_eq!(run.box_geometry(child), Size::new(100.0, 110.0));

    for h in [0.0, 10.0, 80.0, f64::INFINITY] {
        assert_eq!(run.min_intrinsic_width(root, h), 100.0, "min width @ h={h}");
        assert_eq!(run.max_intrinsic_width(root, h), 100.0, "max width @ h={h}");
        assert_eq!(
            run.min_intrinsic_height(root, h),
            20.0,
            "min height @ w={h}"
        );
        assert_eq!(
            run.max_intrinsic_height(root, h),
            200.0,
            "max height @ w={h}"
        );
    }
}

/// Verify that `BoxDryLayoutContext::child_max_intrinsic_width` (the new intrinsic
/// dry-intrinsics channel) routes through the real memoized
/// `intrinsic_query` and returns the same value as a standalone
/// `max_intrinsic_width` call on the child.
///
/// This test uses a thin proxy whose `compute_dry_layout` records the
/// intrinsic it receives so the harness can assert equality.  It is
/// GREEN once the dry-intrinsics channel is wired and would be RED
/// before it (the accessor did not exist).
fn harness_dry_layout_child_intrinsic_channel_matches_standalone_query() {
    use flui_foundation::Single;
    use flui_rendering::{
        constraints::BoxConstraints,
        context::{BoxDryLayoutContext, BoxIntrinsicsContext},
        parent_data::BoxParentData,
        traits::RenderBox,
    };

    // Shared cell: `compute_dry_layout` writes the child intrinsic it observed.
    let captured: Rc<Cell<f64>> = Rc::new(Cell::new(f64::NAN));

    // Inline proxy whose only job is to expose the child's max-intrinsic-width
    // during a dry-layout pass.
    #[derive(Debug)]
    struct IntrinsicCapture {
        captured: Rc<Cell<f64>>,
    }

    inspect_nothing!(IntrinsicCapture);

    impl RenderBox for IntrinsicCapture {
        type Arity = Single;
        type ParentData = BoxParentData;

        fn perform_layout(
            &mut self,
            ctx: &mut flui_rendering::context::BoxLayoutContext<'_, Single, BoxParentData>,
        ) -> flui_rendering::RenderResult<Size> {
            Ok({
                // Pass constraints through to the child and forward the child size.
                let child_size = ctx.layout_child(0, *ctx.constraints())?;
                ctx.position_child(0, Offset::ZERO);
                child_size
            })
        }

        fn compute_max_intrinsic_width(
            &self,
            _height: f64,
            _ctx: &mut BoxIntrinsicsContext<'_>,
        ) -> flui_rendering::RenderResult<f64> {
            Ok(0.0)
        }

        fn compute_dry_layout(
            &self,
            constraints: BoxConstraints,
            ctx: &mut BoxDryLayoutContext<'_>,
        ) -> flui_rendering::RenderResult<Size> {
            Ok({
                // Read the child's max intrinsic width through the new channel.
                let via_channel = ctx.child_max_intrinsic_width(0, f64::INFINITY)?;
                self.captured.set(via_channel);
                // Return the child dry size so the tree is structurally valid.
                ctx.child_dry_layout(0, constraints)?
            })
        }
    }

    // Build: IntrinsicCapture → RenderFlex row [ColoredBox(50x30), ColoredBox(50x30)]
    // Flex row max-intrinsic-width = sum of children = 100.
    let mut run = RenderTester::mount(
        box_node(IntrinsicCapture {
            captured: Rc::clone(&captured),
        })
        .child(
            box_node(Mounted::new(RenderFlex::row()))
                .label("flex")
                .child(box_node(RenderColoredBox::red(50.0, 30.0)))
                .child(box_node(RenderColoredBox::red(50.0, 30.0))),
        ),
    )
    .with_constraints(loose(500.0))
    .run_layout();

    let flex_id = run.id("flex");

    // Trigger dry-layout on the root (which will call compute_dry_layout on the
    // capture proxy, which in turn calls child_max_intrinsic_width).
    let constraints = BoxConstraints::new(0.0, 500.0, 0.0, 300.0);
    run.dry_layout(run.root(), constraints);

    let via_channel = captured.get();
    assert!(
        !via_channel.is_nan(),
        "compute_dry_layout was not called — channel not exercised"
    );

    // The standalone query must agree with what the channel reported.
    let standalone = run.max_intrinsic_width(flex_id, f64::INFINITY);
    assert_eq!(
        via_channel, standalone,
        "dry-layout child_max_intrinsic_width ({via_channel}) != \
         standalone max_intrinsic_width ({standalone})"
    );
    // Concretely: flex row of two 50-wide children → 100.
    assert_eq!(
        via_channel, 100.0,
        "flex intrinsic width should be 100 (2 × 50)"
    );
}

// ============================================================================
// RenderIntrinsicHeight
// ============================================================================

// ---- RenderIntrinsicHeight shrink-wrapping ----------------------------------

/// Shrink-wrapping height.
fn harness_intrinsic_height_shrink_wrapping_height_oracle() {
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderIntrinsicHeight::new()))
            .child(box_node(RenderTestBox::new(10.0, 100.0, 20.0, 200.0)).label("child")),
    )
    .with_constraints(BoxConstraints::new(5.0, 500.0, 8.0, 800.0))
    .run_layout();

    let root = run.root();
    assert_eq!(run.box_geometry(root), Size::new(55.0, 200.0));

    for w in [0.0, 10.0, 80.0, f64::INFINITY] {
        assert_eq!(run.min_intrinsic_width(root, w), 10.0, "min width @ h={w}");
        assert_eq!(run.max_intrinsic_width(root, w), 100.0, "max width @ h={w}");
        assert_eq!(
            run.min_intrinsic_height(root, w),
            200.0,
            "min height @ w={w}"
        );
        assert_eq!(
            run.max_intrinsic_height(root, w),
            200.0,
            "max height @ w={w}"
        );
    }
}

// ============================================================================
// RenderConstrainedOverflowBox
// ============================================================================

fn harness_constrained_overflow_box_max_fit_claims_full_parent() {
    // Max fit (default): OverflowBox claims all of its loose parent space.
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderConstrainedOverflowBox::centered()))
            .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_layout();

    // Max fit: claimed size = constraints.biggest() = 200×200.
    assert_eq!(
        run.box_geometry(run.root()),
        Size::new(200.0, 200.0),
        "OverflowBoxFit::Max must claim all available space",
    );
}

// ============================================================================
// RenderSizedOverflowBox
// ============================================================================

fn harness_sized_overflow_box_child_lays_out_under_incoming_constraints() {
    // Key contract: child sees the PARENT constraints, not the requested size.
    // Under loose(200) the child (fixed 40×40 ColoredBox) stays at 40×40,
    // even though the box claims 80×60.
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderSizedOverflowBox::centered(80.0, 60.0)))
            .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_layout();

    assert_eq!(
        run.box_geometry(run.id("child")),
        Size::new(40.0, 40.0),
        "child must be laid out under incoming constraints, not the requested size",
    );
}

// ============================================================================
// RenderConstraintsTransformBox
// ============================================================================

fn harness_constraints_transform_box_reports_overflow_when_child_exceeds_own_size() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderConstraintsTransformBox::new(
            Alignment::CENTER,
            None,
            Clip::HardEdge,
        )))
        .child(box_node(RenderColoredBox::red(200.0, 200.0)).label("child")),
    )
    .with_constraints(BoxConstraints::new(0.0, 50.0, 0.0, 50.0))
    .run_layout();

    let node = run
        .owner()
        .render_object::<Mounted<RenderConstraintsTransformBox>>(run.root())
        .expect("root should be a RenderConstraintsTransformBox");
    let size = Size::new(50.0, 50.0);
    assert_eq!(
        flui_rendering::traits::RenderObject::<flui_rendering::protocol::BoxProtocol>::describe_approximate_paint_clip(node, 0, size),
        Some(Rect::from_origin_size(Point::ZERO, size)),
        "a 200x200 child inside a 50x50 box must be cut to it"
    );
}

// ============================================================================
// RenderRotatedBox
// ============================================================================

fn harness_rotated_box_odd_turns_swaps_axes() {
    // 1 quarter turn: child is constrained under flipped constraints (200h×200w),
    // then size is swapped: child 60×40 → parent reports 40×60.
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderRotatedBox::new(1)))
            .child(box_node(RenderColoredBox::red(60.0, 40.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_layout();

    // After 90°: width becomes height and vice versa.
    assert_eq!(
        run.box_geometry(run.root()),
        Size::new(40.0, 60.0),
        "1 quarter turn must swap child width↔height for the parent-reported size",
    );
}

// ============================================================================
// RenderFlow — paint-time transform layout
// ============================================================================

/// Translates child `i` by `i * step` along x. Mirrors
/// `flow_delegate.rs`'s `LinearFlowDelegate` test fixture.
#[derive(Debug)]
struct StepFlowDelegate {
    step: f64,
    opacity: flui_rendering::traits::PaintOpacity,
}

impl FlowDelegate for StepFlowDelegate {
    fn size(&self, constraints: BoxConstraints) -> Size {
        constraints.biggest()
    }

    fn constraints_for_child(&self, _index: usize, constraints: BoxConstraints) -> BoxConstraints {
        BoxConstraints::loose(constraints.biggest())
    }

    fn paint_children(&self, context: &mut FlowPaintingContext<'_, '_>) {
        for i in 0..context.child_count() {
            context.paint_child_with_opacity(
                i,
                Matrix4::translation(i as f64 * self.step, 0.0, 0.0),
                self.opacity,
            );
        }
    }

    fn should_relayout(&self, _old_delegate: &dyn FlowDelegate) -> bool {
        false
    }

    fn should_repaint(&self, _old_delegate: &dyn FlowDelegate) -> bool {
        true
    }
}

/// Paints child 0 with a degenerate (zero-scale, non-invertible) transform;
/// every other child gets an ordinary translation.
#[derive(Debug)]
struct DegenerateFlowDelegate;

#[derive(Debug, Clone)]
struct SemanticFlowDelegate {
    selected: Rc<Cell<usize>>,
    x: Rc<Cell<f64>>,
    notifier: Rc<flui_foundation::ChangeNotifier>,
}

impl FlowDelegate for SemanticFlowDelegate {
    fn size(&self, constraints: BoxConstraints) -> Size {
        constraints.biggest()
    }

    fn constraints_for_child(&self, _index: usize, constraints: BoxConstraints) -> BoxConstraints {
        BoxConstraints::loose(constraints.biggest())
    }

    fn paint_children(&self, context: &mut FlowPaintingContext<'_, '_>) {
        let transform = Matrix4::translation(self.x.get() * context.size().width / 40.0, 0.0, 0.0);
        if self.selected.get() < context.child_count() {
            context.paint_child(self.selected.get(), transform);
        } else {
            for index in (0..context.child_count()).rev() {
                context.paint_child(index, transform);
            }
        }
    }

    fn should_relayout(&self, _old_delegate: &dyn FlowDelegate) -> bool {
        false
    }
    fn should_repaint(&self, _old_delegate: &dyn FlowDelegate) -> bool {
        true
    }
    fn repaint(&self) -> Option<Rc<dyn flui_foundation::Listenable>> {
        Some(self.notifier.clone())
    }
}

fn semantic_flow(delegate: SemanticFlowDelegate) -> FrameRun {
    let child = |label| {
        let mut config = labelled(label);
        config.set_role(SemanticsRole::Button);
        config.add_action(
            flui_semantics::SemanticsAction::Click,
            SemanticsActionHandler::new(|_| {}),
        );
        annotated(RenderSemanticsAnnotations::from_configuration(config).with_container(true))
            .child(box_node(RenderColoredBox::red(40.0, 40.0)))
    };
    RenderTester::mount(
        box_node(RenderFlow::new(Rc::new(delegate)))
            .child(child("First flow child"))
            .child(child("Second flow child")),
    )
    .with_size(Size::new(40.0, 40.0))
    .with_semantics_enabled()
    .run_frame()
}

fn harness_flow_accessible_bounds_follow_clip_without_layout() {
    let delegate = SemanticFlowDelegate {
        selected: Rc::new(Cell::new(0)),
        x: Rc::new(Cell::new(20.0)),
        notifier: Rc::new(flui_foundation::ChangeNotifier::new()),
    };
    let mut run = semantic_flow(delegate);
    for clip in [Clip::HardEdge, Clip::None, Clip::AntiAlias, Clip::None] {
        let root = run.root();
        flui_rendering::testing::update_render_object::<RenderFlow>(
            run.owner_mut(),
            root,
            |flow| flow.set_clip_behavior(clip),
        );
        run.pump();
        let content = semantics_content(&run);
        let first = content
            .iter()
            .find(|entry| entry.0 == "First flow child")
            .expect("painted child");
        let width = if clip == Clip::None { 40.0 } else { 20.0 };
        assert_eq!(
            first.2,
            Rect::from_xywh(20.0, 0.0, width, 40.0),
            "clip={clip:?}"
        );
    }
}

/// A flow is hit where it painted its children, not where its delegate would
/// paint them now: a delegate that changed and notified hits at the old
/// transform until the repaint lands, then at the new one.
fn harness_flow_hits_where_it_painted_until_it_repaints() {
    let delegate = SemanticFlowDelegate {
        selected: Rc::new(Cell::new(0)),
        x: Rc::new(Cell::new(0.0)),
        notifier: Rc::new(flui_foundation::ChangeNotifier::new()),
    };
    let mut run = RenderTester::mount(
        box_node(RenderFlow::new(Rc::new(delegate.clone())))
            .child(box_node(RenderColoredBox::red(20.0, 40.0)).label("first"))
            .child(box_node(RenderColoredBox::blue(20.0, 40.0)).label("second")),
    )
    .with_size(Size::new(40.0, 40.0))
    .run_frame();
    let first = run.id("first");
    assert!(run.hit(5.0, 20.0).contains(&first), "painted at x = 0");
    assert!(!run.hit(25.0, 20.0).contains(&first));

    delegate.x.set(20.0);
    delegate.notifier.notify_listeners();
    assert!(
        run.hit(5.0, 20.0).contains(&first),
        "still on screen at x = 0 until the repaint"
    );

    run.pump();
    assert!(!run.hit(5.0, 20.0).contains(&first), "repainted at x = 20");
    assert!(run.hit(25.0, 20.0).contains(&first));
}

/// A repaint whose pass unwinds as it opens keeps the last presentation: the pass is
/// discarded, so its pixels stay on screen, hits keep reaching the children
/// where they show, the queue keeps the repaint, and the retry moves them.
fn harness_flow_keeps_hitting_its_last_presentation_after_a_pass_that_unwound() {
    let delegate = SemanticFlowDelegate {
        selected: Rc::new(Cell::new(0)),
        x: Rc::new(Cell::new(0.0)),
        notifier: Rc::new(flui_foundation::ChangeNotifier::new()),
    };
    let mut run = RenderTester::mount(
        box_node(RenderFlow::new(Rc::new(delegate.clone())))
            .child(box_node(RenderColoredBox::red(20.0, 40.0)).label("first"))
            .child(box_node(RenderColoredBox::blue(20.0, 40.0)).label("second")),
    )
    .with_size(Size::new(40.0, 40.0))
    .run_frame();
    let first = run.id("first");
    assert!(run.hit(5.0, 20.0).contains(&first), "painted at x = 0");

    delegate.x.set(20.0);
    let root = run.root();
    run.mark_needs_paint(root);
    let queued = run.owner().queued_for_paint();
    assert!(!queued.is_empty(), "precondition: the flow owes a repaint");
    flui_rendering::testing::unwind::unwinds_under(
        flui_rendering::testing::unwind::Trigger::SpanOpens("paint"),
        || run.try_pump(),
    );
    assert_eq!(run.owner().queued_for_paint(), queued, "the queue is kept");
    assert!(
        run.hit(5.0, 20.0).contains(&first),
        "the child still on screen is still hit"
    );
    assert!(!run.hit(25.0, 20.0).contains(&first));

    run.pump();
    assert!(
        run.hit(25.0, 20.0).contains(&first),
        "the retry repainted it"
    );
}

/// Paints child `i` at `(20 * i, 0)`; while `fail` is set it paints the first child at
/// `(20, 0)` and panics before the rest.
#[derive(Debug)]
struct FailingFlowDelegate {
    fail: Rc<Cell<bool>>,
}

impl FlowDelegate for FailingFlowDelegate {
    fn size(&self, constraints: BoxConstraints) -> Size {
        constraints.biggest()
    }

    fn constraints_for_child(&self, _index: usize, constraints: BoxConstraints) -> BoxConstraints {
        BoxConstraints::loose(constraints.biggest())
    }

    fn paint_children(&self, context: &mut FlowPaintingContext<'_, '_>) {
        if self.fail.get() {
            context.paint_child(0, Matrix4::translation(20.0, 0.0, 0.0));
            panic!("flow delegate paint failed");
        }
        for i in 0..context.child_count() {
            context.paint_child(i, Matrix4::translation(i as f64 * 20.0, 0.0, 0.0));
        }
    }

    fn should_relayout(&self, _old_delegate: &dyn FlowDelegate) -> bool {
        false
    }

    fn should_repaint(&self, _old_delegate: &dyn FlowDelegate) -> bool {
        true
    }
}

/// A flow whose delegate panics partway through its paint is filled with `error_fill`, and
/// none of its children is drawn or hit, the one the delegate placed before it panicked
/// included; once the delegate paints again the flow presents and hits its children where the
/// delegate puts them, as a repaint that never failed does.
fn harness_flow_whose_delegate_panics_is_a_hole_until_it_paints() {
    let fail = Rc::new(Cell::new(false));
    let mut run = RenderTester::mount(
        box_node(RenderFlow::new(Rc::new(FailingFlowDelegate {
            fail: Rc::clone(&fail),
        })))
        .child(box_node(RenderColoredBox::red(20.0, 40.0)).label("first"))
        .child(box_node(RenderColoredBox::blue(20.0, 40.0)).label("second")),
    )
    .with_size(Size::new(40.0, 40.0))
    .run_frame();
    let first = run.id("first");
    let second = run.id("second");
    assert!(
        run.hit(25.0, 20.0).contains(&second),
        "premise: painted at x = 20"
    );

    fail.set(true);
    let root = run.root();
    run.mark_needs_paint(root);
    run.try_pump()
        .expect("a delegate's paint panic is contained in the flow");
    let [panic] = run.paint_panics() else {
        panic!("one report, got {:?}", run.paint_panics());
    };
    assert_eq!(
        panic.payload_text.as_deref(),
        Some("flow delegate paint failed")
    );
    let drawn = run.draw_list();
    assert_eq!(
        drawn.rects_of(flui_rendering::error::error_fill()),
        [Rect::from_ltwh(0.0, 0.0, 40.0, 40.0)],
        "the flow's box is filled"
    );
    assert_eq!(
        drawn.rects().len(),
        1,
        "and no child is drawn: {:?}",
        drawn.rects()
    );
    let hit = run.hit(25.0, 20.0);
    assert!(
        !hit.contains(&first) && !hit.contains(&second),
        "no child is hit: {hit:?}"
    );

    fail.set(false);
    run.mark_needs_paint(root);
    run.pump();
    assert!(
        run.hit(5.0, 20.0).contains(&first),
        "the first child is back at x = 0"
    );
    assert!(
        run.hit(25.0, 20.0).contains(&second),
        "the second at x = 20"
    );
    assert_eq!(
        run.draw_list()
            .rects_of(flui_rendering::error::error_fill()),
        [],
        "no fill is left"
    );
}

fn harness_flow_only_announces_presented_children_after_repaint_and_replacement() {
    use flui_semantics::{ActionCall, SemanticsActionRequest};
    let delegate = SemanticFlowDelegate {
        selected: Rc::new(Cell::new(0)),
        x: Rc::new(Cell::new(0.0)),
        notifier: Rc::new(flui_foundation::ChangeNotifier::new()),
    };
    let mut run = semantic_flow(delegate.clone());
    let first = semantics_content(&run);
    assert_eq!(
        first
            .iter()
            .map(|entry| entry.0.as_str())
            .collect::<Vec<_>>(),
        ["First flow child"]
    );
    let stale = SemanticsActionRequest::new(first[0].1, ActionCall::click());
    delegate.selected.set(1);
    delegate.x.set(10.0);
    delegate.notifier.notify_listeners();
    run.pump();
    let second = semantics_content(&run);
    assert_eq!(
        second
            .iter()
            .map(|entry| entry.0.as_str())
            .collect::<Vec<_>>(),
        ["Second flow child"]
    );
    assert_eq!(second[0].2, Rect::from_xywh(10.0, 0.0, 30.0, 40.0));
    assert!(
        run.owner()
            .semantics_owner()
            .expect("semantics enabled")
            .resolve_action(stale)
            .is_err()
    );

    let root = run.root();
    flui_rendering::testing::update_render_object::<RenderFlow>(run.owner_mut(), root, |flow| {
        flow.set_delegate(Rc::new(SemanticFlowDelegate {
            selected: Rc::new(Cell::new(0)),
            x: Rc::new(Cell::new(5.0)),
            notifier: Rc::new(flui_foundation::ChangeNotifier::new()),
        }))
    });
    run.pump();
    let replaced = semantics_content(&run);
    assert_eq!(
        replaced
            .iter()
            .map(|entry| entry.0.as_str())
            .collect::<Vec<_>>(),
        ["First flow child"]
    );
    assert_eq!(replaced[0].2, Rect::from_xywh(5.0, 0.0, 35.0, 40.0));

    flui_rendering::testing::update_render_object::<RenderFlow>(run.owner_mut(), root, |flow| {
        flow.set_delegate(Rc::new(SemanticFlowDelegate {
            selected: Rc::new(Cell::new(usize::MAX)),
            x: Rc::new(Cell::new(0.0)),
            notifier: Rc::new(flui_foundation::ChangeNotifier::new()),
        }))
    });
    run.pump();
    assert_eq!(
        semantics_content(&run)
            .iter()
            .map(|entry| entry.0.as_str())
            .collect::<Vec<_>>(),
        ["First flow child", "Second flow child"],
        "logical reading order stays declarative even when paint order reverses"
    );
}

impl FlowDelegate for DegenerateFlowDelegate {
    fn size(&self, constraints: BoxConstraints) -> Size {
        constraints.biggest()
    }

    fn constraints_for_child(&self, _index: usize, constraints: BoxConstraints) -> BoxConstraints {
        BoxConstraints::loose(constraints.biggest())
    }

    fn paint_children(&self, context: &mut FlowPaintingContext<'_, '_>) {
        for i in 0..context.child_count() {
            let transform = if i == 0 {
                Matrix4::scaling(0.0, 0.0, 1.0)
            } else {
                Matrix4::translation(i as f64 * 50.0, 0.0, 0.0)
            };
            context.paint_child(i, transform);
        }
    }

    fn should_relayout(&self, _old_delegate: &dyn FlowDelegate) -> bool {
        false
    }

    fn should_repaint(&self, _old_delegate: &dyn FlowDelegate) -> bool {
        true
    }
}

fn harness_flow_child_opacity_reaches_compositing_and_input() {
    for alpha in [0.0, 0.234_567_89, 1.0] {
        for repaint_boundary in [false, true] {
            let child = box_node(RenderColoredBox::red(20.0, 20.0)).label("child");
            let child = if repaint_boundary {
                box_node(Mounted::new(RenderRepaintBoundary)).child(child)
            } else {
                child
            };
            let run = RenderTester::mount(
                box_node(RenderFlow::new(Rc::new(StepFlowDelegate {
                    step: 30.0,
                    opacity: flui_rendering::traits::PaintOpacity::new(alpha),
                })))
                .child(child),
            )
            .with_size(Size::new(100.0, 50.0))
            .run_frame();
            assert_eq!(
                run.paint().opacities(),
                (alpha > 0.0 && alpha < 1.0).then_some(alpha).as_slice()
            );
            assert_eq!(
                run.hit_first(5.0, 5.0),
                (alpha > 0.0).then(|| run.id("child"))
            );
            let painted = !run.draw_list().rects().is_empty();
            assert_eq!(
                painted,
                alpha > 0.0,
                "alpha={alpha}, boundary={repaint_boundary}"
            );
        }
    }
}

fn harness_flow_paints_children_in_delegate_order_under_per_child_transform_layers() {
    let run = RenderTester::mount(
        box_node(RenderFlow::new(Rc::new(StepFlowDelegate {
            step: 30.0,
            opacity: flui_rendering::traits::PaintOpacity::new(1.0),
        })))
        .child(box_node(RenderColoredBox::red(20.0, 20.0)).label("a"))
        .child(box_node(RenderColoredBox::green(20.0, 20.0)).label("b"))
        .child(box_node(RenderColoredBox::blue(20.0, 20.0)).label("c")),
    )
    .with_size(Size::new(200.0, 50.0))
    .run_frame();

    assert_eq!(
        run.draw_list().colors(),
        [Color::RED, Color::GREEN, Color::BLUE],
        "paint order must follow the delegate's paint_child call order"
    );

    // Each child must be wrapped in its OWN Transform layer — proof that
    // paint emits a per-child transform, not one shared node-level
    // transform (which `RenderObject::paint_effects().transform` already
    // supports and would show up as a single Transform layer regardless of
    // child count).
    let transform_layers = run
        .structure()
        .iter()
        .filter(|kind| **kind == "Transform")
        .count();
    assert_eq!(
        transform_layers,
        3,
        "expected one Transform layer per child (3), got structure: {:?}",
        run.structure(),
    );
}

fn harness_flow_degenerate_transform_is_never_hit_but_siblings_still_are() {
    let run = RenderTester::mount(
        box_node(RenderFlow::new(Rc::new(DegenerateFlowDelegate)))
            .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("zeroed"))
            .child(box_node(RenderColoredBox::green(40.0, 40.0)).label("normal")),
    )
    .with_size(Size::new(200.0, 100.0))
    .run_frame();

    // The zero-scale child collapses to a single point; no finite position
    // can hit it, and its inverse doesn't exist so `RenderFlow::hit_test`
    // must skip it outright rather than panicking or matching everything.
    assert_eq!(run.hit(0.0, 0.0), [] as [flui_foundation::RenderId; 0]);
    assert_eq!(run.hit(10.0, 10.0), [] as [flui_foundation::RenderId; 0]);
    // The sibling at a real translation is unaffected by child 0's
    // degenerate transform.
    assert_eq!(run.hit_first(70.0, 20.0), Some(run.id("normal")));
}

// ============================================================================
// RenderTable
// ============================================================================

/// Tight width (forces `_computeColumnWidths`' pass 2 to grow the Flex column
/// to fill the remainder), loose height (so the table's own height comes from
/// content, not the incoming constraints).
fn table_tight_width_loose_height(width: f64, max_height: f64) -> BoxConstraints {
    BoxConstraints::new(width, width, 0.0, max_height)
}

fn harness_table_grid_lays_out_each_cell_at_its_exact_offset_and_size() {
    // 2 columns: Fixed(50) + Flex(1.0, the default) under a tight 200px
    // width -> column widths resolve to [50, 150] (pass 2 grows the flex
    // column to fill the 150px remainder). Row heights are each row's
    // tallest cell: row 0 = max(20, 30) = 30; row 1 = max(15, 10) = 15.
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderTable::new([
            TrackSize::Fixed(50.0),
            TrackSize::Flex(1.0),
        ])))
        .child(box_node(RenderColoredBox::red(50.0, 20.0)).label("a"))
        .child(box_node(RenderColoredBox::green(150.0, 30.0)).label("b"))
        .child(box_node(RenderColoredBox::blue(50.0, 15.0)).label("c"))
        .child(box_node(RenderColoredBox::red(150.0, 10.0)).label("d")),
    )
    .with_constraints(table_tight_width_loose_height(200.0, 800.0))
    .run_frame();

    assert_eq!(
        run.box_geometry(run.root()),
        Size::new(200.0, 45.0),
        "table size must be the sum of resolved column widths (200) and row heights (30+15)",
    );

    assert_eq!(run.offset(run.id("a")), Offset::new(0.0, 0.0));
    assert_eq!(run.box_geometry(run.id("a")), Size::new(50.0, 20.0));

    assert_eq!(run.offset(run.id("b")), Offset::new(50.0, 0.0));
    assert_eq!(run.box_geometry(run.id("b")), Size::new(150.0, 30.0));

    assert_eq!(run.offset(run.id("c")), Offset::new(0.0, 30.0));
    assert_eq!(run.box_geometry(run.id("c")), Size::new(50.0, 15.0));

    assert_eq!(run.offset(run.id("d")), Offset::new(50.0, 30.0));
    assert_eq!(run.box_geometry(run.id("d")), Size::new(150.0, 10.0));

    assert_descendant_properties(
        &run.render_snapshot(),
        "RenderTable",
        &["column_count", "vertical_alignment"],
    );
}

fn harness_table_paints_row_decoration_then_children_then_border_in_order() {
    // 1 row x 2 columns, uniform border (so the outer edge is one DrawDRRect)
    // plus a solid `vertical_inside` (so there's exactly one interior line —
    // no `horizontal_inside` line since there's only 1 row).
    let border = TableBorder::all(BorderSide::new(Color::BLUE, 2.0, BorderStyle::Solid));
    let run = RenderTester::mount(
        box_node(Mounted::new(
            RenderTable::new(vec![TrackSize::Flex(1.0); 2])
                .with_row_decorations(vec![Some(BoxDecoration::with_color(Color::RED))])
                .with_border(Some(border)),
        ))
        .child(box_node(RenderColoredBox::green(20.0, 10.0)).label("a"))
        .child(box_node(RenderColoredBox::green(20.0, 10.0)).label("b")),
    )
    .with_constraints(loose(200.0))
    .run_frame();

    let commands = run.draw_list();
    // No run of the table clips or saves, so none is spliced inside a scope
    // of its own: a scope around a run that changes no replay state changes
    // nothing. The list is the row decoration, cell "a", cell "b", the
    // `vertical_inside` interior line and the uniform outer border, and nothing else.
    let ops: Vec<&DrawOp> = commands.iter().map(|command| &command.op).collect();
    assert!(
        matches!(
            ops[..],
            [
                DrawOp::Rect { .. },
                DrawOp::Rect { .. },
                DrawOp::Rect { .. },
                DrawOp::Line { .. },
                DrawOp::DRRect { .. },
            ]
        ),
        "paint order must be decoration -> children -> border, with no scope around a run \
         that only draws; commands:\n{commands:#?}"
    );
    let colors = commands.colors();
    assert_eq!(
        (&colors[..3], colors[4]),
        (&[Color::RED, Color::GREEN, Color::GREEN][..], Color::BLUE),
        "{commands:#?}"
    );
}

/// A border and a row decoration take no room: changing them repaints and lays nothing out.
fn harness_table_paints_a_new_border_and_decoration_without_a_layout() {
    let table = || RenderTable::new([TrackSize::Flex(1.0)]);
    let border = TableBorder::all(BorderSide::new(Color::BLUE, 2.0, BorderStyle::Solid));
    let red = BoxDecoration::with_color(Color::RED);
    for mut next in [
        table().with_border(Some(border)),
        table().with_row_decorations(vec![Some(red)]),
        table().with_rows_around(true, false),
        table().with_rows_around(false, true),
    ] {
        let impact = Mounted::new(table()).update(&mut next);
        assert_eq!(impact, RenderUpdateImpact::PAINT, "{next:?}");
    }
}

/// A row of a larger table is a node of its own under any parent, and so is each of its cells.
fn harness_table_with_a_row_index_is_a_row_of_nodes() {
    let row = |index| RenderTable::new([TrackSize::Flex(1.0)]).with_row_index(index);
    let third = std::num::NonZeroUsize::new(3);
    let told = |row: &Mounted<RenderTable>| {
        let mut config = SemanticsConfiguration::new();
        flui_rendering::RenderObject::<flui_rendering::protocol::BoxProtocol>::describe_semantics_configuration(row, &mut config);
        config
    };
    let mut shown = Mounted::new(row(None));
    assert!(!told(&shown).is_semantics_boundary());

    let impact = shown.update(&mut row(third));
    assert_eq!(impact, RenderUpdateImpact::SEMANTICS);
    assert_eq!(shown.update(&mut row(third)), RenderUpdateImpact::NONE);
    let config = told(&shown);
    assert_eq!(config.role(), SemanticsRole::Row);
    assert_eq!(config.row_index(), third);
    assert!(config.is_semantics_boundary() && config.explicit_child_nodes());

    let impact = shown.update(&mut row(None));
    assert_eq!(impact, RenderUpdateImpact::SEMANTICS);
    let config = told(&shown);
    assert_eq!(config.row_index(), None);
    assert!(!config.is_semantics_boundary());
}

/// Until something else is declared, the set that a lazy sliver announces is all its items, under
/// the label it was given.
fn harness_sliver_lists_announce_all_their_items() {
    macro_rules! announces {
        ($sliver:expr) => {{
            let mut sliver = $sliver;
            let label = std::sync::Arc::from("Orders");
            for impact in [RenderUpdateImpact::SEMANTICS, RenderUpdateImpact::NONE] {
                assert_eq!(sliver.set_collection_label(Some(&label)), impact);
            }
            let mut config = SemanticsConfiguration::new();
            sliver.describe_semantics_configuration(&mut config);
            let collection = config.collection().expect("a set");
            assert_eq!(
                (config.label(), collection.count()),
                (Some("Orders"), Some(7))
            );

            for impact in [RenderUpdateImpact::SEMANTICS, RenderUpdateImpact::NONE] {
                assert_eq!(sliver.set_semantic_set(None), impact);
            }
            let mut config = SemanticsConfiguration::new();
            sliver.describe_semantics_configuration(&mut config);
            assert_eq!((config.label(), config.collection()), (None, None));
            // Nobody is told the name of what is no set, until it is one again.
            let label = std::sync::Arc::from("Invoices");
            assert_eq!(
                sliver.set_collection_label(Some(&label)),
                RenderUpdateImpact::NONE
            );
            assert_eq!(
                sliver.set_semantic_set(Some(SetSize::Known(9))),
                RenderUpdateImpact::SEMANTICS
            );
            let mut config = SemanticsConfiguration::new();
            sliver.describe_semantics_configuration(&mut config);
            assert_eq!(config.label(), Some("Invoices"));
        }};
    }
    use flui_rendering::traits::RenderSliver as _;

    announces!(RenderSliverList::new(7, 50.0));
    announces!(RenderSliverFixedExtentList::new(50.0, 7));
    announces!(RenderSliverVariedExtentList::new(
        Rc::new(varied_extent::Extents::fixed(50.0)),
        7,
    ));
    announces!(RenderSliverGrid::new(
        SliverGridDelegateWithFixedCrossAxisCount::new(6),
        7,
    ));
    announces!(RenderSliverCarousel::new(
        CarouselConfig::new(
            CarouselLayout::uncontained(50.0).expect("a positive extent"),
            0.0,
        ),
        7,
        CarouselItemFrames::new(),
    ));
    announces!(RenderTreeSliver::new(
        tree_sliver::Tree::flat(7, 50.0).revision(),
        TreeIndentation::STANDARD,
    ));
}

/// A table whose rows go on in another one draws the line between two rows on that edge.
fn harness_table_draws_the_line_it_shares_with_another() {
    let side = |color| BorderSide::new(color, 2.0, BorderStyle::Solid);
    let border = TableBorder::symmetric(side(Color::BLUE), side(Color::RED));
    for (above, below, expected) in [
        (false, false, &[10.0][..]),
        (true, false, &[0.0, 10.0]),
        (false, true, &[10.0, 20.0]),
        (true, true, &[0.0, 10.0, 20.0]),
    ] {
        let table = RenderTable::new([TrackSize::Flex(1.0)])
            .with_border(Some(border))
            .with_rows_around(above, below);
        let run = RenderTester::mount(
            box_node(Mounted::new(table))
                .child(box_node(RenderColoredBox::green(20.0, 10.0)))
                .child(box_node(RenderColoredBox::green(20.0, 10.0))),
        )
        .with_constraints(loose(200.0))
        .run_frame();
        let mut lines = Vec::new();
        for command in &run.draw_list() {
            if let DrawOp::Line { p1, p2, .. } = &command.op {
                assert_eq!(p1.y, p2.y);
                lines.push(p1.y);
            }
        }
        assert_eq!(lines, expected, "above {above}, below {below}");
    }
}

/// `max_lines` of zero is no limit, so setting it again changes nothing.
fn harness_paragraph_max_lines_of_zero_changes_nothing() {
    let mut paragraph = RenderParagraph::new(TextSpan::new("text"), TextDirection::Ltr);
    assert_eq!(
        paragraph.set_max_lines(Some(0)),
        flui_rendering::RenderUpdateImpact::NONE
    );
    assert_ne!(
        paragraph.set_max_lines(Some(2)),
        flui_rendering::RenderUpdateImpact::NONE
    );
    assert_ne!(
        paragraph.set_max_lines(Some(0)),
        flui_rendering::RenderUpdateImpact::NONE
    );
}

/// A quarter turn keeps rectangles upright to the last bit, which the engine asks for before it
/// snaps a clip to the pixel grid.
fn harness_rotated_box_paints_through_an_exact_quarter_turn() {
    for turns in 1..4 {
        let run = RenderTester::mount(
            box_node(Mounted::new(RenderRotatedBox::new(turns)))
                .child(box_node(RenderColoredBox::red(60.0, 40.0))),
        )
        .with_constraints(loose(200.0))
        .run_frame();
        let matrix = run
            .layer_tree()
            .and_then(flui_rendering::testing::inspect::first_transform_matrix)
            .expect("a turned child is painted through a transform");
        let linear = [matrix.m[0], matrix.m[1], matrix.m[4], matrix.m[5]];
        assert!(
            linear.iter().all(|part| [-1.0, 0.0, 1.0].contains(part)),
            "{turns} turns: {linear:?}"
        );
    }
}

/// A fraction of zero gives the child nothing whatever the box is, so it asks for no room on its
/// axis: the intrinsic width is 0, not the infinity a division by the factor answers.
fn harness_fractionally_sized_box_with_a_zero_factor_asks_for_no_room() {
    for with_child in [true, false] {
        let mut fraction = box_node(Mounted::new(
            RenderFractionallySizedBox::new()
                .with_width_factor(FractionFactor::ZERO)
                .with_height_factor(FractionFactor::ZERO),
        ));
        if with_child {
            fraction = fraction.child(box_node(RenderColoredBox::red(40.0, 30.0)));
        }
        let mut run = RenderTester::mount(fraction)
            .with_constraints(loose(200.0))
            .run_layout();
        let root = run.root();

        for extent in [100.0, f64::INFINITY] {
            assert_eq!(
                [
                    run.min_intrinsic_width(root, extent),
                    run.max_intrinsic_width(root, extent),
                    run.min_intrinsic_height(root, extent),
                    run.max_intrinsic_height(root, extent),
                ],
                [0.0; 4],
                "with a child: {with_child}, asked at {extent}"
            );
        }
    }
}

fn harness_table_baseline_alignment_lines_up_cells_on_their_shared_baseline() {
    // Both cells opt into `Baseline` alignment; the table-wide baseline
    // (`before_baseline`) is the max reported baseline in the row (30, from
    // "tall"). "short" (baseline 10) must be pushed down by 30 - 10 = 20 so
    // its own baseline coincides with "tall"'s at y=30 from the row top.
    let run = RenderTester::mount(
        box_node(Mounted::new(
            RenderTable::new(vec![TrackSize::Flex(1.0); 2])
                .with_text_baseline(Some(TextBaseline::Alphabetic)),
        ))
        .child(
            box_node(Mounted::new(RenderBaseline::new(
                TextBaseline::Alphabetic,
                30.0,
            )))
            .child(box_node(RenderColoredBox::red(20.0, 10.0)))
            .with_table_parent_data(
                TableCellParentData::new().with_alignment(TableCellVerticalAlignment::Baseline),
            )
            .label("tall"),
        )
        .child(
            box_node(Mounted::new(RenderBaseline::new(
                TextBaseline::Alphabetic,
                10.0,
            )))
            .child(box_node(RenderColoredBox::green(20.0, 5.0)))
            .with_table_parent_data(
                TableCellParentData::new().with_alignment(TableCellVerticalAlignment::Baseline),
            )
            .label("short"),
        ),
    )
    .with_constraints(loose(200.0))
    .run_frame();

    assert_eq!(run.offset(run.id("tall")).dy, 0.0);
    assert_eq!(run.offset(run.id("short")).dy, 20.0);
    assert_eq!(
        run.box_geometry(run.root()).height,
        30.0,
        "row height must be the table-wide baseline distance (30) since \
         after_baseline is 0 for both cells",
    );
}

// ============================================================================
// RenderAnimatedSize
// ============================================================================
//
// Every test below owns the `SizeMotion` (as the `AnimatedSize` view would),
// registered with its own `Vsync`, and drives it across frames with
// `VsyncDriver::tick_all` at deterministic virtual times, with no `thread::sleep`.
// The first tick of a run anchors its epoch. `run.pump()` only re-runs the
// render pipeline; it does not itself advance the run, so a
// value-listener-driven `mark_needs_layout` (buffered by `attach`) is drained
// on the very next `pump()`/`run_frame()` after a tick.

/// A size owner and the driver and clock that drive it.
fn animated_size_motion() -> (SizeMotion, VsyncDriver, MotionClock) {
    let driver = VsyncDriver::new();
    let size = SizeMotion::new(Some(driver.vsync()));
    (size, driver, MotionClock::new())
}

/// A linear run of 100 ms.
fn linear_run() -> MotionSpec {
    MotionSpec::Curve {
        duration: Duration::from_millis(100),
        curve: SharedCurve::new(curves::LINEAR),
    }
}

fn tick_size(driver: &VsyncDriver, clock: &mut MotionClock, millis: u64) {
    driver.tick_all(&clock.frame(Duration::from_millis(millis)));
}

fn assert_size_approx(actual: Size, expected: Size, eps: f64, what: &str) {
    assert!(
        (actual.width - expected.width).abs() < eps
            && (actual.height - expected.height).abs() < eps,
        "{what}: expected ~{expected:?} (±{eps}), got {actual:?}",
    );
}

fn harness_render_animated_size_interpolates_over_several_frames_not_snap() {
    let (size, driver, mut clock) = animated_size_motion();
    let ro = Mounted::new(RenderAnimatedSize::new(size.handle(), linear_run()));

    let mut run = RenderTester::mount(
        box_node(ro)
            .label("root")
            .child(box_node(RenderColoredBox::red(10.0, 10.0)).label("child")),
    )
    .run_frame();
    assert_eq!(run.box_geometry(run.root()), Size::new(10.0, 10.0));

    // Grow the child: Stable -> Changed, a run from the shown 10 toward 50.
    run.update::<RenderColoredBox>(run.id("child"), |b| {
        assert_eq!(
            b.set_preferred_size(Size::new(50.0, 50.0)),
            flui_rendering::RenderUpdateImpact::LAYOUT
        );
    });
    run.pump();
    assert_eq!(
        run.box_geometry(run.root()),
        Size::new(10.0, 10.0),
        "the retarget frame itself reports t=0 (still the begin size) — no snap to end",
    );

    // Tick the run to known fractions of the 100ms run and confirm the
    // reported size actually interpolates, not just holds or jumps straight
    // to the target. A linear run from rest starts and arrives with zero
    // velocity (the `flui_animation::MotionSpec` curve segment), which for a
    // linear curve is smoothstep: 10 + 40 * (3t^2 - 2t^3).
    tick_size(&driver, &mut clock, 0);
    tick_size(&driver, &mut clock, 25); // 25ms of 100ms => t=0.25
    run.pump();
    assert_size_approx(
        run.box_geometry(run.root()),
        Size::new(16.25, 16.25), // 10 + 40 * 0.15625
        0.5,
        "t=0.25",
    );

    tick_size(&driver, &mut clock, 50); // t=0.5
    run.pump();
    assert_size_approx(
        run.box_geometry(run.root()),
        Size::new(30.0, 30.0),
        0.5,
        "t=0.5",
    );

    tick_size(&driver, &mut clock, 75); // t=0.75
    run.pump();
    assert_size_approx(
        run.box_geometry(run.root()),
        Size::new(43.75, 43.75),
        0.5,
        "t=0.75",
    );

    tick_size(&driver, &mut clock, 100); // t=1.0, run completes
    run.pump();
    assert_eq!(
        run.box_geometry(run.root()),
        Size::new(50.0, 50.0),
        "a completed run must land exactly on the target size",
    );
}

fn harness_render_animated_size_retarget_mid_flight_has_no_discontinuous_jump() {
    let (size, driver, mut clock) = animated_size_motion();
    let ro = Mounted::new(RenderAnimatedSize::new(size.handle(), linear_run()));

    let mut run = RenderTester::mount(
        box_node(ro)
            .label("root")
            .child(box_node(RenderColoredBox::red(10.0, 10.0)).label("child")),
    )
    .run_frame();

    // First retarget: 10 -> 50, let it run to t=0.5 and settle into `Stable`
    // (the child's size holds steady for one frame, so the ORIGINAL
    // interpolation span is left running rather than being touched).
    run.update::<RenderColoredBox>(run.id("child"), |b| {
        assert_eq!(
            b.set_preferred_size(Size::new(50.0, 50.0)),
            flui_rendering::RenderUpdateImpact::LAYOUT
        );
    });
    run.pump();
    tick_size(&driver, &mut clock, 0);
    tick_size(&driver, &mut clock, 50); // t=0.5 of the 10->50 span
    run.pump();
    let mid_flight_size = run.box_geometry(run.root());
    assert_size_approx(
        mid_flight_size,
        Size::new(30.0, 30.0),
        0.5,
        "midpoint of the first span",
    );

    // Second retarget while STILL mid-flight (the 10->50 run has not reached
    // t=1.0): begin must be the CURRENT committed value (continuous), not a
    // jump to the child, which is for one that changes in the very next layout
    // (`..._follows_a_child_that_animates_itself`).
    run.update::<RenderColoredBox>(run.id("child"), |b| {
        assert_eq!(
            b.set_preferred_size(Size::new(90.0, 90.0)),
            flui_rendering::RenderUpdateImpact::LAYOUT
        );
    });
    run.pump();
    let retarget_frame_size = run.box_geometry(run.root());

    assert_eq!(
        retarget_frame_size, mid_flight_size,
        "retargeting mid-flight must begin exactly at the last committed \
         size — no discontinuous jump on the retarget frame itself",
    );
}

/// A completion hook that releases the size's owner leaves the render object
/// showing the last size, with the registration withdrawn; a later resize
/// finds no owner and neither panics nor moves.
fn harness_render_animated_size_survives_its_owner_released_on_completion() {
    let (size, driver, mut clock) = animated_size_motion();
    let handle = size.handle();
    let owner = Rc::new(std::cell::RefCell::new(Some(size)));
    let completions = Rc::new(Cell::new(0));
    {
        let release = Rc::clone(&owner);
        let completions = Rc::clone(&completions);
        owner
            .borrow_mut()
            .as_mut()
            .expect("owner present")
            .set_on_complete(Some(Rc::new(move || {
                completions.set(completions.get() + 1);
                let released = release.borrow_mut().take();
                drop(released);
            })));
    }
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderAnimatedSize::new(handle, linear_run())))
            .label("root")
            .child(box_node(RenderColoredBox::red(10.0, 10.0)).label("child")),
    )
    .run_frame();
    run.update::<RenderColoredBox>(run.id("child"), |b| {
        let _ = b.set_preferred_size(Size::new(50.0, 50.0));
    });
    run.pump();
    tick_size(&driver, &mut clock, 0);
    tick_size(&driver, &mut clock, 100);
    assert_eq!(completions.get(), 1, "the run completed once");
    assert!(owner.borrow().is_none(), "the hook released the owner");
    assert!(
        driver.vsync().is_empty(),
        "releasing the owner withdrew its seat"
    );
    run.pump();
    assert_eq!(run.box_geometry(run.root()), Size::new(50.0, 50.0));

    run.update::<RenderColoredBox>(run.id("child"), |b| {
        let _ = b.set_preferred_size(Size::new(70.0, 70.0));
    });
    run.pump();
    assert_eq!(
        run.box_geometry(run.root()),
        Size::new(50.0, 50.0),
        "without an owner the last shown size stays"
    );
    run.pump_idle_frames(2);
}

/// Releasing the owner mid-resize freezes the shown size; dry layout reports
/// that frozen size, as real layout does, not the child's.
fn harness_render_animated_size_dry_layout_after_mid_flight_release() {
    let (size, driver, mut clock) = animated_size_motion();
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderAnimatedSize::new(
            size.handle(),
            linear_run(),
        )))
        .label("root")
        .child(box_node(RenderColoredBox::red(10.0, 10.0)).label("child")),
    )
    .run_frame();
    run.update::<RenderColoredBox>(run.id("child"), |b| {
        let _ = b.set_preferred_size(Size::new(50.0, 50.0));
    });
    run.pump();
    tick_size(&driver, &mut clock, 0);
    tick_size(&driver, &mut clock, 50);
    run.pump();
    drop(size);
    run.pump();
    let shown = run.box_geometry(run.root());
    assert_size_approx(shown, Size::new(30.0, 30.0), 0.5, "frozen mid-flight");
    let constraints = BoxConstraints::loose(Size::new(200.0, 200.0));
    assert_eq!(
        run.dry_layout(run.root(), constraints),
        shown,
        "dry layout agrees with the frozen size real layout shows"
    );
}

/// A childless box at rest does not keep itself busy: settled frames are
/// idle instead of re-snapping, re-marking layout and requesting frames.
fn harness_render_animated_size_rests_without_a_frame_loop() {
    let (size, _driver, _clock) = animated_size_motion();
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderAnimatedSize::new(
            size.handle(),
            linear_run(),
        )))
        .label("root"),
    )
    .run_frame();
    run.pump_idle_frames(3);
}

/// A curve that panics once when evaluated.
struct ArmedCurve(Arc<std::sync::atomic::AtomicBool>);

impl flui_animation::Curve for ArmedCurve {
    fn transform(&self, t: f64) -> f64 {
        assert!(
            !self.0.swap(false, std::sync::atomic::Ordering::SeqCst),
            "armed curve"
        );
        t
    }
}

/// A one-second motion along a curve that panics the first time it is armed.
fn armed_motion() -> (MotionSpec, Arc<std::sync::atomic::AtomicBool>) {
    let armed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let motion = MotionSpec::Curve {
        duration: Duration::from_secs(1),
        curve: SharedCurve::new(ArmedCurve(Arc::clone(&armed))),
    };
    (motion, armed)
}

/// Mounts a box whose 10 -> 50 resize is a quarter through its linear run.
fn animated_size_mid_flight() -> (SizeMotion, VsyncDriver, MotionClock, FrameRun) {
    let (size, driver, mut clock) = animated_size_motion();
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderAnimatedSize::new(
            size.handle(),
            linear_run(),
        )))
        .label("root")
        .child(box_node(RenderColoredBox::red(10.0, 10.0)).label("child")),
    )
    .run_frame();
    run.update::<RenderColoredBox>(run.id("child"), |b| {
        let _ = b.set_preferred_size(Size::new(50.0, 50.0));
    });
    run.pump();
    tick_size(&driver, &mut clock, 0);
    tick_size(&driver, &mut clock, 25);
    run.pump();
    (size, driver, clock, run)
}

/// Pumps a frame whose resize is refused by a panic of the curve, which leaves the frame once every
/// proposal of its layout was heard.
fn pump_refused_resize(run: &mut FrameRun) {
    let failed = flui_foundation::panic::catch(|| run.pump());
    assert!(failed.is_err(), "the authored curve refused the resize");
}

/// Gives the box another motion, as a rebuild does.
fn give_motion(run: &mut FrameRun, size: &SizeMotion, motion: MotionSpec) {
    let root = run.root();
    let mut next = RenderAnimatedSize::new(size.handle(), motion);
    flui_rendering::testing::update_render_object::<Mounted<RenderAnimatedSize>>(
        run.owner_mut(),
        root,
        |shown| shown.update(&mut next),
    );
}

/// A box whose motion takes no time follows its child in the frame of the change, answers a question
/// about its size alike, and animates again once it is given a motion that takes some.
fn harness_render_animated_size_follows_at_once_until_its_motion_takes_time() {
    let (size, driver, mut clock) = animated_size_motion();
    let at_once = MotionSpec::Curve {
        duration: Duration::ZERO,
        curve: SharedCurve::new(curves::LINEAR),
    };
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderAnimatedSize::new(
            size.handle(),
            at_once,
        )))
        .label("root")
        .child(box_node(RenderColoredBox::red(10.0, 10.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    let root = run.root();
    let grow = |run: &mut FrameRun, extent: f64| {
        run.update::<RenderColoredBox>(run.id("child"), |b| {
            let _ = b.set_preferred_size(Size::new(extent, extent));
        });
        run.pump();
        run.box_geometry(root)
    };

    assert_eq!(grow(&mut run, 50.0), Size::new(50.0, 50.0));
    assert_eq!(run.dry_layout(root, loose(200.0)), Size::new(50.0, 50.0));
    // The size lands after the layout, and its tick is the last.
    run.pump();
    run.pump_idle_frames(2);
    assert!(!driver.vsync().has_running(), "nothing runs");

    give_motion(&mut run, &size, linear_run());
    run.pump();
    assert_eq!(run.box_geometry(root), Size::new(50.0, 50.0));
    assert_eq!(
        grow(&mut run, 90.0),
        Size::new(50.0, 50.0),
        "the resize begins from the size shown"
    );
    tick_size(&driver, &mut clock, 0);
    tick_size(&driver, &mut clock, 50);
    run.pump();
    assert_size_approx(
        run.box_geometry(root),
        Size::new(70.0, 70.0),
        0.5,
        "halfway from 50 to 90",
    );
}

/// A child that changes in one layout after another is animated by somebody else: the box has its size
/// at once, without a motion of its own, for as long as that lasts, and once the child has rested it
/// animates the next change again.
fn harness_render_animated_size_follows_a_child_that_animates_itself() {
    // At the ninth frame running a node that asks for its own layouts is heard no more; these are not
    // asked for by the box.
    for frames in [3_u32, 9, 18] {
        let (size, driver, mut clock) = animated_size_motion();
        let mut run = RenderTester::mount(
            box_node(Mounted::new(RenderAnimatedSize::new(
                size.handle(),
                linear_run(),
            )))
            .label("root")
            .child(box_node(RenderColoredBox::red(10.0, 10.0)).label("child")),
        )
        .with_constraints(loose(200.0))
        .run_frame();
        let grow = |run: &mut FrameRun, extent: f64| {
            run.update::<RenderColoredBox>(run.id("child"), |b| {
                let _ = b.set_preferred_size(Size::new(extent, extent));
            });
            run.pump();
            run.box_geometry(run.root())
        };

        assert_eq!(grow(&mut run, 11.0), Size::new(10.0, 10.0));
        assert!(driver.vsync().has_running(), "the first change is animated");
        for frame in 1..frames {
            let extent = 11.0 + f64::from(frame);
            assert_eq!(
                grow(&mut run, extent),
                Size::new(extent, extent),
                "frame {frame} of {frames}"
            );
            assert!(!driver.vsync().has_running(), "frame {frame} of {frames}");
        }

        // The child rests.
        run.pump();
        run.pump();
        run.pump_idle_frames(2);
        let shown = run.box_geometry(run.root());
        assert_eq!(
            grow(&mut run, 100.0),
            shown,
            "{frames}: it begins where it is"
        );
        tick_size(&driver, &mut clock, 0);
        tick_size(&driver, &mut clock, 50);
        run.pump();
        assert_size_approx(
            run.box_geometry(run.root()),
            Size::new(
                f64::midpoint(shown.width, 100.0),
                f64::midpoint(shown.height, 100.0),
            ),
            0.5,
            "halfway of the next change",
        );
    }
}

/// A box whose motion changes its registry goes by the new one at its next resize, updated or not.
fn harness_render_animated_size_goes_by_the_registry_its_motion_has() {
    let (mut size, driver, _) = animated_size_motion();
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderAnimatedSize::new(
            size.handle(),
            linear_run(),
        )))
        .label("root")
        .child(box_node(RenderColoredBox::red(10.0, 10.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    let mut resized = |extent: f64| {
        run.update::<RenderColoredBox>(run.id("child"), |child| {
            let _ = child.set_preferred_size(Size::new(extent, extent));
        });
        run.pump();
        let shown = run.box_geometry(run.root()).width;
        run.pump();
        shown
    };
    size.rebind(None).expect("nothing is registered");
    assert_eq!(resized(30.0), 30.0, "without a registry it lands at once");
    size.rebind(Some(driver.vsync())).expect("a seat is free");
    assert_eq!(resized(60.0), 30.0, "with one it is on its way");
    assert!(driver.vsync().has_running());
}

/// A curve that panics while the owner is taken out for a motion change
/// leaves the owner in place: the next resize still animates.
fn harness_render_animated_size_keeps_its_owner_through_a_curve_panic() {
    let (size, driver, mut clock, mut run) = animated_size_mid_flight();
    let (motion, armed) = armed_motion();
    armed.store(true, std::sync::atomic::Ordering::SeqCst);
    give_motion(&mut run, &size, motion);
    pump_refused_resize(&mut run);
    assert!(
        !armed.load(std::sync::atomic::Ordering::SeqCst),
        "the resize evaluated the armed curve"
    );
    tick_size(&driver, &mut clock, 1_000);
    run.pump();
    let rested = run.box_geometry(run.root());
    run.update::<RenderColoredBox>(run.id("child"), |b| {
        let _ = b.set_preferred_size(Size::new(90.0, 90.0));
    });
    run.pump();
    // The run continues the value's clock from its last frame at 1 s.
    tick_size(&driver, &mut clock, 1_050);
    run.pump();
    let moving = run.box_geometry(run.root());
    assert!(
        moving.width > rested.width && moving.width < 90.0,
        "the next resize animates from {rested:?}, got {moving:?}"
    );
}

/// A motion change refused by a panicking curve is not recorded as applied:
/// the box asks for it again in the next frame.
fn harness_render_animated_size_retries_a_refused_motion() {
    let (size, driver, mut clock, mut run) = animated_size_mid_flight();
    let (motion, armed) = armed_motion();
    armed.store(true, std::sync::atomic::Ordering::SeqCst);
    give_motion(&mut run, &size, motion);
    pump_refused_resize(&mut run);
    run.pump();
    tick_size(&driver, &mut clock, 200);
    assert!(
        driver.vsync().has_running(),
        "the one-second motion replaced the 100 ms run"
    );
}

/// A curve that panics while a resize is admitted leaves the box ready to
/// ask for that resize again instead of believing it already did.
fn harness_render_animated_size_retries_a_resize_whose_curve_panicked() {
    let (motion, armed) = armed_motion();
    let driver = VsyncDriver::new();
    let mut clock = MotionClock::new();
    let size = SizeMotion::new(Some(driver.vsync()));
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderAnimatedSize::new(size.handle(), motion)))
            .label("root")
            .child(box_node(RenderColoredBox::red(10.0, 10.0)).label("child")),
    )
    .run_frame();
    armed.store(true, std::sync::atomic::Ordering::SeqCst);
    run.update::<RenderColoredBox>(run.id("child"), |b| {
        let _ = b.set_preferred_size(Size::new(50.0, 50.0));
    });
    pump_refused_resize(&mut run);
    assert!(
        !armed.load(std::sync::atomic::Ordering::SeqCst),
        "admitting the resize evaluated the armed curve"
    );
    run.pump();
    tick_size(&driver, &mut clock, 0);
    tick_size(&driver, &mut clock, 500);
    run.pump();
    let shown = run.box_geometry(run.root());
    assert!(
        shown.width > 10.0 && shown.width < 50.0,
        "the resize runs after the contained panic, got {shown:?}"
    );
}

// ============================================================================
// RenderSliverPersistentHeader family
// ============================================================================
//
// The shrink and float rows read `paint_extent`, `effective_scroll_offset`
// and `max_scroll_obstruction_extent`, none of which depend on
// `constraints.overlap` at the offsets used here. The stretch row scrolls the
// viewport to a negative offset, whose over-scroll reaches the header as
// `overlap`.

struct ObservedViewportOffset {
    position: flui_rendering::view::FixedViewportOffset,
    source: Rc<ViewportCallbacks>,
}

#[derive(Default)]
struct ViewportCallbacks {
    callbacks: std::cell::RefCell<Vec<Rc<dyn Fn()>>>,
    fail_remove: Cell<bool>,
    fail_add: Cell<bool>,
    fail_drop: Cell<bool>,
}

impl std::fmt::Debug for ObservedViewportOffset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ObservedViewportOffset")
            .finish_non_exhaustive()
    }
}

impl ObservedViewportOffset {
    fn new(source: Rc<ViewportCallbacks>) -> Self {
        Self {
            position: flui_rendering::view::FixedViewportOffset::zero(),
            source,
        }
    }
}

impl Drop for ObservedViewportOffset {
    fn drop(&mut self) {
        assert!(
            !self.source.fail_drop.replace(false),
            "viewport offset drop"
        );
    }
}

impl flui_rendering::view::ViewportOffset for ObservedViewportOffset {
    type Layout = flui_rendering::view::FixedViewportLayout;
    fn begin_layout(&self) -> Self::Layout {
        self.position.begin_layout()
    }
    fn accept_layout(&mut self, layout: Self::Layout) -> flui_rendering::RenderResult<()> {
        self.position.accept_layout(layout)
    }
    fn pixels(&self) -> f64 {
        self.position.pixels()
    }
    fn has_pixels(&self) -> bool {
        self.position.has_pixels()
    }
    fn apply_viewport_dimension(&mut self, value: f64) -> bool {
        self.position.apply_viewport_dimension(value)
    }
    fn apply_content_dimensions(&mut self, min: f64, max: f64) -> bool {
        self.position.apply_content_dimensions(min, max)
    }
    fn correct_by(&mut self, value: f64) {
        self.position.correct_by(value);
    }
    fn user_scroll_direction(&self) -> ScrollDirection {
        self.position.user_scroll_direction()
    }
    fn add_listener(&self, callback: Rc<dyn Fn()>) {
        self.source.callbacks.borrow_mut().push(callback);
        assert!(
            !self.source.fail_add.replace(false),
            "viewport registration"
        );
    }
    fn remove_listener(&self, callback: &Rc<dyn Fn()>) {
        assert!(
            !self.source.fail_remove.replace(false),
            "viewport cancellation"
        );
        self.source
            .callbacks
            .borrow_mut()
            .retain(|current| !Rc::ptr_eq(current, callback));
    }
}

/// The viewports, each of which keeps the same subscription on its offset.
#[derive(Clone, Copy, Debug)]
enum ViewportKind {
    Filling,
    ShrinkWrapping,
    SingleChild,
}

impl ViewportKind {
    const ALL: [Self; 3] = [Self::Filling, Self::ShrinkWrapping, Self::SingleChild];

    /// A childless viewport of this kind over `offset`.
    fn over(self, offset: ObservedViewportOffset) -> TreeNode {
        let (axis, cross) = (AxisDirection::TopToBottom, AxisDirection::LeftToRight);
        match self {
            Self::Filling => box_node(RenderViewport::with_offset(axis, cross, offset)),
            Self::ShrinkWrapping => box_node(RenderShrinkWrappingViewport::with_offset(
                axis, cross, offset,
            )),
            Self::SingleChild => box_node(RenderSingleChildViewport::with_offset(axis, offset)),
        }
    }

    /// Replaces the offset of `run`'s root, a viewport of this kind.
    fn replace_offset(self, run: &mut FrameRun, offset: ObservedViewportOffset) {
        use flui_rendering::testing::update_render_object;

        let root = run.root();
        let owner = run.owner_mut();
        match self {
            Self::Filling => update_render_object::<RenderViewport<ObservedViewportOffset>>(
                owner,
                root,
                |viewport| viewport.set_offset(offset),
            ),
            Self::ShrinkWrapping => update_render_object::<
                RenderShrinkWrappingViewport<ObservedViewportOffset>,
            >(owner, root, |viewport| {
                viewport.set_offset(offset)
            }),
            Self::SingleChild => update_render_object::<
                RenderSingleChildViewport<ObservedViewportOffset>,
            >(owner, root, |viewport| viewport.set_offset(offset)),
        }
    }

    /// Binds `run`'s root, a viewport of this kind, to `handle`, or unbinds it with `None`, as
    /// the tree does where the node enters or leaves it.
    fn rebind(
        self,
        run: &mut FrameRun,
        handle: Option<flui_rendering::pipeline::LocalRenderInvalidationHandle>,
    ) {
        use flui_rendering::traits::RenderBox;
        use flui_rendering::{RenderUpdateImpact, pipeline::LocalRenderInvalidationHandle};

        fn call<R: RenderBox>(run: &mut FrameRun, handle: Option<LocalRenderInvalidationHandle>) {
            let root = run.root();
            flui_rendering::testing::update_render_object::<R>(run.owner_mut(), root, |viewport| {
                match handle {
                    Some(handle) => RenderBox::attach(viewport, handle),
                    None => RenderBox::detach(viewport),
                }
                RenderUpdateImpact::NONE
            });
        }
        match self {
            Self::Filling => call::<RenderViewport<ObservedViewportOffset>>(run, handle),
            Self::ShrinkWrapping => {
                call::<RenderShrinkWrappingViewport<ObservedViewportOffset>>(run, handle);
            }
            Self::SingleChild => {
                call::<RenderSingleChildViewport<ObservedViewportOffset>>(run, handle);
            }
        }
    }
}

fn harness_viewport_owner_release_cancels_offset_callbacks() {
    for kind in ViewportKind::ALL {
        let source = Rc::new(ViewportCallbacks::default());
        let run = RenderTester::mount(kind.over(ObservedViewportOffset::new(source.clone())))
            .with_size(Size::new(100.0, 100.0))
            .run_frame();
        assert_eq!(source.callbacks.borrow().len(), 1);
        drop(run);
        assert_eq!(
            source.callbacks.borrow().len(),
            0,
            "released viewport retains its callback: {kind:?}"
        );
    }
}

/// A viewport holds one callback on its offset from the time it is bound to the time it is
/// unbound. One that leaves its tree without being released, as a node moved to another owner
/// does, keeps none, and takes none on an offset it is given meanwhile.
fn harness_viewport_subscribes_while_it_is_bound() {
    for kind in ViewportKind::ALL {
        let source = Rc::new(ViewportCallbacks::default());
        let held = |source: &ViewportCallbacks| source.callbacks.borrow().len();
        let mut run = RenderTester::mount(kind.over(ObservedViewportOffset::new(source.clone())))
            .with_size(Size::new(100.0, 100.0))
            .run_frame();
        let handle = run
            .owner()
            .local_render_invalidation_handle(run.root())
            .expect("the root is attached");

        kind.rebind(&mut run, Some(handle.clone()));
        assert_eq!(held(&source), 1, "{kind:?}: bound again, one callback");
        kind.rebind(&mut run, None);
        assert_eq!(held(&source), 0, "{kind:?}: unbound, none");

        let next = Rc::new(ViewportCallbacks::default());
        kind.replace_offset(&mut run, ObservedViewportOffset::new(next.clone()));
        assert_eq!(held(&next), 0, "{kind:?}: an offset given while unbound");
        kind.rebind(&mut run, Some(handle));
        assert_eq!(held(&next), 1, "{kind:?}: the offset it is bound with");
    }
}

/// A viewport holds its scroll in one transform layer, so what it scrolls stands still in that
/// layer: a scroll within a row changes the layer and paints the rows its two edges cut, where the
/// window shows seven. The layer starts over before the places in it lose their precision, and it
/// moves on through a start the content is dragged past (ADR-0622 §2).
///
/// Red-check: let the layer hold the whole offset.
/// ```diff
/// src/sliver/viewport/core.rs
/// -    let along = scroll_offset % MOVED_SPACE_EXTENT;
/// +    let along = scroll_offset;
/// ```
fn harness_viewport_holds_its_scroll_in_one_layer() {
    use flui_layer::testing::inspect::transform_matrices;
    use flui_rendering::view::OffsetWriteCause;

    const ROW: f64 = 50.0;
    let rows = || (0..200).map(|_| box_node(RenderColoredBox::red(ROW, ROW)));
    for kind in ViewportKind::ALL {
        for (axis, cross, back) in [
            (
                AxisDirection::TopToBottom,
                AxisDirection::LeftToRight,
                (0.0, -1.0),
            ),
            (
                AxisDirection::BottomToTop,
                AxisDirection::LeftToRight,
                (0.0, 1.0),
            ),
            (
                AxisDirection::LeftToRight,
                AxisDirection::TopToBottom,
                (-1.0, 0.0),
            ),
            (
                AxisDirection::RightToLeft,
                AxisDirection::TopToBottom,
                (1.0, 0.0),
            ),
        ] {
            let (position, writer) = ScrollPosition::with_writer(0.0);
            let tree = match kind {
                ViewportKind::Filling => {
                    box_node(RenderViewport::with_offset(axis, cross, position))
                        .child(fixed_extent_list(ROW, rows().collect()))
                }
                ViewportKind::ShrinkWrapping => box_node(
                    RenderShrinkWrappingViewport::with_offset(axis, cross, position),
                )
                .child(fixed_extent_list(ROW, rows().collect())),
                ViewportKind::SingleChild => {
                    let line = if back.0 == 0.0 {
                        RenderFlex::column()
                    } else {
                        RenderFlex::row()
                    };
                    box_node(RenderSingleChildViewport::with_offset(axis, position))
                        .child(rows().fold(box_node(Mounted::new(line)), TreeNode::child))
                }
            };
            let mut run = RenderTester::mount(tree)
                .with_size(Size::new(300.0, 300.0))
                .run_frame();
            let mut scroll = |to: f64| {
                writer.set_pixels(to, OffsetWriteCause::Ballistic);
                let before = run.owner().counters().nodes_painted;
                run.pump();
                let painted = run.owner().counters().nodes_painted - before;
                let layers = run.layer_tree().expect("a frame that paints");
                let moves: Vec<_> = transform_matrices(layers)
                    .iter()
                    .map(flui_foundation::geometry::Matrix4::translation_component)
                    .collect();
                (moves, painted)
            };
            for (to, held) in [
                (10.0, 10.0),
                (8010.0, 8010.0),
                (8210.0, 18.0),
                (8020.0, 8020.0),
                (-10.0, -10.0),
            ] {
                let (moves, _) = scroll(to);
                let expected = (back.0 * held, back.1 * held, 0.0);
                assert_eq!(moves, [expected], "{kind:?}, {axis:?}, scrolled to {to}");
            }
            for start in [0.0, 8010.0] {
                let _ = scroll(start);
                let (_, painted) = scroll(start + 10.0);
                // The viewport, the line of rows, and the row at each edge.
                assert_eq!(painted, 4, "{kind:?}, {axis:?}, from {start}");
            }
        }
    }
}

/// A viewport lays out at a whole device pixel of its offset, so that content moves by whole
/// device pixels at every ratio while the offset keeps its exact position. The end of the
/// content is the one exception, where the last row meets the viewport's end: content that
/// grew there is on the grid in the same layout (ADR-0425 §6).
fn harness_viewport_lays_out_at_a_whole_device_pixel_of_its_offset() {
    use flui_rendering::view::OffsetWriteCause;

    const VIEW: f64 = 300.0;
    const CONTENT: f64 = 2_000.3;
    let (axis, cross) = (AxisDirection::TopToBottom, AxisDirection::LeftToRight);
    for kind in ViewportKind::ALL {
        for ratio in [1.0, 1.25, 1.5, 2.625] {
            let (position, writer) = ScrollPosition::with_writer(0.0);
            let content = box_node(RenderSizedBox::fixed(100.0, CONTENT)).label("content");
            let sliver = |content| {
                sliver_node(RenderSliverToBoxAdapter::new())
                    .label("sliver")
                    .child(content)
            };
            let offset = position.clone();
            let tree = match kind {
                ViewportKind::Filling => box_node(RenderViewport::with_offset(axis, cross, offset))
                    .child(sliver(content)),
                ViewportKind::ShrinkWrapping => box_node(
                    RenderShrinkWrappingViewport::with_offset(axis, cross, offset),
                )
                .child(sliver(content)),
                ViewportKind::SingleChild => {
                    box_node(RenderSingleChildViewport::with_offset(axis, offset)).child(content)
                }
            };
            let mut run = RenderTester::mount(tree)
                .with_size(Size::new(100.0, VIEW))
                .run_frame();
            run.owner_mut()
                .set_device_pixel_ratio(device_pixel_ratio(ratio));
            let scrolled = |run: &FrameRun| {
                let sliver = match kind {
                    ViewportKind::SingleChild => 0.0,
                    _ => run.offset(run.id("sliver")).dy,
                };
                -(sliver + run.offset(run.id("content")).dy)
            };
            let on_the_grid = |scrolled: f64| {
                let device = scrolled * ratio;
                (device - device.round()).abs() < 1e-6
            };

            for step in 0..16 {
                let pixels = 100.0 + f64::from(step) * 7.37;
                writer.set_pixels(pixels, OffsetWriteCause::Ballistic);
                run.pump();
                let at = scrolled(&run);
                assert!(
                    on_the_grid(at) && ((at - pixels) * ratio).abs() <= 0.5 + 1e-6,
                    "{kind:?}, ratio {ratio}: {pixels} is laid out at {at}"
                );
                assert_eq!(
                    position.pixels(),
                    pixels,
                    "{kind:?}, ratio {ratio}: the position stays exact"
                );
            }

            let end = CONTENT - VIEW;
            writer.set_pixels(end, OffsetWriteCause::Ballistic);
            run.pump();
            assert!(
                (scrolled(&run) - end).abs() < 1e-9,
                "{kind:?}, ratio {ratio}: the last row meets the end, at {} of {end}",
                scrolled(&run)
            );
            writer.set_pixels(end + 0.1, OffsetWriteCause::Ballistic);
            run.pump();
            assert!(
                scrolled(&run) >= end - 1e-9,
                "{kind:?}, ratio {ratio}: past the end is not laid out before it, at {}",
                scrolled(&run)
            );
            writer.set_pixels(end, OffsetWriteCause::Ballistic);
            let content = run.id("content");
            run.update::<RenderSizedBox>(content, |content| {
                let _ = content.set_size(Some(100.0), Some(CONTENT + 90.0));
            });
            run.pump();
            assert!(
                on_the_grid(scrolled(&run)),
                "{kind:?}, ratio {ratio}: over content that grew, at {}",
                scrolled(&run)
            );
        }
    }
}

/// What the offset's own code raises while a viewport subscribes, unsubscribes or lets the offset
/// go reaches the caller, and leaves neither a layout lost nor a callback that wakes the viewport.
fn harness_viewport_reports_what_its_offset_raises() {
    fn raised(act: impl FnOnce()) -> String {
        caught_failure(flui_foundation::panic::catch(act))
    }
    for kind in ViewportKind::ALL {
        let source = Rc::new(ViewportCallbacks::default());
        let mut run = RenderTester::mount(kind.over(ObservedViewportOffset::new(source.clone())))
            .with_size(Size::new(100.0, 100.0))
            .run_frame();
        let handle = run
            .owner()
            .local_render_invalidation_handle(run.root())
            .expect("the root is attached");

        source.fail_remove.set(true);
        assert_eq!(
            raised(|| kind.rebind(&mut run, None)),
            "viewport cancellation",
            "{kind:?}: unbinding"
        );
        source.fail_add.set(true);
        assert_eq!(
            raised(|| kind.rebind(&mut run, Some(handle.clone()))),
            "viewport registration",
            "{kind:?}: binding"
        );
        kind.rebind(&mut run, Some(handle));
        run.pump();

        source.fail_drop.set(true);
        let next = Rc::new(ViewportCallbacks::default());
        assert_eq!(
            raised(|| kind.replace_offset(&mut run, ObservedViewportOffset::new(next.clone()))),
            "viewport offset drop",
            "{kind:?}: replacing"
        );
        assert!(
            run.pump().painted,
            "{kind:?}: the offset that took its place is laid out"
        );

        // A registration that fails and cannot be taken back leaves its callback on the offset.
        let stuck = Rc::new(ViewportCallbacks::default());
        stuck.fail_add.set(true);
        stuck.fail_remove.set(true);
        assert_eq!(
            raised(|| kind.replace_offset(&mut run, ObservedViewportOffset::new(stuck.clone()))),
            "viewport registration",
            "{kind:?}: replacing with one that refuses the callback"
        );
        run.pump();
        let left: Vec<_> = stuck.callbacks.borrow().clone();
        assert_eq!(left.len(), 1, "{kind:?}: premise: the callback stayed");
        for callback in left {
            callback();
        }
        assert!(
            !run.pump().painted,
            "{kind:?}: a callback of a refused registration wakes nothing"
        );

        let last = Rc::new(ViewportCallbacks::default());
        kind.replace_offset(&mut run, ObservedViewportOffset::new(last.clone()));
        last.fail_remove.set(true);
        assert_eq!(
            raised(|| drop(run)),
            "viewport cancellation",
            "{kind:?}: releasing"
        );
    }
}

fn harness_viewport_replacement_finishes_subscription_migration_after_failure() {
    for kind in ViewportKind::ALL {
        for (old_fails, new_fails) in [(false, false), (true, false), (false, true), (true, true)] {
            let old = Rc::new(ViewportCallbacks::default());
            let new = Rc::new(ViewportCallbacks::default());
            let mut run = RenderTester::mount(kind.over(ObservedViewportOffset::new(old.clone())))
                .with_size(Size::new(100.0, 100.0))
                .run_frame();
            old.fail_remove.set(old_fails);
            new.fail_add.set(new_fails);
            let result = flui_foundation::panic::catch(|| {
                kind.replace_offset(&mut run, ObservedViewportOffset::new(new.clone()));
            });
            if old_fails || new_fails {
                assert_eq!(
                    caught_failure(result),
                    if old_fails {
                        "viewport cancellation"
                    } else {
                        "viewport registration"
                    }
                );
            } else {
                result.expect("healthy migration");
            }
            assert_eq!(
                new.callbacks.borrow().len(),
                usize::from(!new_fails),
                "new admission finishes independently of old cancellation"
            );
            assert!(
                run.pump().painted,
                "committed replacement remains deliverable after failure"
            );
            for callback in old.callbacks.borrow().clone() {
                callback();
            }
            assert!(
                !run.pump().painted,
                "revoked old callbacks cannot wake the replacement"
            );
            let recovered = Rc::new(ViewportCallbacks::default());
            kind.replace_offset(&mut run, ObservedViewportOffset::new(recovered.clone()));
            assert_eq!(recovered.callbacks.borrow().len(), 1);
            assert!(run.pump().painted);
            drop(run);
            assert_eq!(recovered.callbacks.borrow().len(), 0);
        }
    }
}

fn viewport_multi_with_scroll(
    offset: f64,
    slivers: impl IntoIterator<Item = TreeNode>,
) -> TreeNode {
    let mut node = box_node(RenderViewport::with_offset(
        AxisDirection::TopToBottom,
        AxisDirection::LeftToRight,
        ScrollPosition::fixed(offset),
    ))
    .label("viewport");
    for sliver in slivers {
        node = node.child(sliver);
    }
    node
}

/// A tall filler sliver giving the viewport enough total scroll extent that
/// scrolling the header through its full shrink/reveal range never gets
/// clamped back down by `apply_content_dimensions`.
fn filler_sliver() -> TreeNode {
    sliver_node(RenderSliverToBoxAdapter::new())
        .label("filler")
        .child(box_node(RenderColoredBox::red(300.0, 2000.0)).label("filler_child"))
}

fn harness_sliver_persistent_header_scrolling_shrinks_then_scrolls_off() {
    let header = RenderSliverScrollingPersistentHeader::new(40.0, 120.0);
    let mut run = RenderTester::mount(viewport_multi_with_scroll(
        0.0,
        [
            sliver_node(header)
                .label("header")
                .child(box_node(RenderColoredBox::red(300.0, 1000.0)).label("child")),
            filler_sliver(),
        ],
    ))
    .with_size(Size::new(300.0, 400.0))
    .run_layout();

    let header_id = run.id("header");
    let vp_id = run.id("viewport");

    assert_eq!(
        run.sliver_geometry(header_id).paint_extent,
        120.0,
        "scroll_offset=0: fully expanded at max_extent",
    );
    assert!(run.sliver_geometry(header_id).has_visual_overflow);
    assert_eq!(
        run.offset(run.id("child")).dy,
        0.0,
        "fully expanded: child sits at the sliver's own origin",
    );

    run.update::<RenderViewport<ScrollPosition>>(vp_id, |vp| {
        let _ = vp.set_offset(ScrollPosition::fixed(60.0));
    });
    run.relayout();
    assert_eq!(
        run.sliver_geometry(header_id).paint_extent,
        60.0,
        "mid-shrink: paint_extent = max_extent - scroll_offset",
    );

    run.update::<RenderViewport<ScrollPosition>>(vp_id, |vp| {
        let _ = vp.set_offset(ScrollPosition::fixed(80.0));
    });
    run.relayout();
    assert_eq!(
        run.sliver_geometry(header_id).paint_extent,
        40.0,
        "at scroll_offset = max_extent - min_extent: shrunk to exactly min_extent",
    );

    run.update::<RenderViewport<ScrollPosition>>(vp_id, |vp| {
        let _ = vp.set_offset(ScrollPosition::fixed(200.0));
    });
    run.relayout();
    assert_eq!(
        run.sliver_geometry(header_id).paint_extent,
        0.0,
        "past max_extent: fully scrolled off, paint_extent clamps to 0",
    );
}

/// A header stretched by an over-scrolled viewport runs its trigger once per
/// crossing of the offset. A stretch that lands exactly on the offset reaches
/// it, and the next layout past it is not a second crossing (Flutter compares
/// the previous stretch with `<=` and runs it again there); falling below
/// the offset re-arms it.
fn harness_sliver_persistent_header_scrolling_stretch_trigger_runs_once_per_crossing() {
    const TRIGGER_OFFSET: f64 = 40.0;
    let calls = Rc::new(Cell::new(0_u32));
    let counted = Rc::clone(&calls);
    let header = RenderSliverScrollingPersistentHeader::new(40.0, 120.0)
        .with_stretch_configuration(OverScrollHeaderStretchConfiguration::new(
            TRIGGER_OFFSET,
            Some(StretchTrigger::new(move || counted.set(counted.get() + 1))),
        ));
    // A position its writer moves past the start: a fixed one is clamped
    // into its extents by layout.
    let (position, writer) = ScrollPosition::with_writer(0.0);
    let mut run = RenderTester::mount(
        box_node(RenderViewport::with_offset(
            AxisDirection::TopToBottom,
            AxisDirection::LeftToRight,
            position,
        ))
        .label("viewport")
        .child(
            sliver_node(header)
                .label("header")
                .child(box_node(RenderColoredBox::red(300.0, 1000.0)).label("child")),
        )
        .child(filler_sliver()),
    )
    .with_size(Size::new(300.0, 400.0))
    .run_layout();
    let vp_id = run.id("viewport");
    let child_id = run.id("child");

    // (over-scroll in logical pixels, calls after its layout, what it pins)
    let steps = [
        (20.0, 0, "below the offset"),
        (
            TRIGGER_OFFSET,
            1,
            "landing exactly on the offset crosses it",
        ),
        (
            45.0,
            1,
            "past the offset after resting on it is no new crossing",
        ),
        (10.0, 1, "falling below runs nothing"),
        (
            TRIGGER_OFFSET,
            2,
            "the next reach of the offset crosses again",
        ),
    ];
    assert_eq!(calls.get(), 0, "no over-scroll, no stretch, no call");
    for (stretch, expected, why) in steps {
        writer.set_pixels(-stretch, flui_rendering::view::OffsetWriteCause::UserInput);
        // The layout-only run does not lay out again on an offset write by
        // itself: mark the viewport.
        run.update::<RenderViewport<ScrollPosition>>(vp_id, |_| {});
        run.relayout();
        assert_eq!(
            run.box_geometry(child_id).height,
            120.0 + stretch,
            "premise: the over-scroll stretches the child by {stretch}",
        );
        assert_eq!(calls.get(), expected, "{why}");
    }
}

fn harness_sliver_persistent_header_pinned_stays_at_zero_and_reports_max_scroll_obstruction_extent()
{
    let header = RenderSliverPinnedPersistentHeader::new(40.0, 120.0);
    let mut run = RenderTester::mount(viewport_multi_with_scroll(
        0.0,
        [
            sliver_node(header)
                .label("header")
                .child(box_node(RenderColoredBox::red(300.0, 1000.0)).label("child")),
            filler_sliver(),
        ],
    ))
    .with_size(Size::new(300.0, 400.0))
    .run_layout();

    let header_id = run.id("header");
    let vp_id = run.id("viewport");

    assert_eq!(
        run.sliver_geometry(header_id).max_scroll_obstruction_extent,
        40.0,
        "max_scroll_obstruction_extent must report min_extent",
    );
    assert_eq!(run.offset(run.id("child")).dy, 0.0);

    // Scroll well past full shrink — pinned headers never scroll off.
    run.update::<RenderViewport<ScrollPosition>>(vp_id, |vp| {
        let _ = vp.set_offset(ScrollPosition::fixed(300.0));
    });
    run.relayout();
    assert_eq!(
        run.sliver_geometry(header_id).paint_extent,
        40.0,
        "pinned at min_extent even scrolled far past max_extent",
    );
    assert_eq!(
        run.offset(run.id("child")).dy,
        0.0,
        "the defining pinned behavior: the child stays at 0.0",
    );

    // What follows the header asks the viewport which slivers precede it, and reads the obstruction
    // asserted above from each.
    let mut before_filler = None;
    run.update::<RenderViewport<ScrollPosition>>(vp_id, |vp| {
        before_filler = vp.laid_out_before(1);
    });
    assert_eq!(before_filler, Some(0..1));
}

fn harness_swapping_the_snap_controller_moves_the_layout_listener() {
    macro_rules! check {
        ($header:ty, $initially_bound:expr) => {{
            let initially_bound = $initially_bound;
            let old = AnimationController::builder(Duration::from_millis(100)).build();
            let new = AnimationController::builder(Duration::from_millis(100)).build();
            let header = <$header>::new(40.0, 120.0, initially_bound.then(|| old.clone()));
            let mut run = RenderTester::mount(viewport_multi_with_scroll(
                0.0,
                [
                    sliver_node(header)
                        .label("header")
                        .child(box_node(RenderColoredBox::red(300.0, 1000.0))),
                    filler_sliver(),
                ],
            ))
            .with_size(Size::new(300.0, 400.0))
            .run_frame();
            let id = run.id("header");
            run.update::<$header>(id, |header| header.set_snap_controller(Some(new.clone())));
            run.pump();
            let clean = run.owner().layout_roots_total();
            old.set_value(0.25).expect("no build is running");
            run.pump();
            assert_eq!(
                run.owner().layout_roots_total(),
                clean,
                "the outgoing controller no longer requests header layout"
            );
            new.set_value(0.25).expect("no build is running");
            run.pump();
            assert!(
                run.owner().layout_roots_total() > clean,
                "the attached replacement requests header layout"
            );
            run.update::<$header>(id, |header| header.set_snap_controller(None));
            run.pump();
            let clean = run.owner().layout_roots_total();
            new.set_value(0.5).expect("no build is running");
            run.pump();
            assert_eq!(
                run.owner().layout_roots_total(),
                clean,
                "withdrawing the controller withdraws its layout subscription"
            );
            run.update::<$header>(id, |header| header.set_snap_controller(Some(new.clone())));
            run.pump();
            run.owner_mut().remove_render_object(id);
            run.pump();
            new.set_value(0.75).expect("no build is running");
            assert_eq!(
                run.owner_mut().drain_pending_dirty(),
                0,
                "detach removes the current subscription before the node is retired"
            );
        }};
    }
    for initially_bound in [false, true] {
        check!(RenderSliverFloatingPersistentHeader, initially_bound);
        check!(RenderSliverFloatingPinnedPersistentHeader, initially_bound);
    }
}

/// A floating persistent header shown whole, or hidden at its maximum
/// extent, starts no snap when a settle points at the edge it is at; one
/// partly shown snaps.
fn harness_floating_persistent_header_settled_at_its_edge_starts_no_snap() {
    use ScrollDirection::{Forward, Reverse};
    type Scrolls = &'static [(f64, ScrollDirection)];
    macro_rules! check {
        ($header:ty) => {{
            let cases: [(&str, Scrolls, ScrollDirection, bool); 3] = [
                ("shown whole", &[], Forward, false),
                (
                    "hidden at its maximum extent",
                    &[(120.0, Reverse)],
                    Reverse,
                    false,
                ),
                (
                    "partly shown",
                    &[(300.0, Reverse), (280.0, Forward)],
                    Forward,
                    true,
                ),
            ];
            for (case, scrolls, direction, snaps) in cases {
                let driver = VsyncDriver::new();
                let controller = AnimationController::builder(Duration::from_millis(100))
                    .build_on(Some(driver.vsync()));
                let header = <$header>::new(40.0, 120.0, Some(controller.controller().clone()))
                    .with_snap_configuration(FloatingHeaderSnapConfiguration::new(
                        SharedCurve::new(curves::LINEAR),
                        Duration::from_millis(100),
                    ));
                let mut run = RenderTester::mount(viewport_multi_with_scroll(
                    0.0,
                    [
                        sliver_node(header)
                            .label("header")
                            .child(box_node(RenderColoredBox::red(300.0, 1000.0))),
                        filler_sliver(),
                    ],
                ))
                .with_size(Size::new(300.0, 400.0))
                .run_layout();
                let (header_id, vp_id) = (run.id("header"), run.id("viewport"));
                for &(pixels, scroll) in scrolls {
                    run.update::<RenderViewport<ScrollPosition>>(vp_id, |vp| {
                        let _ = vp.set_offset(scrolled(pixels, scroll));
                    });
                    run.relayout();
                }
                run.update::<$header>(header_id, |header| {
                    let _ = header.apply_snap_command(SnapCommand {
                        epoch: 1,
                        action: SnapAction::Settle(direction),
                    });
                });
                run.relayout();
                assert_eq!(
                    controller.controller().is_animating(),
                    snaps,
                    "{}, {case}: a snap starts only off the edge",
                    stringify!($header)
                );
            }
        }};
    }
    check!(RenderSliverFloatingPersistentHeader);
    check!(RenderSliverFloatingPinnedPersistentHeader);
}

fn harness_sliver_persistent_header_floating_reveals_on_reverse_scroll_and_pointer_scroll_start_direction_permits_reveal()
 {
    let header: RenderSliverFloatingPersistentHeader =
        RenderSliverFloatingPersistentHeader::new(40.0, 120.0, None);
    let mut run = RenderTester::mount(viewport_multi_with_scroll(
        0.0,
        [
            sliver_node(header)
                .label("header")
                .child(box_node(RenderColoredBox::red(300.0, 1000.0)).label("child")),
            filler_sliver(),
        ],
    ))
    .with_size(Size::new(300.0, 400.0))
    .run_layout();

    let header_id = run.id("header");
    let vp_id = run.id("viewport");

    // Step 1: scroll forward past max_extent — header fully shrunk/hidden.
    // Shrinking (delta < 0) is unconditional regardless of user_scroll_direction,
    // so the exact direction here doesn't matter for this step.
    run.update::<RenderViewport<ScrollPosition>>(vp_id, |vp| {
        let _ = vp.set_offset(scrolled(300.0, ScrollDirection::Reverse));
    });
    run.relayout();
    let mut effective = None;
    run.update::<RenderSliverFloatingPersistentHeader>(header_id, |h| {
        effective = h.effective_scroll_offset();
    });
    assert_eq!(
        effective,
        Some(300.0),
        "effective_scroll_offset == actual scroll_offset once fully shrunk"
    );
    assert_eq!(run.sliver_geometry(header_id).paint_extent, 0.0);

    // Step 2 (trap #3 + basic trap #4): scroll BACKWARD to 280 with
    // user_scroll_direction = Forward (FLUI's `ScrollDirection::Forward` is
    // the *reveal* direction — scroll offset decreasing, per its own doc
    // comment). The re-reveal branch engages (scroll_offset < last_actual)
    // and `allow_floating_expansion` is satisfied via its first disjunct,
    // clamping the stale effective_scroll_offset (300, past max_extent) down
    // to max_extent BEFORE applying the real 20px delta.
    run.update::<RenderViewport<ScrollPosition>>(vp_id, |vp| {
        let _ = vp.set_offset(scrolled(280.0, ScrollDirection::Forward));
    });
    run.relayout();
    run.update::<RenderSliverFloatingPersistentHeader>(header_id, |h| {
        effective = h.effective_scroll_offset();
    });
    assert_eq!(
        effective,
        Some(100.0),
        "effective clamps to max_extent (120) first, then the 20px delta \
         applies: 120 - 20 = 100"
    );
    assert_eq!(run.sliver_geometry(header_id).paint_extent, 20.0);

    // Step 3 (trap #4's SECOND disjunct): continue scrolling backward to 250
    // with user_scroll_direction = Idle, but with `last_started_scroll_direction`
    // pre-seeded to Forward via `update_scroll_start_direction` (no caller
    // wires this in production yet — see the module docs — so a test drives
    // it directly). Without this disjunct, `allow_floating_expansion` would
    // be false, `delta` would be zeroed (only shrinking allowed), and
    // effective/paint_extent would stay at 100/20 (unchanged) instead of
    // continuing to reveal.
    run.update::<RenderSliverFloatingPersistentHeader>(header_id, |h| {
        h.update_scroll_start_direction(ScrollDirection::Forward);
    });
    run.update::<RenderViewport<ScrollPosition>>(vp_id, |vp| {
        let _ = vp.set_offset(scrolled(250.0, ScrollDirection::Idle));
    });
    run.relayout();
    run.update::<RenderSliverFloatingPersistentHeader>(header_id, |h| {
        effective = h.effective_scroll_offset();
    });
    assert_eq!(
        effective,
        Some(70.0),
        "the second allow_floating_expansion disjunct (pointer/wheel scroll \
         bookkeeping) must still permit the reveal to continue: 100 - 30 = 70"
    );
    assert_eq!(
        run.sliver_geometry(header_id).paint_extent,
        50.0,
        "trap #4 regression: dropping the second disjunct would leave this \
         at 20.0 (unchanged from step 2) instead of continuing to 50.0"
    );
}

/// A child that refuses its layout, as a text whose fonts are still being prepared does, while
/// `refuses` is set.
#[derive(Debug)]
struct RefusingLeaf {
    refuses: Rc<Cell<bool>>,
}

impl flui_foundation::inspect::Inspect for RefusingLeaf {
    fn kind(&self) -> &'static str {
        "RefusingLeaf"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for RefusingLeaf {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        if self.refuses.get() {
            return Err(flui_rendering::RenderError::TextContextBusy);
        }
        Ok(ctx.constraints().biggest())
    }

    fn paint(&self, _: &mut flui_rendering::context::PaintContext<'_, Self::Arity>) {}
}

/// A layout refused below a floating header and run again reveals the header by the scroll once:
/// 100 px back shows 100 px of it.
fn harness_sliver_persistent_header_floating_reveals_once_when_its_layout_is_retried() {
    let refuses = Rc::new(Cell::new(false));
    let header: RenderSliverFloatingPersistentHeader =
        RenderSliverFloatingPersistentHeader::new(40.0, 120.0, None);
    let mut run = RenderTester::mount(viewport_multi_with_scroll(
        0.0,
        [
            sliver_node(header).label("header").child(
                box_node(RefusingLeaf {
                    refuses: Rc::clone(&refuses),
                })
                .label("child"),
            ),
            filler_sliver(),
        ],
    ))
    .with_size(Size::new(300.0, 400.0))
    .run_layout();
    let (header, viewport) = (run.id("header"), run.id("viewport"));
    let scroll_to = |run: &mut flui_rendering::testing::LayoutRun, pixels, direction| {
        run.update::<RenderViewport<ScrollPosition>>(viewport, |viewport| {
            let _ = viewport.set_offset(scrolled(pixels, direction));
        });
    };
    scroll_to(&mut run, 300.0, ScrollDirection::Reverse);
    run.relayout();

    refuses.set(true);
    scroll_to(&mut run, 200.0, ScrollDirection::Forward);
    let refused = run.owner_mut().layout_pass().run_layout();
    assert!(
        matches!(refused, Err(flui_rendering::RenderError::TextContextBusy)),
        "premise: the header's child refuses the layout; got {refused:?}"
    );
    refuses.set(false);
    run.relayout();

    assert_eq!(run.sliver_geometry(header).paint_extent, 100.0);
}

/// A pinned sliver before a stretching header is no over-scroll: scrolled under it, the header
/// is offered its own extent and runs no stretch trigger.
fn harness_sliver_persistent_header_scrolling_stretches_by_over_scroll_alone() {
    let calls = Rc::new(Cell::new(0_u32));
    let counted = Rc::clone(&calls);
    let stretching = RenderSliverScrollingPersistentHeader::new(40.0, 120.0)
        .with_stretch_configuration(OverScrollHeaderStretchConfiguration::new(
            10.0,
            Some(StretchTrigger::new(move || counted.set(counted.get() + 1))),
        ));
    // The first header paints 60 px and lays out 30 at this offset, so the second starts 30 px
    // under it.
    let run = RenderTester::mount(viewport_multi_with_scroll(
        170.0,
        [
            sliver_node(RenderSliverPinnedPersistentHeader::new(60.0, 200.0))
                .child(box_node(RenderColoredBox::blue(300.0, 1000.0))),
            sliver_node(stretching)
                .label("header")
                .child(box_node(RenderColoredBox::red(300.0, 1000.0)).label("child")),
            filler_sliver(),
        ],
    ))
    .with_size(Size::new(300.0, 400.0))
    .run_layout();

    assert_eq!(run.box_geometry(run.id("child")).height, 120.0);
    assert_eq!(calls.get(), 0, "nothing is over-scrolled");
}

fn harness_sliver_persistent_header_floating_pinned_shares_reveal_sequence_but_clamps_paint_extent_and_stays_pinned()
 {
    // Same re-reveal state machine as plain Floating (shared, not
    // duplicated — see the module docs) — reusing steps 1+2 of the Floating
    // reveal test, but asserting FloatingPinned's DISTINCT contract: paint
    // extent never drops below min_extent, and the child is
    // always at 0.0 (unlike plain Floating, which can be negative).
    let header: RenderSliverFloatingPinnedPersistentHeader =
        RenderSliverFloatingPinnedPersistentHeader::new(40.0, 120.0, None);
    let mut run = RenderTester::mount(viewport_multi_with_scroll(
        0.0,
        [
            sliver_node(header)
                .label("header")
                .child(box_node(RenderColoredBox::red(300.0, 1000.0)).label("child")),
            filler_sliver(),
        ],
    ))
    .with_size(Size::new(300.0, 400.0))
    .run_layout();

    let header_id = run.id("header");
    let vp_id = run.id("viewport");

    run.update::<RenderViewport<ScrollPosition>>(vp_id, |vp| {
        let _ = vp.set_offset(scrolled(300.0, ScrollDirection::Reverse));
    });
    run.relayout();
    assert_eq!(
        run.sliver_geometry(header_id).paint_extent,
        40.0,
        "always at least min_extent visible, pinned — plain Floating would \
         report 0.0 here (fully hidden)",
    );
    assert_eq!(
        run.offset(run.id("child")).dy,
        0.0,
        "the child is always at 0.0, even fully shrunk past max_extent",
    );

    run.update::<RenderViewport<ScrollPosition>>(vp_id, |vp| {
        let _ = vp.set_offset(scrolled(280.0, ScrollDirection::Forward));
    });
    run.relayout();
    assert_eq!(
        run.sliver_geometry(header_id).paint_extent,
        40.0,
        "still clamped to min_extent while mid-reveal (raw formula gives 20, \
         below the pinned floor of 40)",
    );
    assert_eq!(
        run.offset(run.id("child")).dy,
        0.0,
        "the child stays at 0.0 mid-reveal too, unlike plain Floating",
    );
}

// ============================================================================
// RenderLayoutBuilder (ADR-0017) — the render half of the
// build-during-layout seam. It publishes constraints; it never builds.
//
// These assertions encode the algorithm recorded in ADR-0017.
// ============================================================================

// The build-during-layout mailboxes are owner-thread state: publishing from
// `perform_layout` takes no lock, which only a `!Sync` cell can promise.
static_assertions::assert_not_impl_any!(LayoutConstraintsCell: Sync);
static_assertions::assert_not_impl_any!(flui_objects::HeaderShrinkCell: Sync);
static_assertions::assert_not_impl_any!(flui_objects::SliverConstraintsCell: Sync);

/// A layout pass must publish the **real** incoming constraints — not a
/// placeholder, and not a default. This is the regression that catches a
/// reprise of the pre-rewrite `LayoutBuilder`, whose builder was handed
/// `BoxConstraints::UNCONSTRAINED` (commit `bb58a8fa`).
fn harness_layout_builder_publishes_the_real_incoming_constraints() {
    let cell = Rc::new(LayoutConstraintsCell::new());
    let incoming = BoxConstraints::new(10.0, 120.0, 20.0, 90.0);

    let _run = RenderTester::mount(
        box_node(RenderLayoutBuilder::new(Rc::clone(&cell)))
            .child(box_node(RenderColoredBox::green(30.0, 40.0)).label("child")),
    )
    .with_constraints(incoming)
    .run_layout();

    assert_eq!(
        cell.constraints(),
        Some(incoming),
        "the builder must see the exact constraints the parent imposed"
    );
    assert!(
        cell.needs_build(),
        "the first-ever publish must schedule the builder"
    );
}

/// Before its builder has run once, a builder has no child, and its size
/// stands in for one pass only. It must be finite under any constraints: a
/// builder freshly mounted in a list or a column gets an unbounded main axis,
/// and the biggest size there is infinite, which failed the layout of every
/// ancestor up to the list for that frame.
fn harness_layout_builder_without_a_child_takes_its_smallest_size() {
    let cases = [
        (
            "unbounded_height",
            BoxConstraints::new(0.0, 300.0, 0.0, f64::INFINITY),
            Size::ZERO,
        ),
        (
            "unbounded_width_with_a_floor",
            BoxConstraints::new(12.0, f64::INFINITY, 0.0, 40.0),
            Size::new(12.0, 0.0),
        ),
        (
            "tight",
            BoxConstraints::tight(Size::new(80.0, 30.0)),
            Size::new(80.0, 30.0),
        ),
    ];
    for (name, constraints, expected) in cases {
        let run = RenderTester::mount(box_node(RenderLayoutBuilder::new(Rc::new(
            LayoutConstraintsCell::new(),
        ))))
        .with_constraints(constraints)
        .try_run_layout()
        .unwrap_or_else(|error| panic!("{name}: a childless builder failed layout: {error:?}"));
        assert_eq!(run.box_geometry(run.root()), expected, "{name}");
    }
}

// ============================================================================
// Catalog guard — every exported render type must be exercised in a row
// ============================================================================

/// The directory of the family files beside this file. `include_str!` takes a
/// literal only, so the default arm of `family_files!` spells it out, and
/// `the_family_macro_reads_the_family_directory` holds the two equal.
const FAMILY_DIRECTORY: &str = "harness";

/// The `(name, source)` pairs of the family files, built from the names alone:
/// `family_files![a, b]`. The source is `include_str!` of `harness/<name>.rs`,
/// a path the compiler resolves beside this file, so the text the guard counts
/// is always the file the name mounts. The expansion also imports the module
/// `<name>`: a compile-time backstop, held by the compiler, for a mount that
/// `is_mounted` reads as present but the compiler does not build at the top
/// level, such as a pair written at column 0 inside a multi-line string, a
/// macro invocation's body or a `#[rustfmt::skip]` item
/// (`compiled_at_top_level` says why the text cannot tell). A row has no
/// such backstop. No test
/// reaches the import: a case that must not compile needs a compile-fail
/// suite, which this crate does not have. The `@in` arm takes another
/// directory, for the macro's own test.
macro_rules! family_files {
    (@in $directory:literal, $($name:ident),* $(,)?) => {
        &[$({
            #[expect(
                unused_imports,
                reason = "the import only proves that the family's module is compiled"
            )]
            use self::$name as _;
            (
                stringify!($name),
                include_str!(concat!($directory, "/", stringify!($name), ".rs")),
            )
        }),*]
    };
    ($($name:ident),* $(,)?) => {
        family_files!(@in "harness", $($name),*)
    };
}

/// The modules of `harness/`, each mounted from this root with
/// `#[path = "harness/<name>.rs"]` and `mod <name>;` (`is_mounted` says where
/// the two lines may stand): family modules of rows, and modules of tests with
/// no rows of their own (`configuration`, `flutter_corpus`). A file counts
/// toward the catalog only when it is listed here and mounted
/// (`family_files_are_mounted_and_listed`).
const FAMILY_FILES: &[(&str, &str)] = family_files![
    blend_group,
    cells,
    child_sized_header,
    column_content,
    configuration,
    content_sizes,
    editable_inline_children,
    editable_lines,
    filters,
    first_that_fits,
    flex_hit,
    flutter_corpus,
    flutter_hit_corpus,
    flutter_viewport_corpus,
    frame_contracts,
    grid,
    icon,
    image_paint,
    item_effect,
    inline_children,
    interactive_drawing,
    layout_geometry,
    lazy_demand,
    live_paint,
    native_view,
    video,
    mesh_gradient,
    one_child_boxes,
    overflow_bar,
    paragraph_overflow,
    pointer_areas,
    popup,
    predictions,
    any_constraints,
    shown,
    single_child_viewport,
    sliver_clip,
    sliver_decorated,
    sliver_geometry,
    sliver_layout_builder,
    sliver_pass_through,
    sliver_testing,
    space_3d,
    sticky_rows,
    tap_region,
    text_leaders,
    toolbar_pages,
    transform_motion,
    tree_sliver,
    varied_extent,
    wheel,
    wrap_overflow,
    wrapper_impacts
];

/// The directory of the family files. The run's `CARGO_MANIFEST_DIR` comes
/// first: cargo and nextest set it for the test process, and a nextest archive
/// run with a workspace remap sets it to where the sources are on the machine
/// that runs the binary, which the path compiled into it need not be. The
/// compile-time path is the fallback for a binary started by hand.
fn family_directory() -> std::path::PathBuf {
    std::env::var_os("CARGO_MANIFEST_DIR")
        .map_or_else(
            || std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            std::path::PathBuf::from,
        )
        .join("tests")
        .join(FAMILY_DIRECTORY)
}

fn is_identifier_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Whether `text` holds `name` as a whole identifier: neither neighbour is a
/// letter, a digit or an underscore.
fn names_whole_identifier(text: &str, name: &str) -> bool {
    text.match_indices(name).any(|(start, _)| {
        let before = text[..start].chars().next_back();
        let after = text[start + name.len()..].chars().next();
        !before.is_some_and(is_identifier_char) && !after.is_some_and(is_identifier_char)
    })
}

/// Whether `line` opens a row: `fn harness_` at column 0 under any visibility.
fn opens_row(line: &str) -> bool {
    let rest = match line.strip_prefix("pub") {
        Some(after_pub) if after_pub.starts_with('(') => after_pub
            .split_once(") ")
            .map_or(line, |(_, after_restriction)| after_restriction),
        Some(after_pub) => after_pub.strip_prefix(' ').unwrap_or(line),
        None => line,
    };
    rest.starts_with("fn harness_")
}

/// The mount lines the root must hold, at column 0, for the family file `name`.
fn mount_lines(name: &str) -> [String; 2] {
    [
        format!("#[path = \"{FAMILY_DIRECTORY}/{name}.rs\"]"),
        format!("mod {name};"),
    ]
}

/// The code of `line`, trimmed: the text before its first `//`, without the
/// block comments that open and close on the line. An opener whose comment
/// does not close on the line, or holds another opener before its first
/// closer (block comments nest), is kept with the rest of the line, so
/// `first_block_comment` sees it. Strings are not told apart from code
/// (`compiled_at_top_level` states what that costs).
fn code_of(line: &str) -> String {
    let mut rest = line.split_once("//").map_or(line, |(code, _)| code);
    let mut code = String::new();
    while let Some(open) = rest.find(BLOCK_COMMENT_OPENER) {
        let inside = &rest[open + BLOCK_COMMENT_OPENER.len()..];
        let Some(close) = inside.find("*/") else {
            break;
        };
        if inside[..close].contains(BLOCK_COMMENT_OPENER) {
            break;
        }
        code.push_str(&rest[..open]);
        code.push(' ');
        rest = &inside[close + "*/".len()..];
    }
    code.push_str(rest);
    code.trim().to_owned()
}

/// The two characters that open a block comment, spelled in two pieces so that
/// this file, which the guard reads, holds no opener in its code.
const BLOCK_COMMENT_OPENER: &str = concat!("/", "*");

/// The index of the first line whose code (`code_of`) still holds a
/// block-comment opener: one whose comment does not close on that line. The
/// line itself is read as code up to the opener; the lines below it are not.
fn first_block_comment(lines: &[&str]) -> Option<usize> {
    lines
        .iter()
        .position(|line| code_of(line).contains(BLOCK_COMMENT_OPENER))
}

/// For each line of a source, whether an item that starts there at column 0
/// is one the compiler builds, as far as the guard can tell from the text.
/// `is_mounted` and `rows_naming` both read this, so a mount pair and a row
/// are seen as compiled by one rule. An item is refused when
/// - the nearest code above it (`code_of` each line, blank ones skipped) is an
///   attribute (starts with `#[`) or does not end an item (with `;` or `}`): a
///   `#[cfg(..)]` or any other attribute over the item, on one line or over
///   several, refuses it, and so does a one-line `#[attr] item;` right above
///   it; an item right below an inner attribute is refused too;
/// - it stands below the first line that opens a block comment which does not
///   close on that line (`first_block_comment`). An item on the opener's own
///   line counts; a comment that opens and closes on one line hides nothing.
///
/// The guard reads text, and these are its limits, which the root and the
/// family files keep to:
/// - Column 0 is read as the top level of the file. rustfmt, which CI's format
///   check holds, indents the items inside an item, but not the contents of a
///   string literal, a macro invocation's body or a `#[rustfmt::skip]` item:
///   a row or mount line written at column 0 inside one of those is
///   indistinguishable from code. Guard input written as a string literal
///   goes on one line with `\n` escapes, as this file's tests write it.
/// - Strings are not told apart from code. A `/*` inside a string that its
///   line does not close reads as an opener, so every row below it stops
///   counting (the catalog's failure names the line); a string spells it
///   through `BLOCK_COMMENT_OPENER`. A `//`
///   inside a string reads as a line comment, which refuses the item right
///   below it and hides a block comment opened after it on the line, so the
///   rows inside that comment would count: no line holds a string with `//`
///   and then a block comment.
fn compiled_at_top_level(lines: &[&str]) -> Vec<bool> {
    let block_comment = first_block_comment(lines);
    let mut compiled = Vec::with_capacity(lines.len());
    let mut below_an_item_end = true;
    for (at, line) in lines.iter().enumerate() {
        let below_a_block_comment = block_comment.is_some_and(|opener| opener < at);
        compiled.push(!below_a_block_comment && below_an_item_end);
        let code = code_of(line);
        if !code.is_empty() {
            below_an_item_end = !code.starts_with("#[") && code.ends_with([';', '}']);
        }
    }
    compiled
}

/// Whether the root mounts the family file `name`: its two `mount_lines` stand
/// as consecutive lines at column 0, and the first is an item the compiler
/// builds at the top level (`compiled_at_top_level`).
fn is_mounted(root: &str, name: &str) -> bool {
    let [path_line, mod_line] = mount_lines(name);
    let lines: Vec<&str> = root.lines().collect();
    let compiled = compiled_at_top_level(&lines);
    lines
        .windows(2)
        .zip(compiled)
        .any(|(pair, compiled)| compiled && pair[0] == path_line && pair[1] == mod_line)
}

/// The code of each row the guard counts, one string per row with its lines
/// joined by `\n`. The rows are those of the root and of the mounted family
/// files. A row starts at a column-0 `fn harness_` under any visibility that
/// the compiler builds (`compiled_at_top_level`: no attribute over it, no
/// block comment opened above it). A row whose opening line's code (`code_of`)
/// ends with `}` (a one-line row such as `fn harness_x() {} // to come`) is
/// that line alone; any other row is its opening line and the lines after it
/// up to, not including, its closing line, the first that starts at column 0
/// with `}`. When a signature does not leave room for its `{`, rustfmt puts
/// the brace on the next line: at column 0 when the signature fits its line,
/// after one space when the signature itself is longer; either line belongs
/// to the row. Lines are read without a `\r` before their `\n`, so a source
/// saved with CRLF ends its rows where an LF source does.
///
/// Only code is kept (`code_of`, cut again at a block comment left open), so
/// a comment that names a type does not cover it, and a row's lines below an
/// unclosed opener are not read. A string that names a type does: by
/// convention a row that names a type in a string, such as an assertion
/// message, exercises it.
fn counted_row_codes(root: &str, families: &[(&str, &str)]) -> Vec<String> {
    let mounted = families
        .iter()
        .filter(|(name, _)| is_mounted(root, name))
        .map(|&(_, source)| source);
    let mut rows = Vec::new();
    for source in std::iter::once(root).chain(mounted) {
        let lines: Vec<&str> = source.lines().collect();
        let compiled = compiled_at_top_level(&lines);
        let read_to = first_block_comment(&lines).map_or(lines.len(), |opener| opener + 1);
        for start in (0..lines.len()).filter(|&start| compiled[start] && opens_row(lines[start])) {
            let end = if code_of(lines[start]).ends_with('}') {
                start + 1
            } else {
                lines[start + 1..]
                    .iter()
                    .position(|line| line.starts_with('}'))
                    .map_or(lines.len(), |length| start + 1 + length)
            };
            let code: Vec<String> = lines[start..end.min(read_to)]
                .iter()
                .map(|line| {
                    let code = code_of(line);
                    code.split_once(BLOCK_COMMENT_OPENER)
                        .map_or(code.as_str(), |(before, _)| before)
                        .to_owned()
                })
                .collect();
            rows.push(code.join("\n"));
        }
    }
    rows
}

/// How many rows of the root and of the mounted family files name `type_name`
/// as a whole identifier (`counted_row_codes` says which rows count).
fn rows_naming(root: &str, families: &[(&str, &str)], type_name: &str) -> usize {
    counted_row_codes(root, families)
        .iter()
        .filter(|row| names_whole_identifier(row, type_name))
        .count()
}

/// Every whole identifier that at least one counted row names: what
/// `rows_naming` finds for a name, read once for all of them.
fn identifiers_named_by_rows(rows: &[String]) -> std::collections::BTreeSet<&str> {
    rows.iter()
        .flat_map(|row| row.split(|c: char| !is_identifier_char(c)))
        .filter(|word| !word.is_empty())
        .collect()
}

/// The stems of the `.rs` files in `directory`, sorted (`rs_stems`). A
/// directory that does not exist holds none (git stores no empty directory);
/// any other failure to list it, such as a path that is a file, panics with
/// the path.
fn family_file_stems(directory: &std::path::Path) -> Vec<String> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => panic!(
            "{}: cannot read the family directory: {error}",
            directory.display()
        ),
    };
    rs_stems(entries.map(|entry| {
        entry
            .expect("the family directory lists its entries")
            .path()
    }))
}

/// The stems of the paths that end in `.rs`, sorted, whatever order the
/// paths come in.
fn rs_stems(paths: impl IntoIterator<Item = std::path::PathBuf>) -> Vec<String> {
    let mut stems: Vec<String> = paths
        .into_iter()
        .filter(|path| path.extension().is_some_and(|extension| extension == "rs"))
        .filter_map(|path| {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
        })
        .collect();
    stems.sort_unstable();
    stems
}

/// What is wrong between the files on disk, `FAMILY_FILES`' names and the
/// root's mount lines; empty when all three agree.
fn mount_problems(root: &str, listed: &[&str], on_disk: &[String]) -> Vec<String> {
    let mut problems = Vec::new();
    for stem in on_disk {
        if !listed.contains(&stem.as_str()) {
            problems.push(format!("{stem}.rs is not listed in FAMILY_FILES"));
        }
    }
    for &name in listed {
        if !on_disk.iter().any(|stem| stem == name) {
            problems.push(format!("FAMILY_FILES lists {name}, which has no file"));
        }
        if !is_mounted(root, name) {
            let [path_line, mod_line] = mount_lines(name);
            problems.push(format!(
                "{name} is not mounted: the root needs `{path_line}` and `{mod_line}` as \
                 consecutive column-0 lines below a complete item, with no attribute over \
                 them and no block comment above them",
            ));
        }
    }
    problems
}

#[test]
fn catalog_covers_every_render_object_name() {
    let root = include_str!("render_object_harness.rs");
    // Where a block comment opens, every row below it stops counting, so the
    // failure names those lines.
    let block_comments: Vec<String> = std::iter::once(("render_object_harness", root))
        .chain(FAMILY_FILES.iter().copied())
        .filter_map(|(name, source)| {
            let lines: Vec<&str> = source.lines().collect();
            first_block_comment(&lines).map(|at| format!("{name}.rs:{}", at + 1))
        })
        .collect();
    let rows = counted_row_codes(root, FAMILY_FILES);
    let named = identifiers_named_by_rows(&rows);
    for &type_name in RENDER_OBJECT_TYPES {
        assert!(
            named.contains(type_name),
            "{type_name} must appear as a whole identifier in at least one `fn harness_*` row; \
             a row under an attribute or below the first block comment of its file does not \
             count (block comments open at {block_comments:?})",
        );
    }
}

#[test]
fn family_files_are_mounted_and_listed() {
    let root = include_str!("render_object_harness.rs");
    let listed: Vec<&str> = FAMILY_FILES.iter().map(|&(name, _)| name).collect();
    let directory = family_directory();
    let on_disk = family_file_stems(&directory);
    let problems = mount_problems(root, &listed, &on_disk);
    assert!(
        problems.is_empty(),
        "{}: {problems:#?}",
        directory.display()
    );
}

#[test]
fn a_family_entry_is_the_file_its_name_mounts() {
    // `harness_snapshot` is mounted beside this file, so the `@in "."` arm
    // expands as it does for a family under `harness/`, without a family file
    // on disk. The pair is asserted; the import it also expands to compiles
    // here because the module is mounted, and no test sees it removed.
    let families: &[(&str, &str)] = family_files!(@in ".", harness_snapshot);
    assert_eq!(
        families,
        [("harness_snapshot", include_str!("harness_snapshot.rs"))]
    );
}

#[test]
fn the_guard_counts_a_pub_row_of_a_family_file() {
    let root = "#[path = \"harness/shown.rs\"]\nmod shown;\n";
    let family = "pub(super) fn harness_a() {\n    RenderShown::new();\n}\n\npub fn harness_b() {\n    RenderShown::new();\n}\n\npub(crate) fn harness_c() {\n    RenderOther::new();\n}\n\nfn helper() {\n    RenderShown::new();\n}\n";
    // A file saved with CRLF ends its rows at the same lines.
    for line_end in ["\n", "\r\n"] {
        let root = root.replace('\n', line_end);
        let family = family.replace('\n', line_end);
        let families = [("shown", family.as_str())];
        assert_eq!(
            rows_naming(&root, &families, "RenderShown"),
            2,
            "{line_end:?}"
        );
        assert_eq!(
            rows_naming(&root, &families, "RenderOther"),
            1,
            "{line_end:?}"
        );
    }
}

#[test]
fn the_guard_ends_a_row_at_its_own_end() {
    let root = "#[path = \"harness/shown.rs\"]\nmod shown;\n";
    // Each row names nothing; the helper after it names `RenderShown`, so a
    // body that runs past the row's own end credits the row with it.
    let rows_naming_nothing = [
        (
            "a one-line row",
            "pub(super) fn harness_a() {}\n\nfn shown_node() {\n    RenderShown::new();\n}\n",
        ),
        (
            "a one-line row with a comment after it",
            "pub(super) fn harness_a() {} // the row to come\n\nfn shown_node() {\n    RenderShown::new();\n}\n",
        ),
        (
            "a one-line row with a block comment after it",
            "pub(super) fn harness_a() {} /* the row to come */\n\nfn shown_node() {\n    RenderShown::new();\n}\n",
        ),
        (
            "a one-line row whose comment names the type",
            "pub(super) fn harness_a() {} // RenderShown to come\n",
        ),
        (
            "a row that names the type only in a comment",
            "pub(super) fn harness_a() {\n    // RenderShown is covered elsewhere\n    other(); /* RenderShown */\n}\n",
        ),
        (
            "a row closed with a comment",
            "pub(super) fn harness_a() {\n    other();\n} // RenderShown\n\nfn shown_node() {\n    RenderShown::new();\n}\n",
        ),
        (
            "a row closed with trailing whitespace",
            "pub(super) fn harness_a() {\n    other();\n}  \nfn shown_node() {\n    RenderShown::new();\n}\n",
        ),
    ];
    for (form, family) in rows_naming_nothing {
        let families = [("shown", family)];
        assert_eq!(rows_naming(root, &families, "RenderShown"), 0, "{form}");
        assert_eq!(rows_naming(family, &[], "RenderShown"), 0, "{form}");
    }
    // A one-line row counts what it names, and a signature that leaves no
    // room for its `{` keeps its body below the brace, which rustfmt puts at
    // column 0 when the signature fits its line and after one space when the
    // signature is longer than the line.
    let rows_naming_it = [
        (
            "a one-line row",
            "pub(super) fn harness_a() { RenderShown::new(); }\n",
        ),
        (
            "a signature that fits its line, the brace at column 0",
            "pub(super) fn harness_a_with_a_name_too_long_for_its_line()\n{\n    RenderShown::new();\n}\n",
        ),
        (
            "a signature longer than its line, the brace after one space",
            "pub(super) fn harness_a_with_a_name_longer_than_the_line()\n {\n    RenderShown::new();\n}\n",
        ),
        (
            "a row that names the type in a string",
            "pub(super) fn harness_a() {\n    check(\"RenderShown lays out\");\n}\n",
        ),
    ];
    for (form, family) in rows_naming_it {
        let families = [("shown", family)];
        assert_eq!(rows_naming(root, &families, "RenderShown"), 1, "{form}");
        assert_eq!(rows_naming(family, &[], "RenderShown"), 1, "{form}");
    }
}

#[test]
fn the_guard_skips_a_row_the_compiler_does_not_build() {
    let root = "#[path = \"harness/shown.rs\"]\nmod shown;\n";
    let row = "pub(super) fn harness_a() {\n    RenderShown::new();\n}\n";
    let skipped = [
        ("cfg-gated", format!("#[cfg(any())]\n{row}")),
        (
            "cfg-gated over several lines",
            format!("#[cfg(\n    any()\n)]\n{row}"),
        ),
        (
            "under an attribute and a doc comment",
            format!("#[cfg(any())]\n/// Row.\n{row}"),
        ),
        (
            "inside a block comment",
            format!("{BLOCK_COMMENT_OPENER}\n{row}*/\n"),
        ),
        (
            "inside a nested block comment closed once on its line",
            format!(
                "{BLOCK_COMMENT_OPENER} a {BLOCK_COMMENT_OPENER} b */\nconst A: u8 = 0;\n{row}*/\n"
            ),
        ),
        (
            "inside a block comment opened after code, below a row",
            format!(
                "const A: u8 = 0; {BLOCK_COMMENT_OPENER}\npub(super) fn harness_b() {{}}\n{row}*/\n"
            ),
        ),
    ];
    for (form, family) in &skipped {
        let families = [("shown", family.as_str())];
        assert_eq!(rows_naming(root, &families, "RenderShown"), 0, "{form}");
        assert_eq!(rows_naming(family, &[], "RenderShown"), 0, "{form}");
    }
    let counted = [
        ("at the top", row.to_owned()),
        (
            "below an item and a doc comment",
            format!("const A: u8 = 0;\n\n/// Row.\n{row}"),
        ),
        (
            "below a closed item",
            format!("mod outer {{\n    fn f() {{}}\n}}\n{row}"),
        ),
        (
            "below a block comment closed on its line",
            format!("{BLOCK_COMMENT_OPENER} rows */\nconst A: u8 = 0;\n{row}"),
        ),
        // The opener's own line is code up to the opener: the row there
        // counts what it names before it, and nothing below it is read.
        (
            "on the line that opens a block comment",
            format!(
                "pub(super) fn harness_a() {{ RenderShown::new(); {BLOCK_COMMENT_OPENER} a note\n    RenderOther::new(); */\n}}\n"
            ),
        ),
    ];
    for (form, family) in &counted {
        let families = [("shown", family.as_str())];
        assert_eq!(rows_naming(root, &families, "RenderShown"), 1, "{form}");
        assert_eq!(rows_naming(family, &[], "RenderShown"), 1, "{form}");
    }
    let (_, on_the_opener_line) = counted.last().expect("the table has cases");
    assert_eq!(rows_naming(on_the_opener_line, &[], "RenderOther"), 0);
}

#[test]
fn the_guard_refuses_a_name_inside_a_longer_one() {
    let root = "fn harness_a() {\n    RenderSliverFloatingHeaderRow::new();\n    my_RenderFloat();\n    RenderFloat2::new();\n}\n";
    assert_eq!(rows_naming(root, &[], "RenderSliverFloatingHeader"), 0);
    assert_eq!(rows_naming(root, &[], "RenderFloat"), 0);
    assert_eq!(rows_naming(root, &[], "RenderSliverFloatingHeaderRow"), 1);
}

#[test]
fn the_guard_refuses_a_family_file_that_is_not_mounted() {
    let family = "pub fn harness_a() {\n    RenderShown::new();\n}\n";
    let families = [("shown", family)];
    let mounted = "#[path = \"harness/shown.rs\"]\nmod shown;\n";
    let refused = [
        ("empty", ""),
        ("only the path line", "#[path = \"harness/shown.rs\"]\n"),
        ("only the mod line", "mod shown;\n"),
        (
            "indented",
            "    #[path = \"harness/shown.rs\"]\n    mod shown;\n",
        ),
        (
            "separated by an item",
            "#[path = \"harness/shown.rs\"]\nfn other() {}\nmod shown;\n",
        ),
        (
            "in the wrong order",
            "mod shown;\n#[path = \"harness/shown.rs\"]\n",
        ),
        (
            "cfg-gated",
            "#[cfg(any())]\n#[path = \"harness/shown.rs\"]\nmod shown;\n",
        ),
        (
            "under another attribute",
            "#[allow(dead_code)]\n#[path = \"harness/shown.rs\"]\nmod shown;\n",
        ),
        (
            "cfg-gated over several lines",
            "#[cfg(\n    any()\n)]\n#[path = \"harness/shown.rs\"]\nmod shown;\n",
        ),
        (
            "cfg-gated with a trailing comment",
            "#[cfg(any())] // gated;\n#[path = \"harness/shown.rs\"]\nmod shown;\n",
        ),
        (
            "cfg-gated over several lines with a trailing comment",
            "#[cfg(\n    any()\n)] // gated;\n#[path = \"harness/shown.rs\"]\nmod shown;\n",
        ),
        (
            "cfg-gated across a blank line and a comment",
            "#[cfg(any())]\n\n// rows\n#[path = \"harness/shown.rs\"]\nmod shown;\n",
        ),
        (
            "line comments",
            "// #[path = \"harness/shown.rs\"]\n// mod shown;\n",
        ),
        (
            "right below a line that does not end an item",
            "mod outer {\n#[path = \"harness/shown.rs\"]\nmod shown;\n}\n",
        ),
        (
            "cfg-gated, the attribute's string holding `;//`",
            "#[cfg(feature = \"a;//b\")]\n#[path = \"harness/shown.rs\"]\nmod shown;\n",
        ),
        (
            "below a one-line attribute and item",
            "#[cfg(any())] const A: u8 = 0;\n#[path = \"harness/shown.rs\"]\nmod shown;\n",
        ),
    ];
    // The opener is spliced in: this file is guard input, and an opener in its
    // code would stop every row below it from counting.
    let pair = "#[path = \"harness/shown.rs\"]\nmod shown;\n";
    let refused_below_a_block_comment = [
        (
            "inside a block comment",
            format!("{BLOCK_COMMENT_OPENER}\n{pair}*/\n"),
        ),
        (
            "inside a block comment, below an item",
            format!("{BLOCK_COMMENT_OPENER}\nconst A: u8 = 0;\n{pair}*/\n"),
        ),
        (
            "inside an indented block comment, below an item",
            format!("    {BLOCK_COMMENT_OPENER}\nconst A: u8 = 0;\n{pair}*/\n"),
        ),
        (
            "inside a nested block comment closed once on its line",
            format!(
                "{BLOCK_COMMENT_OPENER} a {BLOCK_COMMENT_OPENER} b */\nconst A: u8 = 0;\n{pair}*/\n"
            ),
        ),
        (
            "inside a block comment opened after code, below an item",
            format!("const A: u8 = 0; {BLOCK_COMMENT_OPENER}\nconst B: u8 = 0;\n{pair}*/\n"),
        ),
    ];
    let refused = refused
        .map(|(form, root)| (form, root.to_owned()))
        .into_iter()
        .chain(refused_below_a_block_comment);
    for (form, root) in refused {
        assert_eq!(rows_naming(&root, &families, "RenderShown"), 0, "{form}");
        let problems = mount_problems(&root, &["shown"], &["shown".to_owned()]);
        assert_eq!(problems.len(), 1, "{form}: {problems:?}");
    }
    let accepted = [
        ("at the top", mounted),
        (
            "below another mount",
            "#[path = \"harness_snapshot.rs\"]\nmod harness_snapshot;\n\n#[path = \"harness/shown.rs\"]\nmod shown;\n",
        ),
        (
            "below an item and a doc comment",
            "const A: u8 = 0;\n\n/// Rows.\n#[path = \"harness/shown.rs\"]\nmod shown;\n",
        ),
        (
            "with CRLF line ends",
            "fn other() {}\r\n#[path = \"harness/shown.rs\"]\r\nmod shown;\r\n",
        ),
        (
            "below a block comment closed on its line",
            "/* rows */\nconst A: u8 = 0;\n#[path = \"harness/shown.rs\"]\nmod shown;\n",
        ),
    ];
    for (form, root) in accepted {
        assert_eq!(rows_naming(root, &families, "RenderShown"), 1, "{form}");
        assert_eq!(
            mount_problems(root, &["shown"], &["shown".to_owned()]),
            Vec::<String>::new(),
            "{form}"
        );
    }
    assert_eq!(
        mount_problems(
            mounted,
            &["shown"],
            &["shown".to_owned(), "extra".to_owned()]
        ),
        ["extra.rs is not listed in FAMILY_FILES"],
    );
    assert_eq!(
        mount_problems(mounted, &["shown"], &[]),
        ["FAMILY_FILES lists shown, which has no file"],
    );
}

#[test]
fn the_family_macro_reads_the_family_directory() {
    // `include_str!` takes a literal, so the default arm of `family_files!`
    // cannot name `FAMILY_DIRECTORY`; its one line is read from this source.
    let root = include_str!("render_object_harness.rs");
    let default_arms: Vec<&str> = root
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("family_files!(@in \"") && line.ends_with(", $($name),*)"))
        .collect();
    assert_eq!(
        default_arms,
        [format!(
            "family_files!(@in \"{FAMILY_DIRECTORY}\", $($name),*)"
        )],
    );
}

#[test]
fn the_mount_check_takes_a_missing_directory_as_no_files() {
    let scratch = scratch_directory();
    let missing = scratch.path().join(FAMILY_DIRECTORY);
    assert_eq!(family_file_stems(&missing), Vec::<String>::new());
    assert_eq!(
        mount_problems("", &[], &family_file_stems(&missing)),
        Vec::<String>::new()
    );

    std::fs::create_dir(&missing).expect("the scratch directory is writable");
    std::fs::write(missing.join("shown.rs"), "").expect("the scratch directory is writable");
    std::fs::write(missing.join("notes.txt"), "").expect("the scratch directory is writable");
    assert_eq!(family_file_stems(&missing), ["shown"]);

    // Dropping the scratch directory removes it with the files it holds.
    let path = scratch.path().to_owned();
    drop(scratch);
    assert!(!path.exists(), "{}", path.display());
}

#[test]
fn the_mount_check_sorts_the_stems() {
    let paths = ["c.rs", "a.rs", "notes.txt", "d.rs", "b.rs"].map(std::path::PathBuf::from);
    assert_eq!(rs_stems(paths), ["a", "b", "c", "d"]);
}

#[test]
#[should_panic(expected = "cannot read the family directory")]
fn the_mount_check_refuses_a_directory_it_cannot_list() {
    let scratch = scratch_directory();
    let file = scratch.path().join(FAMILY_DIRECTORY);
    std::fs::write(&file, "").expect("the scratch directory is writable");
    let stems = family_file_stems(&file);
    unreachable!("a file listed as a directory gave {stems:?}");
}

/// A directory of the test's own under the system temporary directory,
/// removed with its contents when dropped, after a failed assertion too.
fn scratch_directory() -> tempfile::TempDir {
    tempfile::tempdir().unwrap_or_else(|error| panic!("cannot create a scratch directory: {error}"))
}

#[test]
fn coverage_map_lists_every_render_object_type() {
    // The header's table rows are `//! | `RenderX` | …`; each type once.
    let root = include_str!("render_object_harness.rs");
    let mut mapped: Vec<&str> = root
        .lines()
        .filter_map(|line| line.strip_prefix("//! | `"))
        .filter_map(|rest| rest.split_once('`').map(|(name, _)| name))
        .collect();
    mapped.sort_unstable();
    let mut types = RENDER_OBJECT_TYPES.to_vec();
    types.sort_unstable();
    assert_eq!(mapped, types);
}

#[test]
fn render_object_types_match_exports() {
    let objects_mod = include_str!("../src/lib.rs");
    let mut exported: Vec<&str> = Vec::new();
    let mut in_pub_use = false;
    for line in objects_mod.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("pub use ") {
            in_pub_use = true;
        }
        if in_pub_use {
            for word in trimmed.split(|c: char| !c.is_alphanumeric() && c != '_') {
                if word.starts_with("Render") {
                    exported.push(word);
                }
            }
            if trimmed.ends_with(';') {
                in_pub_use = false;
            }
        }
    }
    exported.sort_unstable();
    exported.dedup();
    // Generic family roots: the catalog targets their concrete aliases
    // (`RenderClipRect`, `RenderPhysicalShape`, `RenderSliverClipRect`,
    // `RenderSliverFloatingPersistentHeader`, …).
    exported.retain(|name| {
        !matches!(
            *name,
            "RenderAnimatedClip"
                | "RenderClip"
                | "RenderPhysicalClip"
                | "RenderSliverClip"
                | "RenderSliverFloatingExtentHeader"
        )
    });

    let mut catalog: Vec<&str> = RENDER_OBJECT_TYPES.to_vec();
    catalog.sort_unstable();

    assert_eq!(
        catalog, exported,
        "RENDER_OBJECT_TYPES must match `pub use` exports in objects/mod.rs",
    );
}

// ── RenderTheater ─────────────────────────────────────────────────────────────

/// The leading `skip_count` children are offstage: not laid out, not painted,
/// not hit-tested. Paint and hit-test order both start at the first onstage
/// child, and layout only walks paint order.
fn harness_theater_skips_leading_children_in_layout_paint_and_hit_test() {
    let run = RenderTester::mount(
        box_node(RenderTheater::new().with_skip_count(1))
            .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("offstage"))
            .child(box_node(RenderColoredBox::green(30.0, 30.0)).label("onstage")),
    )
    .with_constraints(loose(200.0))
    .run_frame();

    assert_eq!(
        run.box_geometry(run.root()),
        Size::new(200.0, 200.0),
        "skipping children must not change the theater's own size",
    );
    assert_eq!(
        run.try_box_geometry(run.id("offstage")),
        None,
        "the skipped child must never be laid out — it has no committed geometry",
    );
    assert_eq!(
        run.box_geometry(run.id("onstage")),
        Size::new(200.0, 200.0),
        "the onstage child is still tight to the theater's size",
    );
    assert_eq!(
        run.hit_first(10.0, 10.0),
        Some(run.id("onstage")),
        "the skipped child must not be hit-testable",
    );

    assert_eq!(
        run.draw_list().colors(),
        [Color::GREEN],
        "the onstage green child paints, the offstage red child does not"
    );
}

// ── Ancestor paint transforms (ADR-0021) ──────────────────────────────────────
//
// `PipelineOwner::transform_to` composes one
// `RenderObject::apply_paint_transform` per level. The default body is the paint
// pipeline's own composition: `paint_effects(size).transform`, then a translation
// by the child's committed offset. A configuration with a `present` hook
// (`RenderRotatedBox`, `RenderFittedBox`, `RenderFractionalTranslation`) answers
// from the hook, in `Mounted`: a plain move has no layer, so the mapping must carry
// the matrix there too. `RenderTransform` overrides for the same reason, and
// `RenderFlow` because its paint bypasses the committed offset altogether (a
// per-child transform scope). These tests pin each of the shapes.

/// Nesting the two override cases inside a transforming ancestor: the walk must
/// compose every level, outermost first.
fn harness_transform_to_composes_a_whole_chain() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderTransform::uniform_scale(2.0)))
            .label("root")
            .child(
                box_node(Mounted::new(RenderFractionalTranslation::translated(
                    TranslationFraction::new(0.5, 0.0),
                )))
                .label("shift")
                .child(box_node(RenderColoredBox::red(20.0, 20.0)).label("child")),
            ),
    )
    .with_constraints(loose(200.0))
    .run_layout();

    let transform = run
        .owner()
        .transform_to(run.id("child"), run.root())
        .expect("descendant");

    // `shift` is 20×20, so it moves the child +10 in x. `root` is 20×20 and
    // scales ×2 about its centre: x' = 2·(10) − 10 = 10, y' = 2·0 − 10 = −10.
    let (x, y) = transform.transform_point(0.0, 0.0);
    assert_transform_point(x, y, 10.0, -10.0, "scale ∘ fractional translation");
}

/// Asserts a transformed point, with the tolerance a 4×4 float matrix needs
/// (a quarter turn leaves ~2e-6 of residue on the zeroed axis).
fn assert_transform_point(x: f64, y: f64, expected_x: f64, expected_y: f64, what: &str) {
    assert!(
        (x - expected_x).abs() < 1e-4 && (y - expected_y).abs() < 1e-4,
        "{what}: expected ({expected_x}, {expected_y}), got ({x}, {y})",
    );
}

// ── RenderSubtreeAnchor (ADR-0021) ───────────────────────────────────────────
//
// The anchor's whole job is identity: publish its own `RenderId` while mounted,
// clear it when it leaves. `attach(RenderInvalidationHandle)` is the first — and only —
// hook where that id exists (`RenderInvalidationHandle::id()`); `detach()` is its mirror.
// Everything else must be invisible.

/// `attach` publishes the render object's **real** id — the one the pipeline
/// knows it by, not a fabricated or zeroed placeholder.
fn harness_subtree_anchor_attach_publishes_the_real_render_id() {
    let anchor = SubtreeAnchor::new();
    assert_eq!(anchor.get(), None, "an anchor names nothing before mount");
    assert!(!anchor.is_anchored());

    let run = RenderTester::mount(
        box_node(Mounted::new(RenderSubtreeAnchor::new(anchor.clone())))
            .label("anchor")
            .child(box_node(RenderColoredBox::red(40.0, 24.0)).label("child")),
    )
    .with_constraints(loose(200.0))
    .run_layout();

    assert_eq!(
        anchor.get(),
        Some(run.id("anchor")),
        "the published id must be the anchor node's own RenderId"
    );
    assert!(anchor.is_anchored());
}

fn harness_sliver_cross_axis_group_allocates_tracks_in_both_physical_axes() {
    use flui_rendering::parent_data::{SliverCrossAxisAllocation, SliverCrossAxisParentData};

    for (axis, cross_axis) in [
        (AxisDirection::TopToBottom, AxisDirection::LeftToRight),
        (AxisDirection::TopToBottom, AxisDirection::RightToLeft),
        (AxisDirection::BottomToTop, AxisDirection::LeftToRight),
        (AxisDirection::LeftToRight, AxisDirection::TopToBottom),
        (AxisDirection::LeftToRight, AxisDirection::BottomToTop),
        (AxisDirection::RightToLeft, AxisDirection::TopToBottom),
    ] {
        let horizontal = axis.axis() == Axis::Horizontal;
        let adapter = |main, label| {
            sliver_node(RenderSliverToBoxAdapter::new()).child(
                box_node(if horizontal {
                    RenderColoredBox::red(main, 200.0)
                } else {
                    RenderColoredBox::red(200.0, main)
                })
                .label(label),
            )
        };
        let track = |allocation| {
            ParentDataSeed::SliverCrossAxis(SliverCrossAxisParentData::new(allocation))
        };
        let group = sliver_node(RenderSliverCrossAxisGroup::new())
            .label("group")
            .child(
                sliver_node(RenderSliverConstrainedCrossAxis::try_new(40.0).unwrap())
                    .label("content_track")
                    .with_parent_data_seed(track(SliverCrossAxisAllocation::Content))
                    .child(adapter(30.0, "a")),
            )
            .child(adapter(60.0, "b").label("one_share"))
            .child(
                adapter(90.0, "c")
                    .label("two_shares")
                    .with_parent_data_seed(track(SliverCrossAxisAllocation::Flex(
                        std::num::NonZeroU32::new(2).unwrap(),
                    ))),
            );
        let run = RenderTester::mount(
            box_node(RenderViewport::with_offset(
                axis,
                cross_axis,
                ScrollPosition::fixed(0.0),
            ))
            .child(group),
        )
        .with_size(if horizontal {
            Size::new(100.0, 160.0)
        } else {
            Size::new(160.0, 100.0)
        })
        .run_frame();
        for (label, extent, forward_cross, main_size) in [
            ("content_track", 40.0, 0.0, 30.0),
            ("one_share", 40.0, 40.0, 60.0),
            ("two_shares", 80.0, 80.0, 90.0),
        ] {
            let cross = if cross_axis.is_reversed() {
                160.0 - forward_cross - extent
            } else {
                forward_cross
            };
            let main = if axis.is_reversed() {
                90.0 - main_size
            } else {
                0.0
            };
            assert_eq!(
                run.offset(run.id(label)),
                if horizontal {
                    Offset::new(main, cross)
                } else {
                    Offset::new(cross, main)
                },
                "{axis:?}/{cross_axis:?}/{label}"
            );
        }
        for (label, cross_extent) in [("a", 40.0), ("b", 40.0), ("c", 80.0)] {
            let size = run.box_geometry(run.id(label));
            assert_eq!(
                if horizontal { size.height } else { size.width },
                cross_extent
            );
        }
        let geometry = run.sliver_geometry(run.id("group"));
        assert_eq!(geometry.scroll_extent, 90.0);
        assert_eq!(geometry.paint_extent, 90.0);
        assert_eq!(geometry.layout_extent, 90.0);
        assert!(geometry.visible);
        assert!(run.painted());
        if axis == AxisDirection::TopToBottom && cross_axis == AxisDirection::LeftToRight {
            for (x, label) in [(5.0, "a"), (45.0, "b"), (85.0, "c")] {
                assert_eq!(run.hit_first(x, 5.0), Some(run.id(label)));
            }
        }
    }
}

#[derive(Debug)]
struct CorrectingTrack {
    corrected: bool,
    layouts: Rc<Cell<usize>>,
}

inspect_nothing!(CorrectingTrack);

impl flui_rendering::traits::RenderSliver for CorrectingTrack {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::SliverLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_rendering::constraints::SliverGeometry> {
        use flui_rendering::constraints::SliverGeometry;
        self.layouts.set(self.layouts.get() + 1);
        if !self.corrected {
            self.corrected = true;
            return Ok(SliverGeometry::scroll_offset_correction(10.0));
        }
        let constraints = ctx.constraints();
        Ok(SliverGeometry::new(
            200.0,
            (200.0 - constraints.scroll_offset).clamp(0.0, constraints.remaining_paint_extent),
            0.0,
        )
        .with_max_paint_extent(200.0))
    }
}

/// A track that paints `extent` from `origin`, relative to its layout offset.
#[derive(Debug)]
struct OriginTrack {
    origin: f64,
    extent: f64,
}

inspect_nothing!(OriginTrack);

impl flui_rendering::traits::RenderSliver for OriginTrack {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        _ctx: &mut flui_rendering::context::SliverLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_rendering::constraints::SliverGeometry> {
        Ok(
            flui_rendering::constraints::SliverGeometry::new(self.extent, self.extent, self.origin)
                .with_max_paint_extent(self.extent),
        )
    }
}

/// Tracks with different paint origins each paint at their own origin: the
/// group starts at the earliest one and spans to the furthest track end.
fn harness_sliver_cross_axis_group_places_tracks_at_their_own_origins() {
    for axis in [AxisDirection::TopToBottom, AxisDirection::BottomToTop] {
        let group = sliver_node(RenderSliverCrossAxisGroup::new())
            .label("group")
            .child(
                sliver_node(OriginTrack {
                    origin: -20.0,
                    extent: 50.0,
                })
                .label("early"),
            )
            .child(
                sliver_node(OriginTrack {
                    origin: 0.0,
                    extent: 50.0,
                })
                .label("flush"),
            );
        let run = RenderTester::mount(
            box_node(RenderViewport::with_offset(
                axis,
                AxisDirection::LeftToRight,
                ScrollPosition::fixed(0.0),
            ))
            .child(group),
        )
        .with_size(Size::new(200.0, 100.0))
        .run_frame();
        let geometry = run.sliver_geometry(run.id("group"));
        assert_eq!(geometry.paint_origin, -20.0, "{axis:?}");
        assert_eq!(geometry.paint_extent, 70.0, "{axis:?}");
        // Inside the group: the early track at its start, the flush one 20
        // later, mirrored from the far edge on a reversed axis.
        let (early, flush) = if axis.is_reversed() {
            (20.0, 0.0)
        } else {
            (0.0, 20.0)
        };
        assert_eq!(run.offset(run.id("early")).dy, early, "{axis:?}");
        assert_eq!(run.offset(run.id("flush")).dy, flush, "{axis:?}");
    }
}

fn harness_sliver_cross_axis_group_composes_pinned_obstruction_and_scroll_corrections() {
    for (offset, paint, header_offset) in
        [(0.0, 100.0, 0.0), (250.0, 50.0, 0.0), (290.0, 10.0, -10.0)]
    {
        let group = sliver_node(RenderSliverCrossAxisGroup::new())
            .label("group")
            .child(
                sliver_node(RenderSliverPinnedPersistentHeader::new(20.0, 80.0))
                    .label("header")
                    .child(box_node(RenderColoredBox::blue(200.0, 80.0)).label("header_content")),
            )
            .child(
                sliver_node(RenderSliverToBoxAdapter::new())
                    .child(box_node(RenderColoredBox::red(200.0, 300.0))),
            );
        let run = RenderTester::mount(
            viewport_with_scroll(offset, group).child(
                sliver_node(RenderSliverToBoxAdapter::new())
                    .child(box_node(RenderColoredBox::green(200.0, 300.0))),
            ),
        )
        .with_size(Size::new(200.0, 100.0))
        .run_frame();
        let geometry = run.sliver_geometry(run.id("group"));
        assert_eq!(geometry.scroll_extent, 300.0);
        assert_eq!(geometry.max_scroll_obstruction_extent, 20.0);
        assert_eq!(geometry.paint_extent, paint);
        assert_eq!(run.offset(run.id("header")).dy, header_offset);
        assert_eq!(run.hit_first(5.0, 5.0), Some(run.id("header_content")));
    }
    use flui_rendering::view::{ScrollPosition, ViewportOffset};
    let position = ScrollPosition::fixed(0.0);
    let layouts = Rc::new(Cell::new(0));
    let group = sliver_node(RenderSliverCrossAxisGroup::new())
        .child(
            sliver_node(RenderSliverToBoxAdapter::new())
                .label("first")
                .child(box_node(RenderSizedBox::new(None, Some(300.0)))),
        )
        .child(
            sliver_node(CorrectingTrack {
                corrected: false,
                layouts: layouts.clone(),
            })
            .label("correcting"),
        );
    let run = RenderTester::mount(
        box_node(RenderViewport::with_offset(
            AxisDirection::TopToBottom,
            AxisDirection::LeftToRight,
            position.clone(),
        ))
        .child(group),
    )
    .with_size(Size::new(200.0, 100.0))
    .run_frame();
    assert_eq!(position.pixels(), 10.0);
    assert_eq!(position.max_scroll_extent(), 200.0);
    assert_eq!(layouts.get(), 2);
    assert_eq!(run.offset(run.id("correcting")), Offset::new(100.0, 0.0));
    assert_eq!(
        run.sliver_geometry(run.id("correcting")).scroll_extent,
        200.0
    );
}

fn harness_sliver_cross_axis_group_refuses_unrepresentable_tracks_and_missing_content_extent() {
    use flui_rendering::parent_data::{SliverCrossAxisAllocation, SliverCrossAxisParentData};
    use flui_rendering::view::{ScrollPosition, ViewportOffset};
    let missing = sliver_node(RenderSliverCrossAxisGroup::new()).child(
        sliver_node(RenderSliverToBoxAdapter::new())
            .with_parent_data_seed(ParentDataSeed::SliverCrossAxis(
                SliverCrossAxisParentData::new(SliverCrossAxisAllocation::Content),
            ))
            .child(box_node(RenderSizedBox::new(Some(10.0), Some(10.0)))),
    );
    let mut position = ScrollPosition::fixed(17.0);
    position.apply_viewport_dimension(100.0);
    position.apply_content_dimensions(0.0, 42.0);
    let viewport = |child| {
        box_node(RenderViewport::with_offset(
            AxisDirection::TopToBottom,
            AxisDirection::LeftToRight,
            position.clone(),
        ))
        .child(child)
    };
    let _ = RenderTester::mount(viewport(missing))
        .with_size(Size::new(100.0, 100.0))
        .run_layout();
    assert_eq!(
        position.max_scroll_extent(),
        42.0,
        "a missing content extent must not publish stand-in dimensions"
    );
    assert_eq!(position.pixels(), 17.0);

    let mut group = sliver_node(RenderSliverCrossAxisGroup::new());
    for _ in 0..11 {
        group = group.child(
            sliver_node(RenderSliverToBoxAdapter::new())
                .child(box_node(RenderSizedBox::new(None, Some(10.0)))),
        );
    }
    let mut run = RenderTester::mount(viewport(group))
        .with_size(Size::new(f64::MAX, 100.0))
        .run_layout();
    assert_eq!(
        position.max_scroll_extent(),
        42.0,
        "unrepresentable track positions must not publish stand-in dimensions"
    );
    assert_eq!(position.pixels(), 17.0);
    run.owner_mut()
        .set_root_constraints(Some(BoxConstraints::tight(Size::new(110.0, 100.0))));
    run.relayout();
    assert_eq!(
        position.max_scroll_extent(),
        0.0,
        "a representable layout must recover"
    );
    assert_eq!(position.pixels(), 0.0);
}

fn harness_sliver_main_axis_group_composes_scroll_extents_and_places_children() {
    let run = RenderTester::mount(viewport(
        sliver_node(RenderSliverMainAxisGroup::new())
            .label("group")
            .child(
                sliver_node(RenderSliverToBoxAdapter::new())
                    .label("first")
                    .child(box_node(RenderSizedBox::fixed(300.0, 80.0))),
            )
            .child(
                sliver_node(RenderSliverToBoxAdapter::new())
                    .label("second")
                    .child(box_node(RenderSizedBox::fixed(300.0, 120.0))),
            ),
    ))
    .with_size(Size::new(300.0, 600.0))
    .run_layout();

    let group = run.sliver_geometry(run.id("group"));
    assert_eq!(
        group.scroll_extent, 200.0,
        "the group's scroll extent is the sum of its children's (80 + 120)",
    );
    assert_eq!(
        group.paint_extent, 200.0,
        "everything fits: paint extent equals the composed extent",
    );
    assert!(group.visible, "a painting group is visible");
    // The second child is placed after the first along the main axis.
    assert_eq!(run.offset(run.id("first")).dy, 0.0);
    assert_eq!(run.offset(run.id("second")).dy, 80.0);
    assert_has_committed_geometry(
        run.render_snapshot()
            .find_by_kind("RenderSliverMainAxisGroup")
            .unique()
            .expect("group in diagnostics"),
    );
}

/// `IntrinsicHeight` cells are measured AND stretched; `Fill` cells are only
/// stretched. That is the whole difference between the two, and it is what
/// decides how tall the row is.
///
/// `IntrinsicHeight` is grouped with `Top`/`Middle`/`Bottom` in the measure
/// pass and with `Fill` in the position pass.
fn harness_table_intrinsic_height_measures_the_row_then_stretches_every_cell_to_it() {
    let run = RenderTester::mount(
        box_node(Mounted::new(
            RenderTable::new(vec![TrackSize::Flex(1.0); 2])
                .with_vertical_alignment(TableCellVerticalAlignment::IntrinsicHeight),
        ))
        .child(box_node(RenderColoredBox::red(100.0, 40.0)).label("short"))
        .child(box_node(RenderColoredBox::green(100.0, 90.0)).label("tall")),
    )
    .with_constraints(table_tight_width_loose_height(200.0, 800.0))
    .run_frame();

    assert_eq!(
        run.box_geometry(run.root()),
        Size::new(200.0, 90.0),
        "the row is as tall as its tallest cell — the short cell was measured, \
         so it took part in deciding that, and the tall one set it",
    );
    assert_eq!(
        run.box_geometry(run.id("short")).height,
        90.0,
        "and the short cell is then stretched to the row it helped size",
    );
    assert_eq!(run.box_geometry(run.id("tall")).height, 90.0);
    assert_eq!(run.offset(run.id("short")), Offset::new(0.0, 0.0));
    assert_eq!(run.offset(run.id("tall")), Offset::new(100.0, 0.0));
}

// ── The placed-generation gate reaches semantics too ──────────────────────

/// Lays out and positions children `0..laid_out`, leaving the rest untouched —
/// the shape of any virtualising parent, and the only way to observe a child
/// that a LATER pass stopped laying out.
#[derive(Debug)]
struct LaysOutFirstN {
    laid_out: usize,
}

inspect_nothing!(LaysOutFirstN);

impl RenderBox for LaysOutFirstN {
    type Arity = flui_foundation::Variable;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<
            '_,
            flui_foundation::Variable,
            flui_rendering::parent_data::BoxParentData,
        >,
    ) -> flui_rendering::RenderResult<Size> {
        Ok({
            let constraints = *ctx.constraints();
            let count = ctx.child_count().min(self.laid_out);
            for i in 0..count {
                let size = ctx.layout_child(i, constraints)?;
                ctx.position_child(i, Offset::new(0.0, i as f64 * size.height));
            }
            constraints.constrain(Size::new(100.0, 100.0))
        })
    }
}

/// A child dropped from a later layout pass takes no hits at the rect it
/// held. Two frames: a child never laid out has size zero and is missed
/// whatever the gate does, so only one that was laid out and then dropped —
/// keeping its old offset and size — tells the gate apart.
fn harness_placed_generation_gate_excludes_a_dropped_child_from_hits() {
    let mut run = RenderTester::mount(
        box_node(LaysOutFirstN { laid_out: 2 })
            .label("host")
            .child(box_node(RenderColoredBox::red(40.0, 20.0)).label("kept"))
            .child(box_node(RenderColoredBox::blue(40.0, 20.0)).label("dropped")),
    )
    .with_constraints(loose(200.0))
    .run_frame();
    let (host, dropped) = (run.root(), run.id("dropped"));
    assert!(
        run.hit(10.0, 30.0).contains(&dropped),
        "precondition: the second child is hit while it is laid out"
    );

    run.update::<LaysOutFirstN>(host, |object| object.laid_out = 1);
    let run = run.run_frame_again();
    assert!(
        !run.hit(10.0, 30.0).contains(&dropped),
        "a child this pass did not lay out takes no hit at its old rect"
    );
    assert!(run.hit(10.0, 10.0).contains(&run.id("kept")));
}

/// A child dropped from a later layout pass contributes no semantics.
///
/// The third walk, after paint and hit-test. A screen reader sent to a row
/// that is no longer laid out lands somewhere with nothing on it — worse than
/// not announcing it.
///
/// This gate was deferred once, because `harness_merge_semantics_collapses_
/// descendant_boundaries` lost a descendant's `is_button` under it. That is no
/// longer true, and the reason is the point: the stamp now carries the issuing
/// parent's identity, so a child its parent NEVER laid out reads as placed
/// (`placed_by == 0`) rather than as skipped. The gate therefore excludes only
/// children a parent once laid out and then dropped — this case — and leaves
/// alone the ones it never touched, which is what that harness fixture has.
fn harness_placed_generation_gate_excludes_a_dropped_child_from_semantics() {
    let labelled = |label: &str| {
        annotated(
            RenderSemanticsAnnotations::from_configuration(labelled(label)).with_container(true),
        )
        .child(box_node(RenderSizedBox::new(Some(40.0), Some(20.0))))
    };

    let run = RenderTester::mount(
        box_node(LaysOutFirstN { laid_out: 2 })
            .label("host")
            .child(labelled("kept"))
            .child(labelled("dropped")),
    )
    .with_constraints(loose(200.0))
    .with_semantics_enabled()
    .run_to_semantics();

    // Pass one lays both out, so the second is stamped and announced. Without
    // this the second child was never stamped at all, which reads as PLACED —
    // and the test would pass with the gate reverted, as its first draft did.
    let host = run.root();
    let announced_first: Vec<String> = run
        .semantics_owner()
        .expect("semantics enabled")
        .tree()
        .iter()
        .filter_map(|(_, node)| node.label().map(ToString::to_string))
        .collect();
    assert!(
        announced_first.iter().any(|l| l.contains("dropped")),
        "precondition: both rows are announced while both are laid out; got \
         {announced_first:?}"
    );

    // Pass two lays out only the first.
    let run = run.edit_and_run_again::<LaysOutFirstN>(host, |object| object.laid_out = 1);

    let owner = run.semantics_owner().expect("semantics enabled");
    let announced: Vec<String> = owner
        .tree()
        .iter()
        .filter_map(|(_, node)| node.label().map(ToString::to_string))
        .collect();

    assert!(
        announced.iter().any(|l| l.contains("kept")),
        "the child this pass laid out is announced; got {announced:?}"
    );
    assert!(
        !announced.iter().any(|l| l.contains("dropped")),
        "a child this pass did not lay out must not be announced at a rect \
         from a pass that no longer holds; got {announced:?}"
    );
}

/// An entry offstage from its VERY FIRST pass publishes no semantics.
///
/// This is the case the placed-generation stamp provably cannot reach, and it
/// is why the per-child visitor exists. The stamp excludes a child a parent
/// *stopped* laying out; a child skipped from pass one was never stamped, and
/// an unstamped child reads as placed by design — the stamp may only remove a
/// child that demonstrably fell out, or a parent laying out through a path of
/// its own would hide its whole subtree.
///
/// Concretely: an app that STARTS with an opaque route above another never
/// lays the lower one out, so a screen reader announced a route the user could
/// neither see nor touch. Push-then-cover was already handled (the entry was
/// laid out once, so its stamp goes stale); this is the other half.
///
/// Red without `RenderTheater::visits_child_for_semantics`: the covered entry
/// is announced.
fn harness_theater_offstage_from_the_first_pass_publishes_no_semantics() {
    let labelled = |label: &str| {
        annotated(
            RenderSemanticsAnnotations::from_configuration(labelled(label)).with_container(true),
        )
        .child(box_node(RenderSizedBox::new(Some(40.0), Some(20.0))))
    };

    // `skip_count = 1` from the start: the bottom entry is never laid out, so
    // nothing ever stamps it.
    let run = RenderTester::mount(
        box_node(RenderTheater::new().with_skip_count(1))
            .child(labelled("covered"))
            .child(labelled("visible")),
    )
    .with_constraints(loose(200.0))
    .with_semantics_enabled()
    .run_to_semantics();

    let announced: Vec<String> = run
        .semantics_owner()
        .expect("semantics enabled")
        .tree()
        .iter()
        .filter_map(|(_, node)| node.label().map(ToString::to_string))
        .collect();

    assert!(
        announced.iter().any(|l| l.contains("visible")),
        "the presented entry must still be announced; got {announced:?}"
    );
    assert!(
        !announced.iter().any(|l| l.contains("covered")),
        "an entry offstage from its first pass must publish no semantics — a \
         screen reader would otherwise find a route the user cannot see or \
         touch; got {announced:?}"
    );
}

/// Entries under a modal one stay onstage behind the dialog but publish no
/// semantics, so a screen reader reaches only the
/// dialog. Red without `semantics_blocked_count` in
/// `visits_child_for_semantics`: the page under the dialog is announced.
fn harness_theater_semantics_blocked_entries_stay_laid_out_but_unannounced() {
    let labelled = |label: &str| {
        annotated(
            RenderSemanticsAnnotations::from_configuration(labelled(label)).with_container(true),
        )
        .child(box_node(RenderSizedBox::new(Some(40.0), Some(20.0))))
    };

    let run = RenderTester::mount(
        box_node(RenderTheater::new().with_semantics_blocked_count(1))
            .child(labelled("page"))
            .child(labelled("dialog")),
    )
    .with_constraints(loose(200.0))
    .with_semantics_enabled()
    .run_to_semantics();

    let announced: Vec<String> = run
        .semantics_owner()
        .expect("semantics enabled")
        .tree()
        .iter()
        .filter_map(|(_, node)| node.label().map(ToString::to_string))
        .collect();
    assert!(
        announced.iter().any(|l| l.contains("dialog")),
        "the modal entry is announced; got {announced:?}"
    );
    assert!(
        !announced.iter().any(|l| l.contains("page")),
        "an entry under a modal one must publish no semantics; got {announced:?}"
    );
}

/// A right-to-left `Row` lays its children out from the right.
///
/// The text direction turns only a horizontal flex, and
/// until now nothing in this crate set `TextDirection::Rtl` at all — the whole
/// suite passes with the flip hard-coded to `false`, so the behaviour lived
/// entirely on widget-level coverage one layer up. This pins it where it is
/// implemented.
fn harness_flex_row_rtl_lays_children_out_from_the_right() {
    let row = |direction| {
        RenderTester::mount(
            box_node(Mounted::new(
                RenderFlex::row()
                    .with_main_axis_alignment(MainAxisAlignment::Start)
                    .with_text_direction(direction),
            ))
            .child(box_node(RenderColoredBox::red(50.0, 20.0)).label("first"))
            .child(box_node(RenderColoredBox::red(50.0, 20.0)).label("second")),
        )
        .with_size(Size::new(300.0, 100.0))
        .run_layout()
    };

    let ltr = row(TextDirection::Ltr);
    let (ltr_first, ltr_second) = (
        ltr.offset(ltr.id("first")).dx,
        ltr.offset(ltr.id("second")).dx,
    );
    assert_eq!(
        (ltr_first, ltr_second),
        (0.0, 50.0),
        "premise: left-to-right packs from the left, in declaration order"
    );

    let rtl = row(TextDirection::Rtl);
    let (rtl_first, rtl_second) = (
        rtl.offset(rtl.id("first")).dx,
        rtl.offset(rtl.id("second")).dx,
    );
    assert_eq!(
        (rtl_first, rtl_second),
        (250.0, 200.0),
        "right-to-left packs from the right, so the FIRST child sits rightmost \
         — the declaration order is unchanged, the axis is reversed"
    );
    assert!(
        rtl_first > rtl_second,
        "and the two must not merely be translated together: the first child \
         has to end up further right than the second"
    );
}

/// A right-to-left horizontal `Wrap` packs its run against the RIGHT edge.
///
/// `RenderWrap` documented "no axis flipping" until this landed, so nothing in
/// the crate set a direction on it.
///
/// The children are deliberately UNEQUAL (40 then 80) and the container leaves
/// free space. Both matter, and an earlier version of this test had neither:
///
/// * equal children hide a size/index mismatch — positioning child *i* while
///   advancing the cursor by child *j*'s extent overlaps them, and two same-size
///   children make that invisible;
/// * with no free space, `Start` lands on the same coordinate whether or not
///   the alignment itself is flipped, so the test cannot see that half at all.
fn harness_wrap_horizontal_rtl_packs_its_run_against_the_right_edge() {
    let wrap = |direction| {
        RenderTester::mount(
            box_node(Mounted::new(
                RenderWrap::new()
                    .with_direction(Axis::Horizontal)
                    .with_text_direction(direction),
            ))
            .child(box_node(RenderColoredBox::red(40.0, 20.0)).label("narrow"))
            .child(box_node(RenderColoredBox::red(80.0, 20.0)).label("wide")),
        )
        .with_size(Size::new(200.0, 100.0))
        .run_layout()
    };

    let ltr = wrap(TextDirection::Ltr);
    assert_eq!(
        (
            ltr.offset(ltr.id("narrow")).dx,
            ltr.offset(ltr.id("wide")).dx
        ),
        (0.0, 40.0),
        "premise: left-to-right packs against the LEFT edge in declaration \
         order, so the 40px child sits at 0 and the 80px one directly after it"
    );

    let rtl = wrap(TextDirection::Rtl);
    let (narrow, wide) = (
        rtl.offset(rtl.id("narrow")).dx,
        rtl.offset(rtl.id("wide")).dx,
    );
    assert_eq!(
        (narrow, wide),
        (160.0, 80.0),
        "right-to-left packs against the RIGHT edge: the run's 120px of content \
         starts at x=80, the FIRST child takes the rightmost 40px at x=160, and \
         the second sits immediately left of it"
    );
    // The two children must ABUT, not overlap. `narrow` spans [160,200) and
    // `wide` spans [80,160). Advancing the cursor by the wrong child's extent
    // is exactly what produces an overlap here.
    assert_eq!(
        wide + 80.0,
        narrow,
        "the wide child's right edge must meet the narrow child's left edge -- \
         a cursor advanced by the other child's extent overlaps them instead"
    );
}

fn harness_subtree_anchor_detach_preserves_replacement_publication() {
    use flui_rendering::pipeline::PipelineOwner;
    use flui_rendering::protocol::BoxProtocol;
    let anchor = SubtreeAnchor::new();
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let first = owner.insert::<BoxProtocol>(Box::new(Mounted::new(RenderSubtreeAnchor::new(
        anchor.clone(),
    ))));
    let second = owner.insert::<BoxProtocol>(Box::new(Mounted::new(RenderSubtreeAnchor::new(
        anchor.clone(),
    ))));
    assert_eq!(anchor.get(), Some(second));
    owner.remove_render_object(first);
    assert_eq!(anchor.get(), Some(second));
    owner.remove_render_object(second);
    assert_eq!(anchor.get(), None);
}

// ============================================================================
// Family tables: one `#[test]` per family, one row per render object
// ============================================================================

type Case = (&'static str, fn());

/// Runs every row of a family and names each failing row, so one broken
/// render object cannot hide the rest of its family.
fn run_family(family: &str, cases: &[Case]) {
    let mut failed = Vec::new();
    for &(name, case) in cases {
        if flui_foundation::panic::catch(case).is_err() {
            failed.push(name);
        }
    }
    assert!(failed.is_empty(), "{family}: failing rows: {failed:?}");
}

#[test]
fn family_sizing() {
    run_family(
        "sizing",
        &[
            (
                "baseline_dry_layout_matches_its_positioned_child",
                harness_baseline_dry_layout_matches_its_positioned_child,
            ),
            (
                "skeleton_dry_layout_matches_its_width_factor",
                harness_skeleton_dry_layout_matches_its_width_factor,
            ),
            (
                "sized_box_forces_dimensions",
                harness_sized_box_forces_dimensions,
            ),
            (
                "aspect_ratio_enforces_ratio",
                harness_aspect_ratio_enforces_ratio,
            ),
            (
                "aspect_ratio_unbounded_minima_remain_finite",
                harness_aspect_ratio_unbounded_minima_remain_finite,
            ),
            (
                "aspect_ratio_infinite_minima_reject_without_panicking",
                harness_aspect_ratio_infinite_minima_reject_without_panicking,
            ),
            (
                "constrained_box_enforces_minimums",
                harness_constrained_box_enforces_minimums,
            ),
            (
                "constrained_box_preserves_large_finite_bound",
                harness_constrained_box_preserves_large_finite_bound,
            ),
            (
                "constrained_box_keeps_hundredth_quantization",
                harness_constrained_box_keeps_hundredth_quantization,
            ),
            (
                "limited_box_caps_unbounded_width_in_row",
                harness_limited_box_caps_unbounded_width_in_row,
            ),
            (
                "fitted_box_preserves_aspect_ratio_when_sizing_box",
                harness_fitted_box_preserves_aspect_ratio_when_sizing_box,
            ),
            (
                "fractionally_sized_box_applies_width_factor",
                harness_fractionally_sized_box_applies_width_factor,
            ),
            (
                "fractionally_sized_box_hits_its_child_where_layout_put_it",
                harness_fractionally_sized_box_hits_its_child_where_layout_put_it,
            ),
            (
                "constrained_overflow_box_max_fit_claims_full_parent",
                harness_constrained_overflow_box_max_fit_claims_full_parent,
            ),
            (
                "sized_overflow_box_child_lays_out_under_incoming_constraints",
                harness_sized_overflow_box_child_lays_out_under_incoming_constraints,
            ),
            (
                "constraints_transform_box_reports_overflow_when_child_exceeds_own_size",
                harness_constraints_transform_box_reports_overflow_when_child_exceeds_own_size,
            ),
            (
                "rotated_box_odd_turns_swaps_axes",
                harness_rotated_box_odd_turns_swaps_axes,
            ),
            (
                "layout_builder_publishes_the_real_incoming_constraints",
                harness_layout_builder_publishes_the_real_incoming_constraints,
            ),
            (
                "layout_builder_without_a_child_takes_its_smallest_size",
                harness_layout_builder_without_a_child_takes_its_smallest_size,
            ),
        ],
    );
}

#[test]
fn family_intrinsics() {
    run_family(
        "intrinsics",
        &[
            (
                "intrinsic_width_shrink_wrapping_width_oracle",
                harness_intrinsic_width_shrink_wrapping_width_oracle,
            ),
            (
                "intrinsic_width_preserves_size_with_tiny_step",
                harness_intrinsic_width_preserves_size_with_tiny_step,
            ),
            (
                "intrinsic_width_rounds_up_to_ordinary_step",
                harness_intrinsic_width_rounds_up_to_ordinary_step,
            ),
            (
                "dry_layout_child_intrinsic_channel_matches_standalone_query",
                harness_dry_layout_child_intrinsic_channel_matches_standalone_query,
            ),
            (
                "intrinsic_height_shrink_wrapping_height_oracle",
                harness_intrinsic_height_shrink_wrapping_height_oracle,
            ),
        ],
    );
}

#[test]
fn family_alignment() {
    run_family(
        "alignment",
        &[
            (
                "positioned_baselines_answer_no_infinite_sum",
                harness_positioned_baselines_answer_no_infinite_sum,
            ),
            (
                "wrap_reports_its_highest_positioned_baseline",
                harness_wrap_reports_its_highest_positioned_baseline,
            ),
            (
                "theater_baselines_follow_only_onstage_children",
                harness_theater_baselines_follow_only_onstage_children,
            ),
            (
                "offstage_and_layout_builder_forward_live_baselines",
                harness_offstage_and_layout_builder_forward_live_baselines,
            ),
            (
                "single_child_layouts_preserve_live_and_dry_baselines",
                harness_single_child_layouts_preserve_live_and_dry_baselines,
            ),
            (
                "deep_proxy_nesting_preserves_live_baselines",
                harness_deep_proxy_nesting_preserves_live_baselines,
            ),
            (
                "padding_deflates_child_offset",
                harness_padding_deflates_child_offset,
            ),
            ("center_centers_child", harness_center_centers_child),
            (
                "align_bottom_right_places_child_at_free_space",
                harness_align_bottom_right_places_child_at_free_space,
            ),
            (
                "baseline_positions_text_at_offset",
                harness_baseline_positions_text_at_offset,
            ),
            (
                "baseline_dry_baseline_recomputes_per_kind_offsets_after_relayout",
                harness_baseline_dry_baseline_recomputes_per_kind_offsets_after_relayout,
            ),
            (
                "ignore_baseline_hides_its_child_from_a_baseline_row",
                harness_ignore_baseline_hides_its_child_from_a_baseline_row,
            ),
            (
                "fractional_translation_hits_shifted_child_outside_own_bounds",
                harness_fractional_translation_hits_shifted_child_outside_own_bounds,
            ),
            (
                "custom_single_child_layout_positions_child_with_delegate",
                harness_custom_single_child_layout_positions_child_with_delegate,
            ),
            (
                "custom_multi_child_layout_positions_children_by_layout_id",
                harness_custom_multi_child_layout_positions_children_by_layout_id,
            ),
        ],
    );
}

#[test]
fn family_content_paint() {
    run_family(
        "content_paint",
        &[
            (
                "custom_paint_preserves_child_baselines",
                harness_custom_paint_preserves_child_baselines,
            ),
            (
                "colored_box_self_describes_and_paints",
                harness_colored_box_self_describes_and_paints,
            ),
            (
                "render_error_box_fills_bounded_constraints_and_paints",
                harness_render_error_box_fills_bounded_constraints_and_paints,
            ),
            (
                "render_error_box_falls_back_to_a_finite_extent_on_an_unbounded_axis",
                harness_render_error_box_falls_back_to_a_finite_extent_on_an_unbounded_axis,
            ),
            (
                "custom_paint_orders_background_child_foreground",
                harness_custom_paint_orders_background_child_foreground,
            ),
            ("metadata_with_payload", harness_metadata_with_payload),
            (
                "decorated_box_circle_shape_hit_test_misses_the_corner",
                harness_decorated_box_circle_shape_hit_test_misses_the_corner,
            ),
            (
                "decorated_box_pill_hits_the_painted_radius",
                harness_decorated_box_pill_hits_the_painted_radius,
            ),
            (
                "decorated_box_paints_background_before_child",
                harness_decorated_box_paints_background_before_child,
            ),
            (
                "container_paints_its_colours_behind_its_child",
                harness_container_paints_its_colours_behind_its_child,
            ),
            (
                "container_matches_the_widget_stack_it_collapses",
                harness_container_matches_the_widget_stack_it_collapses,
            ),
            (
                "container_childless_fills_bounded_and_collapses_unbounded",
                harness_container_childless_fills_bounded_and_collapses_unbounded,
            ),
            (
                "container_insets_its_child_by_its_resolved_border",
                harness_container_insets_its_child_by_its_resolved_border,
            ),
            (
                "a_ratio_change_lays_out_the_nodes_that_read_it",
                harness_a_ratio_change_lays_out_the_nodes_that_read_it,
            ),
            (
                "container_singular_transform_paints_and_hits_nothing",
                harness_container_singular_transform_paints_and_hits_nothing,
            ),
            (
                "container_hits_its_child_across_its_inset_box",
                harness_container_hits_its_child_across_its_inset_box,
            ),
            (
                "a_transform_of_no_depth_shows_and_hits_its_child",
                harness_a_transform_of_no_depth_shows_and_hits_its_child,
            ),
            (
                "container_transform_change_patches_only_a_kept_layer",
                harness_container_transform_change_patches_only_a_kept_layer,
            ),
        ],
    );
}

#[test]
fn family_text_and_image() {
    run_family(
        "text_and_image",
        &[
            (
                "image_extreme_scale_preserves_constrained_aspect_and_paint",
                harness_image_extreme_scale_preserves_constrained_aspect_and_paint,
            ),
            (
                "image_paints_placeholder_frame",
                harness_image_paints_placeholder_frame,
            ),
            (
                "texture_fills_its_box_and_repaints_on_another_texture",
                harness_texture_fills_its_box_and_repaints_on_another_texture,
            ),
            (
                "scene3d_view_paints_its_scene_and_is_hit_only_on_a_mesh",
                harness_scene3d_view_paints_its_scene_and_is_hit_only_on_a_mesh,
            ),
            (
                "scene3d_view_enters_its_child_where_a_hit_lands_on_its_surface",
                harness_scene3d_view_enters_its_child_where_a_hit_lands_on_its_surface,
            ),
            (
                "scene3d_view_enters_the_child_of_the_nearest_mesh",
                harness_scene3d_view_enters_the_child_of_the_nearest_mesh,
            ),
            (
                "image_placement_slices_and_repeats_in_logical_units",
                harness_image_placement_slices_and_repeats_in_logical_units,
            ),
            (
                "paragraph_paints_text_frame",
                harness_paragraph_paints_text_frame,
            ),
            (
                "paragraph_describes_one_run_as_text_and_several_as_runs",
                harness_paragraph_describes_one_run_as_text_and_several_as_runs,
            ),
            (
                "paragraph_publishes_runs_only_while_selectable",
                harness_paragraph_publishes_runs_only_while_selectable,
            ),
            (
                "paragraph_cuts_its_runs_at_a_renamed_span",
                harness_paragraph_cuts_its_runs_at_a_renamed_span,
            ),
            (
                "paragraph_tells_which_links_show_whenever_its_links_change",
                harness_paragraph_tells_which_links_show_whenever_its_links_change,
            ),
            (
                "paragraph_finds_a_link_behind_a_box",
                harness_paragraph_finds_a_link_behind_a_box,
            ),
            (
                "paragraph_in_another_size_changes_its_semantics_too",
                harness_paragraph_in_another_size_changes_its_semantics_too,
            ),
            (
                "a_weight_adjustment_past_the_largest_is_set_once",
                harness_a_weight_adjustment_past_the_largest_is_set_once,
            ),
            (
                "paragraph_paints_its_selection_behind_the_glyphs",
                harness_paragraph_paints_its_selection_behind_the_glyphs,
            ),
            (
                "icon_resolves_square_and_optional_glyph_together",
                harness_icon_resolves_square_and_optional_glyph_together,
            ),
            (
                "paragraph_follows_its_live_color",
                live_paint::harness_paragraph_follows_its_live_color,
            ),
            (
                "icon_follows_its_live_color",
                live_paint::harness_icon_follows_its_live_color,
            ),
            (
                "icon_without_a_glyph_retains_its_committed_size_answer",
                harness_icon_without_a_glyph_retains_its_committed_size_answer,
            ),
            (
                "icon_equal_inputs_install_the_new_measurement_attempt",
                harness_icon_equal_inputs_install_the_new_measurement_attempt,
            ),
            (
                "icon_zero_side_without_a_glyph_remains_empty",
                harness_icon_zero_side_without_a_glyph_remains_empty,
            ),
            (
                "icon_mirrored_paints_its_glyph_flipped_about_its_box",
                harness_icon_mirrored_paints_its_glyph_flipped_about_its_box,
            ),
            (
                "icon_pending_layout_withdraws_old_glyph_geometry",
                harness_icon_pending_layout_withdraws_old_glyph_geometry,
            ),
            (
                "icon_takes_a_colour_over_the_glyph_it_has",
                icon::harness_icon_takes_a_colour_over_the_glyph_it_has,
            ),
            (
                "icon_of_a_listed_family_stands_as_one_of_its_own",
                icon::harness_icon_of_a_listed_family_stands_as_one_of_its_own,
            ),
            (
                "editable_lays_out_and_paints_collapsed_caret",
                harness_editable_lays_out_and_paints_collapsed_caret,
            ),
            (
                "editable_paints_the_selection_behind_the_glyphs",
                harness_editable_paints_the_selection_behind_the_glyphs,
            ),
            (
                "editable_direction_relays_out_and_describes_again",
                harness_editable_direction_relays_out_and_describes_again,
            ),
            (
                "editable_composing_underline_is_the_span_underline_of_its_bytes",
                harness_editable_composing_underline_is_the_span_underline_of_its_bytes,
            ),
            (
                "editable_lines_bound_its_height",
                editable_lines::harness_editable_lines_bound_its_height,
            ),
            (
                "editable_lines_count_in_the_height_of_its_text",
                editable_lines::harness_editable_lines_count_in_the_height_of_its_text,
            ),
            (
                "editable_lines_underline_the_misspelled_words_in_view",
                editable_lines::harness_editable_lines_underline_the_misspelled_words_in_view,
            ),
            (
                "editable_lines_wrap_at_its_width",
                editable_lines::harness_editable_lines_wrap_at_its_width,
            ),
            (
                "editable_lines_place_a_caret_as_one_line_does",
                editable_lines::harness_editable_lines_place_a_caret_as_one_line_does,
            ),
            (
                "editable_lines_show_a_caret_in_the_frame_that_moves_it",
                editable_lines::harness_editable_lines_show_a_caret_in_the_frame_that_moves_it,
            ),
            (
                "editable_lines_stay_put_until_they_take_input",
                editable_lines::harness_editable_lines_stay_put_until_they_take_input,
            ),
            (
                "editable_lines_follow_a_position_written_elsewhere",
                editable_lines::harness_editable_lines_follow_a_position_written_elsewhere,
            ),
            (
                "editable_lines_keep_a_place_a_line_past_the_caret",
                editable_lines::harness_editable_lines_keep_a_place_a_line_past_the_caret,
            ),
            (
                "editable_lines_change_while_mounted",
                editable_lines::harness_editable_lines_change_while_mounted,
            ),
            (
                "editable_lines_listen_while_attached",
                editable_lines::harness_editable_lines_listen_while_attached,
            ),
            (
                "editable_lines_step_keeps_its_x",
                editable_lines::harness_editable_lines_step_keeps_its_x,
            ),
            (
                "editable_lines_highlight_what_is_in_view",
                editable_lines::harness_editable_lines_highlight_what_is_in_view,
            ),
            (
                "editable_lines_mark_a_break_past_the_end_of_its_line",
                editable_lines::harness_editable_lines_mark_a_break_past_the_end_of_its_line,
            ),
            (
                "editable_lines_scroll_no_text_that_fits",
                editable_lines::harness_editable_lines_scroll_no_text_that_fits,
            ),
            (
                "editable_lines_wrap_at_the_same_width_in_every_measurement",
                editable_lines::harness_editable_lines_wrap_at_the_same_width_in_every_measurement,
            ),
            (
                "editable_lines_show_a_caret_whose_offset_stands",
                editable_lines::harness_editable_lines_show_a_caret_whose_offset_stands,
            ),
            (
                "editable_lines_publish_each_line_where_it_is_painted",
                editable_lines::harness_editable_lines_publish_each_line_where_it_is_painted,
            ),
            (
                "editable_lines_cut_a_long_line_into_runs",
                editable_lines::harness_editable_lines_cut_a_long_line_into_runs,
            ),
            (
                "editable_lines_keep_the_selection_inside_a_shorter_text",
                editable_lines::harness_editable_lines_keep_the_selection_inside_a_shorter_text,
            ),
            (
                "editable_lines_publish_what_a_new_field_would",
                editable_lines::harness_editable_lines_publish_what_a_new_field_would,
            ),
            (
                "editable_lines_paint_what_is_in_view",
                editable_lines::harness_editable_lines_paint_what_is_in_view,
            ),
            (
                "editable_lines_take_the_settings_of_one_line",
                editable_lines::harness_editable_lines_take_the_settings_of_one_line,
            ),
        ],
    );
}

#[test]
fn family_clips_and_effects() {
    run_family(
        "clips_and_effects",
        &[
            ("clip_rect_self_describes", harness_clip_rect_self_describes),
            ("clip_rrect_wraps_child", harness_clip_rrect_wraps_child),
            (
                "clip_rrect_pill_hit_tests_the_painted_radius",
                harness_clip_rrect_pill_hit_tests_the_painted_radius,
            ),
            (
                "clip_rsuperellipse_hit_tests_the_drawn_curve",
                harness_clip_rsuperellipse_hit_tests_the_drawn_curve,
            ),
            ("clip_oval_wraps_child", harness_clip_oval_wraps_child),
            ("clip_path_wraps_child", harness_clip_path_wraps_child),
            (
                "shader_mask_paints_with_shader_mask_layer",
                harness_shader_mask_paints_with_shader_mask_layer,
            ),
            (
                "backdrop_filter_paints_with_backdrop_filter_layer",
                harness_backdrop_filter_paints_with_backdrop_filter_layer,
            ),
            (
                "annotated_region_is_found_in_the_scene_over_its_box",
                harness_annotated_region_is_found_in_the_scene_over_its_box,
            ),
            (
                "backdrop_filter_carries_its_group_to_the_layer",
                harness_backdrop_filter_carries_its_group_to_the_layer,
            ),
            (
                "backdrop_filter_transform_follows_its_node",
                harness_backdrop_filter_transform_follows_its_node,
            ),
            (
                "opacity_paints_with_alpha_layer",
                harness_opacity_paints_with_alpha_layer,
            ),
            (
                "animated_opacity_paint_alpha_tracks_controller_value_at_0_partial_255",
                harness_animated_opacity_paint_alpha_tracks_controller_value_at_0_partial_255,
            ),
            (
                "animated_opacity_owner_release_releases_its_animation_parent",
                harness_animated_opacity_owner_release_releases_its_animation_parent,
            ),
            (
                "animated_opacity_completion_survives_dirty_backpressure",
                harness_animated_opacity_completion_survives_dirty_backpressure,
            ),
            (
                "animated_opacity_completion_survives_wake_failure",
                harness_animated_opacity_completion_survives_wake_failure,
            ),
            (
                "animated_transform_tick_dirty_marking",
                harness_animated_transform_tick_dirty_marking,
            ),
            (
                "animated_transform_states_its_motion",
                transform_motion::harness_animated_transform_states_its_motion,
            ),
            (
                "animated_matrix_is_shown_as_the_animation_goes",
                transform_motion::harness_animated_matrix_is_shown_as_the_animation_goes,
            ),
            (
                "animated_matrix_pivots_about_its_alignment",
                transform_motion::harness_animated_matrix_pivots_about_its_alignment,
            ),
            (
                "an_animated_transforms_track_follows_its_node",
                transform_motion::harness_an_animated_transforms_track_follows_its_node,
            ),
            (
                "an_animated_transform_that_loses_its_layer_is_repainted",
                transform_motion::harness_an_animated_transform_that_loses_its_layer_is_repainted,
            ),
            (
                "a_drawn_track_rests_where_its_picture_does",
                transform_motion::harness_a_drawn_track_rests_where_its_picture_does,
            ),
            (
                "a_track_that_cannot_be_drawn_leaves_the_value",
                transform_motion::harness_a_track_that_cannot_be_drawn_leaves_the_value,
            ),
            (
                "a_turn_past_counting_shows_its_child",
                transform_motion::harness_a_turn_past_counting_shows_its_child,
            ),
            (
                "a_transform_pivots_about_its_alignment_and_its_origin",
                transform_motion::harness_a_transform_pivots_about_its_alignment_and_its_origin,
            ),
            (
                "a_moving_translation_owns_a_layer",
                transform_motion::harness_a_moving_translation_owns_a_layer,
            ),
            (
                "a_tracked_transform_is_hit_where_its_track_puts_it",
                transform_motion::harness_a_tracked_transform_is_hit_where_its_track_puts_it,
            ),
            (
                "animated_transform_translates_by_logical_pixels",
                harness_animated_transform_translates_by_logical_pixels,
            ),
            (
                "animated_transform_singular_paints_and_hits_nothing",
                harness_animated_transform_singular_paints_and_hits_nothing,
            ),
            (
                "animated transform completion keeps semantics after wake failure",
                harness_animated_transform_completion_keeps_semantics_after_wake_failure,
            ),
            (
                "animated_transform_non_finite_sample_keeps_the_last_matrix",
                harness_animated_transform_non_finite_sample_keeps_the_last_matrix,
            ),
            (
                "animated_transform_reads_only_its_cached_sample",
                harness_animated_transform_reads_only_its_cached_sample,
            ),
            (
                "animated_transform_releases_proxy_after_tree_drop",
                harness_animated_transform_releases_proxy_after_tree_drop,
            ),
            (
                "animated_align_tick_moves_the_child",
                harness_animated_align_tick_moves_the_child,
            ),
            (
                "animated_size_factor_sizes_the_box_and_answers_queries",
                harness_animated_size_factor_sizes_the_box_and_answers_queries,
            ),
            (
                "animated_align_refuses_a_non_finite_sample",
                harness_animated_align_refuses_a_non_finite_sample,
            ),
            (
                "animated_inset_tick_places_the_child_at_the_rect",
                harness_animated_inset_tick_places_the_child_at_the_rect,
            ),
            (
                "animated_decorated_box_tick_repaints_without_layout",
                harness_animated_decorated_box_tick_repaints_without_layout,
            ),
            (
                "animated_decorated_box_releases_proxy_after_tree_drop",
                harness_animated_decorated_box_releases_proxy_after_tree_drop,
            ),
            (
                "animated_decorated_box_states_its_track_until_it_settles",
                harness_animated_decorated_box_states_its_track_until_it_settles,
            ),
            (
                "animated_inset_clips_a_child_outside_its_box",
                harness_animated_inset_clips_a_child_outside_its_box,
            ),
            (
                "animated_inset_live_baseline_matches_dry",
                harness_animated_inset_live_baseline_matches_dry,
            ),
            (
                "animated_inset_overflowing_insets_keep_finite_geometry",
                harness_animated_inset_overflowing_insets_keep_finite_geometry,
            ),
            (
                "animated_size_factor_overflowing_factor_keeps_finite_geometry",
                harness_animated_size_factor_overflowing_factor_keeps_finite_geometry,
            ),
            (
                "animated_align_extreme_alignment_keeps_a_finite_offset",
                harness_animated_align_extreme_alignment_keeps_a_finite_offset,
            ),
            (
                "skeleton_retries_a_delivery_whose_wake_failed",
                harness_skeleton_retries_a_delivery_whose_wake_failed,
            ),
            (
                "skeleton_repaints_nothing_for_a_tick_of_the_same_phase",
                harness_skeleton_repaints_nothing_for_a_tick_of_the_same_phase,
            ),
            (
                "skeleton_does_not_retry_a_delivery_already_running",
                harness_skeleton_does_not_retry_a_delivery_already_running,
            ),
            (
                "oversized_child_keeps_centre_and_right_alignment",
                harness_oversized_child_keeps_centre_and_right_alignment,
            ),
            (
                "oversized_child_keeps_paint_and_semantics_finite",
                harness_oversized_child_keeps_paint_and_semantics_finite,
            ),
            (
                "nested_extreme_alignments_keep_paint_and_semantics_finite",
                harness_nested_extreme_alignments_keep_paint_and_semantics_finite,
            ),
            (
                "skeleton_nested_publication_rides_the_running_request",
                harness_skeleton_nested_publication_rides_the_running_request,
            ),
            (
                "animated_inset_clips_its_child_semantics",
                harness_animated_inset_clips_its_child_semantics,
            ),
            (
                "animated_inset_extreme_baseline_stays_finite",
                harness_animated_inset_extreme_baseline_stays_finite,
            ),
            (
                "aligning_boxes_saturate_an_overflowing_dry_baseline",
                harness_aligning_boxes_saturate_an_overflowing_dry_baseline,
            ),
            (
                "baseline_saturates_an_overflowing_alternate_baseline",
                harness_baseline_saturates_an_overflowing_alternate_baseline,
            ),
            (
                "transform_paints_with_transform_layer",
                harness_transform_paints_with_transform_layer,
            ),
            (
                "transform_to_composes_a_whole_chain",
                harness_transform_to_composes_a_whole_chain,
            ),
            (
                "repaint_boundary_splits_layer_tree",
                harness_repaint_boundary_splits_layer_tree,
            ),
            (
                "physical_model_elevation_casts_shadow_before_fill_and_child",
                harness_physical_model_elevation_casts_shadow_before_fill_and_child,
            ),
            (
                "physical_model_without_child_paints_its_surface",
                harness_physical_model_without_child_paints_its_surface,
            ),
            (
                "physical_model_draws_each_outline_as_the_simplest_shape",
                harness_physical_model_draws_each_outline_as_the_simplest_shape,
            ),
            (
                "physical_model_unusable_elevation_casts_no_shadow",
                harness_physical_model_unusable_elevation_casts_no_shadow,
            ),
            (
                "physical_model_paints_its_side_along_its_outline",
                harness_physical_model_paints_its_side_along_its_outline,
            ),
            (
                "physical_model_clip_leaves_a_side_outside_whole",
                harness_physical_model_clip_leaves_a_side_outside_whole,
            ),
            (
                "physical_model_transparent_shadow_records_nothing",
                harness_physical_model_transparent_shadow_records_nothing,
            ),
            (
                "physical_shape_live_values_repaint_without_layout",
                harness_physical_shape_live_values_repaint_without_layout,
            ),
            (
                "physical_shape_detached_live_values_mark_nothing",
                harness_physical_shape_detached_live_values_mark_nothing,
            ),
            (
                "physical_shape_swapped_live_value_resubscribes_once",
                harness_physical_shape_swapped_live_value_resubscribes_once,
            ),
            (
                "decorated_box_live_fill_and_border_repaint_without_layout",
                live_paint::harness_decorated_box_live_fill_and_border_repaint_without_layout,
            ),
            (
                "decorated_box_swapped_live_value_follows_the_new_source",
                live_paint::harness_decorated_box_swapped_live_value_follows_the_new_source,
            ),
            (
                "physical_shape_values_of_one_source_subscribe_once",
                harness_physical_shape_values_of_one_source_subscribe_once,
            ),
            (
                "physical_shape_hit_test_triangular_clipper",
                harness_physical_shape_hit_test_triangular_clipper,
            ),
            (
                "clip_path_function_runs_once_for_the_hits_of_a_size",
                harness_clip_path_function_runs_once_for_the_hits_of_a_size,
            ),
        ],
    );
}

#[test]
fn family_layer_links() {
    run_family(
        "layer_links",
        &[
            (
                "leader_layer_always_pushes_layer_even_with_zero_children",
                harness_leader_layer_always_pushes_layer_even_with_zero_children,
            ),
            (
                "leader_and_follower_children_are_painted_in_their_places",
                harness_leader_and_follower_children_are_painted_in_their_places,
            ),
            (
                "follower_layer_hit_tests_at_resolved_position_across_repaint_boundaries",
                harness_follower_layer_hit_tests_at_resolved_position_across_repaint_boundaries,
            ),
            (
                "follower_layer_hit_tests_under_a_scaled_leader",
                harness_follower_layer_hit_tests_under_a_scaled_leader,
            ),
            (
                "follower_layer_follows_the_newest_claim",
                harness_follower_layer_follows_the_newest_claim,
            ),
            (
                "follower_layer_a_claim_a_listener_refuses_does_not_stand",
                harness_follower_layer_a_claim_a_listener_refuses_does_not_stand,
            ),
            (
                "follower_layer_hides_with_a_clipped_leader",
                harness_follower_layer_hides_with_a_clipped_leader,
            ),
            (
                "a_leader_in_a_mask_of_no_size_still_leads",
                harness_a_leader_in_a_mask_of_no_size_still_leads,
            ),
            (
                "follower_layer_hit_tests_where_its_offset_content_paints",
                harness_follower_layer_hit_tests_where_its_offset_content_paints,
            ),
            (
                "subtree_anchor_attach_publishes_the_real_render_id",
                harness_subtree_anchor_attach_publishes_the_real_render_id,
            ),
            (
                "subtree_anchor_detach_preserves_replacement_publication",
                harness_subtree_anchor_detach_preserves_replacement_publication,
            ),
        ],
    );
}

#[test]
fn family_visibility() {
    run_family(
        "visibility",
        &[
            (
                "offstage_hidden_collapses_and_misses_hits",
                harness_offstage_hidden_collapses_and_misses_hits,
            ),
            (
                "offstage_reports_no_input_region",
                harness_offstage_reports_no_input_region,
            ),
            (
                "visibility_keeps_child_geometry_while_hidden",
                harness_visibility_keeps_child_geometry_while_hidden,
            ),
            (
                "visibility_reports_effective_semantics_changes",
                harness_visibility_reports_effective_semantics_changes,
            ),
        ],
    );
}

#[test]
fn family_semantics() {
    run_family(
        "semantics",
        &[
            (
                "rejected_semantics_drafts_preserve_the_error_and_destroy_the_callbacks",
                harness_rejected_semantics_drafts_preserve_the_error_and_destroy_the_callbacks,
            ),
            (
                "accepted_semantics_drafts_retire_filtered_callbacks",
                harness_accepted_semantics_drafts_retire_filtered_callbacks,
            ),
            (
                "a_moved_region_painter_retires_the_handlers_it_replaces_after_the_phase",
                harness_a_moved_region_painter_retires_the_handlers_it_replaces_after_the_phase,
            ),
            (
                "custom_paint_repaint_refreshes_region_geometry_identity_and_actions",
                harness_custom_paint_repaint_refreshes_region_geometry_identity_and_actions,
            ),
            (
                "flow_accessible_bounds_follow_clip_without_layout",
                harness_flow_accessible_bounds_follow_clip_without_layout,
            ),
            (
                "flow_only_announces_presented_children_after_repaint_and_replacement",
                harness_flow_only_announces_presented_children_after_repaint_and_replacement,
            ),
            (
                "physical_shape_clips_accessible_bounds_and_updates_without_layout",
                harness_physical_shape_clips_accessible_bounds_and_updates_without_layout,
            ),
            (
                "static_opacity_visibility_controls_semantics_and_actions",
                harness_static_opacity_visibility_controls_semantics_and_actions,
            ),
            (
                "static_opacity_changes_report_their_exact_impact",
                harness_static_opacity_changes_report_their_exact_impact,
            ),
            (
                "static_opacity_impact_holds_for_every_pair_of_configurations",
                harness_static_opacity_impact_holds_for_every_pair_of_configurations,
            ),
            (
                "sliver_offstage_removes_hidden_semantics_and_stale_actions",
                harness_sliver_offstage_removes_hidden_semantics_and_stale_actions,
            ),
            (
                "custom_paint_semantic_regions_keep_order_geometry_identity_and_actions",
                harness_custom_paint_semantic_regions_keep_order_geometry_identity_and_actions,
            ),
            (
                "custom_paint_regions_obey_merge_exclude_and_action_blocking",
                harness_custom_paint_regions_obey_merge_exclude_and_action_blocking,
            ),
            (
                "custom_paint_region_failure_keeps_all_anchors_and_retries",
                harness_custom_paint_region_failure_keeps_all_anchors_and_retries,
            ),
            (
                "custom_paint_regions_project_clip_and_rebind_owner",
                harness_custom_paint_regions_project_clip_and_rebind_owner,
            ),
            (
                "custom_paint_region_barriers_follow_painter_placement_and_updates",
                harness_custom_paint_region_barriers_follow_painter_placement_and_updates,
            ),
            (
                "animated_blur_states_its_sample_and_its_track",
                harness_animated_blur_states_its_sample_and_its_track,
            ),
            (
                "animated_backdrop_blur_states_its_sample_and_its_track",
                harness_animated_backdrop_blur_states_its_sample_and_its_track,
            ),
            (
                "custom_paint_moves_ink_by_the_tracks_of_a_motion",
                harness_custom_paint_moves_ink_by_the_tracks_of_a_motion,
            ),
            (
                "custom_paint_states_the_track_of_a_painters_colour",
                harness_custom_paint_states_the_track_of_a_painters_colour,
            ),
            (
                "container_states_the_track_of_its_colour",
                harness_container_states_the_track_of_its_colour,
            ),
            (
                "animated_clip_states_its_sample_and_its_track",
                harness_animated_clip_states_its_sample_and_its_track,
            ),
            (
                "animated_opacity_states_its_fade",
                harness_animated_opacity_states_its_fade,
            ),
            (
                "animated_opacity_semantics_follow_accepted_visibility",
                harness_animated_opacity_semantics_follow_accepted_visibility,
            ),
            (
                "offstage_hidden_drops_its_semantics_subtree",
                harness_offstage_hidden_drops_its_semantics_subtree,
            ),
            (
                "semantics_annotations_builds_semantics_node_and_passes_layout",
                harness_semantics_annotations_builds_semantics_node_and_passes_layout,
            ),
            (
                "sliver_semantics_annotations_preserves_geometry_paint_and_hits",
                harness_sliver_semantics_annotations_preserves_geometry_paint_and_hits,
            ),
            (
                "indexed_semantics_reports_its_index_and_only_republishes_on_change",
                harness_indexed_semantics_reports_its_index_and_only_republishes_on_change,
            ),
            (
                "merge_semantics_collapses_descendant_boundaries",
                harness_merge_semantics_collapses_descendant_boundaries,
            ),
            (
                "exclude_semantics_drops_descendant_content_but_keeps_layout",
                harness_exclude_semantics_drops_descendant_content_but_keeps_layout,
            ),
            (
                "placed_generation_gate_excludes_a_dropped_child_from_semantics",
                harness_placed_generation_gate_excludes_a_dropped_child_from_semantics,
            ),
            (
                "placed_generation_gate_excludes_a_dropped_child_from_hits",
                harness_placed_generation_gate_excludes_a_dropped_child_from_hits,
            ),
            (
                "theater_offstage_from_the_first_pass_publishes_no_semantics",
                harness_theater_offstage_from_the_first_pass_publishes_no_semantics,
            ),
            (
                "theater_semantics_blocked_entries_stay_laid_out_but_unannounced",
                harness_theater_semantics_blocked_entries_stay_laid_out_but_unannounced,
            ),
        ],
    );
}

#[test]
fn family_pointer() {
    run_family(
        "pointer",
        &[
            (
                "mouse_region_preserves_child_baselines",
                harness_mouse_region_preserves_child_baselines,
            ),
            (
                "interactive_draws_a_track_until_it_rests",
                interactive_drawing::harness_interactive_draws_a_track_until_it_rests,
            ),
            (
                "interactive_keeps_a_drawing_through_a_panic_of_its_painter",
                interactive_drawing::harness_interactive_keeps_a_drawing_through_a_panic_of_its_painter,
            ),
            (
                "interactive_listens_to_the_painter_it_shows",
                interactive_drawing::harness_interactive_listens_to_the_painter_it_shows,
            ),
            (
                "interactive_draws_under_its_child_or_over_it",
                interactive_drawing::harness_interactive_draws_under_its_child_or_over_it,
            ),
            (
                "interactive_carries_its_pointer_and_mouse_targets_on_one_entry",
                harness_interactive_carries_its_pointer_and_mouse_targets_on_one_entry,
            ),
            (
                "interactive_behavior_decides_the_hit_outside_its_child",
                harness_interactive_behavior_decides_the_hit_outside_its_child,
            ),
            (
                "interactive_describes_one_semantics_configuration",
                harness_interactive_describes_one_semantics_configuration,
            ),
            (
                "interactive_listens_for_the_part_it_has",
                harness_interactive_listens_for_the_part_it_has,
            ),
            (
                "interactive_ring_follows_the_outline",
                harness_interactive_ring_follows_the_outline,
            ),
            (
                "interactive_paints_the_focus_ring_over_its_child",
                harness_interactive_paints_the_focus_ring_over_its_child,
            ),
            (
                "interactive_claims_presses_for_the_input_regions",
                harness_interactive_claims_presses_for_the_input_regions,
            ),
            (
                "interactive_preserves_child_baselines",
                harness_interactive_preserves_child_baselines,
            ),
            (
                "interactive_publishes_its_identity_into_its_anchor",
                harness_interactive_publishes_its_identity_into_its_anchor,
            ),
            (
                "paragraph_publishes_its_identity_into_its_anchor",
                harness_paragraph_publishes_its_identity_into_its_anchor,
            ),
            (
                "listener_passes_layout_through_and_attaches_handler",
                harness_listener_passes_layout_through_and_attaches_handler,
            ),
            (
                "mouse_region_uses_one_tracker_target_for_hover_enter_and_exit",
                harness_mouse_region_uses_one_tracker_target_for_hover_enter_and_exit,
            ),
            (
                "absorb_pointer_blocks_child_hits",
                harness_absorb_pointer_blocks_child_hits,
            ),
            (
                "pointer_blockers_withhold_the_actions_of_their_subtree",
                harness_pointer_blockers_withhold_the_actions_of_their_subtree,
            ),
            (
                "ignore_pointer_lets_hits_pass_to_sibling_below",
                harness_ignore_pointer_lets_hits_pass_to_sibling_below,
            ),
            (
                "content_shape_oval_rejects_the_corners_of_its_box",
                harness_content_shape_oval_rejects_the_corners_of_its_box,
            ),
            (
                "content_shape_leaves_its_far_edge_to_the_next_box",
                harness_content_shape_leaves_its_far_edge_to_the_next_box,
            ),
            (
                "content_shape_rounded_rect_is_the_hit_area",
                harness_content_shape_rounded_rect_is_the_hit_area,
            ),
            (
                "hit_slop_extends_the_child_hit_area",
                harness_hit_slop_extends_the_child_hit_area,
            ),
            (
                "hit_slop_min_target_centres_on_the_child",
                harness_hit_slop_min_target_centres_on_the_child,
            ),
            ("input_regions", harness_input_regions),
            (
                "input_regions_follow_a_follower_to_its_resolved_position",
                harness_input_regions_follow_a_follower_to_its_resolved_position,
            ),
            (
                "input_regions_follow_the_order_a_parent_paints_in",
                harness_input_regions_follow_the_order_a_parent_paints_in,
            ),
            (
                "input_regions_cut_press_takers_out_of_a_move_area",
                harness_input_regions_cut_press_takers_out_of_a_move_area,
            ),
            (
                "press_pass_through_disabled_cuts_out_again",
                harness_press_pass_through_disabled_cuts_out_again,
            ),
            (
                "input_regions_give_back_presses_no_press_taker_receives",
                harness_input_regions_give_back_presses_no_press_taker_receives,
            ),
            (
                "input_regions_cut_routed_links_out_of_a_move_area",
                harness_input_regions_cut_routed_links_out_of_a_move_area,
            ),
        ],
    );
}

#[test]
fn family_multi_child() {
    run_family(
        "multi_child",
        &[
            (
                "stack_baselines_include_positioned_and_aligned_children",
                harness_stack_baselines_include_positioned_and_aligned_children,
            ),
            (
                "flex_row_positions_children_on_main_axis",
                harness_flex_row_positions_children_on_main_axis,
            ),
            (
                "flex_vertical_direction_positions_and_reports_baselines",
                harness_flex_vertical_direction_positions_and_reports_baselines,
            ),
            (
                "flex_holds_an_overflowing_child_baseline_finite",
                harness_flex_holds_an_overflowing_child_baseline_finite,
            ),
            (
                "flex_row_rtl_lays_children_out_from_the_right",
                harness_flex_row_rtl_lays_children_out_from_the_right,
            ),
            (
                "stack_positioned_child_layout_and_hit_test",
                harness_stack_positioned_child_layout_and_hit_test,
            ),
            (
                "stack_intrinsic_sizing_ignores_positioned_overlays",
                harness_stack_intrinsic_sizing_ignores_positioned_overlays,
            ),
            (
                "stack_resolves_directional_insets_against_its_text_direction",
                harness_stack_resolves_directional_insets_against_its_text_direction,
            ),
            (
                "indexed_stack_sizes_like_stack_but_only_paints_and_hits_selected_child",
                harness_indexed_stack_sizes_like_stack_but_only_paints_and_hits_selected_child,
            ),
            (
                "theater_skips_leading_children_in_layout_paint_and_hit_test",
                harness_theater_skips_leading_children_in_layout_paint_and_hit_test,
            ),
            (
                "toolbar_items_hide_what_does_not_fit_behind_the_button",
                harness_toolbar_items_hide_what_does_not_fit_behind_the_button,
            ),
            (
                "toolbar_items_keep_every_command_reachable",
                harness_toolbar_items_keep_every_command_reachable,
            ),
            (
                "toolbar_items_a_row_is_capped_and_a_column_is_not",
                harness_toolbar_items_a_row_is_capped_and_a_column_is_not,
            ),
        ],
    );
}

#[test]
fn family_sliver_geometry() {
    run_family(
        "sliver_geometry",
        &[
            (
                "sliver_fixed_extent_list_geometry_by_scroll_offset",
                sliver_geometry::harness_sliver_fixed_extent_list_geometry_by_scroll_offset,
            ),
            (
                "sliver_list_geometry_by_scroll_offset",
                sliver_geometry::harness_sliver_list_geometry_by_scroll_offset,
            ),
            (
                "sliver_grid_geometry_by_scroll_offset",
                sliver_geometry::harness_sliver_grid_geometry_by_scroll_offset,
            ),
            (
                "sliver_padding_geometry_by_scroll_offset",
                sliver_geometry::harness_sliver_padding_geometry_by_scroll_offset,
            ),
            (
                "sliver_fill_remaining_geometry_by_scroll_offset",
                sliver_geometry::harness_sliver_fill_remaining_geometry_by_scroll_offset,
            ),
            (
                "sliver_fill_remaining_with_scrollable_geometry_by_scroll_offset",
                sliver_geometry::harness_sliver_fill_remaining_with_scrollable_geometry_by_scroll_offset,
            ),
            (
                "sliver_fill_remaining_and_overscroll_geometry_by_scroll_offset",
                sliver_geometry::harness_sliver_fill_remaining_and_overscroll_geometry_by_scroll_offset,
            ),
            (
                "sliver_fill_viewport_geometry_by_scroll_offset",
                sliver_geometry::harness_sliver_fill_viewport_geometry_by_scroll_offset,
            ),
            (
                "sliver_main_axis_group_geometry_by_scroll_offset",
                sliver_geometry::harness_sliver_main_axis_group_geometry_by_scroll_offset,
            ),
            (
                "sliver_cross_axis_group_geometry_by_scroll_offset",
                sliver_geometry::harness_sliver_cross_axis_group_geometry_by_scroll_offset,
            ),
            (
                "sliver_persistent_header_scrolling_geometry_by_scroll_offset",
                sliver_geometry::harness_sliver_persistent_header_scrolling_geometry_by_scroll_offset,
            ),
            (
                "sliver_persistent_header_pinned_geometry_by_scroll_offset",
                sliver_geometry::harness_sliver_persistent_header_pinned_geometry_by_scroll_offset,
            ),
            (
                "sliver_persistent_header_floating_and_floating_pinned_geometry_by_scroll_offset",
                sliver_geometry::harness_sliver_persistent_header_floating_and_floating_pinned_geometry_by_scroll_offset,
            ),
            (
                "sliver_padding_cache_offset_stops_at_cache_window_end",
                sliver_geometry::harness_sliver_padding_cache_offset_stops_at_cache_window_end,
            ),
            (
                "sliver_main_axis_group_propagates_cache_correction_obstruction_and_zero_allocs",
                sliver_geometry::harness_sliver_main_axis_group_propagates_cache_correction_obstruction_and_zero_allocs,
            ),
        ],
    );
}

#[test]
fn family_layout_geometry() {
    run_family(
        "layout_geometry",
        &[
            ("align_places_its_child_at_each_of_nine_alignments", layout_geometry::harness_align_places_its_child_at_each_of_nine_alignments),
            ("align_factors_size_the_box_from_its_child", layout_geometry::harness_align_factors_size_the_box_from_its_child),
            ("flex_main_axis_alignment_distributes_free_space", layout_geometry::harness_flex_main_axis_alignment_distributes_free_space),
            ("flex_main_axis_alignment_mirrors_a_lone_child", layout_geometry::harness_flex_main_axis_alignment_mirrors_a_lone_child),
            ("flex_cross_axis_alignment_places_children_across", layout_geometry::harness_flex_cross_axis_alignment_places_children_across),
            ("flex_main_axis_size_decides_the_main_extent", layout_geometry::harness_flex_main_axis_size_decides_the_main_extent),
            ("flex_factors_split_the_remaining_space", layout_geometry::harness_flex_factors_split_the_remaining_space),
            ("flex_cross_intrinsics_allocate_remaining_main_extent_by_flex", layout_geometry::harness_flex_cross_intrinsics_allocate_remaining_main_extent_by_flex),
            ("flex_non_positive_flex_factor_lays_out_as_inflexible", layout_geometry::harness_flex_non_positive_flex_factor_lays_out_as_inflexible),
            ("flex_perform_layout_allocates_nothing_up_to_eight_children", layout_geometry::harness_flex_perform_layout_allocates_nothing_up_to_eight_children),
            ("stack_aligns_its_non_positioned_children", layout_geometry::harness_stack_aligns_its_non_positioned_children),
            ("stack_fit_decides_its_non_positioned_constraints", layout_geometry::harness_stack_fit_decides_its_non_positioned_constraints),
            ("stack_positioned_insets_place_and_size_children", layout_geometry::harness_stack_positioned_insets_place_and_size_children),
            ("wrap_alignment_distributes_each_run", layout_geometry::harness_wrap_alignment_distributes_each_run),
            ("wrap_run_alignment_distributes_the_runs", layout_geometry::harness_wrap_run_alignment_distributes_the_runs),
            ("wrap_cross_alignment_places_children_in_their_run", layout_geometry::harness_wrap_cross_alignment_places_children_in_their_run),
            ("wrap_spacing_and_directions_place_children", layout_geometry::harness_wrap_spacing_and_directions_place_children),
            ("wrap_intrinsic_cross_extent_bounds_a_child_by_the_wrap", layout_geometry::harness_wrap_intrinsic_cross_extent_bounds_a_child_by_the_wrap),
            ("fitted_box_maps_its_child_for_each_fit", layout_geometry::harness_fitted_box_maps_its_child_for_each_fit),
            ("fitted_box_alignment_places_the_fitted_child", layout_geometry::harness_fitted_box_alignment_places_the_fitted_child),
            ("fractionally_sized_box_sizes_and_aligns_its_child", layout_geometry::harness_fractionally_sized_box_sizes_and_aligns_its_child),
            ("rotated_box_turns_swap_size_and_rotate_its_child", layout_geometry::harness_rotated_box_turns_swap_size_and_rotate_its_child),
            ("constraints_transform_box_drops_the_free_axes", layout_geometry::harness_constraints_transform_box_drops_the_free_axes),
            ("constrained_box_enforces_its_constraints_within_the_parents", layout_geometry::harness_constrained_box_enforces_its_constraints_within_the_parents),
            ("limited_box_caps_only_its_unbounded_axes", layout_geometry::harness_limited_box_caps_only_its_unbounded_axes),
            ("limited_box_predicts_the_baseline_it_lays_out", layout_geometry::harness_limited_box_predicts_the_baseline_it_lays_out),
            ("aspect_ratio_solves_its_size_from_the_constraints", layout_geometry::harness_aspect_ratio_solves_its_size_from_the_constraints),
            ("padding_insets_its_child_per_edge", layout_geometry::harness_padding_insets_its_child_per_edge),
            ("transform_and_fractional_translation_move_only_paint", layout_geometry::harness_transform_and_fractional_translation_move_only_paint),
            ("flex_as_a_list_stacks_its_children_along_each_direction", layout_geometry::harness_flex_as_a_list_stacks_its_children_along_each_direction),
            ("flow_sizes_constrains_and_paints_by_its_delegate", layout_geometry::harness_flow_sizes_constrains_and_paints_by_its_delegate),
            ("table_resolves_each_column_width_kind", layout_geometry::harness_table_resolves_each_column_width_kind),
            ("table_shrinks_columns_to_their_minimums_and_stacks_rows", layout_geometry::harness_table_shrinks_columns_to_their_minimums_and_stacks_rows),
            ("table_aligns_cells_vertically_in_their_row", layout_geometry::harness_table_aligns_cells_vertically_in_their_row),
            ("table_lines_baseline_cells_up_and_grows_the_row_below", layout_geometry::harness_table_lines_baseline_cells_up_and_grows_the_row_below),
            ("overflow_bar_places_its_column_for_each_alignment_and_direction", layout_geometry::harness_overflow_bar_places_its_column_for_each_alignment_and_direction),
            ("intrinsic_width_steps_its_child_to_whole_steps", layout_geometry::harness_intrinsic_width_steps_its_child_to_whole_steps),
            ("intrinsic_height_forces_its_child_to_its_intrinsic_height", layout_geometry::harness_intrinsic_height_forces_its_child_to_its_intrinsic_height),
            ("sized_overflow_box_claims_its_size_and_aligns_an_overflowing_child", layout_geometry::harness_sized_overflow_box_claims_its_size_and_aligns_an_overflowing_child),
            ("constrained_overflow_box_fits_and_aligns_for_each_fit", layout_geometry::harness_constrained_overflow_box_fits_and_aligns_for_each_fit),
            ("baseline_moves_its_child_baseline_to_the_offset", layout_geometry::harness_baseline_moves_its_child_baseline_to_the_offset),
            ("custom_single_child_layout_feeds_its_delegate_what_it_measured", layout_geometry::harness_custom_single_child_layout_feeds_its_delegate_what_it_measured),
            ("custom_multi_child_layout_reaches_children_by_id_in_any_order", layout_geometry::harness_custom_multi_child_layout_reaches_children_by_id_in_any_order),
            ("custom_multi_child_layout_keeps_its_ids_between_layouts", layout_geometry::harness_custom_multi_child_layout_keeps_its_ids_between_layouts),
            ("custom_multi_child_layout_refuses_a_repeated_and_a_forgotten_id", layout_geometry::harness_custom_multi_child_layout_refuses_a_repeated_and_a_forgotten_id),
        ],
    );
}

#[test]
fn family_item_effect() {
    run_family(
        "item_effect",
        &[
            (
                "a_sliver_without_an_effect_shows_its_items_as_laid_out",
                item_effect::harness_a_sliver_without_an_effect_shows_its_items_as_laid_out,
            ),
            (
                "item_effect_fades_an_item_and_keeps_it_for_a_hit_and_a_reader",
                item_effect::harness_item_effect_fades_an_item_and_keeps_it_for_a_hit_and_a_reader,
            ),
            (
                "item_effect_is_hit_through_its_transform",
                item_effect::harness_item_effect_is_hit_through_its_transform,
            ),
            (
                "item_effect_leaves_a_stuck_header_in_place_over_its_rows",
                item_effect::harness_item_effect_leaves_a_stuck_header_in_place_over_its_rows,
            ),
            (
                "item_effect_states_the_box_of_a_tilted_item",
                item_effect::harness_item_effect_states_the_box_of_a_tilted_item,
            ),
            (
                "item_effect_leaves_the_scroll_extent_unchanged",
                item_effect::harness_item_effect_leaves_the_scroll_extent_unchanged,
            ),
            (
                "item_effect_past_the_edge_of_short_content_is_clipped",
                item_effect::harness_item_effect_past_the_edge_of_short_content_is_clipped,
            ),
            (
                "item_effect_reads_the_place_of_an_item_in_the_viewport",
                item_effect::harness_item_effect_reads_the_place_of_an_item_in_the_viewport,
            ),
            (
                "item_effect_scales_an_item_at_the_viewport_edge",
                item_effect::harness_item_effect_scales_an_item_at_the_viewport_edge,
            ),
            (
                "item_effect_shows_a_sliding_item_where_the_slide_has_it",
                item_effect::harness_item_effect_shows_a_sliding_item_where_the_slide_has_it,
            ),
            (
                "item_effect_that_shows_the_same_lays_nothing_out",
                item_effect::harness_item_effect_that_shows_the_same_lays_nothing_out,
            ),
            (
                "item_effect_with_a_non_finite_transform_hides_the_item",
                item_effect::harness_item_effect_with_a_non_finite_transform_hides_the_item,
            ),
        ],
    );
}
#[test]
fn family_image_paint() {
    run_family(
        "image_paint",
        &[
            (
                "image_intrinsics_are_finite_before_the_image_resolves",
                image_paint::harness_image_intrinsics_are_finite_before_the_image_resolves,
            ),
            (
                "image_paint_properties_mark_paint_only_on_a_change",
                image_paint::harness_image_paint_properties_mark_paint_only_on_a_change,
            ),
            (
                "image_lays_out_by_its_source_and_draws_its_pixels_over_it",
                image_paint::harness_image_lays_out_by_its_source_and_draws_its_pixels_over_it,
            ),
            (
                "image_slices_a_reduced_decode_at_its_scaled_centre",
                image_paint::harness_image_slices_a_reduced_decode_at_its_scaled_centre,
            ),
            (
                "image_box_size_is_the_box_its_layout_takes",
                image_paint::harness_image_box_size_is_the_box_its_layout_takes,
            ),
            (
                "image_writes_its_folded_constraints_to_its_display_demand",
                image_paint::harness_image_writes_its_folded_constraints_to_its_display_demand,
            ),
            (
                "image_marks_its_display_demand_painted_at_its_first_paint",
                image_paint::harness_image_marks_its_display_demand_painted_at_its_first_paint,
            ),
            (
                "image_source_size_and_display_demand_mark_layout_only_on_a_change",
                image_paint::harness_image_source_size_and_display_demand_mark_layout_only_on_a_change,
            ),
            (
                "image_scales_a_slice_centre_only_for_a_reduced_finite_source",
                image_paint::harness_image_scales_a_slice_centre_only_for_a_reduced_finite_source,
            ),
            (
                "image_filter_quality_marks_needs_paint_and_reaches_display_list",
                image_paint::harness_image_filter_quality_marks_needs_paint_and_reaches_display_list,
            ),
            (
                "image_draws_its_tint_then_its_inversion_as_one_filter",
                image_paint::harness_image_draws_its_tint_then_its_inversion_as_one_filter,
            ),
        ],
    );
}

#[test]
fn family_shown() {
    run_family(
        "shown",
        &[
            (
                "stack_hits_and_publishes_a_child_only_where_it_paints",
                shown::harness_stack_hits_and_publishes_a_child_only_where_it_paints,
            ),
            (
                "indexed_stack_hits_and_publishes_a_child_only_where_it_paints",
                shown::harness_indexed_stack_hits_and_publishes_a_child_only_where_it_paints,
            ),
            (
                "wrap_hits_and_publishes_a_child_only_where_it_paints",
                shown::harness_wrap_hits_and_publishes_a_child_only_where_it_paints,
            ),
            (
                "grid_hits_and_publishes_a_child_only_where_it_paints",
                shown::harness_grid_hits_and_publishes_a_child_only_where_it_paints,
            ),
            (
                "wrap_that_stops_hits_and_publishes_a_child_only_where_it_paints",
                shown::harness_wrap_that_stops_hits_and_publishes_a_child_only_where_it_paints,
            ),
            (
                "fitted_box_hits_and_publishes_a_child_only_where_it_paints",
                shown::harness_fitted_box_hits_and_publishes_a_child_only_where_it_paints,
            ),
            (
                "animated_size_hits_and_publishes_a_child_only_where_it_paints",
                shown::harness_animated_size_hits_and_publishes_a_child_only_where_it_paints,
            ),
            (
                "constraints_transform_box_hits_and_publishes_a_child_only_where_it_paints",
                shown::harness_constraints_transform_box_hits_and_publishes_a_child_only_where_it_paints,
            ),
            (
                "animated_inset_hits_and_publishes_a_child_only_where_it_paints",
                shown::harness_animated_inset_hits_and_publishes_a_child_only_where_it_paints,
            ),
            (
                "single_child_viewport_hits_and_publishes_a_child_only_where_it_paints",
                shown::harness_single_child_viewport_hits_and_publishes_a_child_only_where_it_paints,
            ),
            (
                "paragraph_hits_and_publishes_a_child_only_where_it_paints",
                shown::harness_paragraph_hits_and_publishes_a_child_only_where_it_paints,
            ),
            (
                "editable_hits_and_publishes_a_child_only_where_it_paints",
                shown::harness_editable_hits_and_publishes_a_child_only_where_it_paints,
            ),
            (
                "first_that_fits_hits_and_publishes_a_child_only_where_it_paints",
                shown::harness_first_that_fits_hits_and_publishes_a_child_only_where_it_paints,
            ),
            (
                "toolbar_items_hits_and_publishes_a_child_only_where_it_paints",
                shown::harness_toolbar_items_hits_and_publishes_a_child_only_where_it_paints,
            ),
            (
                "toolbar_pages_hits_and_publishes_a_child_only_where_it_paints",
                shown::harness_toolbar_pages_hits_and_publishes_a_child_only_where_it_paints,
            ),
            (
                "sliver_list_hits_and_publishes_a_child_only_where_it_paints",
                shown::harness_sliver_list_hits_and_publishes_a_child_only_where_it_paints,
            ),
            (
                "varied_extent_list_hits_and_publishes_a_child_only_where_it_paints",
                shown::harness_varied_extent_list_hits_and_publishes_a_child_only_where_it_paints,
            ),
            (
                "tree_sliver_hits_and_publishes_a_child_only_where_it_paints",
                shown::harness_tree_sliver_hits_and_publishes_a_child_only_where_it_paints,
            ),
            (
                "sliver_fixed_extent_list_hits_and_publishes_a_child_only_where_it_paints",
                shown::harness_sliver_fixed_extent_list_hits_and_publishes_a_child_only_where_it_paints,
            ),
            (
                "sliver_grid_hits_and_publishes_a_child_only_where_it_paints",
                shown::harness_sliver_grid_hits_and_publishes_a_child_only_where_it_paints,
            ),
            (
                "sliver_wheel_hits_and_publishes_a_child_only_where_it_paints",
                shown::harness_sliver_wheel_hits_and_publishes_a_child_only_where_it_paints,
            ),
            (
                "sliver_carousel_hits_and_publishes_a_child_only_where_it_paints",
                shown::harness_sliver_carousel_hits_and_publishes_a_child_only_where_it_paints,
            ),
            (
                "resizing_header_hits_and_publishes_a_child_only_where_it_paints",
                shown::harness_resizing_header_hits_and_publishes_a_child_only_where_it_paints,
            ),
            (
                "sliver_clip_hits_and_publishes_a_child_only_where_it_paints",
                shown::harness_sliver_clip_hits_and_publishes_a_child_only_where_it_paints,
            ),
            (
                "a_sliver_part_is_hit_where_it_is_painted",
                shown::harness_a_sliver_part_is_hit_where_it_is_painted,
            ),
            (
                "a_carousel_paints_its_largest_mask_last",
                shown::harness_a_carousel_paints_its_largest_mask_last,
            ),
            (
                "a_lazy_sliver_shows_nothing_after_a_layout_that_fails",
                shown::harness_a_lazy_sliver_shows_nothing_after_a_layout_that_fails,
            ),
            (
                "a_lazy_sliver_keeps_showing_past_a_poisoned_child",
                shown::harness_a_lazy_sliver_keeps_showing_past_a_poisoned_child,
            ),
            (
                "first_that_fits_hides_an_unsettled_probe_until_it_settles",
                shown::harness_first_that_fits_hides_an_unsettled_probe_until_it_settles,
            ),
            (
                "a_carousel_item_with_an_empty_mask_is_not_shown",
                shown::harness_a_carousel_item_with_an_empty_mask_is_not_shown,
            ),
            (
                "overlapping_parts_are_hit_in_reverse_paint_order",
                shown::harness_overlapping_parts_are_hit_in_reverse_paint_order,
            ),
            (
                "a_pinned_child_under_the_point_is_not_hit",
                shown::harness_a_pinned_child_under_the_point_is_not_hit,
            ),
            ("sliver_wheel_publishes_its_pinned_child_without_painting_it", shown::harness_sliver_wheel_publishes_its_pinned_child_without_painting_it),
            (
                "sliver_list_publishes_its_pinned_child_without_painting_it",
                shown::harness_sliver_list_publishes_its_pinned_child_without_painting_it,
            ),
            (
                "varied_extent_list_publishes_its_pinned_child_without_painting_it",
                shown::harness_varied_extent_list_publishes_its_pinned_child_without_painting_it,
            ),
            (
                "tree_sliver_publishes_its_pinned_child_without_painting_it",
                shown::harness_tree_sliver_publishes_its_pinned_child_without_painting_it,
            ),
            (
                "sliver_fixed_extent_list_publishes_its_pinned_child_without_painting_it",
                shown::harness_sliver_fixed_extent_list_publishes_its_pinned_child_without_painting_it,
            ),
            (
                "sliver_grid_publishes_its_pinned_child_without_painting_it",
                shown::harness_sliver_grid_publishes_its_pinned_child_without_painting_it,
            ),
            (
                "sliver_carousel_publishes_its_pinned_child_without_painting_it",
                shown::harness_sliver_carousel_publishes_its_pinned_child_without_painting_it,
            ),
            (
                "stack_cuts_semantics_and_regions_at_its_overflow_clip",
                shown::harness_stack_cuts_semantics_and_regions_at_its_overflow_clip,
            ),
            (
                "indexed_stack_cuts_semantics_and_regions_at_its_overflow_clip",
                shown::harness_indexed_stack_cuts_semantics_and_regions_at_its_overflow_clip,
            ),
            (
                "wrap_cuts_semantics_and_regions_at_its_overflow_clip",
                shown::harness_wrap_cuts_semantics_and_regions_at_its_overflow_clip,
            ),
            (
                "fitted_box_cuts_semantics_and_regions_at_its_overflow_clip",
                shown::harness_fitted_box_cuts_semantics_and_regions_at_its_overflow_clip,
            ),
            (
                "animated_size_cuts_semantics_and_regions_at_its_overflow_clip",
                shown::harness_animated_size_cuts_semantics_and_regions_at_its_overflow_clip,
            ),
            (
                "constraints_transform_box_cuts_semantics_and_regions_at_its_overflow_clip",
                shown::harness_constraints_transform_box_cuts_semantics_and_regions_at_its_overflow_clip,
            ),
            (
                "animated_inset_cuts_semantics_and_regions_at_its_overflow_clip",
                shown::harness_animated_inset_cuts_semantics_and_regions_at_its_overflow_clip,
            ),
            (
                "overflow_clip_publishes_what_a_clip_rect_publishes",
                shown::harness_overflow_clip_publishes_what_a_clip_rect_publishes,
            ),
            (
                "an_overflow_box_clips_after_a_layout_that_fails",
                shown::harness_an_overflow_box_clips_after_a_layout_that_fails,
            ),
            (
                "an_indexed_stack_answers_through_a_hidden_child_that_fails",
                shown::harness_an_indexed_stack_answers_through_a_hidden_child_that_fails,
            ),
            (
                "an_overflow_answer_is_cleared_by_a_layout_that_returns_early",
                shown::harness_an_overflow_answer_is_cleared_by_a_layout_that_returns_early,
            ),
            (
                "no_overflow_reports_no_clip",
                shown::harness_no_overflow_reports_no_clip,
            ),
            (
                "an_overflow_box_clips_before_its_first_layout",
                shown::harness_an_overflow_box_clips_before_its_first_layout,
            ),
            (
                "an_overflow_by_one_operand_alone_clips",
                shown::harness_an_overflow_by_one_operand_alone_clips,
            ),
            (
                "a_child_that_fits_exactly_does_not_clip",
                shown::harness_a_child_that_fits_exactly_does_not_clip,
            ),
            (
                "an_animated_size_answers_from_where_its_child_lies",
                shown::harness_an_animated_size_answers_from_where_its_child_lies,
            ),
            (
                "an_animated_size_serves_the_baseline_of_the_child_it_laid_out",
                shown::harness_an_animated_size_serves_the_baseline_of_the_child_it_laid_out,
            ),
            (
                "an_overflow_box_clips_after_a_size_the_walk_refuses",
                shown::harness_an_overflow_box_clips_after_a_size_the_walk_refuses,
            ),
            (
                "an_unclipped_overflow_is_painted_and_published_but_hit_only_inside_the_box",
                shown::harness_an_unclipped_overflow_is_painted_and_published_but_hit_only_inside_the_box,
            ),
        ],
    );
}

#[test]
fn family_child_sized_header() {
    run_family(
        "child_sized_header",
        &[
            (
                "a_header_at_the_edge_is_painted_once_while_the_content_scrolls",
                child_sized_header::harness_a_header_at_the_edge_is_painted_once_while_the_content_scrolls,
            ),
            (
                "pinned_header_takes_its_extent_from_its_child",
                child_sized_header::harness_pinned_header_takes_its_extent_from_its_child,
            ),
            (
                "pinned_header_taller_than_the_viewport_stays_finite",
                child_sized_header::harness_pinned_header_taller_than_the_viewport_stays_finite,
            ),
            (
                "resizing_header_never_paints_hits_or_publishes_its_prototypes",
                child_sized_header::harness_resizing_header_never_paints_hits_or_publishes_its_prototypes,
            ),
            (
                "resizing_header_reports_its_minimum_as_obstruction",
                child_sized_header::harness_resizing_header_reports_its_minimum_as_obstruction,
            ),
            (
                "resizing_header_without_a_maximum_prototype_takes_its_child_intrinsic_extent",
                child_sized_header::harness_resizing_header_without_a_maximum_prototype_takes_its_child_intrinsic_extent,
            ),
            (
                "child_sized_header_keeps_its_measured_extents_over_a_stand_in",
                child_sized_header::harness_child_sized_header_keeps_its_measured_extents_over_a_stand_in,
            ),
            (
                "child_sized_header_reports_whether_its_last_layout_measured",
                child_sized_header::harness_child_sized_header_reports_whether_its_last_layout_measured,
            ),
            (
                "child_sized_header_publishes_its_extents_and_overlap",
                child_sized_header::harness_child_sized_header_publishes_its_extents_and_overlap,
            ),
            (
                "a_header_frame_is_delivered_until_a_wake_returns",
                child_sized_header::harness_a_header_frame_is_delivered_until_a_wake_returns,
            ),
            (
                "resizing_header_refuses_children_that_differ_from_its_prototype_flags",
                child_sized_header::harness_resizing_header_refuses_children_that_differ_from_its_prototype_flags,
            ),
            (
                "a_pinned_header_in_a_group_leaves_with_its_group",
                child_sized_header::harness_a_pinned_header_in_a_group_leaves_with_its_group,
            ),
            (
                "two_pinned_headers_in_one_group_stack",
                child_sized_header::harness_two_pinned_headers_in_one_group_stack,
            ),
            (
                "a_pinned_header_in_a_cross_axis_group_sits_below_a_preceding_pinned_sliver",
                child_sized_header::harness_a_pinned_header_in_a_cross_axis_group_sits_below_a_preceding_pinned_sliver,
            ),
            (
                "floating_header_returns_by_the_distance_scrolled_back",
                child_sized_header::harness_floating_header_returns_by_the_distance_scrolled_back,
            ),
            (
                "floating_header_returns_under_a_preceding_pinned_sliver",
                child_sized_header::harness_floating_header_returns_under_a_preceding_pinned_sliver,
            ),
            (
                "persistent_floating_headers_return_under_a_preceding_pinned_sliver",
                child_sized_header::harness_persistent_floating_headers_return_under_a_preceding_pinned_sliver,
            ),
            (
                "pinned_persistent_header_paints_the_room_it_takes_over_a_short_child",
                child_sized_header::harness_pinned_persistent_header_paints_the_room_it_takes_over_a_short_child,
            ),
            (
                "floating_header_snaps_open_when_released_past_half",
                child_sized_header::harness_floating_header_snaps_open_when_released_past_half,
            ),
        ],
    );
}

#[test]
fn family_sliver_layout_builder() {
    run_family(
        "sliver_layout_builder",
        &[
            (
                "sliver_layout_builder_passes_its_dimensions_to_its_cell",
                sliver_layout_builder::harness_sliver_layout_builder_passes_its_dimensions_to_its_cell,
            ),
            (
                "sliver_layout_builder_unbuilt_holds_the_range_over_every_pass",
                sliver_layout_builder::harness_sliver_layout_builder_unbuilt_holds_the_range_over_every_pass,
            ),
            (
                "layout_builder_unbuilt_holds_the_range_over_every_pass",
                sliver_layout_builder::harness_layout_builder_unbuilt_holds_the_range_over_every_pass,
            ),
            (
                "layout_builder_unbuilt_in_a_box_of_a_fixed_size_holds_no_range",
                sliver_layout_builder::harness_layout_builder_unbuilt_in_a_box_of_a_fixed_size_holds_no_range,
            ),
            (
                "sliver_constraints_report_the_logical_scroll_direction",
                sliver_layout_builder::harness_sliver_constraints_report_the_logical_scroll_direction,
            ),
            (
                "sliver_fractional_padding_pads_by_the_viewport_fraction",
                sliver_layout_builder::harness_sliver_fractional_padding_pads_by_the_viewport_fraction,
            ),
        ],
    );
}

#[test]
fn family_sliver_pass_through() {
    run_family(
        "sliver_pass_through",
        &[
            (
                "a_sliver_proxy_reports_its_child_geometry_and_passes_hits_to_it",
                sliver_pass_through::harness_a_sliver_proxy_reports_its_child_geometry_and_passes_hits_to_it,
            ),
            (
                "a_sliver_proxy_forwards_its_child_correction_unless_hidden",
                sliver_pass_through::harness_a_sliver_proxy_forwards_its_child_correction_unless_hidden,
            ),
            (
                "a_childless_sliver_proxy_has_zero_geometry",
                sliver_pass_through::harness_a_childless_sliver_proxy_has_zero_geometry,
            ),
        ],
    );
}

#[test]
fn family_wrapper_impacts() {
    run_family(
        "wrapper_impacts",
        &[
            (
                "wrapper_updates_ask_for_the_marks_their_change_needs",
                wrapper_impacts::harness_wrapper_updates_ask_for_the_marks_their_change_needs,
            ),
            (
                "image_filtered_impact_holds_for_every_pair_of_configurations",
                wrapper_impacts::harness_image_filtered_impact_holds_for_every_pair_of_configurations,
            ),
            (
                "an_equal_filter_is_held_once_with_the_shown_one",
                wrapper_impacts::harness_an_equal_filter_is_held_once_with_the_shown_one,
            ),
            (
                "over_popups_are_painted_past_the_window",
                popup::harness_over_popups_are_painted_past_the_window,
            ),
        ],
    );
}

#[test]
fn family_sliver_clip() {
    run_family(
        "sliver_clip",
        &[
            (
                "sliver_clip_rect_follows_the_pinned_edge",
                sliver_clip::harness_sliver_clip_rect_follows_the_pinned_edge,
            ),
            (
                "sliver_clip_rrect_preserves_its_shape_under_an_overlap",
                sliver_clip::harness_sliver_clip_rrect_preserves_its_shape_under_an_overlap,
            ),
            (
                "sliver_clip_rejects_a_hit_outside_the_clip",
                sliver_clip::harness_sliver_clip_rejects_a_hit_outside_the_clip,
            ),
            (
                "sliver_clip_follows_the_constraints_over_a_degraded_child",
                sliver_clip::harness_sliver_clip_follows_the_constraints_over_a_degraded_child,
            ),
            (
                "sliver_clip_of_an_unbounded_child_is_finite",
                sliver_clip::harness_sliver_clip_of_an_unbounded_child_is_finite,
            ),
            (
                "sliver_clip_under_a_narrowed_cross_axis_takes_the_narrow_extent",
                sliver_clip::harness_sliver_clip_under_a_narrowed_cross_axis_takes_the_narrow_extent,
            ),
        ],
    );
}

#[test]
fn family_sliver_decorated() {
    run_family(
        "sliver_decorated",
        &[
            (
                "decorated_sliver_covers_its_whole_scroll_extent",
                sliver_decorated::harness_decorated_sliver_covers_its_whole_scroll_extent,
            ),
            (
                "decorated_sliver_over_an_unbounded_list_is_finite",
                sliver_decorated::harness_decorated_sliver_over_an_unbounded_list_is_finite,
            ),
            (
                "decorated_sliver_paints_nothing_when_its_child_is_invisible",
                sliver_decorated::harness_decorated_sliver_paints_nothing_when_its_child_is_invisible,
            ),
            (
                "decorated_sliver_rounds_its_real_ends_not_the_visible_slice",
                sliver_decorated::harness_decorated_sliver_rounds_its_real_ends_not_the_visible_slice,
            ),
            (
                "decorated_sliver_around_a_pinned_child_follows_it",
                sliver_decorated::harness_decorated_sliver_around_a_pinned_child_follows_it,
            ),
            (
                "decorated_sliver_paints_where_its_position_says",
                sliver_decorated::harness_decorated_sliver_paints_where_its_position_says,
            ),
            (
                "decorated_sliver_covers_what_a_failing_child_paints",
                sliver_decorated::harness_decorated_sliver_covers_what_a_failing_child_paints,
            ),
            (
                "decorated_sliver_follows_the_constraints_over_a_degraded_child",
                sliver_decorated::harness_decorated_sliver_follows_the_constraints_over_a_degraded_child,
            ),
        ],
    );
}

#[test]
fn family_native_view() {
    run_family(
        "native_view",
        &[
            (
                "native_view_is_a_hole_over_what_stands_in_for_it",
                native_view::harness_native_view_is_a_hole_over_what_stands_in_for_it,
            ),
            (
                "native_view_takes_the_pointer_and_the_screen_reader_from_its_stand_in",
                native_view::harness_native_view_takes_the_pointer_and_the_screen_reader_from_its_stand_in,
            ),
            (
                "native_view_has_the_presses_nothing_over_it_takes",
                native_view::harness_native_view_has_the_presses_nothing_over_it_takes,
            ),
            (
                "native_view_has_a_bounded_number_of_parts",
                native_view::harness_native_view_has_a_bounded_number_of_parts,
            ),
            (
                "native_view_has_no_press_its_ancestors_keep",
                native_view::harness_native_view_has_no_press_its_ancestors_keep,
            ),
        ],
    );
}

#[test]
fn family_video() {
    run_family(
        "video",
        &[
            (
                "video_has_the_proportion_of_its_picture",
                video::harness_video_has_the_proportion_of_its_picture,
            ),
            (
                "video_puts_its_picture_where_the_fit_says",
                video::harness_video_puts_its_picture_where_the_fit_says,
            ),
            (
                "video_hides_its_stand_in_as_it_is_seen",
                video::harness_video_hides_its_stand_in_as_it_is_seen,
            ),
        ],
    );
}

#[test]
fn family_overflow_bar() {
    run_family(
        "overflow_bar",
        &[
            (
                "overflow_bar_wraps_to_a_column_when_its_row_does_not_fit",
                overflow_bar::harness_overflow_bar_wraps_to_a_column_when_its_row_does_not_fit,
            ),
            (
                "overflow_bar_is_as_high_in_its_content_as_in_a_layout",
                overflow_bar::harness_overflow_bar_is_as_high_in_its_content_as_in_a_layout,
            ),
            (
                "overflow_bar_orders_its_column_by_direction",
                overflow_bar::harness_overflow_bar_orders_its_column_by_direction,
            ),
            (
                "overflow_bar_mirrors_its_row_in_rtl",
                overflow_bar::harness_overflow_bar_mirrors_its_row_in_rtl,
            ),
            (
                "overflow_bar_reports_its_highest_baseline",
                overflow_bar::harness_overflow_bar_reports_its_highest_baseline,
            ),
            (
                "overflow_bar_describes_its_configuration",
                overflow_bar::harness_overflow_bar_describes_its_configuration,
            ),
        ],
    );
}

#[test]
fn family_flex_hit() {
    run_family(
        "flex_hit",
        &[
            (
                "flex_hit_search_matches_the_linear_scan",
                flex_hit::harness_flex_hit_search_matches_the_linear_scan,
            ),
            (
                "flex_hit_with_negative_spacing_tests_every_child",
                flex_hit::harness_flex_hit_with_negative_spacing_tests_every_child,
            ),
            (
                "flex_hit_reaches_a_child_moved_out_of_its_slot",
                flex_hit::harness_flex_hit_reaches_a_child_moved_out_of_its_slot,
            ),
            (
                "flex_hit_after_a_reorder_tests_every_child",
                flex_hit::harness_flex_hit_after_a_reorder_tests_every_child,
            ),
            (
                "flex_hit_stops_searching_once_a_child_stops_declaring",
                flex_hit::harness_flex_hit_stops_searching_once_a_child_stops_declaring,
            ),
            (
                "flex_hit_search_out_of_sequence_is_a_debug_assertion",
                flex_hit::harness_flex_hit_search_out_of_sequence_is_a_debug_assertion,
            ),
            (
                "flex_hit_raw_tests_each_child_from_the_last",
                flex_hit::harness_flex_hit_raw_tests_each_child_from_the_last,
            ),
        ],
    );
}

#[test]
fn family_first_that_fits() {
    run_family(
        "first_that_fits",
        &[
            (
                "first_that_fits_shows_the_first_alternative_that_fits",
                first_that_fits::harness_first_that_fits_shows_the_first_alternative_that_fits,
            ),
            (
                "first_that_fits_lays_each_alternative_out_once_per_pass",
                first_that_fits::harness_first_that_fits_lays_each_alternative_out_once_per_pass,
            ),
            (
                "first_that_fits_falls_back_to_its_last_alternative",
                first_that_fits::harness_first_that_fits_falls_back_to_its_last_alternative,
            ),
            (
                "first_that_fits_hides_the_others_from_hits_and_semantics",
                first_that_fits::harness_first_that_fits_hides_the_others_from_hits_and_semantics,
            ),
            (
                "first_that_fits_on_one_axis_ignores_the_other",
                first_that_fits::harness_first_that_fits_on_one_axis_ignores_the_other,
            ),
            (
                "first_that_fits_dry_layout_makes_the_same_choice",
                first_that_fits::harness_first_that_fits_dry_layout_makes_the_same_choice,
            ),
        ],
    );
}

#[test]
fn family_grid() {
    run_family(
        "grid",
        &[
            (
                "grid_places_a_child_at_the_cell_its_parent_data_names",
                grid::harness_grid_places_a_child_at_the_cell_its_parent_data_names,
            ),
            (
                "grid_shares_free_space_among_fraction_tracks",
                grid::harness_grid_shares_free_space_among_fraction_tracks,
            ),
            (
                "grid_sizes_a_content_track_to_its_widest_child",
                grid::harness_grid_sizes_a_content_track_to_its_widest_child,
            ),
            (
                "grid_shares_the_width_of_a_spanning_child_among_its_tracks",
                grid::harness_grid_shares_the_width_of_a_spanning_child_among_its_tracks,
            ),
            (
                "grid_shares_the_height_of_a_spanning_child_among_its_rows",
                grid::harness_grid_shares_the_height_of_a_spanning_child_among_its_rows,
            ),
            (
                "grid_sizes_rows_after_columns",
                grid::harness_grid_sizes_rows_after_columns,
            ),
            (
                "grid_places_unplaced_children_in_row_order",
                grid::harness_grid_places_unplaced_children_in_row_order,
            ),
            (
                "grid_refuses_overlapping_explicit_cells",
                grid::harness_grid_refuses_overlapping_explicit_cells,
            ),
            (
                "grid_refuses_a_cell_past_its_track_limit",
                grid::harness_grid_refuses_a_cell_past_its_track_limit,
            ),
            (
                "grid_refuses_tracks_and_gaps_past_the_largest_finite_length",
                grid::harness_grid_refuses_tracks_and_gaps_past_the_largest_finite_length,
            ),
            (
                "grid_intrinsics_match_its_layout",
                grid::harness_grid_intrinsics_match_its_layout,
            ),
            (
                "grid_mirrors_its_columns_in_rtl",
                grid::harness_grid_mirrors_its_columns_in_rtl,
            ),
            (
                "grid_of_flex_tracks_under_an_unbounded_axis_is_a_layout_error",
                grid::harness_grid_of_flex_tracks_under_an_unbounded_axis_is_a_layout_error,
            ),
            (
                "grid_marks_what_a_change_of_its_configuration_needs",
                grid::harness_grid_marks_what_a_change_of_its_configuration_needs,
            ),
            (
                "grid_describes_its_tracks_alignment_and_direction",
                grid::harness_grid_describes_its_tracks_alignment_and_direction,
            ),
            (
                "grid_perform_layout_and_dry_queries_allocate_nothing_within_inline_budget",
                grid::harness_grid_perform_layout_and_dry_queries_allocate_nothing_within_inline_budget,
            ),
        ],
    );
}

#[test]
fn family_varied_extent() {
    run_family(
        "varied_extent",
        &[
            (
                "varied_extent_list_places_items_at_the_sum_of_their_extents",
                varied_extent::harness_varied_extent_list_places_items_at_the_sum_of_their_extents,
            ),
            (
                "varied_extent_list_gives_a_child_its_extent_whatever_the_child_wants",
                varied_extent::harness_varied_extent_list_gives_a_child_its_extent_whatever_the_child_wants,
            ),
            (
                "varied_extent_list_asks_the_delegate_once_per_item_between_invalidations",
                varied_extent::harness_varied_extent_list_asks_the_delegate_once_per_item_between_invalidations,
            ),
            (
                "varied_extent_list_asks_at_most_its_budget_in_one_layout",
                varied_extent::harness_varied_extent_list_asks_at_most_its_budget_in_one_layout,
            ),
            (
                "varied_extent_list_with_fixed_answers_asks_nothing_again_on_a_resize",
                varied_extent::harness_varied_extent_list_with_fixed_answers_asks_nothing_again_on_a_resize,
            ),
            (
                "varied_extent_list_never_asks_for_an_index_at_or_past_its_count",
                varied_extent::harness_varied_extent_list_never_asks_for_an_index_at_or_past_its_count,
            ),
            (
                "varied_extent_list_lays_an_item_out_at_exactly_its_extent",
                varied_extent::harness_varied_extent_list_lays_an_item_out_at_exactly_its_extent,
            ),
            (
                "varied_extent_list_refuses_a_non_finite_extent",
                varied_extent::harness_varied_extent_list_refuses_a_non_finite_extent,
            ),
            (
                "varied_extent_list_of_zero_extents_builds_a_bounded_window",
                varied_extent::harness_varied_extent_list_of_zero_extents_builds_a_bounded_window,
            ),
            (
                "varied_extent_list_with_an_endless_source_asks_only_its_window",
                varied_extent::harness_varied_extent_list_with_an_endless_source_asks_only_its_window,
            ),
            (
                "varied_extent_list_restores_a_deep_offset_without_walking_from_zero",
                varied_extent::harness_varied_extent_list_restores_a_deep_offset_without_walking_from_zero,
            ),
            (
                "varied_extent_list_keeps_the_visible_items_in_place_when_items_above_are_first_asked",
                varied_extent::harness_varied_extent_list_keeps_the_visible_items_in_place_when_items_above_are_first_asked,
            ),
            (
                "varied_extent_list_estimates_unasked_items_at_the_mean_of_its_answers",
                varied_extent::harness_varied_extent_list_estimates_unasked_items_at_the_mean_of_its_answers,
            ),
            (
                "varied_extent_list_placement_slides_moved_children_into_place",
                varied_extent::harness_varied_extent_list_placement_slides_moved_children_into_place,
            ),
            (
                "varied_extent_list_lands_a_jump_made_in_the_frame_of_an_invalidation",
                varied_extent::harness_varied_extent_list_lands_a_jump_made_in_the_frame_of_an_invalidation,
            ),
            (
                "varied_extent_list_recovers_from_a_delegate_that_panics",
                varied_extent::harness_varied_extent_list_recovers_from_a_delegate_that_panics,
            ),
            (
                "varied_extent_list_asks_only_the_items_a_count_change_adds",
                varied_extent::harness_varied_extent_list_asks_only_the_items_a_count_change_adds,
            ),
            (
                "varied_extent_list_keeps_the_point_it_shows_across_an_interrupted_change",
                varied_extent::harness_varied_extent_list_keeps_the_point_it_shows_across_an_interrupted_change,
            ),
            (
                "sliver_list_records_each_child_at_its_own_extent",
                varied_extent::harness_sliver_list_records_each_child_at_its_own_extent,
            ),
            (
                "sliver_list_keeps_its_estimate_over_rows_it_has_measured",
                varied_extent::harness_sliver_list_keeps_its_estimate_over_rows_it_has_measured,
            ),
            (
                "sliver_list_counts_a_row_the_widened_band_measured",
                varied_extent::harness_sliver_list_counts_a_row_the_widened_band_measured,
            ),
        ],
    );
}

#[test]
fn family_sticky_rows() {
    run_family(
        "sticky_rows",
        &[
            (
                "sticky_row_is_painted_once_while_the_rows_scroll",
                sticky_rows::harness_sticky_row_is_painted_once_while_the_rows_scroll,
            ),
            (
                "sticky_row_stays_at_the_leading_edge_within_its_section",
                sticky_rows::harness_sticky_row_stays_at_the_leading_edge_within_its_section,
            ),
            (
                "sticky_row_is_pushed_off_by_the_next_header",
                sticky_rows::harness_sticky_row_is_pushed_off_by_the_next_header,
            ),
            (
                "sticky_row_is_hit_before_the_row_it_covers",
                sticky_rows::harness_sticky_row_is_hit_before_the_row_it_covers,
            ),
            (
                "sticky_row_reports_its_extent_as_obstruction",
                sticky_rows::harness_sticky_row_reports_its_extent_as_obstruction,
            ),
            (
                "sticky_row_works_in_all_four_axis_directions",
                sticky_rows::harness_sticky_row_works_in_all_four_axis_directions,
            ),
            (
                "sticky_row_sticks_below_a_pinned_sliver_before_the_list",
                sticky_rows::harness_sticky_row_sticks_below_a_pinned_sliver_before_the_list,
            ),
            (
                "sticky_row_sticks_nothing_in_a_list_the_viewport_has_not_reached",
                sticky_rows::harness_sticky_row_sticks_nothing_in_a_list_the_viewport_has_not_reached,
            ),
            (
                "sticky_row_ignores_a_header_past_the_item_count",
                sticky_rows::harness_sticky_row_ignores_a_header_past_the_item_count,
            ),
            (
                "the_list_without_sticky_rows_paints_and_hits_as_before",
                sticky_rows::harness_the_list_without_sticky_rows_paints_and_hits_as_before,
            ),
            (
                "a_stuck_header_that_is_also_pinned_is_shown_at_the_sticky_offset",
                sticky_rows::harness_a_stuck_header_that_is_also_pinned_is_shown_at_the_sticky_offset,
            ),
            (
                "a_stuck_header_that_grows_as_a_row_shrinks_leaves_the_rows_in_place",
                sticky_rows::harness_a_stuck_header_that_grows_as_a_row_shrinks_leaves_the_rows_in_place,
            ),
        ],
    );
}
#[test]
fn family_wheel() {
    run_family(
        "wheel",
        &[
            ("wheel_hits_an_item_through_its_cylinder_transform_before_the_first_paint", wheel::harness_wheel_hits_an_item_through_its_cylinder_transform_before_the_first_paint),
            ("wheel_hits_the_magnified_item_through_the_magnifier_transform", wheel::harness_wheel_hits_the_magnified_item_through_the_magnifier_transform),
            ("wheel_magnification_is_continuous_across_the_band_edge", wheel::harness_wheel_magnification_is_continuous_across_the_band_edge),
            ("wheel_skips_items_beyond_a_quarter_turn", wheel::harness_wheel_skips_items_beyond_a_quarter_turn),
            ("wheel_semantics_rect_follows_its_transform", wheel::harness_wheel_semantics_rect_follows_its_transform),
            ("wheel_item_across_the_band_edge_reports_its_regions_once", wheel::harness_wheel_item_across_the_band_edge_reports_its_regions_once),
            ("wheel_under_unbounded_constraints_is_a_layout_error", wheel::harness_wheel_under_unbounded_constraints_is_a_layout_error),
            ("wheel_relays_out_when_its_item_count_changes", wheel::harness_wheel_relays_out_when_its_item_count_changes),
            ("wheel_lays_out_along_the_horizontal_axis", wheel::harness_wheel_lays_out_along_the_horizontal_axis),
            ("wheel_lays_out_its_window_whatever_the_item_count", wheel::harness_wheel_lays_out_its_window_whatever_the_item_count),
            ("wheel_paints_at_most_three_opacity_groups", wheel::harness_wheel_paints_at_most_three_opacity_groups),
            ("wheel_pulled_past_its_first_item_keeps_its_window", wheel::harness_wheel_pulled_past_its_first_item_keeps_its_window),
            ("wheel_without_items_has_no_extent_and_shows_nothing", wheel::harness_wheel_without_items_has_no_extent_and_shows_nothing),
            ("wheel_under_a_box_paints_in_what_is_left_of_the_window", wheel::harness_wheel_under_a_box_paints_in_what_is_left_of_the_window),
            ("wheel_in_a_viewport_of_no_extent_keeps_its_place", wheel::harness_wheel_in_a_viewport_of_no_extent_keeps_its_place),
            ("wheel_window_is_every_item_in_sight", wheel::harness_wheel_window_is_every_item_in_sight),
            ("wheel_at_rest_draws_its_centre_item_under_no_scale", wheel::harness_wheel_at_rest_draws_its_centre_item_under_no_scale),
            ("wheel_magnifies_its_centre_item_evenly_on_both_axes", wheel::harness_wheel_magnifies_its_centre_item_evenly_on_both_axes),
            ("wheel_projects_an_items_edges_as_a_perspective_matrix_does", wheel::harness_wheel_projects_an_items_edges_as_a_perspective_matrix_does),
            ("wheel_poses_are_finite_and_ordered_for_every_admitted_geometry", wheel::harness_wheel_poses_are_finite_and_ordered_for_every_admitted_geometry),
            ("wheel_keeps_a_pinned_item_out_of_sight", wheel::harness_wheel_keeps_a_pinned_item_out_of_sight),
        ],
    );
}
#[test]
fn family_tree_sliver() {
    run_family(
        "tree_sliver",
        &[
            (
                "tree_sliver_indents_a_row_by_its_depth",
                tree_sliver::harness_tree_sliver_indents_a_row_by_its_depth,
            ),
            (
                "tree_sliver_indents_from_the_right_in_rtl",
                tree_sliver::harness_tree_sliver_indents_from_the_right_in_rtl,
            ),
            (
                "tree_sliver_paints_a_row_at_its_offset_minus_the_scroll_offset",
                tree_sliver::harness_tree_sliver_paints_a_row_at_its_offset_minus_the_scroll_offset,
            ),
            (
                "tree_sliver_reveal_clip_starts_at_the_parent_rows_trailing_edge",
                tree_sliver::harness_tree_sliver_reveal_clip_starts_at_the_parent_rows_trailing_edge,
            ),
            (
                "tree_sliver_reveal_clip_holds_under_a_scroll_offset",
                tree_sliver::harness_tree_sliver_reveal_clip_holds_under_a_scroll_offset,
            ),
            (
                "tree_sliver_a_row_under_the_reveal_clip_takes_no_hit",
                tree_sliver::harness_tree_sliver_a_row_under_the_reveal_clip_takes_no_hit,
            ),
            (
                "tree_sliver_a_nested_reveal_is_clipped_by_both_blocks",
                tree_sliver::harness_tree_sliver_a_nested_reveal_is_clipped_by_both_blocks,
            ),
            (
                "tree_sliver_a_toggle_asks_only_for_the_rows_it_adds",
                tree_sliver::harness_tree_sliver_a_toggle_asks_only_for_the_rows_it_adds,
            ),
            (
                "tree_sliver_two_toggles_in_one_update_apply_in_order",
                tree_sliver::harness_tree_sliver_two_toggles_in_one_update_apply_in_order,
            ),
            (
                "tree_sliver_an_outrun_edit_log_resets_the_index",
                tree_sliver::harness_tree_sliver_an_outrun_edit_log_resets_the_index,
            ),
            (
                "tree_sliver_a_toggle_above_the_viewport_keeps_the_top_row_in_place",
                tree_sliver::harness_tree_sliver_a_toggle_above_the_viewport_keeps_the_top_row_in_place,
            ),
            (
                "tree_sliver_the_revision_and_reveals_it_holds_are_no_change",
                tree_sliver::harness_tree_sliver_the_revision_and_reveals_it_holds_are_no_change,
            ),
            (
                "tree_sliver_a_replaced_roster_with_the_same_edit_number_resets_the_index",
                tree_sliver::harness_tree_sliver_a_replaced_roster_with_the_same_edit_number_resets_the_index,
            ),
            (
                "tree_sliver_ignores_an_item_count_that_differs_from_its_revision",
                tree_sliver::harness_tree_sliver_ignores_an_item_count_that_differs_from_its_revision,
            ),
            (
                "tree_sliver_keeps_the_top_row_in_place_when_rows_above_are_first_asked",
                tree_sliver::harness_tree_sliver_keeps_the_top_row_in_place_when_rows_above_are_first_asked,
            ),
            (
                "tree_sliver_builds_the_rows_a_hidden_block_brings_into_view",
                tree_sliver::harness_tree_sliver_builds_the_rows_a_hidden_block_brings_into_view,
            ),
            (
                "tree_sliver_asks_every_row_again_when_the_dimensions_its_rows_read_change",
                tree_sliver::harness_tree_sliver_asks_every_row_again_when_the_dimensions_its_rows_read_change,
            ),
            (
                "tree_sliver_refuses_a_non_finite_extent",
                tree_sliver::harness_tree_sliver_refuses_a_non_finite_extent,
            ),
            (
                "tree_sliver_lays_a_pinned_row_out_at_its_own_extent",
                tree_sliver::harness_tree_sliver_lays_a_pinned_row_out_at_its_own_extent,
            ),
            (
                "tree_sliver_a_walk_that_fails_owes_what_its_answers_moved",
                tree_sliver::harness_tree_sliver_a_walk_that_fails_owes_what_its_answers_moved,
            ),
            (
                "tree_sliver_a_correction_outlives_the_pass_that_asked_for_it",
                tree_sliver::harness_tree_sliver_a_correction_outlives_the_pass_that_asked_for_it,
            ),
            (
                "tree_sliver_a_change_in_a_frame_that_moves_the_offset_keeps_the_top_row",
                tree_sliver::harness_tree_sliver_a_change_in_a_frame_that_moves_the_offset_keeps_the_top_row,
            ),
            (
                "tree_sliver_a_replaced_roster_keeps_the_top_row_it_still_holds",
                tree_sliver::harness_tree_sliver_a_replaced_roster_keeps_the_top_row_it_still_holds,
            ),
            (
                "tree_sliver_a_replaced_roster_owes_nothing_of_the_rows_it_replaced",
                tree_sliver::harness_tree_sliver_a_replaced_roster_owes_nothing_of_the_rows_it_replaced,
            ),
            (
                "tree_sliver_a_failed_layout_keeps_its_row_while_the_offset_names_it",
                tree_sliver::harness_tree_sliver_a_failed_layout_keeps_its_row_while_the_offset_names_it,
            ),
            (
                "tree_sliver_a_removal_of_the_tail_with_the_top_row_lands_on_the_new_end",
                tree_sliver::harness_tree_sliver_a_removal_of_the_tail_with_the_top_row_lands_on_the_new_end,
            ),
            (
                "tree_sliver_forgets_a_pinned_rows_answer_with_the_rows_or_dimensions_it_was_for",
                tree_sliver::harness_tree_sliver_forgets_a_pinned_rows_answer_with_the_rows_or_dimensions_it_was_for,
            ),
            (
                "tree_sliver_animates_at_most_its_limit_of_blocks",
                tree_sliver::harness_tree_sliver_animates_at_most_its_limit_of_blocks,
            ),
        ],
    );
}

#[test]
fn family_editable_inline_children() {
    run_family(
        "editable_inline_children",
        &[
            (
                "editable_steps_the_caret_over_an_inline_child",
                editable_inline_children::harness_editable_steps_the_caret_over_an_inline_child,
            ),
            (
                "editable_caret_beside_an_inline_child_has_the_line_height",
                editable_inline_children::harness_editable_caret_beside_an_inline_child_has_the_line_height,
            ),
            (
                "editable_caret_reaches_the_end_after_a_trailing_inline_child",
                editable_inline_children::harness_editable_caret_reaches_the_end_after_a_trailing_inline_child,
            ),
            (
                "editable_steps_over_two_leading_inline_children",
                editable_inline_children::harness_editable_steps_over_two_leading_inline_children,
            ),
            (
                "editable_selection_shows_over_an_inline_child_with_a_background",
                editable_inline_children::harness_editable_selection_shows_over_an_inline_child_with_a_background,
            ),
            (
                "editable_backspace_removes_an_inline_child_whole",
                editable_inline_children::harness_editable_backspace_removes_an_inline_child_whole,
            ),
            (
                "editable_offsets_agree_beside_a_multi_unit_character",
                editable_inline_children::harness_editable_offsets_agree_beside_a_multi_unit_character,
            ),
            (
                "editable_child_scrolled_out_takes_no_press_it_reaches_for",
                editable_inline_children::harness_editable_child_scrolled_out_takes_no_press_it_reaches_for,
            ),
            (
                "editable_moves_and_clips_an_inline_child_with_its_scroll",
                editable_inline_children::harness_editable_moves_and_clips_an_inline_child_with_its_scroll,
            ),
            (
                "editable_of_one_line_scrolls_through_a_position_it_shares",
                editable_inline_children::harness_editable_of_one_line_scrolls_through_a_position_it_shares,
            ),
            (
                "editable_places_an_inline_child_in_a_field_of_many_lines",
                editable_inline_children::harness_editable_places_an_inline_child_in_a_field_of_many_lines,
            ),
            (
                "editable_bounds_an_expanding_child_by_the_fields_width",
                editable_inline_children::harness_editable_bounds_an_expanding_child_by_the_fields_width,
            ),
            (
                "editable_measures_itself_with_its_inline_children",
                editable_inline_children::harness_editable_measures_itself_with_its_inline_children,
            ),
            (
                "editable_refuses_children_that_differ_from_its_placeholders",
                editable_inline_children::harness_editable_refuses_children_that_differ_from_its_placeholders,
            ),
            (
                "editable_shows_no_child_whose_layout_failed",
                editable_inline_children::harness_editable_shows_no_child_whose_layout_failed,
            ),
        ],
    );
}

#[test]
fn family_inline_children() {
    run_family(
        "inline_children",
        &[
            (
                "paragraph_places_an_inline_child_on_its_line",
                inline_children::harness_paragraph_places_an_inline_child_on_its_line,
            ),
            (
                "paragraph_aligns_an_inline_child_to_the_baseline",
                inline_children::harness_paragraph_aligns_an_inline_child_to_the_baseline,
            ),
            (
                "paragraph_lays_each_inline_child_out_once",
                inline_children::harness_paragraph_lays_each_inline_child_out_once,
            ),
            (
                "paragraph_drops_a_truncated_inline_child_from_paint_hits_and_semantics",
                inline_children::harness_paragraph_drops_a_truncated_inline_child_from_paint_hits_and_semantics,
            ),
            (
                "paragraph_places_a_child_after_a_truncated_one",
                inline_children::harness_paragraph_places_a_child_after_a_truncated_one,
            ),
            (
                "paragraph_places_a_child_after_a_fixed_placeholder",
                inline_children::harness_paragraph_places_a_child_after_a_fixed_placeholder,
            ),
            (
                "paragraph_orders_inline_children_right_to_left_in_rtl",
                inline_children::harness_paragraph_orders_inline_children_right_to_left_in_rtl,
            ),
            (
                "paragraph_places_inline_children_in_mixed_direction_text",
                inline_children::harness_paragraph_places_inline_children_in_mixed_direction_text,
            ),
            (
                "paragraph_moves_an_inline_child_with_justified_text",
                inline_children::harness_paragraph_moves_an_inline_child_with_justified_text,
            ),
            (
                "paragraph_intrinsics_include_inline_children",
                inline_children::harness_paragraph_intrinsics_include_inline_children,
            ),
            (
                "paragraph_dry_layout_includes_inline_children",
                inline_children::harness_paragraph_dry_layout_includes_inline_children,
            ),
            (
                "paragraph_bounds_a_child_by_its_own_width_when_it_does_not_wrap",
                inline_children::harness_paragraph_bounds_a_child_by_its_own_width_when_it_does_not_wrap,
            ),
            (
                "paragraph_refuses_children_that_differ_from_its_placeholders",
                inline_children::harness_paragraph_refuses_children_that_differ_from_its_placeholders,
            ),
            (
                "paragraph_shows_no_child_after_a_failed_layout",
                inline_children::harness_paragraph_shows_no_child_after_a_failed_layout,
            ),
            (
                "paragraph_without_inline_children_lays_out_as_before",
                inline_children::harness_paragraph_without_inline_children_lays_out_as_before,
            ),
            (
                "paragraph_highlights_a_selected_inline_child_over_it",
                inline_children::harness_paragraph_highlights_a_selected_inline_child_over_it,
            ),
("paragraph_reads_a_link_by_its_words", inline_children::harness_paragraph_reads_a_link_by_its_words),
("paragraph_reads_the_widget_of_a_link_whose_words_are_cut", inline_children::harness_paragraph_reads_the_widget_of_a_link_whose_words_are_cut),
("paragraph_reads_its_children_by_the_box_that_clips_them", inline_children::harness_paragraph_reads_its_children_by_the_box_that_clips_them),
("paragraph_reads_the_children_of_a_silenced_text", inline_children::harness_paragraph_reads_the_children_of_a_silenced_text),
("paragraph_reads_a_routed_link_that_says_nothing", inline_children::harness_paragraph_reads_a_routed_link_that_says_nothing),
        ],
    );
}

#[test]
fn family_paragraph_overflow() {
    run_family(
        "paragraph_overflow",
        &[
            (
                "paragraph_clips_only_what_leaves_its_box",
                paragraph_overflow::harness_paragraph_clips_only_what_leaves_its_box,
            ),
            (
                "paragraph_clips_the_blanks_that_show",
                paragraph_overflow::harness_paragraph_clips_the_blanks_that_show,
            ),
            (
                "paragraph_places_a_cut_link_by_what_is_shown",
                paragraph_overflow::harness_paragraph_places_a_cut_link_by_what_is_shown,
            ),
            (
                "paragraph_opens_a_link_by_its_glyphs_alone",
                paragraph_overflow::harness_paragraph_opens_a_link_by_its_glyphs_alone,
            ),
            (
                "paragraph_reads_a_hidden_link_in_its_place",
                paragraph_overflow::harness_paragraph_reads_a_hidden_link_in_its_place,
            ),
            (
                "paragraph_reads_its_links_again_for_another_overflow",
                paragraph_overflow::harness_paragraph_reads_its_links_again_for_another_overflow,
            ),
            (
                "paragraph_tells_the_links_its_box_shows",
                paragraph_overflow::harness_paragraph_tells_the_links_its_box_shows,
            ),
            (
                "paragraph_is_cut_by_what_leaves_some_of_it_out",
                paragraph_overflow::harness_paragraph_is_cut_by_what_leaves_some_of_it_out,
            ),
            (
                "paragraph_tells_whether_it_is_cut",
                paragraph_overflow::harness_paragraph_tells_whether_it_is_cut,
            ),
            (
                "paragraph_shows_its_carets_in_its_box",
                paragraph_overflow::harness_paragraph_shows_its_carets_in_its_box,
            ),
            (
                "paragraph_shows_a_caret_at_the_side_that_cuts_its_character",
                paragraph_overflow::harness_paragraph_shows_a_caret_at_the_side_that_cuts_its_character,
            ),
            (
                "paragraph_predicts_its_layout_in_a_low_box",
                paragraph_overflow::harness_paragraph_predicts_its_layout_in_a_low_box,
            ),
        ],
    );
}

#[test]
fn family_text_leaders() {
    run_family(
        "text_leaders",
        &[
            (
                "paragraph_publishes_a_range_with_its_parts",
                text_leaders::harness_paragraph_publishes_a_range_with_its_parts,
            ),
            (
                "paragraph_ends_a_range_by_the_direction_of_its_runs",
                text_leaders::harness_paragraph_ends_a_range_by_the_direction_of_its_runs,
            ),
            (
                "paragraph_places_a_range_on_its_graphemes",
                text_leaders::harness_paragraph_places_a_range_on_its_graphemes,
            ),
            (
                "paragraph_publishes_what_its_box_shows_of_a_range",
                text_leaders::harness_paragraph_publishes_what_its_box_shows_of_a_range,
            ),
            (
                "paragraph_places_a_range_whatever_stands_beside_it",
                text_leaders::harness_paragraph_places_a_range_whatever_stands_beside_it,
            ),
            (
                "paragraph_keeps_the_parts_a_layout_leaves_equal",
                text_leaders::harness_paragraph_keeps_the_parts_a_layout_leaves_equal,
            ),
            (
                "editable_moves_its_places_with_its_scroll",
                text_leaders::harness_editable_moves_its_places_with_its_scroll,
            ),
            (
                "text_measures_its_places_once_per_layout",
                text_leaders::harness_text_measures_its_places_once_per_layout,
            ),
        ],
    );
}

#[test]
fn family_wrap_overflow() {
    run_family(
        "wrap_overflow",
        &[
            (
                "wrap_stops_after_its_maximum_runs",
                wrap_overflow::harness_wrap_stops_after_its_maximum_runs,
            ),
            (
                "wrap_places_its_indicator_at_the_end_of_the_last_run",
                wrap_overflow::harness_wrap_places_its_indicator_at_the_end_of_the_last_run,
            ),
            (
                "wrap_hides_its_indicator_when_everything_fits",
                wrap_overflow::harness_wrap_hides_its_indicator_when_everything_fits,
            ),
            (
                "wrap_reports_the_number_of_hidden_children",
                wrap_overflow::harness_wrap_reports_the_number_of_hidden_children,
            ),
            (
                "wrap_split_is_stable_when_the_indicator_changes_width",
                wrap_overflow::harness_wrap_split_is_stable_when_the_indicator_changes_width,
            ),
            (
                "wrap_hidden_children_are_not_hit_or_published",
                wrap_overflow::harness_wrap_hidden_children_are_not_hit_or_published,
            ),
            (
                "wrap_without_a_maximum_lays_out_as_before",
                wrap_overflow::harness_wrap_without_a_maximum_lays_out_as_before,
            ),
            (
                "wrap_keeps_its_reserve_when_the_indicator_shrinks",
                wrap_overflow::harness_wrap_keeps_its_reserve_when_the_indicator_shrinks,
            ),
            (
                "wrap_drops_its_reserve_when_a_child_changes_size",
                wrap_overflow::harness_wrap_drops_its_reserve_when_a_child_changes_size,
            ),
            (
                "wrap_keeps_its_split_over_a_stand_in",
                wrap_overflow::harness_wrap_keeps_its_split_over_a_stand_in,
            ),
            (
                "wrap_keeps_what_it_showed_after_a_layout_that_fails",
                wrap_overflow::harness_wrap_keeps_what_it_showed_after_a_layout_that_fails,
            ),
        ],
    );
}

#[test]
fn family_wrap_flow_table() {
    run_family(
        "wrap_flow_table",
        &[
            (
                "wrap_intrinsics_include_required_spacing",
                harness_wrap_intrinsics_include_required_spacing,
            ),
            (
                "render_wrap_wraps_to_second_run",
                harness_render_wrap_wraps_to_second_run,
            ),
            (
                "wrap_horizontal_rtl_packs_its_run_against_the_right_edge",
                harness_wrap_horizontal_rtl_packs_its_run_against_the_right_edge,
            ),
            (
                "wrap_describes_its_reading_and_vertical_directions",
                harness_wrap_describes_its_reading_and_vertical_directions,
            ),
            (
                "flow_paints_children_in_delegate_order_under_per_child_transform_layers",
                harness_flow_paints_children_in_delegate_order_under_per_child_transform_layers,
            ),
            (
                "flow_child_opacity_reaches_compositing_and_input",
                harness_flow_child_opacity_reaches_compositing_and_input,
            ),
            (
                "flow_degenerate_transform_is_never_hit_but_siblings_still_are",
                harness_flow_degenerate_transform_is_never_hit_but_siblings_still_are,
            ),
            (
                "flow_hits_where_it_painted_until_it_repaints",
                harness_flow_hits_where_it_painted_until_it_repaints,
            ),
            (
                "flow_keeps_hitting_its_last_presentation_after_a_pass_that_unwound",
                harness_flow_keeps_hitting_its_last_presentation_after_a_pass_that_unwound,
            ),
            (
                "flow_whose_delegate_panics_is_a_hole_until_it_paints",
                harness_flow_whose_delegate_panics_is_a_hole_until_it_paints,
            ),
            (
                "table_grid_lays_out_each_cell_at_its_exact_offset_and_size",
                harness_table_grid_lays_out_each_cell_at_its_exact_offset_and_size,
            ),
            (
                "table_paints_row_decoration_then_children_then_border_in_order",
                harness_table_paints_row_decoration_then_children_then_border_in_order,
            ),
            (
                "table_paints_a_new_border_and_decoration_without_a_layout",
                harness_table_paints_a_new_border_and_decoration_without_a_layout,
            ),
            (
                "table_draws_the_line_it_shares_with_another",
                harness_table_draws_the_line_it_shares_with_another,
            ),
            (
                "table_with_a_row_index_is_a_row_of_nodes",
                harness_table_with_a_row_index_is_a_row_of_nodes,
            ),
            (
                "sliver_lists_announce_all_their_items",
                harness_sliver_lists_announce_all_their_items,
            ),
            (
                "paragraph_max_lines_of_zero_changes_nothing",
                harness_paragraph_max_lines_of_zero_changes_nothing,
            ),
            (
                "rotated_box_paints_through_an_exact_quarter_turn",
                harness_rotated_box_paints_through_an_exact_quarter_turn,
            ),
            (
                "fractionally_sized_box_with_a_zero_factor_asks_for_no_room",
                harness_fractionally_sized_box_with_a_zero_factor_asks_for_no_room,
            ),
            (
                "table_baseline_alignment_lines_up_cells_on_their_shared_baseline",
                harness_table_baseline_alignment_lines_up_cells_on_their_shared_baseline,
            ),
            (
                "table_intrinsic_height_measures_the_row_then_stretches_every_cell_to_it",
                harness_table_intrinsic_height_measures_the_row_then_stretches_every_cell_to_it,
            ),
            (
                "a_cell_that_failed_is_hit_where_it_lies",
                cells::harness_a_cell_that_failed_is_hit_where_it_lies,
            ),
            (
                "a_table_asked_for_its_width_asks_for_no_height",
                cells::harness_a_table_asked_for_its_width_asks_for_no_height,
            ),
        ],
    );
}

#[test]
fn family_animation() {
    run_family(
        "animation",
        &[
            (
                "render_animated_size_interpolates_over_several_frames_not_snap",
                harness_render_animated_size_interpolates_over_several_frames_not_snap,
            ),
            (
                "render_animated_size_retarget_mid_flight_has_no_discontinuous_jump",
                harness_render_animated_size_retarget_mid_flight_has_no_discontinuous_jump,
            ),
            (
                "render_animated_size_survives_its_owner_released_on_completion",
                harness_render_animated_size_survives_its_owner_released_on_completion,
            ),
            (
                "render_animated_size_dry_layout_after_mid_flight_release",
                harness_render_animated_size_dry_layout_after_mid_flight_release,
            ),
            (
                "render_animated_size_rests_without_a_frame_loop",
                harness_render_animated_size_rests_without_a_frame_loop,
            ),
            (
                "render_animated_size_follows_at_once_until_its_motion_takes_time",
                harness_render_animated_size_follows_at_once_until_its_motion_takes_time,
            ),
            (
                "render_animated_size_follows_a_child_that_animates_itself",
                harness_render_animated_size_follows_a_child_that_animates_itself,
            ),
            (
                "render_animated_size_goes_by_the_registry_its_motion_has",
                harness_render_animated_size_goes_by_the_registry_its_motion_has,
            ),
            (
                "render_animated_size_keeps_its_owner_through_a_curve_panic",
                harness_render_animated_size_keeps_its_owner_through_a_curve_panic,
            ),
            (
                "render_animated_size_retries_a_refused_motion",
                harness_render_animated_size_retries_a_refused_motion,
            ),
            (
                "render_animated_size_retries_a_resize_whose_curve_panicked",
                harness_render_animated_size_retries_a_resize_whose_curve_panicked,
            ),
            (
                "paint_anchor_passes_layout_hits_and_splits_a_layer",
                harness_paint_anchor_passes_layout_hits_and_splits_a_layer,
            ),
            (
                "skeleton_band_spans_its_paint_anchor",
                harness_skeleton_band_spans_its_paint_anchor,
            ),
            (
                "skeleton_band_draws_at_the_base_alpha_once",
                harness_skeleton_band_draws_at_the_base_alpha_once,
            ),
            (
                "skeleton_paints_flat_without_anchor_or_band",
                harness_skeleton_paints_flat_without_anchor_or_band,
            ),
            (
                "skeleton_sizes_by_width_factor_and_clamps_corners",
                harness_skeleton_sizes_by_width_factor_and_clamps_corners,
            ),
            (
                "skeleton_tick_repaints_without_layout",
                harness_skeleton_tick_repaints_without_layout,
            ),
            (
                "harness_skeleton_sweep_shows_what_the_phase_paints",
                harness_skeleton_sweep_shows_what_the_phase_paints,
            ),
            (
                "shimmer_mask_masks_only_mid_sweep",
                harness_shimmer_mask_masks_only_mid_sweep,
            ),
        ],
    );
}

#[test]
fn family_sliver_lists() {
    run_family("sliver_lists", &[
        ("sliver_carousel_geometry_and_frames", harness_sliver_carousel_geometry_and_frames),
        (
            "sliver_carousel_frames_listeners_hear_each_changed_layout",
            harness_sliver_carousel_frames_listeners_hear_each_changed_layout,
        ),
        ("sliver_fixed_extent_list_geometry", harness_sliver_fixed_extent_list_geometry),
        ("sliver_list_seeded_residents_laid_out_at_expected_offsets", harness_sliver_list_seeded_residents_laid_out_at_expected_offsets),
        ("lazy_slivers_keep_a_pinned_child_out_of_band", harness_lazy_slivers_keep_a_pinned_child_out_of_band),
        ("lazy_slivers_keep_a_pinned_child_once_scrolled_fully_past", harness_lazy_slivers_keep_a_pinned_child_once_scrolled_fully_past),
        ("sliver_list_anchor_correction_emits_in_both_scroll_directions", harness_sliver_list_anchor_correction_emits_in_both_scroll_directions),
        ("sliver_list_keeps_its_own_estimate_once_it_has_measured", harness_sliver_list_keeps_its_own_estimate_once_it_has_measured),
        ("sliver_list_placement_slides_moved_children_into_place", harness_sliver_list_placement_slides_moved_children_into_place),
        ("sliver_grid_placement_slides_tiles_between_cells", harness_sliver_grid_placement_slides_tiles_between_cells),
        ("sliver_list_placement_displace_slides_an_item_home", harness_sliver_list_placement_displace_slides_an_item_home),
        ("sliver_list_placement_band_reads_right_in_a_reversed_list", harness_sliver_list_placement_band_reads_right_in_a_reversed_list),
        ("sliver_main_axis_group_composes_scroll_extents_and_places_children", harness_sliver_main_axis_group_composes_scroll_extents_and_places_children),
        ("sliver_cross_axis_group_allocates_tracks_in_both_physical_axes", harness_sliver_cross_axis_group_allocates_tracks_in_both_physical_axes),
        ("sliver_cross_axis_group_refuses_unrepresentable_tracks_and_missing_content_extent", harness_sliver_cross_axis_group_refuses_unrepresentable_tracks_and_missing_content_extent),
        ("sliver_cross_axis_group_composes_pinned_obstruction_and_scroll_corrections", harness_sliver_cross_axis_group_composes_pinned_obstruction_and_scroll_corrections),
        ("sliver_cross_axis_group_places_tracks_at_their_own_origins", harness_sliver_cross_axis_group_places_tracks_at_their_own_origins),
        ("scrolling_lazy_request_band", harness_snapshot::scrolling_lazy_sliver_request_band_tracks_scroll_position_and_stays_bounded),
    ]);
}

#[test]
fn family_sliver_wrappers() {
    run_family("sliver_wrappers", &[
        ("sliver_padding_insets_geometry", harness_sliver_padding_insets_geometry),
        ("sliver_constrained_cross_axis_limits_actual_layout_and_refuses_invalid_updates", harness_sliver_constrained_cross_axis_limits_actual_layout_and_refuses_invalid_updates),
        ("sliver_to_box_adapter_scroll_extent_matches_child", harness_sliver_to_box_adapter_scroll_extent_matches_child),
        ("sliver_fill_viewport_fraction", harness_sliver_fill_viewport_fraction),
        ("sliver_fill_remaining_uses_viewport_remainder", harness_sliver_fill_remaining_uses_viewport_remainder),
        ("sliver_fill_remaining_and_overscroll_fills_viewport", harness_sliver_fill_remaining_and_overscroll_fills_viewport),
        ("sliver_fill_remaining_with_scrollable_reports_full_scroll_extent", harness_sliver_fill_remaining_with_scrollable_reports_full_scroll_extent),
        ("sliver_ignore_pointer_blocks_hits_when_active", harness_sliver_ignore_pointer_blocks_hits_when_active),
        ("sliver_subtree_anchor_publishes_its_id_and_the_child_geometry", harness_sliver_subtree_anchor_publishes_its_id_and_the_child_geometry),
        ("sliver_offstage_hidden_reports_zero_geometry", harness_sliver_offstage_hidden_reports_zero_geometry),
        ("sliver_opacity_alpha_zero_emits_no_opacity_layer", harness_sliver_opacity_alpha_zero_emits_no_opacity_layer),
        ("sliver_animated_opacity_paint_alpha_tracks_controller_value_at_0_partial_255", harness_sliver_animated_opacity_paint_alpha_tracks_controller_value_at_0_partial_255),
        ("sliver opacity completion survives dirty backpressure", harness_sliver_animated_opacity_completion_survives_dirty_backpressure),
        ("sliver opacity completion survives wake failure", harness_sliver_animated_opacity_completion_survives_wake_failure),
    ]);
}

#[test]
fn family_viewport() {
    run_family(
        "viewport",
        &[
            (
                "viewport_owner_release_cancels_offset_callbacks",
                harness_viewport_owner_release_cancels_offset_callbacks,
            ),
            (
                "viewport_lays_out_at_a_whole_device_pixel_of_its_offset",
                harness_viewport_lays_out_at_a_whole_device_pixel_of_its_offset,
            ),
            (
                "viewport_holds_its_scroll_in_one_layer",
                harness_viewport_holds_its_scroll_in_one_layer,
            ),
            (
                "viewport_subscribes_while_it_is_bound",
                harness_viewport_subscribes_while_it_is_bound,
            ),
            (
                "viewport_reports_what_its_offset_raises",
                harness_viewport_reports_what_its_offset_raises,
            ),
            (
                "viewport_replacement_finishes_subscription_migration_after_failure",
                harness_viewport_replacement_finishes_subscription_migration_after_failure,
            ),
            (
                "viewport_stacks_two_slivers",
                harness_viewport_stacks_two_slivers,
            ),
            (
                "viewport_names_the_slivers_laid_out_before_one",
                harness_viewport_names_the_slivers_laid_out_before_one,
            ),
            (
                "viewport_predicts_the_size_it_takes",
                harness_viewport_predicts_the_size_it_takes,
            ),
            (
                "viewport_is_a_repaint_boundary",
                harness_viewport_is_a_repaint_boundary,
            ),
            (
                "shrink_wrapping_viewport_sizes_to_sliver_extent_under_unbounded_main_axis",
                harness_shrink_wrapping_viewport_sizes_to_sliver_extent_under_unbounded_main_axis,
            ),
        ],
    );
}

#[test]
fn family_single_child_viewport() {
    run_family(
        "single_child_viewport",
        &[
            (
                "single_child_viewport_takes_the_size_of_its_child",
                single_child_viewport::harness_single_child_viewport_takes_the_size_of_its_child,
            ),
            (
                "single_child_viewport_scrolls_its_child",
                single_child_viewport::harness_single_child_viewport_scrolls_its_child,
            ),
            (
                "single_child_viewport_turns_with_its_direction",
                single_child_viewport::harness_single_child_viewport_turns_with_its_direction,
            ),
            (
                "single_child_viewport_follows_the_size_of_its_content",
                single_child_viewport::harness_single_child_viewport_follows_the_size_of_its_content,
            ),
            (
                "single_child_viewport_keeps_its_offset_over_a_stand_in",
                single_child_viewport::harness_single_child_viewport_keeps_its_offset_over_a_stand_in,
            ),
            (
                "single_child_viewport_clips_over_a_stand_in",
                single_child_viewport::harness_single_child_viewport_clips_over_a_stand_in,
            ),
            (
                "single_child_viewport_takes_a_given_extent_over_a_stand_in",
                single_child_viewport::harness_single_child_viewport_takes_a_given_extent_over_a_stand_in,
            ),
            (
                "single_child_viewport_asks_its_child_as_it_lays_it_out",
                single_child_viewport::harness_single_child_viewport_asks_its_child_as_it_lays_it_out,
            ),
            (
                "single_child_viewport_publishes_what_its_cache_reaches",
                single_child_viewport::harness_single_child_viewport_publishes_what_its_cache_reaches,
            ),
            (
                "single_child_viewport_wraps_its_child_before_it_scrolls",
                single_child_viewport::harness_single_child_viewport_wraps_its_child_before_it_scrolls,
            ),
            (
                "single_child_viewport_describes_its_configuration",
                single_child_viewport::harness_single_child_viewport_describes_its_configuration,
            ),
        ],
    );
}

#[test]
fn family_persistent_header() {
    run_family("persistent_header", &[
        ("swapping_the_snap_controller_moves_the_layout_listener", harness_swapping_the_snap_controller_moves_the_layout_listener),
        ("floating_persistent_header_settled_at_its_edge_starts_no_snap", harness_floating_persistent_header_settled_at_its_edge_starts_no_snap),
        ("sliver_persistent_header_scrolling_shrinks_then_scrolls_off", harness_sliver_persistent_header_scrolling_shrinks_then_scrolls_off),
        ("sliver_persistent_header_scrolling_stretch_trigger_runs_once_per_crossing", harness_sliver_persistent_header_scrolling_stretch_trigger_runs_once_per_crossing),
        ("sliver_persistent_header_pinned_stays_at_zero_and_reports_max_scroll_obstruction_extent", harness_sliver_persistent_header_pinned_stays_at_zero_and_reports_max_scroll_obstruction_extent),
        ("sliver_persistent_header_floating_reveals_on_reverse_scroll_and_pointer_scroll_start_direction_permits_reveal", harness_sliver_persistent_header_floating_reveals_on_reverse_scroll_and_pointer_scroll_start_direction_permits_reveal),
        ("sliver_persistent_header_floating_reveals_once_when_its_layout_is_retried", harness_sliver_persistent_header_floating_reveals_once_when_its_layout_is_retried),
        ("sliver_persistent_header_scrolling_stretches_by_over_scroll_alone", harness_sliver_persistent_header_scrolling_stretches_by_over_scroll_alone),
        ("sliver_persistent_header_floating_pinned_shares_reveal_sequence_but_clamps_paint_extent_and_stays_pinned", harness_sliver_persistent_header_floating_pinned_shares_reveal_sequence_but_clamps_paint_extent_and_stays_pinned),
        ("floating_persistent_header_settle_waits_for_the_last_scroll_steps_layout", child_sized_header::harness_floating_persistent_header_settle_waits_for_the_last_scroll_steps_layout),
    ]);
}

#[test]
fn family_recovery() {
    run_family(
        "recovery",
        &[
            (
                "custom_paint_old_painter_retirement_cannot_erase_the_replacement",
                harness_custom_paint_old_painter_retirement_cannot_erase_the_replacement,
            ),
            (
                "custom_paint_comparison_failure_keeps_the_old_presentation",
                harness_custom_paint_comparison_failure_keeps_the_old_presentation,
            ),
            (
                "custom_paint_failed_subscription_is_inert_and_can_be_replaced",
                harness_custom_paint_failed_subscription_is_inert_and_can_be_replaced,
            ),
            (
                "custom_paint_owner_release_preserves_first_retirement_failure",
                harness_custom_paint_owner_release_preserves_first_retirement_failure,
            ),
            (
                "custom_paint_a_replaced_painter_leaves_their_listenable_first",
                harness_custom_paint_a_replaced_painter_leaves_their_listenable_first,
            ),
            (
                "custom_paint_failed_replacement_commits_new_painter_and_revokes_old_relay",
                harness_custom_paint_failed_replacement_commits_new_painter_and_revokes_old_relay,
            ),
            (
                "flow_subscription_migration_and_owner_release_finish_after_failure",
                harness_flow_subscription_migration_and_owner_release_finish_after_failure,
            ),
            (
                "custom_paint_detach_finishes_both_subscriptions_after_failure",
                harness_custom_paint_detach_finishes_both_subscriptions_after_failure,
            ),
            (
                "custom_paint_owner_release_removes_external_subscriptions",
                harness_custom_paint_owner_release_removes_external_subscriptions,
            ),
            #[cfg(debug_assertions)]
            (
                "custom_paint_unbalanced_save_reports_a_paint_panic",
                harness_custom_paint_unbalanced_save_reports_a_paint_panic,
            ),
            (
                "viewport_degraded_pass_does_not_move_the_scroll_position",
                harness_viewport_degraded_pass_does_not_move_the_scroll_position,
            ),
            (
                "viewport_applies_a_correction_once_when_the_layout_after_it_fails",
                harness_viewport_applies_a_correction_once_when_the_layout_after_it_fails,
            ),
            (
                "viewport_lays_out_only_the_slivers_a_change_reaches",
                harness_viewport_lays_out_only_the_slivers_a_change_reaches,
            ),
            (
                "viewport_does_not_serve_a_cache_built_by_a_degraded_pass",
                harness_viewport_does_not_serve_a_cache_built_by_a_degraded_pass,
            ),
            (
                "sliver_list_failed_child_keeps_its_extent_through_recovery",
                harness_sliver_list_failed_child_keeps_its_extent_through_recovery,
            ),
            (
                "sliver_list_poisoned_child_that_never_laid_out_keeps_its_estimate",
                harness_sliver_list_poisoned_child_that_never_laid_out_keeps_its_estimate,
            ),
            (
                "sliver_list_measures_a_resident_laid_out_over_a_failed_descendant",
                harness_sliver_list_measures_a_resident_laid_out_over_a_failed_descendant,
            ),
        ],
    );
}

fn harness_constrained_box_preserves_large_finite_bound() {
    let width = f64::MAX / 8.0;
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderConstrainedBox::new(
            BoxConstraints::tight(Size::new(width, 10.0)),
        )))
        .child(box_node(RenderColoredBox::red(20.0, 10.0)).label("child")),
    )
    .with_constraints(BoxConstraints::new(0.0, f64::MAX / 4.0, 0.0, 100.0))
    .run_layout();
    assert_eq!(run.box_geometry(run.root()), Size::new(width, 10.0));
    assert_eq!(run.box_geometry(run.id("child")), Size::new(width, 10.0));
}

fn harness_constrained_box_keeps_hundredth_quantization() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderConstrainedBox::new(
            BoxConstraints::tight(Size::new(10.004, 20.006)),
        )))
        .child(box_node(RenderColoredBox::red(20.0, 10.0)).label("child")),
    )
    .with_constraints(loose(100.0))
    .run_layout();
    assert_eq!(run.box_geometry(run.root()), Size::new(10.0, 20.01));
    assert_eq!(run.box_geometry(run.id("child")), Size::new(10.0, 20.01));
}

fn harness_intrinsic_width_preserves_size_with_tiny_step() {
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderIntrinsicWidth::new(
            Some(f64::MIN_POSITIVE),
            None,
        )))
        .child(box_node(RenderTestBox::new(10.0, 40.0, 20.0, 80.0)).label("child")),
    )
    .with_constraints(BoxConstraints::new(0.0, 100.0, 0.0, 100.0))
    .run_layout();
    let root = run.root();
    assert_eq!(run.box_geometry(root).width, 40.0);
    assert_eq!(run.box_geometry(run.id("child")).width, 40.0);
    assert_eq!(run.max_intrinsic_width(root, 100.0), 40.0);
}

fn harness_intrinsic_width_rounds_up_to_ordinary_step() {
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderIntrinsicWidth::new(Some(30.0), None)))
            .child(box_node(RenderTestBox::new(10.0, 40.0, 20.0, 80.0)).label("child")),
    )
    .with_constraints(BoxConstraints::new(0.0, 100.0, 0.0, 100.0))
    .run_layout();
    let root = run.root();
    assert_eq!(run.box_geometry(root).width, 60.0);
    assert_eq!(run.box_geometry(run.id("child")).width, 60.0);
    assert_eq!(run.max_intrinsic_width(root, 100.0), 60.0);
}

/// An override of infinity lets the child overflow, which differs from no override: the
/// description keeps infinity and leaves only the missing override absent.
#[test]
fn an_unbounded_overflow_override_is_described_as_infinite() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderConstrainedOverflowBox::new(
            Alignment::CENTER,
            Some(10.0),
            Some(f64::INFINITY),
            None,
            Some(f64::INFINITY),
            OverflowBoxFit::DeferToChild,
        )))
        .child(box_node(RenderColoredBox::red(40.0, 40.0))),
    )
    .with_constraints(loose(200.0))
    .run_layout();
    let snapshot = run.render_snapshot();
    let overflow = snapshot
        .find_by_kind("RenderConstrainedOverflowBox")
        .unique()
        .expect("one overflow box");
    assert_eq!(overflow.get::<f64>("min_width"), Ok(10.0));
    assert_eq!(overflow.get::<f64>("max_width"), Ok(f64::INFINITY));
    assert_eq!(overflow.get::<f64>("max_height"), Ok(f64::INFINITY));
    let min_height = overflow
        .fields
        .iter()
        .find(|field| field.name == "min_height")
        .expect("listed");
    assert!(
        matches!(min_height.value, OwnedValue::None),
        "no override stays absent"
    );
}

/// Two viewports that differ only in their offset type are different kinds to a diff.
#[test]
fn viewports_over_different_offsets_report_different_kind_arguments() {
    use flui_rendering::view::{FixedViewportOffset, ScrollPosition};

    fn arguments(object: &dyn Inspect) -> Vec<&'static str> {
        let mut found = Vec::new();
        object.kind_args(&mut |name| found.push(name));
        found
    }

    let position = RenderViewport::with_offset(
        AxisDirection::TopToBottom,
        AxisDirection::LeftToRight,
        ScrollPosition::fixed(0.0),
    );
    let fixed = RenderViewport::with_offset(
        AxisDirection::TopToBottom,
        AxisDirection::LeftToRight,
        FixedViewportOffset::new(0.0),
    );
    assert_ne!(arguments(&position), arguments(&fixed));
    assert_eq!(arguments(&position).len(), 1);
}

/// The painter in front is asked first and says nothing by missing, the child next, and the painter
/// behind last, which says nothing by being hit; the one that is hit says the cursor.
#[test]
fn a_custom_paint_is_hit_by_its_painters_around_its_child() {
    use flui_interaction::{events::CursorIcon, pointer::CursorRequest};
    use flui_rendering::{protocol::BoxProtocol, traits::RenderObject};

    #[derive(Debug)]
    struct Pointed(Option<bool>, CursorIcon);
    impl CustomPainter for Pointed {
        fn paint(&self, _: &mut CustomPaintContext<'_>) {}
        fn should_repaint(&self, _: &dyn CustomPainter) -> bool {
            false
        }
        fn hit_test(&self, _: Offset) -> Option<bool> {
            self.0
        }
        fn mouse_cursor(&self, _: Offset) -> CursorRequest {
            CursorRequest::Show(self.1.into())
        }
    }
    let hit = |behind: Option<bool>, in_front: Option<bool>, child_is_hit: bool| {
        let node = custom_paint(
            Some(Rc::new(Pointed(behind, CursorIcon::Grab))),
            Some(Rc::new(Pointed(in_front, CursorIcon::Text))),
            Size::ZERO,
        );
        let node: &dyn RenderObject<BoxProtocol> = &node;
        let size = Size::new(20.0, 20.0);
        let outcome =
            node.hit_test_raw(Offset::new(5.0, 5.0), 1, size, &mut |_, _, _| child_is_hit);
        (outcome.blocks_below, outcome.cursor)
    };
    let show = |icon: CursorIcon| Some(CursorRequest::Show(icon.into()));
    assert_eq!(hit(None, None, false), (true, show(CursorIcon::Grab)));
    assert_eq!(hit(None, None, true), (true, None));
    assert_eq!(hit(None, Some(true), true), (true, show(CursorIcon::Text)));
    assert_eq!(hit(Some(false), None, false), (false, None));
}

/// A painter is asked for its listenable once, whatever it answers, until another takes its place or
/// the box leaves the tree.
#[test]
fn a_painter_is_asked_for_its_listenable_once() {
    #[derive(Debug)]
    struct Asked(Rc<Cell<usize>>);
    impl CustomPainter for Asked {
        fn paint(&self, _: &mut CustomPaintContext<'_>) {}
        fn should_repaint(&self, _: &dyn CustomPainter) -> bool {
            false
        }
        fn repaint(&self) -> Option<Rc<dyn flui_foundation::Listenable>> {
            self.0.set(self.0.get() + 1);
            None
        }
    }
    let asked = Rc::new(Cell::new(0));
    let painter: Rc<dyn CustomPainter> = Rc::new(Asked(Rc::clone(&asked)));
    let node = custom_paint(Some(Rc::clone(&painter)), None, Size::new(20.0, 20.0));
    let mut run = RenderTester::mount(box_node(node)).run_frame();
    let root = run.root();
    assert_eq!(asked.get(), 1);
    show_painters(&mut run, root, Some(Rc::clone(&painter)), None);
    assert_eq!(asked.get(), 1, "the same painter");
    show_painters(
        &mut run,
        root,
        Some(Rc::new(Asked(Rc::clone(&asked)))),
        None,
    );
    assert_eq!(asked.get(), 2, "another");
}

/// Without a child the box answers a question about its content by its preferred size, and by nothing
/// along an axis where that is all the room there is.
#[test]
fn a_custom_paint_without_a_child_has_its_preferred_size_as_content() {
    let node = custom_paint(None, None, Size::new(f64::INFINITY, 30.0));
    let mut run = RenderTester::mount(box_node(node))
        .with_constraints(loose(200.0))
        .run_layout();
    let root = run.root();
    assert_eq!(run.box_geometry(root), Size::new(200.0, 30.0));
    assert_eq!(run.max_intrinsic_width(root, 90.0), 0.0);
    assert_eq!(run.min_intrinsic_height(root, 90.0), 30.0);
}

/// An infinite preferred extent clamps at layout; the description still says infinity.
#[test]
fn an_unbounded_preferred_size_is_described_as_infinite() {
    let run = RenderTester::mount(box_node(custom_paint(
        None,
        None,
        Size::new(f64::INFINITY, 30.0),
    )))
    .with_constraints(loose(200.0))
    .run_layout();
    let snapshot = run.render_snapshot();
    let paint = snapshot
        .find_by_kind("RenderCustomPaint")
        .unique()
        .expect("one custom paint");
    assert_eq!(paint.get::<f64>("preferred_width"), Ok(f64::INFINITY));
    assert_eq!(paint.get::<f64>("preferred_height"), Ok(30.0));
}

/// A requested dimension of infinity clamps at layout; the description still says infinity.
#[test]
fn a_sized_box_describes_an_infinite_dimension_as_infinite() {
    let run = RenderTester::mount(box_node(RenderSizedBox::fixed(f64::INFINITY, 30.0)))
        .with_constraints(loose(200.0))
        .run_layout();
    let snapshot = run.render_snapshot();
    let sized = snapshot
        .find_by_kind("RenderSizedBox")
        .unique()
        .expect("one sized box");
    assert_eq!(sized.get::<f64>("width"), Ok(f64::INFINITY));
    assert_eq!(sized.get::<f64>("height"), Ok(30.0));
}

/// A direction change relays the editable out and describes its text again,
/// whose runs carry the direction and their rects; the same direction again
/// changes nothing.
///
/// Red-check: report a direction change as layout alone, and assistive
/// technology keeps the old runs.
/// ```diff
/// src/text/editable.rs
/// -        reshaped(self.text.set_text_direction(direction))
/// +        match reshaped(self.text.set_text_direction(direction)) {
/// +            flui_rendering::RenderUpdateImpact::NONE => flui_rendering::RenderUpdateImpact::NONE,
/// +            _ => flui_rendering::RenderUpdateImpact::LAYOUT,
/// +        }
/// ```
fn harness_editable_direction_relays_out_and_describes_again() {
    let mut editable = RenderEditable::new("edit me", TextStyle::default(), TextDirection::Ltr);
    assert_eq!(
        editable.set_text_direction(TextDirection::Rtl),
        flui_rendering::RenderUpdateImpact::LAYOUT | flui_rendering::RenderUpdateImpact::SEMANTICS,
    );
    assert_eq!(
        editable.set_text_direction(TextDirection::Rtl),
        flui_rendering::RenderUpdateImpact::NONE,
    );
}

#[derive(Clone, Debug)]
struct CountingFlowDelegate {
    calls: Rc<Cell<usize>>,
    x: Rc<Cell<f64>>,
    notifier: Rc<flui_foundation::ChangeNotifier>,
}

impl FlowDelegate for CountingFlowDelegate {
    fn size(&self, constraints: BoxConstraints) -> Size {
        constraints.biggest()
    }

    fn constraints_for_child(&self, _index: usize, constraints: BoxConstraints) -> BoxConstraints {
        BoxConstraints::loose(constraints.biggest())
    }

    fn paint_children(&self, context: &mut FlowPaintingContext<'_, '_>) {
        self.calls.set(self.calls.get() + 1);
        let transform = Matrix4::translation(self.x.get(), 0.0, 0.0);
        for index in 0..context.child_count() {
            context.paint_child(index, transform);
        }
    }

    fn should_relayout(&self, _old_delegate: &dyn FlowDelegate) -> bool {
        false
    }

    fn should_repaint(&self, _old_delegate: &dyn FlowDelegate) -> bool {
        true
    }

    fn repaint(&self) -> Option<Rc<dyn flui_foundation::Listenable>> {
        Some(self.notifier.clone())
    }
}

#[test]
fn render_flow_caches_semantics_replay_and_releases_painted_borrow_in_hit_test() {
    use flui_foundation::testing::heap::HeapCounts;

    let calls = Rc::new(Cell::new(0));
    let delegate = CountingFlowDelegate {
        calls: Rc::clone(&calls),
        x: Rc::new(Cell::new(4.0)),
        notifier: Rc::new(flui_foundation::ChangeNotifier::new()),
    };
    let mut flow = box_node(RenderFlow::new(Rc::new(delegate.clone())));
    for index in 0..16 {
        let mut config = labelled(&format!("Flow child {index}"));
        config.set_role(SemanticsRole::Button);
        let leaf = box_node(RenderColoredBox::red(20.0, 20.0));
        let leaf = if index == 0 {
            leaf.label("first_box")
        } else {
            leaf
        };
        flow = flow.child(
            annotated(RenderSemanticsAnnotations::from_configuration(config).with_container(true))
                .child(leaf),
        );
    }
    let run = RenderTester::mount(flow)
        .with_size(Size::new(100.0, 100.0))
        .with_semantics_enabled()
        .run_frame();

    // Querying `local_to_global` across 16 children exercises `apply_paint_transform` 16 times.
    // With cached replay presentation, `paint_children` runs at most once (0 if already warm from
    // semantics) and allocates 0 heap blocks once `local_to_global` scratch is warm.
    calls.set(0);
    let first_box = run.id("first_box");
    let first_origin = run
        .owner()
        .local_to_global(first_box, Point::ZERO, None)
        .expect("mapped");
    assert_eq!(first_origin, Point::new(4.0, 0.0));
    assert!(
        calls.get() <= 1,
        "coordinate query on an attached RenderFlow must replay paint_children at most once, got {}",
        calls.get()
    );
    let before = HeapCounts::now();
    for _ in 0..16 {
        let origin = run
            .owner()
            .local_to_global(first_box, Point::ZERO, None)
            .expect("mapped");
        assert_eq!(origin, Point::new(4.0, 0.0));
    }
    let delta = HeapCounts::now().since(before);
    assert!(
        calls.get() <= 1,
        "16 coordinate queries on an attached RenderFlow must replay paint_children at most once, got {}",
        calls.get()
    );
    assert_eq!(
        delta.allocations, 0,
        "cached RenderFlow coordinate queries must allocate 0 heap blocks, got {delta:?}"
    );

    // Notifying the delegate's repaint listenable invalidates the cached replay immediately,
    // even before the next paint pass runs.
    delegate.x.set(18.0);
    delegate.notifier.notify_listeners();
    let updated = run
        .owner()
        .local_to_global(first_box, Point::ZERO, None)
        .expect("mapped after notify");
    assert_eq!(updated, Point::new(18.0, 0.0));
}

#[test]
fn render_table_relayout_allocates_only_its_lines_and_handles_infinite_flex_tracks() {
    let meter = flui_rendering::testing::BoxLayoutHeapMeter::default();
    let last_layout = Rc::clone(&meter.layout);

    let mut table = box_node(Mounted::new(
        RenderTable::new([
            TrackSize::Fixed(40.0),
            TrackSize::Flex(1.0),
            TrackSize::Flex(2.0),
            TrackSize::Fraction(0.2),
        ])
        .with_text_baseline(Some(TextBaseline::Alphabetic)),
    ))
    .label("table");
    for row in 0..12 {
        for col in 0..4 {
            let child = box_node(RenderColoredBox::red(
                20.0,
                16.0 + f64::from((row + col) % 3),
            ));
            let child = if col == 1 {
                child.with_table_parent_data(
                    TableCellParentData::new().with_alignment(TableCellVerticalAlignment::Baseline),
                )
            } else {
                child
            };
            table = table.child(child);
        }
    }

    let mut run = RenderTester::mount(box_node(meter).child(table))
        .with_constraints(table_tight_width_loose_height(300.0, 800.0))
        .run_frame();

    run.owner_mut()
        .set_root_constraints(Some(table_tight_width_loose_height(340.0, 800.0)));
    run.pump_frames(1);
    run.owner_mut()
        .set_root_constraints(Some(table_tight_width_loose_height(360.0, 800.0)));
    run.pump_frames(1);
    let counts = last_layout.get();
    // The edges of 12 rows are more than a node holds in itself, and a layout leaves its value whole or
    // not at all, so it writes no block that the last one left.
    assert_eq!(
        (counts.allocations, counts.allocated_bytes),
        (1, 13 * size_of::<f64>() as u64),
        "a table of 12x4 cells laid out again allocates its rows' edges: {counts:?}"
    );

    // An `Intrinsic { flex: Some(1.0) }` column whose cell reports an infinite max intrinsic width
    // and finite min intrinsic width under a finite table width must shrink cleanly without `inf - inf = NaN`.
    let inf_table = RenderTester::mount(
        box_node(Mounted::new(RenderTable::new([
            TrackSize::Intrinsic { flex: Some(1.0) },
            TrackSize::Fixed(50.0),
        ])))
        .child(box_node(RenderTestBox::new(40.0, f64::INFINITY, 20.0, 20.0)).label("inf_cell"))
        .child(box_node(RenderColoredBox::blue(50.0, 20.0)).label("fixed_cell")),
    )
    .with_constraints(table_tight_width_loose_height(200.0, 400.0))
    .run_frame();
    assert_eq!(
        inf_table.box_geometry(inf_table.root()),
        Size::new(200.0, 20.0)
    );
    assert_eq!(
        inf_table.box_geometry(inf_table.id("inf_cell")),
        Size::new(150.0, 20.0)
    );
}

#[test]
fn render_paragraph_selection_and_handles_repaint_without_plain_text_allocations() {
    use flui_foundation::testing::heap::HeapCounts;

    // Repainting a 16 KiB line of two spans, whose texts are joined to be read, with an active selection and both handle leaders
    // costs what the highlight and the two leader layers take beside the repaint without them,
    // and no copy of the text (`InlineSpan::to_plain_text`), which is 16 KiB each.
    let text = format!("alpha beta {}", "x".repeat(16_384));
    let copy = text.len() as u64;
    let mut paragraph = RenderParagraph::new(
        TextSpan::new("> ").with_child(TextSpan::new(text)),
        TextDirection::Ltr,
    )
    .with_wrap(TextWrap::NoWrap);
    let _ = paragraph.set_selection_color(Color::BLUE);
    let links = [LayerLink::new(), LayerLink::new()];
    let select = |p: &mut RenderParagraph, range: Option<std::ops::Range<usize>>| {
        let leaders = range.clone().map(|range| {
            use flui_painting::typography::TextPosition;
            let ends = [
                TextPosition::downstream(range.start),
                TextPosition::upstream(range.end),
            ];
            let caret = |end: usize| TextLeader::new(links[end], AnchoredText::Caret(ends[end]));
            [caret(0), caret(1)]
        });
        p.set_leaders(leaders.as_ref().map_or(&[], |both| both.as_slice())) | p.set_selection(range)
    };
    let mut run = RenderTester::mount(box_node(paragraph).label("para"))
        .with_constraints(BoxConstraints::new(0.0, 200_000.0, 0.0, 200.0))
        .run_frame();
    let para = run.id("para");

    for range in [Some(1..6), None, Some(2..7), None] {
        flui_rendering::testing::update_render_object::<RenderParagraph>(
            run.owner_mut(),
            para,
            |p| select(p, range),
        );
        run.pump();
    }

    let before_plain = HeapCounts::now();
    flui_rendering::testing::update_render_object::<RenderParagraph>(run.owner_mut(), para, |p| {
        let _ = select(p, None);
        flui_rendering::RenderUpdateImpact::PAINT
    });
    run.pump();
    let without_selection = HeapCounts::now().since(before_plain);

    flui_rendering::testing::update_render_object::<RenderParagraph>(run.owner_mut(), para, |p| {
        select(p, Some(1..6))
    });
    run.pump();

    let before_selected = HeapCounts::now();
    flui_rendering::testing::update_render_object::<RenderParagraph>(run.owner_mut(), para, |p| {
        select(p, Some(2..7))
    });
    run.pump();
    let with_selection = HeapCounts::now().since(before_selected);

    let extra_bytes = with_selection
        .allocated_bytes
        .saturating_sub(without_selection.allocated_bytes);
    assert!(
        extra_bytes < copy,
        "repainting selection + handle leaders on a 16 KiB RenderParagraph must not copy to_plain_text() Strings: with={with_selection:?} vs without={without_selection:?} (extra={extra_bytes})"
    );
}

/// A page holds a paragraph for every text on it, and most have neither a link nor a selection:
/// told so by a view, a paragraph keeps nothing for them.
#[test]
fn a_paragraph_without_links_or_a_selection_keeps_nothing_for_them() {
    use flui_foundation::testing::heap::HeapCounts;

    let mut paragraph = RenderParagraph::new(TextSpan::new("Paid"), TextDirection::Ltr);
    let (heap, impact) = HeapCounts::during(|| {
        paragraph.set_shown_links_listener(None);
        paragraph.set_link_routes(Vec::new())
            | paragraph.set_link_focus(None)
            | paragraph.set_selectable(None)
            | paragraph.set_selection(None)
            | paragraph.set_selection_color(paragraph.selection_color())
            | paragraph.set_leaders(&[])
    });
    assert_eq!(heap.allocations, 0);
    assert_eq!(impact, flui_rendering::RenderUpdateImpact::NONE);

    let other = TextSpan::new("Due");
    let plain = HeapCounts::during(|| paragraph.set_text(other.clone())).0;
    let mut selected = RenderParagraph::new(TextSpan::new("Paid"), TextDirection::Ltr);
    let (heap, impact) = HeapCounts::during(|| selected.set_selection(Some(0..2)));
    assert_eq!(heap.allocations, 1, "a selection makes room for itself");
    assert_eq!(impact, flui_rendering::RenderUpdateImpact::PAINT);
    assert_eq!(selected.selection(), Some(0..2));
    // Another text is another set of links, which the paragraph with a selection reads in place.
    let kept = HeapCounts::during(|| selected.set_text(other.clone())).0;
    assert_eq!(kept.allocations, plain.allocations);
    assert_eq!(
        selected.selection(),
        Some(0..2),
        "a selection outlives a change of the text"
    );
}

#[test]
fn relayouts_of_boxes_of_several_children_allocate_zero_heap() {
    let assert_zero_steady_relayout = |name: &str,
                                       subject: TreeNode,
                                       c1: BoxConstraints,
                                       c2: BoxConstraints,
                                       c3: BoxConstraints| {
        let meter = flui_rendering::testing::BoxLayoutHeapMeter::default();
        let last_layout = Rc::clone(&meter.layout);
        let mut run = RenderTester::mount(box_node(meter).child(subject))
            .with_constraints(c1)
            .run_frame();
        for next in [c2, c3] {
            run.owner_mut().set_root_constraints(Some(next));
            run.pump_frames(1);
        }
        let counts = last_layout.get();
        assert_eq!(
            counts.allocations, 0,
            "{name}: steady-state perform_layout must allocate 0 heap blocks, got {counts:?}"
        );
    };

    // A column at 200, a row from 220 on.
    let mut bar = box_node(Mounted::new(RenderOverflowBar::new().with_spacing(4.0)));
    for _ in 0..8 {
        bar = bar.child(box_node(RenderSizedBox::fixed(24.0, 12.0)));
    }
    let mut stack = box_node(Mounted::new(RenderStack::new()));
    let mut wrap = box_node(Mounted::new(
        RenderWrap::new().with_spacing(4.0).with_run_spacing(4.0),
    ));
    for idx in 0..16 {
        let stack_child = box_node(RenderSizedBox::fixed(30.0, 20.0));
        let stack_child = if idx % 2 == 1 {
            stack_child.with_stack_parent_data(StackParentData::new().with_left(4.0).with_top(4.0))
        } else {
            stack_child
        };
        stack = stack.child(stack_child);
        wrap = wrap.child(box_node(RenderSizedBox::fixed(32.0, 16.0)));
    }
    assert_zero_steady_relayout(
        "RenderOverflowBar(8)",
        bar,
        BoxConstraints::new(0.0, 200.0, 0.0, 400.0),
        BoxConstraints::new(0.0, 220.0, 0.0, 400.0),
        BoxConstraints::new(0.0, 240.0, 0.0, 400.0),
    );
    assert_zero_steady_relayout(
        "RenderStack(16)",
        stack,
        BoxConstraints::new(0.0, 200.0, 0.0, 400.0),
        BoxConstraints::new(0.0, 220.0, 0.0, 400.0),
        BoxConstraints::new(0.0, 240.0, 0.0, 400.0),
    );
    assert_zero_steady_relayout(
        "RenderWrap(16)",
        wrap,
        BoxConstraints::new(0.0, 200.0, 0.0, 400.0),
        BoxConstraints::new(0.0, 220.0, 0.0, 400.0),
        BoxConstraints::new(0.0, 240.0, 0.0, 400.0),
    );
}

#[test]
fn sliver_band_steady_scroll_allocates_zero_heap() {
    let meter = flui_rendering::testing::SliverLayoutHeapMeter::default();
    let last_layout = Rc::clone(&meter.last_layout);
    let mut list = sliver_node(RenderSliverList::new(100, 40.0)).label("list");
    for index in 0..24 {
        list = list.child(
            box_node(RenderColoredBox::red(300.0, 40.0)).with_parent_data_seed(
                ParentDataSeed::SliverMultiBoxAdaptor(SliverMultiBoxAdaptorParentData::new(index)),
            ),
        );
    }
    let meter = sliver_node(meter).child(list);

    let mut run = RenderTester::mount(viewport(meter))
        .with_size(Size::new(300.0, 200.0))
        .run_frame();
    let vp = run.root();
    for offset in [16.0, 32.0, 48.0, 52.0] {
        flui_rendering::testing::update_render_object::<RenderViewport<ScrollPosition>>(
            run.owner_mut(),
            vp,
            |viewport| viewport.set_offset(ScrollPosition::fixed(offset)),
        );
        run.pump_frames(1);
    }
    let counts = last_layout.get();
    assert_eq!(
        counts.allocations, 0,
        "steady-state RenderSliverList scroll pass within warm residents must allocate 0 heap blocks, got {counts:?}"
    );
}

#[test]
fn family_blend_group() {
    run_family(
        "blend_group",
        &[
            (
                "blend_group_changes_its_composite_without_a_paint_of_the_child",
                blend_group::harness_blend_group_changes_its_composite_without_a_paint_of_the_child,
            ),
            (
                "blend_group_at_alpha_zero_is_hidden_unless_its_mode_reads_it",
                blend_group::harness_blend_group_at_alpha_zero_is_hidden_unless_its_mode_reads_it,
            ),
            (
                "blend_group_with_no_child_pushes_no_layer",
                blend_group::harness_blend_group_with_no_child_pushes_no_layer,
            ),
            (
                "mask_with_no_child_pushes_no_layer",
                blend_group::harness_mask_with_no_child_pushes_no_layer,
            ),
            (
                "mask_opens_a_clip_and_two_groups",
                blend_group::harness_mask_opens_a_clip_and_two_groups,
            ),
            (
                "mask_shows_its_first_child_inside_its_box",
                blend_group::harness_mask_shows_its_first_child_inside_its_box,
            ),
            (
                "a_flow_child_at_alpha_zero_is_drawn_under_a_mode_that_reads_it",
                blend_group::harness_a_flow_child_at_alpha_zero_is_drawn_under_a_mode_that_reads_it,
            ),
            (
                "mask_lays_its_mask_out_at_the_size_of_its_content",
                blend_group::harness_mask_lays_its_mask_out_at_the_size_of_its_content,
            ),
            (
                "a_masked_subtree_is_hit_where_its_content_is",
                blend_group::harness_a_masked_subtree_is_hit_where_its_content_is,
            ),
            (
                "a_mask_child_is_not_hit_or_published",
                blend_group::harness_a_mask_child_is_not_hit_or_published,
            ),
        ],
    );
}

#[test]
fn family_filters() {
    run_family(
        "filters",
        &[
            (
                "color_filtered_changes_its_filter_without_a_paint_of_the_child",
                filters::harness_color_filtered_changes_its_filter_without_a_paint_of_the_child,
            ),
            (
                "image_filtered_changes_its_filter_without_a_paint_of_the_child",
                filters::harness_image_filtered_changes_its_filter_without_a_paint_of_the_child,
            ),
            (
                "image_filtered_pushes_no_layer_while_disabled",
                filters::harness_image_filtered_pushes_no_layer_while_disabled,
            ),
            (
                "a_filter_with_no_child_pushes_no_layer",
                filters::harness_a_filter_with_no_child_pushes_no_layer,
            ),
            (
                "a_filtered_subtree_is_hit_where_it_is_laid_out",
                filters::harness_a_filtered_subtree_is_hit_where_it_is_laid_out,
            ),
            (
                "image_filtered_keeps_its_pivot_in_the_box",
                filters::harness_image_filtered_keeps_its_pivot_in_the_box,
            ),
            (
                "an_animated_filter_keeps_its_filter_at_a_step_that_is_not_finite",
                filters::harness_an_animated_filter_keeps_its_filter_at_a_step_that_is_not_finite,
            ),
            (
                "a_filtered_nodes_effects_read_allocates_nothing",
                filters::harness_a_filtered_nodes_effects_read_allocates_nothing,
            ),
        ],
    );
}

#[test]
fn family_space_3d() {
    run_family(
        "space_3d",
        &[
            (
                "space_3d_draws_its_planes_from_the_farthest_and_hits_the_nearest",
                space_3d::harness_space_3d_draws_its_planes_from_the_farthest_and_hits_the_nearest,
            ),
            (
                "space_3d_has_the_highest_baseline_of_its_planes",
                space_3d::harness_space_3d_has_the_highest_baseline_of_its_planes,
            ),
            (
                "space_3d_states_the_box_of_each_plane",
                space_3d::harness_space_3d_states_the_box_of_each_plane,
            ),
            (
                "space_3d_draws_a_wide_plane_behind_a_narrow_one_first",
                space_3d::harness_space_3d_draws_a_wide_plane_behind_a_narrow_one_first,
            ),
            (
                "space_3d_neither_draws_nor_hits_a_hidden_back",
                space_3d::harness_space_3d_neither_draws_nor_hits_a_hidden_back,
            ),
            (
                "space_3d_answers_where_a_plane_is_drawn",
                space_3d::harness_space_3d_answers_where_a_plane_is_drawn,
            ),
            (
                "space_3d_is_hit_on_a_plane_past_its_box",
                space_3d::harness_space_3d_is_hit_on_a_plane_past_its_box,
            ),
            (
                "space_3d_stands_a_plane_with_no_place_in_the_middle",
                space_3d::harness_space_3d_stands_a_plane_with_no_place_in_the_middle,
            ),
            (
                "space_3d_shows_each_of_two_that_cross_where_it_is_nearer",
                space_3d::harness_space_3d_shows_each_of_two_that_cross_where_it_is_nearer,
            ),
        ],
    );
}

#[test]
fn family_mesh_gradient() {
    run_family(
        "mesh_gradient",
        &[
            (
                "mesh_gradient_fills_its_box_behind_its_child",
                mesh_gradient::harness_mesh_gradient_fills_its_box_behind_its_child,
            ),
            (
                "mesh_gradient_is_cut_at_its_box",
                mesh_gradient::harness_mesh_gradient_is_cut_at_its_box,
            ),
            (
                "mesh_gradient_paints_again_for_another_mesh",
                mesh_gradient::harness_mesh_gradient_paints_again_for_another_mesh,
            ),
            (
                "animated_mesh_gradient_states_its_mesh_and_its_track",
                mesh_gradient::harness_animated_mesh_gradient_states_its_mesh_and_its_track,
            ),
        ],
    );
}

#[test]
fn family_tap_region() {
    run_family(
        "tap_region",
        &[
            (
                "tap_region_marks_its_hit_entry_and_joins_the_hits_below",
                tap_region::harness_tap_region_marks_its_hit_entry_and_joins_the_hits_below,
            ),
            (
                "tap_region_scope_marks_its_hit_entry",
                tap_region::harness_tap_region_scope_marks_its_hit_entry,
            ),
        ],
    );
}

#[test]
fn family_toolbar_pages() {
    run_family(
        "toolbar_pages",
        &[
            (
                "toolbar_pages_fill_each_page_and_step_between_them",
                toolbar_pages::harness_toolbar_pages_fill_each_page_and_step_between_them,
            ),
            (
                "toolbar_pages_show_no_button_when_one_page_holds_every_item",
                toolbar_pages::harness_toolbar_pages_show_no_button_when_one_page_holds_every_item,
            ),
            (
                "toolbar_pages_fit_an_item_wider_than_its_page",
                toolbar_pages::harness_toolbar_pages_fit_an_item_wider_than_its_page,
            ),
            (
                "toolbar_pages_mirror_a_right_to_left_page",
                toolbar_pages::harness_toolbar_pages_mirror_a_right_to_left_page,
            ),
            (
                "toolbar_pages_report_their_intrinsics",
                toolbar_pages::harness_toolbar_pages_report_their_intrinsics,
            ),
            (
                "toolbar_pages_keep_no_room_for_a_button_the_rest_does_not_need",
                toolbar_pages::harness_toolbar_pages_keep_no_room_for_a_button_the_rest_does_not_need,
            ),
            (
                "toolbar_pages_clip_a_page_wider_than_its_room",
                toolbar_pages::harness_toolbar_pages_clip_a_page_wider_than_its_room,
            ),
            (
                "toolbar_pages_fill_their_height_and_hold_their_divider",
                toolbar_pages::harness_toolbar_pages_fill_their_height_and_hold_their_divider,
            ),
        ],
    );
}
