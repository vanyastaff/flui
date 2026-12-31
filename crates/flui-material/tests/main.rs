//! flui-material's root `tests/*.rs` files, compiled as modules of one binary. A test
//! that writes process-global state keeps its own `[[test]]` target instead (see
//! `Cargo.toml`).
//!
//! `common` is declared once here and every suite imports it with
//! `use crate::common;` -- a per-suite `mod common;` would load
//! `tests/common/mod.rs` once per suite (`clippy::duplicate_mod`).

#![allow(
    clippy::disallowed_methods,
    reason = "tests of this crate that ask for what production may not are not moved yet (ADR-0634 §3)"
)]
mod common;

#[path = "animated_icon_data.rs"]
mod animated_icon_data;
#[path = "animated_icons.rs"]
mod animated_icons;

#[path = "app_bar.rs"]
mod app_bar;

#[path = "card.rs"]
mod card;
#[path = "carousel_view.rs"]
mod carousel_view;

#[path = "checkbox.rs"]
mod checkbox;

#[path = "checkbox_states_at_paint.rs"]
mod checkbox_states_at_paint;

#[path = "child_form.rs"]
mod child_form;

#[path = "chip.rs"]
mod chip;

#[path = "control_inks.rs"]
mod control_inks;

#[path = "control_rings.rs"]
mod control_rings;

#[path = "data_table.rs"]
mod data_table;

#[path = "dialog.rs"]
mod dialog;

#[path = "divider.rs"]
mod divider;

#[path = "drawer.rs"]
mod drawer;

#[path = "button_states_at_paint.rs"]
mod button_states_at_paint;

#[path = "elevated_button.rs"]
mod elevated_button;

#[path = "flexible_space_bar.rs"]
mod flexible_space_bar;

#[path = "floating_action_button.rs"]
mod floating_action_button;

#[path = "gesture_alternatives.rs"]
mod gesture_alternatives;

/// A `TabBarView`'s alternatives to a swipe (ADR-0216): the input-path matrix
/// rows, whose single-pointer path is the `TabBar` beside it.
#[test]
fn gesture_alternatives() {
    common::run_cases(&[
        (
            "gesture_alternatives::tab_bar_view_with_its_tab_bar",
            gesture_alternatives::tab_bar_view_with_its_tab_bar,
        ),
        (
            "gesture_alternatives::tab_bar_view_without_a_tab_bar",
            gesture_alternatives::tab_bar_view_without_a_tab_bar,
        ),
        (
            "gesture_alternatives::the_end_tabs_have_no_step_beyond_them",
            gesture_alternatives::the_end_tabs_have_no_step_beyond_them,
        ),
        (
            "gesture_alternatives::unmounting_the_tab_bar_unregisters_it",
            gesture_alternatives::unmounting_the_tab_bar_unregisters_it,
        ),
        (
            "gesture_alternatives::replacing_the_controller_moves_the_pager_and_bar_to_the_new_one",
            gesture_alternatives::replacing_the_controller_moves_the_pager_and_bar_to_the_new_one,
        ),
    ]);
}

#[path = "icon_button.rs"]
mod icon_button;

#[path = "icon_face.rs"]
mod icon_face;

#[path = "ink_ripple.rs"]
mod ink_ripple;

#[path = "ink_well.rs"]
mod ink_well;

#[path = "input_decorator.rs"]
mod input_decorator;

#[path = "list_tile.rs"]
mod list_tile;

#[path = "material.rs"]
mod material;

#[path = "material_app.rs"]
mod material_app;

#[path = "named_by_semantics.rs"]
mod named_by_semantics;

#[path = "navigation_bar.rs"]
mod navigation_bar;

#[path = "open_container.rs"]
mod open_container;

#[path = "page_transitions.rs"]
mod page_transitions;

mod performs;

#[path = "progress_indicator.rs"]
mod progress_indicator;

#[path = "progress_variants.rs"]
mod progress_variants;

#[path = "radio.rs"]
mod radio;

#[path = "rebuild_exactness.rs"]
mod rebuild_exactness;

#[path = "scaffold.rs"]
mod scaffold;

#[path = "show_dialog.rs"]
mod show_dialog;

#[path = "sliver_app_bar.rs"]
mod sliver_app_bar;

#[path = "sliver_data_table.rs"]
mod sliver_data_table;

#[path = "snack_bar.rs"]
mod snack_bar;

#[path = "switch.rs"]
mod switch;

#[path = "tab_bar_view.rs"]
mod tab_bar_view;

#[path = "tabs.rs"]
mod tabs;
#[path = "tabs_model.rs"]
mod tabs_model;

#[path = "selection_states_at_paint.rs"]
mod selection_states_at_paint;

#[path = "selection_toolbar.rs"]
mod selection_toolbar;

#[path = "selection_handles.rs"]
mod selection_handles;

#[path = "text_field.rs"]
mod text_field;

#[path = "text_form_field.rs"]
mod text_form_field;
mod text_limits;
#[path = "theme.rs"]
mod theme;

#[path = "theme_fields.rs"]
mod theme_fields;

#[path = "tooltip.rs"]
mod tooltip;

