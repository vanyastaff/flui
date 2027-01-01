//! flui-app's root `tests/*.rs` files, compiled as modules of one binary. A test
//! that writes process-global state keeps its own `[[test]]` target instead (see
//! `Cargo.toml`).

// `Application` is the desktop entry point.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "capability_registration.rs"]
mod capability_registration;

#[path = "config_options.rs"]
mod config_options;

#[path = "data_transfer_transport.rs"]
mod data_transfer_transport;

#[path = "execution_public_paths.rs"]
mod execution_public_paths;

#[path = "runner_frame_ordering.rs"]
mod runner_frame_ordering;

// The runner's test kit drives a headless desktop loop, which Android, iOS
// and the web have no counterpart for.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "runner_teardown.rs"]
mod runner_teardown;

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "../src/hold.rs"]
mod hold;

// The development restart runs on the desktop loop.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "runner_restart.rs"]
mod runner_restart;

// The same kit, with a main window that renders with its stand-in renderer.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "runner_close.rs"]
mod runner_close;

// The same kit, with a window that is covered, minimized or suspended.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "runner_unseen.rs"]
mod runner_unseen;

// The same kit, with a reload hook each loop builds.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "dev_reload.rs"]
mod dev_reload;

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[test]
fn dev_reload() {
    run_table(
        "dev_reload",
        &[
            (
                "each_loop_builds_a_hook_of_its_own_for_every_window",
                dev_reload::each_loop_builds_a_hook_of_its_own_for_every_window as fn(),
            ),
            (
                "a_factory_that_panics_leaves_its_loop_without_reload",
                dev_reload::a_factory_that_panics_leaves_its_loop_without_reload as fn(),
            ),
            (
                "a_restart_never_calls_the_later_applications_factory",
                dev_reload::a_restart_never_calls_the_later_applications_factory as fn(),
            ),
        ],
    );
}

// The same kit, with a scene hook that draws the window.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "dev_scene.rs"]
mod dev_scene;

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[test]
fn dev_scene() {
    run_table(
        "dev_scene",
        &[
            (
                "each_loop_builds_a_hook_of_its_own_and_destroys_it",
                dev_scene::each_loop_builds_a_hook_of_its_own_and_destroys_it as fn(),
            ),
            (
                "a_factory_that_panics_leaves_the_window_its_widgets",
                dev_scene::a_factory_that_panics_leaves_the_window_its_widgets as fn(),
            ),
            (
                "a_hook_that_panics_is_dropped_and_the_frame_shows_the_widgets",
                dev_scene::a_hook_that_panics_is_dropped_and_the_frame_shows_the_widgets as fn(),
            ),
            (
                "a_hook_that_panics_as_the_loop_ends_ends_with_it",
                dev_scene::a_hook_that_panics_as_the_loop_ends_ends_with_it as fn(),
            ),
            (
                "a_second_window_asks_the_loops_hook",
                dev_scene::a_second_window_asks_the_loops_hook as fn(),
            ),
        ],
    );
}

