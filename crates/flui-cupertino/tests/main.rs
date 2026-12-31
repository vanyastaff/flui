//! flui-cupertino's root `tests/*.rs` files, compiled as modules of one binary. A test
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

#[path = "activity_indicator.rs"]
mod activity_indicator;

#[path = "bottom_tab_bar.rs"]
mod bottom_tab_bar;

#[path = "button.rs"]
mod button;

#[path = "colors.rs"]
mod colors;

#[path = "cupertino_app.rs"]
mod cupertino_app;

#[path = "nav_bar.rs"]
mod nav_bar;

#[path = "page_control.rs"]
mod page_control;

#[path = "page_scaffold.rs"]
mod page_scaffold;

mod performs;

#[path = "refresh_indicator.rs"]
mod refresh_indicator;
#[path = "selection_handles.rs"]
mod selection_handles;
#[path = "selection_popup.rs"]
mod selection_popup;
#[path = "selection_toolbar.rs"]
mod selection_toolbar;

#[path = "route.rs"]
mod route;

#[path = "tab_scaffold.rs"]
mod tab_scaffold;

#[path = "theme.rs"]
mod theme;

/// `CupertinoActivityIndicator`: tick alphas on virtual time, semantics, the
/// refresh indicator `CupertinoApp` builds from it
/// and the controller's release.
#[test]
fn cupertino_activity_indicator_ticks_step() {
    common::run_cases(&[
        (
            "activity_indicator::ticks step once per eighth of a second",
            activity_indicator::ticks_step_once_per_eighth_of_a_second,
        ),
        (
            "activity_indicator::announced as a loading spinner",
            activity_indicator::announced_as_a_loading_spinner,
        ),
        (
            "activity_indicator::an indicator is labelled in the scope's language",
            activity_indicator::an_indicator_is_labelled_in_the_scopes_language,
        ),
        (
            "activity_indicator::unmount releases the controller",
            activity_indicator::unmount_releases_the_controller,
        ),
        (
            "activity_indicator::reduced motion keeps visible loading without continuation",
            activity_indicator::reduced_motion_keeps_visible_loading_without_continuation,
        ),
        (
            "activity_indicator::inactive loading stays visible and resumes",
            activity_indicator::inactive_loading_stays_visible_and_resumes,
        ),
        (
            "refresh_indicator::a cupertino app refresh shows the activity indicator",
            refresh_indicator::a_cupertino_app_refresh_shows_the_activity_indicator,
        ),
        (
            "activity_indicator::radius and color size and tint the ticks",
            activity_indicator::radius_and_color_size_and_tint_the_ticks,
        ),
        (
            "activity_indicator::animating starts and stops a mounted indicator",
            activity_indicator::animating_starts_and_stops_a_mounted_indicator,
        ),
        (
            "activity_indicator::partially revealed shows still ticks for its progress",
            activity_indicator::partially_revealed_shows_still_ticks_for_its_progress,
        ),
    ]);
}