/// Buttons, ink and tappable surfaces, one row per behaviour: dispatch, semantics, and theme-slot precedence on the mounted tree.
#[test]
fn action_component_contracts() {
    common::run_cases(&[
        (
            "button_states_at_paint::hovering and pressing a button repaints without building",
            button_states_at_paint::hovering_and_pressing_a_button_repaints_without_building,
        ),
        (
            "button_states_at_paint::a foreground that varies by state repaints the label and the icon",
            button_states_at_paint::a_foreground_that_varies_by_state_repaints_the_label_and_the_icon,
        ),
        (
            "button_states_at_paint::what names its colour in a label keeps it",
            button_states_at_paint::what_names_its_colour_in_a_label_keeps_it,
        ),
        (
            "button_states_at_paint::a state that changes the padding rebuilds the button",
            button_states_at_paint::a_state_that_changes_the_padding_rebuilds_the_button,
        ),
        (
            "button_states_at_paint::a resolver that panics on hover reaches the error view",
            button_states_at_paint::a_resolver_that_panics_on_hover_reaches_the_error_view,
        ),
        (
            "button_states_at_paint::a style or theme change with no state change repaints",
            button_states_at_paint::a_style_or_theme_change_with_no_state_change_repaints,
        ),
        (
            "button_states_at_paint::a button removed while pressed resolves nothing as it goes",
            button_states_at_paint::a_button_removed_while_pressed_resolves_nothing_as_it_goes,
        ),
        (
            "checkbox_states_at_paint::hovering and pressing a checkbox repaints without building",
            checkbox_states_at_paint::hovering_and_pressing_a_checkbox_repaints_without_building,
        ),
        (
            "checkbox_states_at_paint::a checkbox changed with no state change repaints",
            checkbox_states_at_paint::a_checkbox_changed_with_no_state_change_repaints,
        ),
        (
            "checkbox_states_at_paint::a resolver that panics on hover reaches the error view",
            checkbox_states_at_paint::a_checkbox_resolver_that_panics_on_hover_reaches_the_error_view,
        ),
        (
            "checkbox_states_at_paint::a checkbox paints each colour of its theme",
            checkbox_states_at_paint::a_checkbox_paints_each_colour_of_its_theme,
        ),
        (
            "checkbox_states_at_paint::a replaced theme never resolves the states of the new view",
            checkbox_states_at_paint::a_replaced_theme_never_resolves_the_states_of_the_new_view,
        ),
        (
            "checkbox_states_at_paint::a checkbox removed while pressed resolves nothing",
            checkbox_states_at_paint::a_checkbox_removed_while_pressed_resolves_nothing,
        ),
        (
            "selection_states_at_paint::hovering and pressing a radio or a switch repaints without building",
            selection_states_at_paint::hovering_and_pressing_a_radio_or_a_switch_repaints_without_building,
        ),
        (
            "selection_states_at_paint::a radio or a switch changed with no pointer repaints",
            selection_states_at_paint::a_radio_or_a_switch_changed_with_no_pointer_repaints,
        ),
        (
            "selection_states_at_paint::a switch hovered during a toggle blends its hovered ends",
            selection_states_at_paint::a_switch_hovered_during_a_toggle_blends_its_hovered_ends,
        ),
        (
            "elevated_button::a button rebuilt under another theme takes its defaults",
            elevated_button::a_button_rebuilt_under_another_theme_takes_its_defaults,
        ),
        (
            "elevated_button::a filled button turned tonal under one theme takes the tonal defaults",
            elevated_button::a_filled_button_turned_tonal_under_one_theme_takes_the_tonal_defaults,
        ),
        (
            "elevated_button::a label sits at the centre of a larger button or where the style says",
            elevated_button::a_label_sits_at_the_centre_of_a_larger_button_or_where_the_style_says,
        ),
        (
            "elevated_button::a control is named by the words beside a widget in its label",
            elevated_button::a_control_is_named_by_the_words_beside_a_widget_in_its_label,
        ),
        (
            "elevated_button::elevated button with text child announces one labelled button node",
            elevated_button::elevated_button_with_text_child_announces_one_labelled_button_node,
        ),
        (
            "elevated_button::material controls publish their identifier",
            elevated_button::material_controls_publish_their_identifier,
        ),
        (
            "elevated_button::style button is one button node enabled or disabled",
            elevated_button::style_button_is_one_button_node_enabled_or_disabled,
        ),
        (
            "elevated_button::widget level style wins over the elevated button theme",
            elevated_button::widget_level_style_wins_over_the_elevated_button_theme,
        ),
        (
            "icon_button::icon button theme slot reaches the icons icon theme",
            icon_button::icon_button_theme_slot_reaches_the_icons_icon_theme,
        ),
        (
            "icon_button::a labelled icon names the button it sits in",
            icon_button::a_labelled_icon_names_the_button_it_sits_in,
        ),
        (
            "icon_button::a toggle icon button announces its selection",
            icon_button::a_toggle_icon_button_announces_its_selection,
        ),
        (
            "icon_button::a selected icon button takes the primary color",
            icon_button::a_selected_icon_button_takes_the_primary_color,
        ),
        (
            "icon_button::a toggle cross fades to its selected icon",
            icon_button::a_toggle_cross_fades_to_its_selected_icon,
        ),
        (
            "icon_button::a selected icon button hovers in primary",
            icon_button::a_selected_icon_button_hovers_in_primary,
        ),
        (
            "ink_well::a well shows focus only when the keyboard is in use",
            ink_well::a_well_shows_focus_only_when_the_keyboard_is_in_use,
        ),
        (
            "ink_well::a checkbox shows focus with its halo not a ring",
            ink_well::a_checkbox_shows_focus_with_its_halo_not_a_ring,
        ),
        (
            "ink_well::disabled ink well does not fire a tap callback",
            ink_well::disabled_ink_well_does_not_fire_a_tap_callback,
        ),
        (
            "ink_well::a well with its painter attached follows its states without rebuilding",
            ink_well::a_well_with_its_painter_attached_follows_its_states_without_rebuilding,
        ),
        (
            "ink_well::press highlight lasts its delay under reduced motion",
            ink_well::press_highlight_lasts_its_delay_under_reduced_motion,
        ),
        (
            "ink_well::pointer and keyboard activation write the owning signal",
            ink_well::pointer_and_keyboard_activation_write_the_owning_signal,
        ),
        (
            "ink_well::enter on a focused elevated button writes a signal and rebuilds its reader",
            ink_well::enter_on_a_focused_elevated_button_writes_a_signal_and_rebuilds_its_reader,
        ),
        (
            "ink_well::ink well a11y tree matches wrappers",
            ink_well::ink_well_a11y_tree_matches_wrappers,
        ),
        (
            "ink_well::ink well contests like gesture detector",
            ink_well::ink_well_contests_like_gesture_detector,
        ),
        (
            "ink_well::a disabled ink well is disabled in every part",
            ink_well::a_disabled_ink_well_is_disabled_in_every_part,
        ),
        (
            "ink_well::the press hold survives a rebuild and a disable ends it",
            ink_well::the_press_hold_survives_a_rebuild_and_a_disable_ends_it,
        ),
        (
            "ink_well::a replaced controller keeps no disabled",
            ink_well::a_replaced_controller_keeps_no_disabled,
        ),
        (
            "ink_well::each press of a well reaches its own handler",
            ink_well::each_press_of_a_well_reaches_its_own_handler,
        ),
        (
            "ink_well::a well with only another press is enabled",
            ink_well::a_well_with_only_another_press_is_enabled,
        ),
        (
            "ink_well::a press the well does not take reaches the detector around it",
            ink_well::a_press_the_well_does_not_take_reaches_the_detector_around_it,
        ),
        (
            "ink_well::a rebuild changes the presses a well answers",
            ink_well::a_rebuild_changes_the_presses_a_well_answers,
        ),
        (
            "ink_well::a control turned off or on builds each element once",
            ink_well::a_control_turned_off_or_on_builds_each_element_once,
        ),
        (
            "ink_well::a rebuilt well calls its new handler and releases it when unmounted",
            ink_well::a_rebuilt_well_calls_its_new_handler_and_releases_it_when_unmounted,
        ),
        (
            "ink_well::a well is hit over its whole box and hides what is behind",
            ink_well::a_well_is_hit_over_its_whole_box_and_hides_what_is_behind,
        ),
        (
            "floating_action_button::hovering and pressing a fab repaints without building",
            floating_action_button::hovering_and_pressing_a_fab_repaints_without_building,
        ),
        (
            "floating_action_button::a fab with an elevation that shows none is not repainted by a build",
            floating_action_button::a_fab_with_an_elevation_that_shows_none_is_not_repainted_by_a_build,
        ),
        (
            "floating_action_button::fab theme slot reaches the mounted materials color and elevation",
            floating_action_button::fab_theme_slot_reaches_the_mounted_materials_color_and_elevation,
        ),
        (
            "floating_action_button::mounted geometry in a scaffold slot is exactly 56 by 56 at the end float position",
            floating_action_button::mounted_geometry_in_a_scaffold_slot_is_exactly_56_by_56_at_the_end_float_position,
        ),
        (
            "floating_action_button::a floating action button is a button node enabled or disabled",
            floating_action_button::a_floating_action_button_is_a_button_node_enabled_or_disabled,
        ),
        (
            "chip::a filter chip announces its selection as pressed",
            chip::a_filter_chip_announces_its_selection_as_pressed,
        ),
        (
            "chip::a chip is its own node and disabled only when it says so",
            chip::a_chip_is_its_own_node_and_disabled_only_when_it_says_so,
        ),
        (
            "chip::a chip that gains or loses its handler keeps its subtree",
            chip::a_chip_that_gains_or_loses_its_handler_keeps_its_subtree,
        ),
        (
            "chip::disabled chip and its delete icon are both inert through dispatch",
            chip::disabled_chip_and_its_delete_icon_are_both_inert_through_dispatch,
        ),
        (
            "chip::the check of a filter chip fills three quarters of its cell",
            chip::the_check_of_a_filter_chip_fills_three_quarters_of_its_cell,
        ),
        (
            "chip::tapping the delete icon fires on deleted only not the chip tap",
            chip::tapping_the_delete_icon_fires_on_deleted_only_not_the_chip_tap,
        ),
        (
            "chip::a right to left chip puts its delete icon on the left",
            chip::a_right_to_left_chip_puts_its_delete_icon_on_the_left,
        ),
        (
            "chip::a long label leaves the delete icon inside the chip",
            chip::a_long_label_leaves_the_delete_icon_inside_the_chip,
        ),
        (
            "chip::a chip names its delete button from the localizations",
            chip::a_chip_names_its_delete_button_from_the_localizations,
        ),
        (
            "control_rings::a control's ring is whole device pixels wide",
            control_rings::a_controls_ring_is_whole_device_pixels_wide,
        ),
        (
            "control_rings::an outlined button draws its line and its focus ring along its shape",
            control_rings::an_outlined_button_draws_its_line_and_its_focus_ring_along_its_shape,
        ),
        (
            "control_inks::a tab's icon takes the colour of its label",
            control_inks::a_tabs_icon_takes_the_colour_of_its_label,
        ),
        (
            "control_inks::a disabled field's text fades",
            control_inks::a_disabled_fields_text_fades,
        ),
        (
            "control_inks::a dialog's text stands back from its title",
            control_inks::a_dialogs_text_stands_back_from_its_title,
        ),
        (
            "control_rings::a control's ring stands where its side is aligned",
            control_rings::a_controls_ring_stands_where_its_side_is_aligned,
        ),
        (
            "list_tile::a selectable tile is an option whether or not selected",
            list_tile::a_selectable_tile_is_an_option_whether_or_not_selected,
        ),
        (
            "list_tile::merge semantics over a tile and radio announces as one radio button",
            list_tile::merge_semantics_over_a_tile_and_radio_announces_as_one_radio_button,
        ),
        (
            "list_tile::merge semantics over a tile and radio clicks the radio",
            list_tile::merge_semantics_over_a_tile_and_radio_clicks_the_radio,
        ),
        (
            "list_tile::whole tile tap fires from a point inside the content padding",
            list_tile::whole_tile_tap_fires_from_a_point_inside_the_content_padding,
        ),
        (
            "list_tile::a tile is disabled only when it says so and operable with a handler",
            list_tile::a_tile_is_disabled_only_when_it_says_so_and_operable_with_a_handler,
        ),
        (
            "list_tile::turning a tile off and on keeps its handler and builds the well once",
            list_tile::turning_a_tile_off_and_on_keeps_its_handler_and_builds_the_well_once,
        ),
        (
            "list_tile::the default insets follow the reading direction",
            list_tile::the_default_insets_follow_the_reading_direction,
        ),
    ]);
}

