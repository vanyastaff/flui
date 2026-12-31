//! Single consolidated integration-test binary: every root tests/*.rs is included as a
//! module here (files stay in place) so cargo links ONE binary instead of 49 — cutting
//! link time and target/ disk. The shared harness is mounted once as `crate::common`.

#![allow(
    clippy::disallowed_methods,
    reason = "tests of this crate that ask for what production may not are not moved yet (ADR-0634 §3)"
)]
#![allow(
    clippy::unwrap_used,
    reason = "scenario functions are rows of the contract tables, so clippy no longer sees them as test functions"
)]

/// Counts what each test thread asks of the heap, so a contract can hold an
/// allocation bar (`routable_derive::a_nested_location_allocates_only_its_values`).
#[global_allocator]
static ALLOCATOR: flui_foundation::testing::heap::CountingAllocator =
    flui_foundation::testing::heap::CountingAllocator;

#[expect(
    deprecated,
    reason = "ADR-0400: moves to Tester with its lay_out harness"
)]
mod catalog_disclosure;
mod catalog_slider;
mod collapsing_header;
mod common;
mod context_menu_area;
mod contracts;
mod creation_site;
mod frame_partitions;
mod gesture_alternatives;
mod gesture_input_regressions;
mod gesture_settings;
mod inline_content;
mod interactive_viewer;
mod keep_screen_on;
mod keyboard_focus;
mod keyboard_modifiers;
mod motion_tracks;
mod nested_scroll;
mod no_alternative;
mod phone_screen;
mod pointer_vocabulary;
mod random_trees;
mod refresh_indicator;
mod reorder_model;
mod reorderable;
mod reorderable_grid;
mod touchpad_pan;
mod transform_motion;