// The same kit, with a budget of one value for what left a window's trees.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "runner_freeing.rs"]
mod runner_freeing;

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[test]
fn runner_unseen() {
    run_table(
        "runner_unseen",
        &[
            (
                "runner_freeing::what_left_a_window_is_freed_between_its_frames",
                runner_freeing::what_left_a_window_is_freed_between_its_frames as fn(),
            ),
            (
                "runner_unseen::a_timer_goes_on_in_a_window_nobody_sees",
                runner_unseen::a_timer_goes_on_in_a_window_nobody_sees as fn(),
            ),
            (
                "runner_unseen::a_timer_goes_on_in_a_window_whose_frames_do_not_come",
                runner_unseen::a_timer_goes_on_in_a_window_whose_frames_do_not_come as fn(),
            ),
            (
                "runner_unseen::a_woken_task_runs_in_a_window_whose_frames_do_not_come",
                runner_unseen::a_woken_task_runs_in_a_window_whose_frames_do_not_come as fn(),
            ),
            (
                "runner_unseen::work_queued_behind_a_frame_that_does_not_come_is_done",
                runner_unseen::work_queued_behind_a_frame_that_does_not_come_is_done as fn(),
            ),
            (
                "runner_unseen::a_late_frame_serves_its_own_work",
                runner_unseen::a_late_frame_serves_its_own_work as fn(),
            ),
            (
                "runner_unseen::a_window_seen_again_waits_for_its_first_frame",
                runner_unseen::a_window_seen_again_waits_for_its_first_frame as fn(),
            ),
            (
                "runner_unseen::a_change_made_without_frames_is_drawn_once_they_come",
                runner_unseen::a_change_made_without_frames_is_drawn_once_they_come as fn(),
            ),
            (
                "runner_unseen::a_turn_inside_a_runtime_without_word_of_its_frames_is_given_again",
                runner_unseen::a_turn_inside_a_runtime_without_word_of_its_frames_is_given_again
                    as fn(),
            ),
            (
                "runner_unseen::a_task_woken_from_a_thread_runs_in_a_covered_window",
                runner_unseen::a_task_woken_from_a_thread_runs_in_a_covered_window as fn(),
            ),
            (
                "runner_unseen::work_queued_before_the_window_is_covered_is_done",
                runner_unseen::work_queued_before_the_window_is_covered_is_done as fn(),
            ),
            (
                "runner_unseen::a_turn_inside_the_runtimes_own_code_is_given_again_after_it",
                runner_unseen::a_turn_inside_the_runtimes_own_code_is_given_again_after_it
                    as fn(),
            ),
            (
                "runner_unseen::a_restless_task_is_paced_in_a_covered_window",
                runner_unseen::a_restless_task_is_paced_in_a_covered_window as fn(),
            ),
            (
                "runner_unseen::an_idle_covered_window_asks_for_no_turns",
                runner_unseen::an_idle_covered_window_asks_for_no_turns as fn(),
            ),
            (
                "runner_unseen::a_change_made_unseen_is_drawn_when_the_window_is_seen",
                runner_unseen::a_change_made_unseen_is_drawn_when_the_window_is_seen as fn(),
            ),
        ],
    );
}

// The same kit, with a main and a secondary window that take keyboard input.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "runner_keyboard_traversal.rs"]
mod runner_keyboard_traversal;

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "headless_storage.rs"]
mod headless_storage;

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "kept_answers.rs"]
mod kept_answers;

// The escape hatch from a widget, through the same headless kit. It exists
// with the `native` feature, which CI's `test` job turns on through the
// facade's `flui/native` (`TEST_FEATURES` in `ci.yml`).
#[cfg(all(
    feature = "native",
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "native_window.rs"]
mod native_window;

// The reports of a window's menus in the system's bar and of its popups, through the same headless kit.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "lifted_drag.rs"]
mod lifted_drag;
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "menu_bar.rs"]
mod menu_bar;
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "popups.rs"]
mod popups;

#[cfg(all(
    feature = "native",
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[test]
fn native_window() {
    run_table(
        "native_window",
        &[(
            "native_window::a_widget_acquires_its_window_in_create_state",
            native_window::a_widget_acquires_its_window_in_create_state as fn(),
        )],
    );
}

// The driver agent's threads are read from `/proc`; the property is the runner's, the same on
// every desktop.
#[cfg(target_os = "linux")]
#[path = "agent_unlaunched.rs"]
mod agent_unlaunched;

/// Runs every case even after one fails, then panics listing the failing case names.
fn run_table(table: &str, cases: &[(&str, fn())]) {
    let failed: Vec<&str> = cases
        .iter()
        .filter(|(_, case)| flui_foundation::panic::catch(*case).is_err())
        .map(|(name, _)| *name)
        .collect();
    assert!(failed.is_empty(), "{table}: failing cases: {failed:?}");
}

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[test]
fn capability_registration() {
    run_table(
        "capability_registration",
        &[
            (
                "capability_registration::conflicting_registrations_fail_run_before_the_platform_starts",
                capability_registration::conflicting_registrations_fail_run_before_the_platform_starts
                    as fn(),
            ),
            (
                "capability_registration::a_conflicting_launch_fails_run_app_before_the_platform_starts",
                capability_registration::a_conflicting_launch_fails_run_app_before_the_platform_starts
                    as fn(),
            ),
            (
                "capability_registration::a_plugin_panic_before_the_loop_is_the_runs_panic",
                capability_registration::a_plugin_panic_before_the_loop_is_the_runs_panic
                    as fn(),
            ),
        ],
    );
}

// An application on Linux runs on the native host of its session.
#[cfg(target_os = "linux")]
#[path = "native_linux.rs"]
mod native_linux;