/// `InkWell`'s state layer and ripple on the recorded display list: alpha
/// tokens, wave radius and fade timing, clipping, reduced motion and a
/// disabled configuration.
#[test]
fn ink_feedback_contracts() {
    common::run_cases(&[
        (
            "ink_ripple::a settled hover paints the hover state layer",
            ink_ripple::a_settled_hover_paints_the_hover_state_layer,
        ),
        (
            "ink_ripple::a hover fades with no frame of the tree",
            ink_ripple::a_hover_fades_with_no_frame_of_the_tree,
        ),
        (
            "ink_ripple::a wave the scene does not show ends too",
            ink_ripple::a_wave_the_scene_does_not_show_ends_too,
        ),
        (
            "ink_ripple::ink over child covers a photo",
            ink_ripple::ink_over_child_covers_a_photo,
        ),
        (
            "ink_ripple::the state layer takes up a press that outlives its wave",
            ink_ripple::the_state_layer_takes_up_a_press_that_outlives_its_wave,
        ),
        (
            "ink_ripple::a wave held as the clock slows fades at the slower pace",
            ink_ripple::a_wave_held_as_the_clock_slows_fades_at_the_slower_pace,
        ),
        (
            "ink_ripple::a slowed clock animates the wave in the tree",
            ink_ripple::a_slowed_clock_animates_the_wave_in_the_tree,
        ),
        (
            "ink_ripple::a wave grows and fades with no frame of the tree",
            ink_ripple::a_wave_grows_and_fades_with_no_frame_of_the_tree,
        ),
        (
            "ink_ripple::a state of another colour is entered in its own time",
            ink_ripple::a_state_of_another_colour_is_entered_in_its_own_time,
        ),
        (
            "ink_ripple::a hover after a state that shows nothing is entered in its own time",
            ink_ripple::a_hover_after_a_state_that_shows_nothing_is_entered_in_its_own_time,
        ),
        (
            "ink_ripple::a resting well holds no state layer animation",
            ink_ripple::a_resting_well_holds_no_state_layer_animation,
        ),
        (
            "ink_ripple::a held press grows a wave between its start and end radius",
            ink_ripple::a_held_press_grows_a_wave_between_its_start_and_end_radius,
        ),
        (
            "ink_ripple::a quick release finishes the fade in before fading out",
            ink_ripple::a_quick_release_finishes_the_fade_in_before_fading_out,
        ),
        (
            "ink_ripple::a cancelled press fades out at once",
            ink_ripple::a_cancelled_press_fades_out_at_once,
        ),
        (
            "ink_ripple::reduced motion paints the state layer without a wave",
            ink_ripple::reduced_motion_paints_the_state_layer_without_a_wave,
        ),
        (
            "ink_ripple::a wave never paints inside the adjacent well",
            ink_ripple::a_wave_never_paints_inside_the_adjacent_well,
        ),
        (
            "ink_ripple::a press without a wave shows the pressed state layer",
            ink_ripple::a_press_without_a_wave_shows_the_pressed_state_layer,
        ),
        (
            "ink_ripple::a contact dragged past the slop cancels its wave",
            ink_ripple::a_contact_dragged_past_the_slop_cancels_its_wave,
        ),
        (
            "ink_ripple::a huge well publishes only finite ink",
            ink_ripple::a_huge_well_publishes_only_finite_ink,
        ),
        (
            "ink_ripple::a long press winning the arena cancels the wave",
            ink_ripple::a_long_press_winning_the_arena_cancels_the_wave,
        ),
        (
            "ink_ripple::a second contact grows no wave beside a pending tap",
            ink_ripple::a_second_contact_grows_no_wave_beside_a_pending_tap,
        ),
        (
            "ink_ripple::releasing another button leaves the primary pressing",
            ink_ripple::releasing_another_button_leaves_the_primary_pressing,
        ),
        (
            "ink_ripple::a primary release under another button ends the press",
            ink_ripple::a_primary_release_under_another_button_ends_the_press,
        ),
        (
            "ink_ripple::a well without a frame clock shows the pressed layer",
            ink_ripple::a_well_without_a_frame_clock_shows_the_pressed_layer,
        ),
        (
            "ink_ripple::a settled well detaches its painter",
            ink_ripple::a_settled_well_detaches_its_painter,
        ),
        (
            "ink_ripple::a press shows on the inner of two wells",
            ink_ripple::a_press_shows_on_the_inner_of_two_wells,
        ),
        (
            "ink_ripple::a disabled ripple configuration paints no feedback",
            ink_ripple::a_disabled_ripple_configuration_paints_no_feedback,
        ),
    ]);
}