/// Component contracts, one row per widget: what mounts, how it announces, and its geometry.
#[test]
fn component_contracts() {
    common::run_cases(&[
        (
            "selection_handles::a selection shows stems with knobs outside the line",
            selection_handles::a_selection_shows_stems_with_knobs_outside_the_line,
        ),
        (
            "selection_handles::a knob takes the touch where it is drawn",
            selection_handles::a_knob_takes_the_touch_where_it_is_drawn,
        ),
        (
            "selection_handles::a caret box takes the touch over the line",
            selection_handles::a_caret_box_takes_the_touch_over_the_line,
        ),
        (
            "selection_popup::a secondary click opens the macos menu on a desktop",
            selection_popup::a_secondary_click_opens_the_macos_menu_on_a_desktop,
        ),
        (
            "selection_popup::the menu follows a theme that changed between openings",
            selection_popup::the_menu_follows_a_theme_that_changed_between_openings,
        ),
        (
            "selection_popup::a phone keeps the plain menu",
            selection_popup::a_phone_keeps_the_plain_menu,
        ),
        (
            "selection_toolbar::the toolbar is a rounded bar whose arrow points at the selection",
            selection_toolbar::the_toolbar_is_a_rounded_bar_whose_arrow_points_at_the_selection,
        ),
        (
            "selection_toolbar::a narrow toolbar steps between pages with its chevrons",
            selection_toolbar::a_narrow_toolbar_steps_between_pages_with_its_chevrons,
        ),
        (
            "selection_toolbar::a page fades out before the next one shows",
            selection_toolbar::a_page_fades_out_before_the_next_one_shows,
        ),
        (
            "selection_toolbar::a toolbar that covers the selection draws no arrow",
            selection_toolbar::a_toolbar_that_covers_the_selection_draws_no_arrow,
        ),
        (
            "selection_toolbar::a toolbar pushed over the handle still points at the line",
            selection_toolbar::a_toolbar_pushed_over_the_handle_still_points_at_the_line,
        ),
        (
            "selection_toolbar::a pressed button is tinted while its tap is held",
            selection_toolbar::a_pressed_button_is_tinted_while_its_tap_is_held,
        ),
        (
            "selection_toolbar::a label wider than its page ends in an ellipsis",
            selection_toolbar::a_label_wider_than_its_page_ends_in_an_ellipsis,
        ),
        (
            "bottom_tab_bar::every item mounts its icon and label",
            bottom_tab_bar::every_item_mounts_its_icon_and_label,
        ),
        (
            "bottom_tab_bar::each item is one node its click reaches on_tap",
            bottom_tab_bar::each_item_is_one_node_its_click_reaches_on_tap,
        ),
        (
            "bottom_tab_bar::a tab says its place among the tabs",
            bottom_tab_bar::a_tab_says_its_place_among_the_tabs,
        ),
        (
            "bottom_tab_bar::the default border is a hairline and border replaces it",
            bottom_tab_bar::the_default_border_is_a_hairline_and_border_replaces_it,
        ),
        (
            "button::tap callback writes a signal and rebuilds its reader",
            button::tap_callback_writes_a_signal_and_rebuilds_its_reader,
        ),
        (
            "button::button publishes its identifier",
            button::button_publishes_its_identifier,
        ),
        (
            "button::a label around a button names the buttons own node",
            button::a_label_around_a_button_names_the_buttons_own_node,
        ),
        (
            "button::an active press fade migrates and retires",
            button::an_active_button_press_fade_migrates_and_retires,
        ),
        (
            "button::an active release fade migrates and retires",
            button::an_active_button_release_fade_migrates_and_retires,
        ),
        (
            "button::cupertino button with text child announces one labelled button node",
            button::cupertino_button_with_text_child_announces_one_labelled_button_node,
        ),
        (
            "button::long press only button announces enabled",
            button::long_press_only_button_announces_enabled,
        ),
        (
            "button::a held press long presses and a quick one taps",
            button::a_held_press_long_presses_and_a_quick_one_taps,
        ),
        (
            "button::a rebuild that adds or removes the long press reshapes the press",
            button::a_rebuild_that_adds_or_removes_the_long_press_reshapes_the_press,
        ),
        (
            "button::disabled button announces disabled",
            button::disabled_button_announces_disabled,
        ),
        (
            "button::the focus ring follows the corners of the fill",
            button::the_focus_ring_follows_the_corners_of_the_fill,
        ),
        (
            "button::the title of a disabled button is grey in every style",
            button::the_title_of_a_disabled_button_is_grey_in_every_style,
        ),
        (
            "button::the activation key presses a focused button and a disabled one takes no focus",
            button::the_activation_key_presses_a_focused_button_and_a_disabled_one_takes_no_focus,
        ),
        (
            "button::the press fade follows the held contact and a cancelled press restores it",
            button::the_press_fade_follows_the_held_contact_and_a_cancelled_press_restores_it,
        ),
        (
            "button::a contactless activation runs the handler without a fade",
            button::a_contactless_activation_runs_the_handler_without_a_fade,
        ),
        (
            "button::a plain button paints its resolved colour with its own alpha",
            button::a_plain_button_paints_its_resolved_colour_with_its_own_alpha,
        ),
        (
            "nav_bar::leading middle and trailing all mount",
            nav_bar::leading_middle_and_trailing_all_mount,
        ),
        (
            "nav_bar::the bar names the icons seen on its background",
            nav_bar::the_bar_names_the_icons_seen_on_its_background,
        ),
        (
            "nav_bar::the middle announces as a level one heading",
            nav_bar::the_middle_announces_as_a_level_one_heading,
        ),
        (
            "nav_bar::the default border is one device pixel",
            nav_bar::the_default_border_is_one_device_pixel,
        ),
        (
            "nav_bar::the middle is centred until it would reach a side",
            nav_bar::the_middle_is_centred_until_it_would_reach_a_side,
        ),
        (
            "nav_bar::a translucent bar blurs its backdrop and an opaque one does not",
            nav_bar::a_translucent_bar_blurs_its_backdrop_and_an_opaque_one_does_not,
        ),
        (
            "nav_bar::a bar whose background crosses full opacity keeps its slots state",
            nav_bar::a_bar_whose_background_crosses_full_opacity_keeps_its_slots_state,
        ),
        (
            "page_scaffold::content runs under a translucent bar and below an opaque one",
            page_scaffold::content_runs_under_a_translucent_bar_and_below_an_opaque_one,
        ),
        (
            "tab_scaffold::tab controller relays keep failure custody",
            tab_scaffold::tab_controller_relays_keep_failure_custody,
        ),
    ]);
}