#[cfg(target_os = "linux")]
#[test]
fn native_linux() {
    run_table(
        "native_linux",
        &[
            (
                "native_linux::an_app_runs_on_the_native_wayland_host",
                native_linux::an_app_runs_on_the_native_wayland_host as fn(),
            ),
            (
                "native_linux::an_app_runs_on_the_native_x11_host",
                native_linux::an_app_runs_on_the_native_x11_host as fn(),
            ),
            (
                "native_linux::an_app_whose_window_is_never_drawn_still_quits",
                native_linux::an_app_whose_window_is_never_drawn_still_quits as fn(),
            ),
            (
                "native_linux::an_idle_window_draws_no_frame_and_sleeps",
                native_linux::an_idle_window_draws_no_frame_and_sleeps as fn(),
            ),
            (
                "native_linux::a_timer_goes_on_in_a_suspended_wayland_window",
                native_linux::a_timer_goes_on_in_a_suspended_wayland_window as fn(),
            ),
            (
                "native_linux::a_wayland_window_hidden_and_shown_draws_again",
                native_linux::a_wayland_window_hidden_and_shown_draws_again as fn(),
            ),
            (
                "native_linux::a_drivers_process_runs_beside_the_running_instance",
                native_linux::a_drivers_process_runs_beside_the_running_instance as fn(),
            ),
            (
                "native_linux::a_later_process_whose_link_is_refused_ends_as_a_failure",
                native_linux::a_later_process_whose_link_is_refused_ends_as_a_failure as fn(),
            ),
            (
                "native_linux::a_threads_sleeps_are_read_from_its_status",
                native_linux::a_threads_sleeps_are_read_from_its_status as fn(),
            ),
        ],
    );
}

/// The application `native_linux` runs in a child process of this binary;
/// a no-op unless that case started it.
#[cfg(target_os = "linux")]
#[test]
fn native_linux_child() {
    native_linux::child();
}

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[test]
fn runner_keyboard_traversal() {
    run_table(
        "runner_keyboard_traversal",
        &[(
            "runner_keyboard_traversal::tab_moves_focus_in_every_window_a_runner_installs",
            runner_keyboard_traversal::tab_moves_focus_in_every_window_a_runner_installs as fn(),
        )],
    );
}

// The same kit, with what the operating system opens the application with.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "runner_open.rs"]
mod runner_open;