/// Checkbox, radio, switch and the data table's selection column: tap dispatch, tri-state semantics and disabled handling.
#[test]
fn selection_control_contracts() {
    common::run_cases(&[
        (
            "checkbox::indeterminate tristate exports mixed semantics",
            checkbox::indeterminate_tristate_exports_mixed_semantics,
        ),
        (
            "checkbox::tristate cycle survives a rebuild between each tap",
            checkbox::tristate_cycle_survives_a_rebuild_between_each_tap,
        ),
        (
            "checkbox::toggles and chips are one node with their state",
            checkbox::toggles_and_chips_are_one_node_with_their_state,
        ),
        (
            "checkbox::a bare toggle invents no label and the audit names it",
            checkbox::a_bare_toggle_invents_no_label_and_the_audit_names_it,
        ),
        (
            "named_by_semantics::a label around a control names the controls own node",
            named_by_semantics::a_label_around_a_control_names_the_controls_own_node,
        ),
        (
            "named_by_semantics::a toggle keeps its identifier whatever names the node above it",
            named_by_semantics::a_toggle_keeps_its_identifier_whatever_names_the_node_above_it,
        ),
        (
            "named_by_semantics::a disabled toggle does not join a row that taps",
            named_by_semantics::a_disabled_toggle_does_not_join_a_row_that_taps,
        ),
        (
            "radio::a mounted radio announces as a radio button",
            radio::a_mounted_radio_announces_as_a_radio_button,
        ),
        (
            "radio::tap on an unselected radio fires on changed with its own value",
            radio::tap_on_an_unselected_radio_fires_on_changed_with_its_own_value,
        ),
        (
            "switch::disabled switch swallows a tap then resyncs once a handler is added",
            switch::disabled_switch_swallows_a_tap_then_resyncs_once_a_handler_is_added,
        ),
        (
            "switch::mounted switch exports its role and toggle state",
            switch::mounted_switch_exports_its_role_and_toggle_state,
        ),
        (
            "switch::tap fires on changed with the flipped value",
            switch::tap_fires_on_changed_with_the_flipped_value,
        ),
        (
            "switch::a toggle is strictly between its ends at half time and mirrored in rtl",
            switch::a_toggle_is_strictly_between_its_ends_at_half_time_and_mirrored_in_rtl,
        ),
        (
            "switch::reversing a toggle mid flight continues from the shown position",
            switch::reversing_a_toggle_mid_flight_continues_from_the_shown_position,
        ),
        (
            "switch::reduced motion shows a toggle on its first frame",
            switch::reduced_motion_shows_a_toggle_on_its_first_frame,
        ),
        (
            "data_table::heading checkbox tap selects all from the indeterminate state",
            data_table::heading_checkbox_tap_selects_all_from_the_indeterminate_state,
        ),
        (
            "data_table::the checkboxes are named in the ambient language",
            data_table::the_checkboxes_are_named_in_the_ambient_language,
        ),
        (
            "data_table::widget override beats theme beats default on a mounted tree",
            data_table::widget_override_beats_theme_beats_default_on_a_mounted_tree,
        ),
        (
            "data_table::themed checkbox margin matches the same widget margin",
            data_table::themed_checkbox_margin_matches_the_same_widget_margin,
        ),
        (
            "data_table::checkbox margin override beats theme and retains default spacing",
            data_table::checkbox_margin_override_beats_the_theme_without_changing_default_spacing,
        ),
        (
            "data_table::a data table lays out from the reading start edge",
            data_table::a_data_table_lays_out_from_the_reading_start_edge,
        ),
        (
            "data_table::a data row min height above default expands max height without panicking",
            data_table::a_data_row_min_height_above_default_expands_max_height_without_panicking,
        ),
        (
            "data_table::each builder of a look does what the field of the theme does",
            data_table::each_builder_of_a_look_does_what_the_field_of_the_theme_does,
        ),
        (
            "data_table::a selected row is tinted and the rows are divided",
            data_table::a_selected_row_is_tinted_and_the_rows_are_divided,
        ),
        (
            "data_table::the heading checkbox sums up the rows",
            data_table::the_heading_checkbox_sums_up_the_rows,
        ),
        (
            "data_table::a tap at the edge of a grown row selects it",
            data_table::a_tap_at_the_edge_of_a_grown_row_selects_it,
        ),
        (
            "data_table::a row is as tall as its wrapped text",
            data_table::a_row_is_as_tall_as_its_wrapped_text,
        ),
        (
            "data_table::a table wider than its window scrolls to its last column",
            data_table::a_table_wider_than_its_window_scrolls_to_its_last_column,
        ),
        (
            "data_table::a text wider than its column wraps",
            data_table::a_text_wider_than_its_column_wraps,
        ),
        (
            "data_table::only rows of another length are told of",
            data_table::only_rows_of_another_length_are_told_of,
        ),
        (
            "data_table::a later column starts half the spacing in",
            data_table::a_later_column_starts_half_the_spacing_in,
        ),
        (
            "data_table::a row that cannot be selected is disabled without checkboxes too",
            data_table::a_row_that_cannot_be_selected_is_disabled_without_checkboxes_too,
        ),
        (
            "sliver_data_table::each heading is one column header",
            sliver_data_table::each_heading_is_one_column_header,
        ),
        (
            "sliver_data_table::a decoration is drawn as around a box",
            sliver_data_table::a_decoration_is_drawn_as_around_a_box,
        ),
        (
            "sliver_data_table::the decoration shows at the heading",
            sliver_data_table::the_decoration_shows_at_the_heading,
        ),
        (
            "sliver_data_table::a decoration that comes keeps the rows",
            sliver_data_table::a_decoration_that_comes_keeps_the_rows,
        ),
        (
            "sliver_data_table::a row of no height is as tall as by default",
            sliver_data_table::a_row_of_no_height_is_as_tall_as_by_default,
        ),
        (
            "sliver_data_table::a lazy table stands where a data table does",
            sliver_data_table::a_lazy_table_stands_where_a_data_table_does,
        ),
        (
            "sliver_data_table::only the rows near the window are built",
            sliver_data_table::only_the_rows_near_the_window_are_built,
        ),
        (
            "sliver_data_table::a cell wider than its column ends in an ellipsis",
            sliver_data_table::a_cell_wider_than_its_column_ends_in_an_ellipsis,
        ),
        (
            "sliver_data_table::a row of a taller style grows with its text",
            sliver_data_table::a_row_of_a_taller_style_grows_with_its_text,
        ),
        (
            "sliver_data_table::the header checkbox shows the stated selection and only with a handler",
            sliver_data_table::the_header_checkbox_shows_the_stated_selection_and_only_with_a_handler,
        ),
        (
            "sliver_data_table::a tap on a row selects it",
            sliver_data_table::a_tap_on_a_row_selects_it,
        ),
        (
            "sliver_data_table::the heading hides the rows under it",
            sliver_data_table::the_heading_hides_the_rows_under_it,
        ),
        (
            "sliver_data_table::the columns are measured again for other data and another look",
            sliver_data_table::the_columns_are_measured_again_for_other_data_and_another_look,
        ),
        (
            "sliver_data_table::the widest values widen the columns",
            sliver_data_table::the_widest_values_widen_the_columns,
        ),
        (
            "sliver_data_table::a row with another number of cells is squared up",
            sliver_data_table::a_row_with_another_number_of_cells_is_squared_up,
        ),
        (
            "sliver_data_table::a row keeps its state through a sort and the keyboard reaches every row",
            sliver_data_table::a_row_keeps_its_state_through_a_sort_and_the_keyboard_reaches_every_row,
        ),
        (
            "sliver_data_table::a table's decoration follows the text",
            sliver_data_table::a_tables_decoration_follows_the_text,
        ),
        (
            "sliver_data_table::a row is disabled in a table with a selection alone",
            sliver_data_table::a_row_is_disabled_in_a_table_with_a_selection_alone,
        ),
    ]);
}