/// Theme and colour resolution through a mounted context, including the live brightness
/// republish and the interface level.
#[test]
fn theme_and_color_resolution() {
    common::run_cases(&[
        (
            "theme::mounted text roles paint distinct numeric sizing answers",
            theme::mounted_text_roles_paint_distinct_numeric_sizing_answers,
        ),
        (
            "colors::authored and nested colors ignore outer contrast",
            colors::authored_and_nested_colors_ignore_outer_contrast,
        ),
        (
            "cupertino_app::explicit app brightness applies to live contrast colors",
            cupertino_app::explicit_app_brightness_applies_to_live_contrast_colors,
        ),
        (
            "colors::retained colors follow contrast and explicit brightness",
            colors::retained_colors_follow_contrast_and_explicit_brightness,
        ),
        (
            "colors::static color resolves to itself through a real context",
            colors::static_color_resolves_to_itself_through_a_real_context,
        ),
        (
            "colors::palette constants resolve to flutters values",
            colors::palette_constants_resolve_to_flutters_values,
        ),
        (
            "colors::an elevated level picks the elevated variants",
            colors::an_elevated_level_picks_the_elevated_variants,
        ),
        (
            "colors::a theme below an elevated level resolves apart",
            colors::a_theme_below_an_elevated_level_resolves_apart,
        ),
        (
            "theme::explicit theme brightness overrides media query",
            theme::explicit_theme_brightness_overrides_media_query,
        ),
        (
            "theme::an unset primary follows the system accent",
            theme::an_unset_primary_follows_the_system_accent,
        ),
        (
            "theme::a forced brightness or a light accent keeps the theme legible",
            theme::a_forced_brightness_or_a_light_accent_keeps_the_theme_legible,
        ),
        (
            "cupertino_app::publishes the resolved theme to descendants",
            cupertino_app::publishes_the_resolved_theme_to_descendants,
        ),
        (
            "cupertino_app::a live brightness republish re resolves the theme",
            cupertino_app::a_live_brightness_republish_re_resolves_the_theme,
        ),
        (
            "cupertino_app::a nested media query resolves the app theme below it",
            cupertino_app::a_nested_media_query_resolves_the_app_theme_below_it,
        ),
        (
            "cupertino_app::the window clears to the scaffold background",
            cupertino_app::the_window_clears_to_the_scaffold_background,
        ),
        (
            "theme::every text role set on the theme reaches a reader",
            theme::every_text_role_set_on_the_theme_reaches_a_reader,
        ),
        (
            "theme::readers under one context share one resolution",
            theme::readers_under_one_context_share_one_resolution,
        ),
        (
            "theme::local cupertino theme is captured by popup opened from page handle",
            theme::local_cupertino_theme_is_captured_by_popup_opened_from_page_handle,
        ),
    ]);
}

/// Route transition and tab-scaffold state contracts.
#[test]
fn navigation_contracts() {
    common::run_cases(&[
        (
            "route::cupertino app slides a page in from off the right edge over 500ms",
            route::cupertino_app_slides_a_page_in_from_off_the_right_edge_over_500ms,
        ),
        (
            "route::cupertino route does not slide under reduced motion",
            route::cupertino_route_does_not_slide_under_reduced_motion,
        ),
        (
            "route::cupertino route casts its edge shadow only while moving",
            route::cupertino_route_casts_its_edge_shadow_only_while_moving,
        ),
        (
            "route::cupertino app dims the page below while the next slides over it",
            route::cupertino_app_dims_the_page_below_while_the_next_slides_over_it,
        ),
        (
            "route::cupertino app page pops on an edge swipe",
            route::cupertino_app_page_pops_on_an_edge_swipe,
        ),
        (
            "route::cupertino app page pops on an edge swipe through the tester",
            route::cupertino_app_page_pops_on_an_edge_swipe_through_the_tester,
        ),
        (
            "route::the back swipe of a page is no finding and a card on it is",
            route::the_back_swipe_of_a_page_is_no_finding_and_a_card_on_it_is,
        ),
        (
            "tab_scaffold::a tab that leaves with the focus gives it back",
            tab_scaffold::a_tab_that_leaves_with_the_focus_gives_it_back,
        ),
        (
            "tab_scaffold::a tab keeps its focus to itself",
            tab_scaffold::a_tab_keeps_its_focus_to_itself,
        ),
        (
            "tab_scaffold::an inactive tabs state survives switching away and back",
            tab_scaffold::an_inactive_tabs_state_survives_switching_away_and_back,
        ),
        (
            "tab_scaffold::controller mutation during build is refused",
            tab_scaffold::controller_mutation_during_build_is_refused,
        ),
        (
            "tab_scaffold::a swapped in controller refuses writes during build",
            tab_scaffold::a_swapped_in_controller_refuses_writes_during_build,
        ),
        (
            "tab_scaffold::tapping a tab item switches the active tab",
            tab_scaffold::tapping_a_tab_item_switches_the_active_tab,
        ),
        (
            "tab_scaffold::out of range controller selection reports error and recovers",
            tab_scaffold::out_of_range_controller_selection_reports_error_and_recovers,
        ),
        (
            "tab_scaffold::standalone bar rejects an out of range selection",
            tab_scaffold::standalone_bar_rejects_an_out_of_range_selection,
        ),
    ]);
}