// The same kit, with windows a widget and `on_ready` open through `Windows`.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "runner_windows.rs"]
mod runner_windows;

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[test]
fn runner_windows() {
    run_table(
        "runner_windows",
        &[
            (
                "runner_windows::a_widget_opens_a_window_through_windows",
                runner_windows::a_widget_opens_a_window_through_windows as fn(),
            ),
            (
                "runner_windows::on_ready_opens_a_window_through_windows",
                runner_windows::on_ready_opens_a_window_through_windows as fn(),
            ),
            (
                "runner_windows::every_window_opens_with_the_applications_icon",
                runner_windows::every_window_opens_with_the_applications_icon as fn(),
            ),
            (
                "runner_windows::dropping_the_open_window_closes_it",
                runner_windows::dropping_the_open_window_closes_it as fn(),
            ),
            (
                "runner_windows::a_window_the_user_closes_reads_closed",
                runner_windows::a_window_the_user_closes_reads_closed as fn(),
            ),
            (
                "runner_windows::a_quit_closes_a_window_on_ready_opened",
                runner_windows::a_quit_closes_a_window_on_ready_opened as fn(),
            ),
            (
                "runner_windows::an_open_the_host_defers_fails",
                runner_windows::an_open_the_host_defers_fails as fn(),
            ),
            (
                "runner_windows::an_open_from_the_last_window_keeps_the_loop",
                runner_windows::an_open_from_the_last_window_keeps_the_loop as fn(),
            ),
            (
                "runner_windows::a_root_that_panics_while_mounting_fails_as_panicked",
                runner_windows::a_root_that_panics_while_mounting_fails_as_panicked as fn(),
            ),
            (
                "runner_windows::a_window_whose_first_frame_paint_panics_fails_its_open",
                runner_windows::a_window_whose_first_frame_paint_panics_fails_its_open as fn(),
            ),
            (
                "runner_windows::dropping_an_opening_window_leaves_no_window",
                runner_windows::dropping_an_opening_window_leaves_no_window as fn(),
            ),
            (
                "runner_windows::the_application_handler_hears_a_root_panic_of_an_opened_window",
                runner_windows::the_application_handler_hears_a_root_panic_of_an_opened_window
                    as fn(),
            ),
            (
                "runner_windows::a_held_window_refuses_its_owner_and_close_now_passes_the_hold",
                runner_windows::a_held_window_refuses_its_owner_and_close_now_passes_the_hold
                    as fn(),
            ),
        ],
    );
}

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
mod window_options;

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[test]
fn window_options_refuse_the_start() {
    run_table(
        "window_options_refuse_the_start",
        &[
            (
                "window_options::a_minimum_with_a_zero_side_refuses_the_start",
                window_options::a_minimum_with_a_zero_side_refuses_the_start as fn(),
            ),
            (
                "window_options::a_minimum_above_the_maximum_refuses_the_start",
                window_options::a_minimum_above_the_maximum_refuses_the_start as fn(),
            ),
        ],
    );
}

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[test]
fn runner_open() {
    run_table(
        "runner_open",
        &[
            (
                "runner_open::a_link_that_launched_the_app_opens_its_first_router_on_it",
                runner_open::a_link_that_launched_the_app_opens_its_first_router_on_it as fn(),
            ),
            (
                "runner_open::a_link_goes_to_the_main_window_whichever_window_is_focused",
                runner_open::a_link_goes_to_the_main_window_whichever_window_is_focused as fn(),
            ),
            (
                "runner_open::an_undeclared_scheme_opens_nothing",
                runner_open::an_undeclared_scheme_opens_nothing as fn(),
            ),
            (
                "runner_open::a_service_opens_the_applications_own_links",
                runner_open::a_service_opens_the_applications_own_links as fn(),
            ),
            (
                "runner_open::an_application_no_link_reaches_has_none_of_its_own",
                runner_open::an_application_no_link_reaches_has_none_of_its_own as fn(),
            ),
            (
                "runner_open::a_link_past_the_bound_is_refused",
                runner_open::a_link_past_the_bound_is_refused as fn(),
            ),
            (
                "runner_open::a_plugin_opens_links_no_widget_asked_for",
                runner_open::a_plugin_opens_links_no_widget_asked_for as fn(),
            ),
            (
                "runner_open::opened_files_reach_on_open_files",
                runner_open::opened_files_reach_on_open_files as fn(),
            ),
            (
                "runner_open::a_panic_in_the_first_urls_navigation_does_not_lose_the_second",
                runner_open::a_panic_in_the_first_urls_navigation_does_not_lose_the_second
                    as fn(),
            ),
            (
                "runner_open::the_entry_functions_manifest_declares_what_a_run_opens",
                runner_open::the_entry_functions_manifest_declares_what_a_run_opens as fn(),
            ),
            (
                "runner_open::a_link_with_no_window_reopens_the_main_window_on_it",
                runner_open::a_link_with_no_window_reopens_the_main_window_on_it as fn(),
            ),
            (
                "runner_open::a_link_that_launched_a_resident_app_opens_its_main_window_on_it",
                runner_open::a_link_that_launched_a_resident_app_opens_its_main_window_on_it
                    as fn(),
            ),
            (
                "runner_open::a_link_no_declaration_admits_opens_no_window",
                runner_open::a_link_no_declaration_admits_opens_no_window as fn(),
            ),
            (
                "runner_open::a_burst_of_links_with_no_window_opens_one_window_on_the_last",
                runner_open::a_burst_of_links_with_no_window_opens_one_window_on_the_last as fn(),
            ),
            (
                "runner_open::a_link_for_a_window_nobody_opens_is_refused_and_leaves_the_applications_link",
                runner_open::a_link_for_a_window_nobody_opens_is_refused_and_leaves_the_applications_link
                    as fn(),
            ),
            (
                "runner_open::a_link_for_a_closed_window_is_refused_as_it_arrives",
                runner_open::a_link_for_a_closed_window_is_refused_as_it_arrives as fn(),
            ),
            (
                "runner_open::a_link_after_the_quit_opens_no_window_and_is_refused_at_the_end",
                runner_open::a_link_after_the_quit_opens_no_window_and_is_refused_at_the_end
                    as fn(),
            ),
            (
                "runner_open::a_panic_in_on_open_files_ends_the_run_and_refuses_the_link",
                runner_open::a_panic_in_on_open_files_ends_the_run_and_refuses_the_link as fn(),
            ),
            (
                "runner_open::a_link_whose_window_fails_before_its_runtime_is_refused_after_one_attempt",
                runner_open::a_link_whose_window_fails_before_its_runtime_is_refused_after_one_attempt
                    as fn(),
            ),
            (
                "runner_open::a_link_goes_to_the_main_window_not_a_window_its_files_open",
                runner_open::a_link_goes_to_the_main_window_not_a_window_its_files_open as fn(),
            ),
            (
                "runner_open::a_link_whose_window_cannot_open_causes_one_attempt_and_is_refused",
                runner_open::a_link_whose_window_cannot_open_causes_one_attempt_and_is_refused
                    as fn(),
            ),
            (
                "runner_open::a_link_goes_to_the_main_window_never_a_hidden_helper",
                runner_open::a_link_goes_to_the_main_window_never_a_hidden_helper as fn(),
            ),
            (
                "runner_open::a_link_restores_the_minimized_window_it_opens_in",
                runner_open::a_link_restores_the_minimized_window_it_opens_in as fn(),
            ),
            (
                "runner_open::a_link_shows_the_hidden_window_it_opens_in",
                runner_open::a_link_shows_the_hidden_window_it_opens_in as fn(),
            ),
            (
                "runner_open::a_reopen_during_a_deferred_quit_opens_when_the_quit_is_abandoned",
                runner_open::a_reopen_during_a_deferred_quit_opens_when_the_quit_is_abandoned
                    as fn(),
            ),
            (
                "runner_open::a_reopen_during_a_deferred_quit_is_dropped_when_the_quit_goes_ahead",
                runner_open::a_reopen_during_a_deferred_quit_is_dropped_when_the_quit_goes_ahead
                    as fn(),
            ),
            (
                "runner_open::a_link_that_finds_the_main_window_opening_is_refused_when_that_opening_fails",
                runner_open::a_link_that_finds_the_main_window_opening_is_refused_when_that_opening_fails
                    as fn(),
            ),
            (
                "runner_open::a_panic_in_the_navigation_of_a_link_that_reopens_the_main_window_is_contained_by_its_runtime",
                runner_open::a_panic_in_the_navigation_of_a_link_that_reopens_the_main_window_is_contained_by_its_runtime
                    as fn(),
            ),
        ],
    );
}