/// Text input stack: decorator, field focus and form validation reach the mounted tree.
#[test]
fn text_input_contracts() {
    common::run_cases(&[
        (
            "input_decorator::error replaces helper at the mounted level",
            input_decorator::error_replaces_helper_at_the_mounted_level,
        ),
        (
            "input_decorator::a standalone decorator keeps its label and hint readable",
            input_decorator::a_standalone_decorator_keeps_its_label_and_hint_readable,
        ),
        (
            "input_decorator::hovering a field repaints without building",
            input_decorator::hovering_a_field_repaints_without_building,
        ),
        (
            "input_decorator::hovering a field in error repaints its label without building",
            input_decorator::hovering_a_field_in_error_repaints_its_label_without_building,
        ),
        (
            "input_decorator::a label keeps the text style around its field",
            input_decorator::a_label_keeps_the_text_style_around_its_field,
        ),
        (
            "input_decorator::a label follows a new text style around its field",
            input_decorator::a_label_follows_a_new_text_style_around_its_field,
        ),
        (
            "input_decorator::a field disabled under the pointer shows no hover",
            input_decorator::a_field_disabled_under_the_pointer_shows_no_hover,
        ),
        (
            "input_decorator::a field given another theme repaints",
            input_decorator::a_field_given_another_theme_repaints,
        ),
        (
            "input_decorator::a labelled field keeps its height as its label floats",
            input_decorator::a_labelled_field_keeps_its_height_as_its_label_floats,
        ),
        (
            "input_decorator::a hint and a label stand on the reading side",
            input_decorator::a_hint_and_a_label_stand_on_the_reading_side,
        ),
        (
            "selection_handles::a selection shows material drops pointing at its ends",
            selection_handles::a_selection_shows_material_drops_pointing_at_its_ends,
        ),
        (
            "selection_handles::a drop takes the touch where it is drawn",
            selection_handles::a_drop_takes_the_touch_where_it_is_drawn,
        ),
        (
            "selection_handles::a caret shows a material drop pointing up",
            selection_handles::a_caret_shows_a_material_drop_pointing_up,
        ),
        (
            "selection_handles::a field selection shows material drops outside a word read against its line",
            selection_handles::a_field_selection_shows_material_drops_outside_a_word_read_against_its_line,
        ),
        (
            "selection_toolbar::the toolbar is a card in the android menu colours",
            selection_toolbar::the_toolbar_is_a_card_in_the_android_menu_colours,
        ),
        (
            "selection_toolbar::the toolbar's more button opens a column whose commands run",
            selection_toolbar::the_toolbar_s_more_button_opens_a_column_whose_commands_run,
        ),
        (
            "selection_toolbar::a press on a toolbar button is shown",
            selection_toolbar::a_press_on_a_toolbar_button_is_shown,
        ),
        (
            "selection_toolbar::the open toolbar grows away from the text in a box that stands still",
            selection_toolbar::the_open_toolbar_grows_away_from_the_text_in_a_box_that_stands_still,
        ),
        (
            "selection_toolbar::the open toolbar does not grow under reduced motion",
            selection_toolbar::the_open_toolbar_does_not_grow_under_reduced_motion,
        ),
        (
            "selection_toolbar::an open toolbar given other commands shows its row",
            selection_toolbar::an_open_toolbar_given_other_commands_shows_its_row,
        ),
        (
            "text_field::tapping the decorated area focuses the field and reaches the decorator",
            text_field::tapping_the_decorated_area_focuses_the_field_and_reaches_the_decorator,
        ),
        (
            "text_field::a text field anchors its text",
            text_field::a_text_field_anchors_its_text,
        ),
        (
            "text_field::a field highlights its selection in the theme colours",
            text_field::a_field_highlights_its_selection_in_the_theme_colours,
        ),
        (
            "text_field::the input purpose reaches the platform",
            text_field::the_text_input_reaches_the_platform,
        ),
        (
            "text_field::the field carries its label hint and error for assistive technology",
            text_field::the_field_carries_its_label_hint_and_error_for_assistive_technology,
        ),
        (
            "text_field::error line sits below the indicator outside the tap target",
            text_field::error_line_sits_below_the_indicator_outside_the_tap_target,
        ),
        (
            "text_field::replacing and unmounting the field withdraws its node subscription",
            text_field::replacing_and_unmounting_the_field_withdraws_its_node_subscription,
        ),
        (
            "text_field::an autofocus field takes the focus on mount",
            text_field::an_autofocus_field_takes_the_focus_on_mount,
        ),
        (
            "text_field::a field of many lines stands tall and takes breaks",
            text_field::a_field_of_many_lines_stands_tall_and_takes_breaks,
        ),
        (
            "text_field::no debug output of a field holds what was typed",
            text_field::no_debug_output_of_a_field_holds_what_was_typed,
        ),
        (
            "text_form_field::validator error reaches the input decorator error line",
            text_form_field::validator_error_reaches_the_input_decorator_error_line,
        ),
        (
            "text_form_field::the decoration decides whether the field is enabled",
            text_form_field::the_decoration_decides_whether_the_field_is_enabled,
        ),
    ]);
}

/// Dialogs, snack bars and the drawer: what mounts, what dismisses, and single-fire actions.
#[test]
fn overlay_contracts() {
    common::run_cases(&[
        ("snack_bar_keeps_its_display_duration_under_reduced_motion", snack_bar::snack_bar_keeps_its_display_duration_under_reduced_motion),
        ("unmounting_a_hovered_snack_bar_releases_its_timer_pause", snack_bar::unmounting_a_hovered_snack_bar_releases_its_timer_pause),
        ("snack_bar_display_timer_pauses_while_hovered", snack_bar::snack_bar_display_timer_pauses_while_hovered),
        ("snack_bar::a_resting_snack_bar_schedules_no_frame_until_its_timeout", snack_bar::a_resting_snack_bar_schedules_no_frame_until_its_timeout),
        ("snack_bar::a_nested_scaffold_leaves_the_snack_bar_to_the_outer_one", snack_bar::a_nested_scaffold_leaves_the_snack_bar_to_the_outer_one),
        ("drawer::an_open_drawer_has_the_focus_until_it_closes", drawer::an_open_drawer_has_the_focus_until_it_closes),
        (
            "drawer::a drawer swiped out focuses its field and then the page",
            drawer::a_drawer_swiped_out_focuses_its_field_and_then_the_page,
        ),
        (
            "drawer::a closed drawer takes no focus after a listener that panics",
            drawer::a_closed_drawer_takes_no_focus_after_a_listener_that_panics,
        ),
        ("drawer::drawer_settling_uses_the_captured_fling_profile", drawer::drawer_settling_uses_the_captured_fling_profile),
        ("drawer::open_drawer_settling_uses_the_captured_fling_profile", drawer::open_drawer_settling_uses_the_captured_fling_profile),
        ("drawer::a_drawer_release_keeps_finger_speed", drawer::a_drawer_release_keeps_finger_speed),
        ("drawer::a_drawer_mirrors_its_strip_inset_and_corners_with_the_reading_direction", drawer::a_drawer_mirrors_its_strip_inset_and_corners_with_the_reading_direction),
        ("drawer::a_direction_flip_mid_drag_keeps_progress_and_signs_the_next_move_by_the_new_side", drawer::a_direction_flip_mid_drag_keeps_progress_and_signs_the_next_move_by_the_new_side),
        ("drawer::grabbing_a_closing_drawer_preserves_its_panel", drawer::grabbing_a_closing_drawer_preserves_its_panel),
        ("drawer::drawer_slides_without_rebuilding_per_frame", drawer::drawer_slides_without_rebuilding_per_frame),
        ("drawer::incoming_end_drawer_scrim_covers_the_outgoing_start_panel", drawer::incoming_end_drawer_scrim_covers_the_outgoing_start_panel),
        (
        "snack_bar::a completion panic still advances the accepted snack bar queue",
        snack_bar::a_completion_panic_still_advances_the_accepted_snack_bar_queue,
    ),
        ("drawer::narrow_start_drawer_cancel_uses_its_actual_panel_extent", drawer::narrow_start_drawer_cancel_uses_its_actual_panel_extent),
        ("drawer::narrow_end_drawer_cancel_uses_its_actual_panel_extent", drawer::narrow_end_drawer_cancel_uses_its_actual_panel_extent),
        ("drawer::smaller_configured_drawer_keeps_its_declared_panel_extent", drawer::smaller_configured_drawer_keeps_its_declared_panel_extent),
        ("drawer::ordinary_drawer_keeps_its_configured_extent_in_a_wider_viewport", drawer::ordinary_drawer_keeps_its_configured_extent_in_a_wider_viewport),
        ("drawer::retained_drawer_recomputes_its_extent_after_a_collapsed_resize", drawer::retained_drawer_recomputes_its_extent_after_a_collapsed_resize),
        (
            "drawer::cancelled fast edge drag settles closed below halfway",
            drawer::cancelled_fast_edge_drag_settles_closed_below_halfway,
        ),
        (
            "drawer::cancelled fast panel drag settles open above halfway",
            drawer::cancelled_fast_panel_drag_settles_open_above_halfway,
        ),
        (
            "dialog::a tap on an action fires its handler",
            dialog::a_tap_on_an_action_fires_its_handler,
        ),
        (
            "dialog::a dialog without a title is named",
            dialog::a_dialog_without_a_title_is_named,
        ),
        (
            "dialog::actions too wide for a row stand in a column",
            dialog::actions_too_wide_for_a_row_stand_in_a_column,
        ),
        (
            "dialog::a dialog stands above the soft keyboard",
            dialog::a_dialog_stands_above_the_soft_keyboard,
        ),
        (
            "show_dialog::a shown dialog keeps clear of the safe area",
            show_dialog::a_shown_dialog_keeps_clear_of_the_safe_area,
        ),
        (
            "show_dialog::dialog covers the page and a barrier tap dismisses it leaving page state intact",
            show_dialog::dialog_covers_the_page_and_a_barrier_tap_dismisses_it_leaving_page_state_intact,
        ),
        (
            "show_dialog::a shown dialog hides the page beneath from assistive technology",
            show_dialog::a_shown_dialog_hides_the_page_beneath_from_assistive_technology,
        ),
        (
            "show_dialog::a dialog barrier is a dismiss button that closes it",
            show_dialog::a_dialog_barrier_is_a_dismiss_button_that_closes_it,
        ),
        (
            "show_dialog::dialog inherits local theme override from opening page",
            show_dialog::show_dialog_inherits_local_theme_override_from_opening_page,
        ),
        (
            "show_dialog::root theme change reaches open dialog while local override updates page handle",
            show_dialog::root_theme_change_reaches_open_dialog_while_local_override_updates_page_handle,
        ),
        (
            "snack_bar::a snack bar completion cannot write another presentations signal",
            snack_bar::a_snack_bar_completion_cannot_write_another_presentations_signal,
        ),
        (
            "snack_bar::a shown snack bar is announced as a polite status",
            snack_bar::a_shown_snack_bar_is_announced_as_a_polite_status,
        ),
        (
            "snack_bar::action press closes the snack bar and is single fire",
            snack_bar::action_press_closes_the_snack_bar_and_is_single_fire,
        ),
        (
            "snack_bar::the insets follow the reading direction",
            snack_bar::the_insets_follow_the_reading_direction,
        ),
        (
            "action_callback_panic_disables_the_button_and_fresh_action_progresses",
            snack_bar::action_callback_panic_disables_the_button_and_fresh_action_progresses,
        ),
        (
            "drawer::a fast release below halfway flings the drawer open rather than snapping shut",
            drawer::a_fast_release_below_halfway_flings_the_drawer_open_rather_than_snapping_shut,
        ),
        (
            "drawer::scrim mounts when open and a tap closes the drawer",
            drawer::scrim_mounts_when_open_and_a_tap_closes_the_drawer,
        ),
        (
            "drawer::a drawer closes without its swipe by the button its scrim is",
            drawer::a_drawer_closes_without_its_swipe_by_the_button_its_scrim_is,
        ),
        (
            "drawer::a_drawer_removed_while_open_comes_back_closed",
            drawer::a_drawer_removed_while_open_comes_back_closed,
        ),
        (
            "drawer::dragging_an_opened_drawer_past_halfway_reports_it_closed",
            drawer::dragging_an_opened_drawer_past_halfway_reports_it_closed,
        ),
        (
            "drawer::a drawer with an unusable width or elevation lays out finite",
            drawer::a_drawer_with_an_unusable_width_or_elevation_lays_out_finite,
        ),
    ]);
}