#[path = "absorb_pointer.rs"]
mod absorb_pointer;
#[path = "action_outcome.rs"]
mod action_outcome;
#[path = "actions.rs"]
mod actions;
#[path = "activity_indicator.rs"]
mod activity_indicator;
mod anchored_drag;
mod anchored_placement;
#[expect(
    deprecated,
    reason = "ADR-0400: moves to Tester with its lay_out harness"
)]
#[path = "animated_icon.rs"]
mod animated_icon;
#[path = "animated_lens.rs"]
mod animated_lens;
#[expect(
    deprecated,
    reason = "ADR-0400: moves to Tester with its lay_out harness"
)]
#[path = "animated_list.rs"]
mod animated_list;
#[path = "animated_rest.rs"]
mod animated_rest;
#[path = "animated_size.rs"]
mod animated_size;
#[path = "back_gesture.rs"]
mod back_gesture;
mod back_order;
#[path = "back_root.rs"]
mod back_root;
#[expect(
    deprecated,
    reason = "ADR-0400: moves to Tester with its lay_out harness"
)]
#[path = "binding_animation.rs"]
mod binding_animation;
#[path = "blend_group.rs"]
mod blend_group;
#[path = "block_semantics.rs"]
mod block_semantics;
#[path = "branches.rs"]
mod branches;
#[path = "branches_model.rs"]
mod branches_model;
#[path = "carousel.rs"]
mod carousel;
#[path = "child_form.rs"]
mod child_form;
#[path = "child_sized_header.rs"]
mod child_sized_header;
#[path = "child_type_swap.rs"]
mod child_type_swap;
#[path = "collection_semantics.rs"]
mod collection_semantics;
#[path = "component_child_ordering.rs"]
mod component_child_ordering;
#[path = "composition.rs"]
mod composition;
#[path = "container_decoration.rs"]
mod container_decoration;
#[path = "control_cursor.rs"]
mod control_cursor;
#[path = "controller_labels.rs"]
mod controller_labels;
#[path = "custom_multi_child_layout.rs"]
mod custom_multi_child_layout;
#[path = "decorated_sliver.rs"]
mod decorated_sliver;
#[path = "decoration_direction.rs"]
mod decoration_direction;
#[expect(
    deprecated,
    reason = "ADR-0400: moves to Tester with its lay_out harness"
)]
#[path = "directionality_dependency.rs"]
mod directionality_dependency;
#[path = "dismissible.rs"]
mod dismissible;
#[path = "drag_and_drop.rs"]
mod drag_and_drop;
mod drag_model;
#[path = "editable_text.rs"]
mod editable_text;
#[path = "editable_text_apple_keys.rs"]
mod editable_text_apple_keys;
#[path = "editable_text_clicks.rs"]
mod editable_text_clicks;
#[path = "editable_text_clipboard.rs"]
mod editable_text_clipboard;
#[path = "editable_text_composing.rs"]
mod editable_text_composing;
#[path = "editable_text_directions.rs"]
mod editable_text_directions;
#[expect(
    deprecated,
    reason = "ADR-0400: moves to Tester with its lay_out harness"
)]
#[path = "editable_text_handles.rs"]
mod editable_text_handles;
#[path = "editable_text_history.rs"]
mod editable_text_history;
#[path = "editable_text_lines.rs"]
mod editable_text_lines;
#[path = "editable_text_page.rs"]
mod editable_text_page;
#[expect(
    deprecated,
    reason = "ADR-0400: moves to Tester with its lay_out harness"
)]
#[path = "editable_text_platform_selection.rs"]
mod editable_text_platform_selection;
#[path = "editable_text_spelling.rs"]
mod editable_text_spelling;
#[path = "editing_model.rs"]
mod editing_model;
#[path = "editing_value.rs"]
mod editing_value;
#[path = "equal_views.rs"]
mod equal_views;
#[path = "field_chips.rs"]
mod field_chips;
#[path = "field_model.rs"]
mod field_model;
#[path = "filtered.rs"]
mod filtered;
#[path = "first_click.rs"]
mod first_click;
#[path = "first_that_fits.rs"]
mod first_that_fits;
#[path = "flex_parent_data.rs"]
mod flex_parent_data;
#[path = "focus.rs"]
mod focus;
#[path = "form.rs"]
mod form;
#[path = "future_builder.rs"]
mod future_builder;
#[path = "geometry_observer.rs"]
mod geometry_observer;
#[path = "gesture_detector.rs"]
mod gesture_detector;
#[path = "gesture_detector_advanced.rs"]
mod gesture_detector_advanced;
#[path = "gesture_model.rs"]
mod gesture_model;
#[path = "grid.rs"]
mod grid;
mod haptics;
#[path = "hero.rs"]
mod hero;
#[path = "hero_controller.rs"]
mod hero_controller;
#[path = "hero_flight.rs"]
mod hero_flight;
#[path = "hero_gesture.rs"]
mod hero_gesture;
#[path = "hero_public.rs"]
mod hero_public;
#[path = "hero_seam.rs"]
mod hero_seam;
mod hero_waypoint_tracks;
#[path = "hit_slop.rs"]
mod hit_slop;
#[path = "hot_reload_state.rs"]
mod hot_reload_state;
#[cfg(feature = "images")]
mod image_display_size;
#[expect(
    deprecated,
    reason = "ADR-0400: moves to Tester with its lay_out harness"
)]
#[path = "implicit_animations.rs"]
mod implicit_animations;
mod intent_arguments;
mod item_effect;
#[path = "layer_inspection.rs"]
mod layer_inspection;
#[path = "layout_builder.rs"]
mod layout_builder;
#[path = "layout_options.rs"]
mod layout_options;
#[path = "lazy_grid.rs"]
mod lazy_grid;
#[path = "lazy_list.rs"]
mod lazy_list;
mod lazy_window_cap;
#[path = "lifted_drag.rs"]
mod lifted_drag;
#[path = "list_model.rs"]
mod list_model;
#[path = "list_wheel.rs"]
mod list_wheel;
#[path = "listenable_relays.rs"]
mod listenable_relays;
#[path = "listener.rs"]
mod listener;
#[path = "live_color.rs"]
mod live_color;
#[path = "localizations.rs"]
mod localizations;
#[path = "media_query_fields.rs"]
mod media_query_fields;
#[path = "menu_anchor.rs"]
mod menu_anchor;
#[path = "menu_bar.rs"]
mod menu_bar;
mod menu_bar_system;
#[path = "menu_entries.rs"]
mod menu_entries;
#[path = "menu_page_actions.rs"]
mod menu_page_actions;
#[path = "mesh_gradient_box.rs"]
mod mesh_gradient_box;
#[path = "messages.rs"]
mod messages;
#[path = "modal_barrier.rs"]
mod modal_barrier;
#[path = "modal_route.rs"]
mod modal_route;
#[path = "motion.rs"]
mod motion;
#[path = "moving_decoration.rs"]
mod moving_decoration;
mod native_view;
#[path = "navigator.rs"]
mod navigator;
#[expect(
    deprecated,
    reason = "ADR-0400: moves to Tester with its lay_out harness"
)]
#[path = "navigator_public.rs"]
mod navigator_public;
#[path = "nested_router.rs"]
mod nested_router;
#[path = "outlet.rs"]
mod outlet;
mod outlet_pages;
#[path = "overflow_bar.rs"]
mod overflow_bar;
#[path = "overflow_probe.rs"]
mod overflow_probe;
/// Issue #536: an `Opacity` rebuild reaches the composited layer.
#[path = "overlay.rs"]
mod overlay;
#[path = "owner_code.rs"]
mod owner_code;
#[path = "owner_local_values.rs"]
mod owner_local_values;
#[path = "page_indicator.rs"]
mod page_indicator;
#[path = "page_route.rs"]
mod page_route;
#[path = "page_transitions.rs"]
mod page_transitions;
#[path = "page_view.rs"]
mod page_view;
#[path = "page_view_changes.rs"]
mod page_view_changes;
#[path = "page_view_events.rs"]
mod page_view_events;
#[path = "pages_model.rs"]
mod pages_model;
#[path = "parent_data_ancestry.rs"]
mod parent_data_ancestry;
#[path = "particles.rs"]
mod particles;
mod performs;
#[path = "pop_scope.rs"]
mod pop_scope;
#[path = "popup_surfaces.rs"]
mod popup_surfaces;
#[path = "raw_button.rs"]
mod raw_button;
#[path = "routable_derive.rs"]
mod routable_derive;
#[path = "router.rs"]
mod router;
mod router_guard;
#[path = "router_model.rs"]
mod router_model;
#[path = "router_nextgen.rs"]
mod router_nextgen;
mod router_refusals;
mod run_back;
mod run_depth;
mod run_popups;
#[path = "scene3d_view.rs"]
mod scene3d_view;
#[path = "scene_gestures.rs"]
mod scene_gestures;
#[path = "screen_reader_reach.rs"]
mod screen_reader_reach;
#[path = "scroll.rs"]
mod scroll;
#[path = "scroll_listener.rs"]
mod scroll_listener;
#[path = "scrollbar.rs"]
mod scrollbar;
#[expect(
    deprecated,
    reason = "ADR-0400: moves to Tester with its lay_out harness"
)]
#[path = "selection_area.rs"]
mod selection_area;
#[path = "selection_area_controller.rs"]
mod selection_area_controller;
#[expect(
    deprecated,
    reason = "ADR-0400: moves to Tester with its lay_out harness"
)]
#[path = "selection_area_handles.rs"]
mod selection_area_handles;
#[expect(
    deprecated,
    reason = "ADR-0400: moves to Tester with its lay_out harness"
)]
#[path = "selection_area_input.rs"]
mod selection_area_input;
#[path = "selection_area_keys.rs"]
mod selection_area_keys;
#[expect(
    deprecated,
    reason = "ADR-0400: moves to Tester with its lay_out harness"
)]
#[path = "selection_area_menu.rs"]
mod selection_area_menu;
#[path = "selection_area_nested.rs"]
mod selection_area_nested;
#[expect(
    deprecated,
    reason = "ADR-0400: moves to Tester with its lay_out harness"
)]
#[path = "selection_menu.rs"]
mod selection_menu;
#[path = "selection_model.rs"]
mod selection_model;
#[path = "selection_toolbar_placement.rs"]
mod selection_toolbar_placement;
#[expect(
    deprecated,
    reason = "ADR-0400: moves to Tester with its lay_out harness"
)]
#[path = "semantics.rs"]
mod semantics;
#[path = "shortcuts.rs"]
mod shortcuts;
#[path = "signals.rs"]
mod signals;
#[path = "signals_legal_shapes.rs"]
mod signals_legal_shapes;
#[path = "single_child_layout.rs"]
mod single_child_layout;
#[path = "sliver_clip.rs"]
mod sliver_clip;
#[path = "sliver_floating_header.rs"]
mod sliver_floating_header;
#[path = "sliver_fractional_padding.rs"]
mod sliver_fractional_padding;
#[path = "sliver_layout_builder.rs"]
mod sliver_layout_builder;
#[path = "sliver_persistent_header.rs"]
mod sliver_persistent_header;
mod sliver_table;
#[path = "sliver_table_reveal.rs"]
mod sliver_table_reveal;
#[path = "sliver_visibility.rs"]
mod sliver_visibility;
#[path = "snap_step.rs"]
mod snap_step;
#[path = "space_3d.rs"]
mod space_3d;
mod spoken_language;
#[path = "stack_positioned.rs"]
mod stack_positioned;
#[path = "sticky_rows.rs"]
mod sticky_rows;
#[path = "stream_builder.rs"]
mod stream_builder;
#[path = "submenus.rs"]
mod submenus;
mod swipe_actions;
#[expect(
    deprecated,
    reason = "ADR-0400: moves to Tester with its lay_out harness"
)]
#[path = "symbol_effect.rs"]
mod symbol_effect;
#[path = "system_gesture_exclusion.rs"]
mod system_gesture_exclusion;
mod tab_order;
#[path = "table.rs"]
mod table;
#[path = "tap_region.rs"]
mod tap_region;
#[expect(
    deprecated,
    reason = "ADR-0400: moves to Tester with its lay_out harness"
)]
#[path = "text.rs"]
mod text;
mod text_anchor;
mod text_cut;
#[path = "text_field.rs"]
mod text_field;
#[path = "text_field_widget.rs"]
mod text_field_widget;
#[path = "text_overflow.rs"]
mod text_overflow;
#[path = "text_store_kit.rs"]
mod text_store_kit;
#[path = "toolbar_items.rs"]
mod toolbar_items;
#[path = "toolbar_pages.rs"]
mod toolbar_pages;
#[path = "tooltip.rs"]
mod tooltip;
#[path = "transform_3d.rs"]
mod transform_3d;
#[path = "transition_route.rs"]
mod transition_route;
#[expect(
    deprecated,
    reason = "ADR-0400: three rows drive a controller on a registry the test owns"
)]
#[path = "transitions.rs"]
mod transitions;
#[path = "tree_sliver.rs"]
mod tree_sliver;
#[path = "unchanged_child.rs"]
mod unchanged_child;
#[path = "url_owner.rs"]
mod url_owner;
#[path = "varied_extent_list.rs"]
mod varied_extent_list;
#[path = "video.rs"]
mod video;
#[path = "visibility.rs"]
mod visibility;
#[path = "visibility_observer.rs"]
mod visibility_observer;
#[path = "web_page.rs"]
mod web_page;
#[path = "widgets_app.rs"]
mod widgets_app;
#[path = "widgets_app_router.rs"]
mod widgets_app_router;
#[path = "window_background.rs"]
mod window_background;
#[path = "window_chrome.rs"]
mod window_chrome;
#[path = "wrap.rs"]
mod wrap;
#[path = "wrap_overflow.rs"]
mod wrap_overflow;

// Localization delegates, image providers and animated-list keys carry no
// thread bound (ADR-0323 §4).
mod owner_local;