// A whole application through a `Tester`, on the virtual clock of its run.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "app_run.rs"]
mod app_run;

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[test]
fn app_run() {
    run_table(
        "app_run",
        &[
            (
                "app_run::app_run_waits_in_virtual_time",
                app_run::app_run_waits_in_virtual_time as fn(),
            ),
            (
                "app_run::an_animation_has_a_frame_at_each_refresh",
                app_run::an_animation_has_a_frame_at_each_refresh as fn(),
            ),
            (
                "app_run::a_window_opened_later_has_a_tester_of_its_own",
                app_run::a_window_opened_later_has_a_tester_of_its_own as fn(),
            ),
            (
                "app_run::a_window_nobody_opens_is_not_waited_for_long",
                app_run::a_window_nobody_opens_is_not_waited_for_long as fn(),
            ),
            (
                "app_run::a_window_the_user_closes_ends_the_application",
                app_run::a_window_the_user_closes_ends_the_application as fn(),
            ),
            (
                "app_run::an_application_that_quits_ends_the_test_clean",
                app_run::an_application_that_quits_ends_the_test_clean as fn(),
            ),
            (
                "app_run::a_panic_after_the_last_step_fails_the_end",
                app_run::a_panic_after_the_last_step_fails_the_end as fn(),
            ),
            (
                "app_run::a_panic_the_application_survives_fails_its_step",
                app_run::a_panic_the_application_survives_fails_its_step as fn(),
            ),
            (
                "app_run::an_application_that_does_not_start_says_why",
                app_run::an_application_that_does_not_start_says_why as fn(),
            ),
            (
                "app_run::an_application_that_quits_under_the_end_ends_the_test_clean",
                app_run::an_application_that_quits_under_the_end_ends_the_test_clean as fn(),
            ),
            (
                "app_run::a_failure_names_the_window_it_happened_in",
                app_run::a_failure_names_the_window_it_happened_in as fn(),
            ),
            (
                "app_run::a_timer_rings_in_a_resting_window_and_in_a_covered_one",
                app_run::a_timer_rings_in_a_resting_window_and_in_a_covered_one as fn(),
            ),
            (
                "app_run::a_panic_that_ends_the_run_is_what_the_next_step_says",
                app_run::a_panic_that_ends_the_run_is_what_the_next_step_says as fn(),
            ),
            (
                "app_run::a_panic_that_ended_a_run_is_told_of_that_run",
                app_run::a_panic_that_ended_a_run_is_told_of_that_run as fn(),
            ),
            (
                "app_run::the_applications_own_handler_still_hears_its_failures",
                app_run::the_applications_own_handler_still_hears_its_failures as fn(),
            ),
            (
                "app_run::a_run_ends_with_its_last_connection",
                app_run::a_run_ends_with_its_last_connection as fn(),
            ),
            (
                "app_run::a_view_that_breaks_as_an_audit_gives_its_text_back_fails_the_audit",
                app_run::a_view_that_breaks_as_an_audit_gives_its_text_back_fails_the_audit
                    as fn(),
            ),
        ],
    );
}