/// App bars, scaffold, navigation bar, tabs and route transitions: geometry, scroll behaviour, selection dispatch and the motion of pushed routes.
#[test]
fn navigation_and_layout_contracts() {
    common::run_cases(&[
        (
            "open_container::open container morph by scenario",
            open_container::open_container_morph_by_scenario,
        ),
        (
            "page_transitions::page transitions by platform and variant",
            page_transitions::page_transitions_by_platform_and_variant,
        ),
        (
            "page_transitions::a material dialog fades in over 150 ms",
            page_transitions::a_material_dialog_fades_in_over_150_ms,
        ),
        (
            "page_transitions::page transitions theme defaults and equality",
            page_transitions::page_transitions_theme_defaults_and_equality,
        ),
        (
            "tabs::small tab height overrides determine the mounted bar height",
            tabs::small_tab_height_overrides_determine_the_mounted_bar_height,
        ),
        (
            "tabs::mixed and empty tab bars keep their content height rules",
            tabs::mixed_and_empty_tab_bars_keep_their_content_height_rules,
        ),
        (
            "tabs::a tab is one node that takes its contents and their actions",
            tabs::a_tab_is_one_node_that_takes_its_contents_and_their_actions,
        ),
        (
            "tabs::a selection change keeps every tab in place",
            tabs::a_selection_change_keeps_every_tab_in_place,
        ),
        (
            "app_bar::a title stands clear of the edge and its neighbours",
            app_bar::a_title_stands_clear_of_the_edge_and_its_neighbours,
        ),
        (
            "app_bar::a title grows with the text and stays on one line in the bar",
            app_bar::a_title_grows_with_the_text_and_stays_on_one_line_in_the_bar,
        ),
        (
            "app_bar::a title stops at the toolbar however the text is sized",
            app_bar::a_title_stops_at_the_toolbar_however_the_text_is_sized,
        ),
        (
            "app_bar::a title is told of no inset the bar took",
            app_bar::a_title_is_told_of_no_inset_the_bar_took,
        ),
        (
            "app_bar::actions without a title stay at the end edge",
            app_bar::actions_without_a_title_stay_at_the_end_edge,
        ),
        (
            "app_bar::tapping the implied back button pops the route",
            app_bar::tapping_the_implied_back_button_pops_the_route,
        ),
        (
            "app_bar::a back button is named in the ambient language",
            app_bar::a_back_button_is_named_in_the_ambient_language,
        ),
        (
            "app_bar::the bar names the icons seen on its background",
            app_bar::the_bar_names_the_icons_seen_on_its_background,
        ),
        (
            "app_bar::a page names the icons over its picture",
            app_bar::a_page_names_the_icons_over_its_picture,
        ),
        (
            "app_bar::the title announces as a level one heading",
            app_bar::the_title_announces_as_a_level_one_heading,
        ),
        (
            "app_bar::a right to left app bar starts its toolbar at the right",
            app_bar::a_right_to_left_app_bar_starts_its_toolbar_at_the_right,
        ),
        (
            "app_bar::a bar implies a button for each drawer of its scaffold",
            app_bar::a_bar_implies_a_button_for_each_drawer_of_its_scaffold,
        ),
        (
            "app_bar::a drawer's button takes the place of the way back",
            app_bar::a_drawers_button_takes_the_place_of_the_way_back,
        ),
        (
            "sliver_app_bar::a pinned bar holds its collapsed height at deep scroll",
            sliver_app_bar::a_pinned_bar_holds_its_collapsed_height_at_deep_scroll,
        ),
        (
            "flexible_space_bar::collapsed background fades out and parallaxes up",
            flexible_space_bar::collapsed_background_fades_out_and_parallaxes_up,
        ),
        (
            "navigation_bar::tap fires on destination selected with the tapped index",
            navigation_bar::tap_fires_on_destination_selected_with_the_tapped_index,
        ),
        (
            "navigation_bar::tapping a disabled destination does not fire the callback",
            navigation_bar::tapping_a_disabled_destination_does_not_fire_the_callback,
        ),
        (
            "navigation_bar::an empty destination list is rejected",
            navigation_bar::an_empty_destination_list_is_rejected,
        ),
        (
            "navigation_bar::a single destination is rejected",
            navigation_bar::a_single_destination_is_rejected,
        ),
        (
            "navigation_bar::destinations announce as tabs with their selection",
            navigation_bar::destinations_announce_as_tabs_with_their_selection,
        ),
        (
            "navigation_bar::a tab says its place among the tabs",
            navigation_bar::a_tab_says_its_place_among_the_tabs,
        ),
        (
            "navigation_bar::a selection change expands the new indicator and collapses the old",
            navigation_bar::a_selection_change_expands_the_new_indicator_and_collapses_the_old,
        ),
        (
            "navigation_bar::reduced motion shows a selection change on its first frame",
            navigation_bar::reduced_motion_shows_a_selection_change_on_its_first_frame,
        ),
        (
            "navigation_bar::a newly selected icon bounces",
            navigation_bar::a_newly_selected_icon_bounces,
        ),
        (
            "navigation_bar::a distinct selected icon bounces too",
            navigation_bar::a_distinct_selected_icon_bounces_too,
        ),
        (
            "navigation_bar::an index at the destination count is rejected",
            navigation_bar::an_index_at_the_destination_count_is_rejected,
        ),
        (
            "navigation_bar::an unrepresentable destination index is rejected",
            navigation_bar::an_unrepresentable_destination_index_is_rejected,
        ),
        (
            "tabs::default tab controller survives a length shrink past the selected index",
            tabs::default_tab_controller_survives_a_length_shrink_past_the_selected_index,
        ),
        (
            "tabs::controller mutation during build is refused",
            tabs::controller_mutation_during_build_is_refused,
        ),
        (
            "tabs::tab controller listener writes from an event callback",
            tabs::tab_controller_listener_writes_from_an_event_callback,
        ),
        (
            "tabs::tap sets the controller index through real pointer dispatch",
            tabs::tap_sets_the_controller_index_through_real_pointer_dispatch,
        ),
        (
            "tab_bar_view::an inactive tabs state survives switching away and back",
            tab_bar_view::an_inactive_tabs_state_survives_switching_away_and_back,
        ),
        (
            "tab_bar_view::a drag moves the position and indicator but not the index",
            tab_bar_view::a_drag_moves_the_position_and_indicator_but_not_the_index,
        ),
        (
            "tab_bar_view::a released drag commits the page it settles on",
            tab_bar_view::a_released_drag_commits_the_page_it_settles_on,
        ),
        (
            "tab_bar_view::a jump during a tab animation keeps the jumped index",
            tab_bar_view::a_jump_during_a_tab_animation_keeps_the_jumped_index,
        ),
        (
            "tab_bar_view::a second view on one controller is refused",
            tab_bar_view::a_second_view_on_one_controller_is_refused,
        ),
        (
            "tabs::a panicking position observer does not hide the index change",
            tabs::a_panicking_position_observer_does_not_hide_the_index_change,
        ),
        (
            "tabs::a nested change beside a panicking observer does not outlive it",
            tabs::a_nested_change_beside_a_panicking_observer_does_not_outlive_it,
        ),
        (
            "tab_bar_view::unmounting the view mid animation keeps the committed index",
            tab_bar_view::unmounting_the_view_mid_animation_keeps_the_committed_index,
        ),
        (
            "tab_bar_view::a page change in a collapsed viewport reaches position observers",
            tab_bar_view::a_page_change_in_a_collapsed_viewport_reaches_position_observers,
        ),
        (
            "tab_bar_view::reduced motion settles an attached view on the first frame",
            tab_bar_view::reduced_motion_settles_an_attached_view_on_the_first_frame,
        ),
        (
            "tab_bar_view::a failed view does not claim the controller",
            tab_bar_view::a_failed_view_does_not_claim_the_controller,
        ),
        (
            "tabs::a listener that removes itself and panics does not skip the rest",
            tabs::a_listener_that_removes_itself_and_panics_does_not_skip_the_rest,
        ),
        (
            "tabs::a refused motion still lands on the committed index",
            tabs::a_refused_motion_still_lands_on_the_committed_index,
        ),
        (
            "tabs::on tap runs beside a panicking position observer",
            tabs::on_tap_runs_beside_a_panicking_position_observer,
        ),
        (
            "tabs::the position follows the surviving bars clock",
            tabs::the_position_follows_the_surviving_bars_clock,
        ),
        (
            "tab_bar_view::unmounting the view mid drag keeps the index",
            tab_bar_view::unmounting_the_view_mid_drag_keeps_the_index,
        ),
        (
            "tab_bar_view::a_view_mounted_again_commits_a_released_drag",
            tab_bar_view::a_view_mounted_again_commits_a_released_drag,
        ),
        (
            "tab_bar_view::a refused view does not change the holders motion policy",
            tab_bar_view::a_refused_view_does_not_change_the_holders_motion_policy,
        ),
        (
            "tab_bar_view::an updated view that fails releases its claim",
            tab_bar_view::an_updated_view_that_fails_releases_its_claim,
        ),
        (
            "tab_bar_view::a wheel pulse settles onto the committed page",
            tab_bar_view::a_wheel_pulse_settles_onto_the_committed_page,
        ),
        (
            "tab_bar_view::a refused curve still moves an attached pager",
            tab_bar_view::a_refused_curve_still_moves_an_attached_pager,
        ),
        (
            "tab_bar_view::a finger that catches the pages holds them",
            tab_bar_view::a_finger_that_catches_the_pages_holds_them,
        ),
        (
            "tab_bar_view::a tap on the selected tab brings its pages back",
            tab_bar_view::a_tap_on_the_selected_tab_brings_its_pages_back,
        ),
        (
            "tab_bar_view::a key that turns a page selects its tab",
            tab_bar_view::a_key_that_turns_a_page_selects_its_tab,
        ),
        (
            "tabs::a controller left by its last bar settles without a clock",
            tabs::a_controller_left_by_its_last_bar_settles_without_a_clock,
        ),
        (
            "tabs::a tap on the indicator band reaches the tab",
            tabs::a_tap_on_the_indicator_band_reaches_the_tab,
        ),
        (
            "tabs::a tap without a view animates the position and settles",
            tabs::a_tap_without_a_view_animates_the_position_and_settles,
        ),
        (
            "tabs::the elastic indicator stretches mid way between tabs",
            tabs::the_elastic_indicator_stretches_mid_way_between_tabs,
        ),
        (
            "tabs::the indicator mirrors in a right to left row",
            tabs::the_indicator_mirrors_in_a_right_to_left_row,
        ),
        (
            "tabs::reduced motion settles the owned position on the first frame",
            tabs::reduced_motion_settles_the_owned_position_on_the_first_frame,
        ),
        (
            "scaffold::body is positioned below the app bar with no padding",
            scaffold::body_is_positioned_below_the_app_bar_with_no_padding,
        ),
        (
            "scaffold::floating action button floats above the keyboard",
            scaffold::floating_action_button_floats_above_the_keyboard,
        ),
        (
            "scaffold::the floating action button sits at the reading end clear of that sides inset",
            scaffold::the_floating_action_button_sits_at_the_reading_end_clear_of_that_sides_inset,
        ),
        (
            "scaffold::plain body text takes the theme body style and components keep theirs",
            scaffold::plain_body_text_takes_the_theme_body_style_and_components_keep_theirs,
        ),
    ]);
}

/// Static surfaces (material shape, card, divider): shape hit-testing and theme-slot precedence.
#[test]
fn surface_contracts() {
    common::run_cases(&[
        (
            "material::stadium shape excludes a corner a sharp rectangle would include",
            material::stadium_shape_excludes_a_corner_a_sharp_rectangle_would_include,
        ),
        (
            "material::a material without a color paints the theme surface",
            material::a_material_without_a_color_paints_the_theme_surface,
        ),
        (
            "material::an elevated surface casts its shadow in the color it is given",
            material::an_elevated_surface_casts_its_shadow_in_the_color_it_is_given,
        ),
        (
            "material::a shadow follows the theme",
            material::a_shadow_follows_the_theme,
        ),
        (
            "card::card theme slot reaches the mounted materials color and elevation",
            card::card_theme_slot_reaches_the_mounted_materials_color_and_elevation,
        ),
        (
            "card::a card takes the look of its variant",
            card::a_card_takes_the_look_of_its_variant,
        ),
        (
            "card::the card theme overrides each variant",
            card::the_card_theme_overrides_each_variant,
        ),
        (
            "child_form::optional child is a builder and may be absent",
            child_form::optional_child_is_a_builder_and_may_be_absent,
        ),
        (
            "divider::widget color override wins over the divider theme",
            divider::widget_color_override_wins_over_the_divider_theme,
        ),
        (
            "divider::the line is a border side as wide as the box is high",
            divider::the_line_is_a_border_side_as_wide_as_the_box_is_high,
        ),
        (
            "divider::the indents follow the reading direction",
            divider::the_indents_follow_the_reading_direction,
        ),
    ]);
}

/// Theme access and resolution, per-presentation themes and exact rebuild sets.
#[test]
fn theme_and_app_contracts() {
    common::run_cases(&[
        (
            "theme::retained theme roles paint distinct numeric sizing answers",
            theme::retained_theme_roles_paint_distinct_numeric_sizing_answers,
        ),
        (
            "material_app::contrast selects authored themes in a retained app",
            material_app::contrast_selects_authored_themes_in_a_retained_app,
        ),
        (
            "theme::theme of panicking accessor returns ancestor theme data",
            theme::theme_of_panicking_accessor_returns_ancestor_theme_data,
        ),
        (
            "theme::theme of shares the ancestor data instead of copying it",
            theme::theme_of_shares_the_ancestor_data_instead_of_copying_it,
        ),
        (
            "theme::theme installs the focus ring style",
            theme::theme_installs_the_focus_ring_style,
        ),
        (
            "theme_fields::changing one theme slot rebuilds that slots readers and whole theme readers only",
            theme_fields::changing_one_theme_slot_rebuilds_that_slots_readers_and_whole_theme_readers_only,
        ),
        (
            "material_app::theme mode switch on a live app updates descendants",
            material_app::theme_mode_switch_on_a_live_app_updates_descendants,
        ),
        (
            "material_app::theme mode switch animates through a blended theme",
            material_app::theme_mode_switch_animates_through_a_blended_theme,
        ),
        (
            "material_app::the selected theme reaches descendants without a copy",
            material_app::the_selected_theme_reaches_descendants_without_a_copy,
        ),
        (
            "material_app::a material app holds its themes by reference",
            material_app::a_material_app_holds_its_themes_by_reference,
        ),
        (
            "material_app::the window clears to the theme surface",
            material_app::the_window_clears_to_the_theme_surface,
        ),
        (
            "material_app::two presentations resolve different themes simultaneously",
            material_app::two_presentations_resolve_different_themes_simultaneously,
        ),
        (
            "rebuild_exactness::swapping theme data rebuilds exactly the dependents",
            rebuild_exactness::swapping_theme_data_rebuilds_exactly_the_dependents,
        ),
    ]);
}

/// `LinearProgressIndicator`: indeterminate bars on virtual time and its
/// semantics.
#[test]
fn linear_progress_indeterminate_keyframes() {
    common::run_cases(&[
        (
            "progress_indicator::indeterminate bars follow the published timing",
            progress_indicator::indeterminate_bars_follow_the_published_timing,
        ),
        (
            "progress_indicator::a retained indicator moves to another registry in its phase",
            progress_indicator::a_retained_indicator_moves_to_another_registry_in_its_phase,
        ),
        (
            "the bars are as thick as the track in a higher box",
            progress_indicator::the_bars_are_as_thick_as_the_track_in_a_higher_box,
        ),
        (
            "the bars move without the tree and with it alike",
            progress_indicator::the_bars_move_without_the_tree_and_with_it_alike,
        ),
        (
            "progress_indicator::the track is cut around both indeterminate bars",
            progress_indicator::the_track_is_cut_around_both_indeterminate_bars,
        ),
        (
            "progress_indicator::announced as progress",
            progress_indicator::announced_as_progress,
        ),
        (
            "progress_indicator::an indicator is labelled in the scope's language",
            progress_indicator::an_indicator_is_labelled_in_the_scopes_language,
        ),
        (
            "progress_indicator::reduced motion keeps visible loading without continuation",
            progress_indicator::reduced_motion_keeps_visible_loading_without_continuation,
        ),
        (
            "progress_indicator::initially inactive loading stays visible without a percentage",
            progress_indicator::initially_inactive_loading_stays_visible_without_a_percentage,
        ),
        (
            "progress_indicator::nested pause and policy changes retain visible loading",
            progress_indicator::nested_pause_and_policy_changes_retain_visible_loading,
        ),
    ]);
}

/// The progress indicator family: gap and stop, circular and wavy variants, the value
/// policy, reduced motion, and the Material refresh indicator.
#[test]
fn progress_indicator_variants() {
    common::run_cases(&[
        (
            "linear gap and stop",
            progress_variants::linear_gap_and_stop,
        ),
        (
            "linear states its bound",
            progress_variants::linear_states_its_bound,
        ),
        (
            "circular determinate arcs",
            progress_variants::circular_determinate_arcs,
        ),
        (
            "determinate values stay finite",
            progress_variants::determinate_values_stay_finite,
        ),
        (
            "circular indeterminate is the activity arc",
            progress_variants::circular_indeterminate_is_the_activity_arc,
        ),
        (
            "waves rise, lie flat and travel",
            progress_variants::waves_rise_lie_flat_and_travel,
        ),
        (
            "wave amplitude eases in",
            progress_variants::wave_amplitude_eases_in,
        ),
        (
            "a short bar lies on its wave",
            progress_variants::a_short_bar_lies_on_its_wave,
        ),
        (
            "flat waves need no frames",
            progress_variants::flat_waves_need_no_frames,
        ),
        (
            "huge layouts stay bounded",
            progress_variants::huge_layouts_stay_bounded,
        ),
        (
            "material app refresh shows the circular indicator",
            progress_variants::material_app_refresh_shows_the_circular_indicator,
        ),
        (
            "loading indicator morphs on a spring",
            progress_variants::loading_indicator_morphs_on_a_spring,
        ),
        (
            "loading indicator stands still",
            progress_variants::loading_indicator_stands_still,
        ),
        (
            "loading indicator follows its value",
            progress_variants::loading_indicator_follows_its_value,
        ),
        (
            "contained loading indicator has its container",
            progress_variants::contained_loading_indicator_has_its_container,
        ),
        (
            "expressive material app refresh shows the loading indicator",
            progress_variants::expressive_material_app_refresh_shows_the_loading_indicator,
        ),
    ]);
}

/// `LinearProgressIndicator`: the switch to a determinate value.
#[test]
fn linear_progress_switches_to_determinate() {
    common::run_cases(&[
        (
            "progress_indicator::reduced motion determinate switches keep their meaning",
            progress_indicator::reduced_motion_determinate_switches_keep_their_meaning,
        ),
        (
            "progress_indicator::switching to a value stops the bars",
            progress_indicator::switching_to_a_value_stops_the_bars,
        ),
        (
            "progress_indicator::a value turned indeterminate starts the bars",
            progress_indicator::a_value_turned_indeterminate_starts_the_bars,
        ),
        (
            "progress_indicator::values outside the range are clamped",
            progress_indicator::values_outside_the_range_are_clamped,
        ),
        (
            "progress_indicator::right-to-left progress starts at the right",
            progress_indicator::right_to_left_progress_starts_at_the_right,
        ),
        (
            "progress_indicator::negative zero announces zero percent",
            progress_indicator::negative_zero_announces_zero_percent,
        ),
    ]);
}

/// The Material animated icons: checked data, drawn inside the box, mirrored when they say so.
#[test]
fn material_animated_icons() {
    common::run_cases(&[(
        "animated_icons::every icon draws inside its box",
        animated_icons::every_icon_draws_inside_its_box,
    )]);
}

/// `CarouselView`: cards on the mask, the theme cascade, taps and the snap a layout implies.
#[test]
fn carousel_view_contracts() {
    common::run_cases(&[
        (
            "carousel_view::every layout implies its snap",
            carousel_view::every_layout_implies_its_snap,
        ),
        (
            "carousel_view::the implied snap settles a release and none scrolls freely",
            carousel_view::the_implied_snap_settles_a_release_and_none_scrolls_freely,
        ),
        (
            "carousel_view::cards cover the shown part of each item",
            carousel_view::cards_cover_the_shown_part_of_each_item,
        ),
        (
            "carousel_view::the widget beats the theme which beats the tokens",
            carousel_view::the_widget_beats_the_theme_which_beats_the_tokens,
        ),
        (
            "carousel_view::a tap reports its card and cards are buttons only with on_tap",
            carousel_view::a_tap_reports_its_card_and_cards_are_buttons_only_with_on_tap,
        ),
    ]);
}
