//! Single-binary consolidation of flui-testing's root integration tests.
//!
//! Each former standalone test target linked the full dependency stack
//! separately; compiling them as modules of one `flui_testing_it` binary cuts
//! link time and `target/` disk. Source files stay in place (see
//! `autotests = false` + `[[test]]` in `Cargo.toml`).
//!
//! Convention (mirrors `flui-view/tests/main.rs`): tests that WRITE
//! process-global state get their own [[test]] target instead. The modules
//! here each drive their own host or binding (no singletons, no env vars,
//! no statics) — with one bounded exception worth naming, since it is exactly
//! the kind of thing this convention exists to catch.
//!
//! `log_capture` registers two sentinel dispatchers that live for the process.
//! They are process-wide by necessity — `tracing`'s per-callsite interest cache
//! is — but they hold no state, receive no events, and never occupy the global
//! default subscriber slot, so nothing here can observe another module's
//! capture.

#![allow(
    clippy::disallowed_methods,
    reason = "test code catches a panic to assert on it (ADR-0303 §5)"
)]

/// Counts what each test thread asks of the heap, so `scenario_frame` holds `Tester::measure`
/// to the counts it reports (ADR-0396 §1); the counters are per thread, so no module sees
/// another's.
#[global_allocator]
static ALLOCATOR: flui_testing::heap::CountingAllocator = flui_testing::heap::CountingAllocator;
#[path = "a11y_query.rs"]
mod a11y_query;
#[path = "agent_service.rs"]
mod agent_service;
#[path = "async_driver.rs"]
mod async_driver;
#[path = "background_work.rs"]
mod background_work;

#[test]
fn background_work() {
    run_table(
        "background_work",
        &[
            (
                "background_work::a_compute_job_answers_at_the_pump_that_runs_it",
                background_work::a_compute_job_answers_at_the_pump_that_runs_it as fn(),
            ),
            (
                "background_work::on_complete_keeps_the_work_and_runs_once_with_its_answer",
                background_work::on_complete_keeps_the_work_and_runs_once_with_its_answer as fn(),
            ),
            (
                "background_work::held_work_keeps_its_widget_loading_until_released",
                background_work::held_work_keeps_its_widget_loading_until_released as fn(),
            ),
            (
                "background_work::run_background_runs_held_work_and_its_answer_settles_at_the_pump",
                background_work::run_background_runs_held_work_and_its_answer_settles_at_the_pump
                    as fn(),
            ),
            (
                "background_work::a_dropped_task_skips_its_job",
                background_work::a_dropped_task_skips_its_job as fn(),
            ),
            (
                "background_work::a_dropped_task_drops_its_parked_future_at_the_next_pump",
                background_work::a_dropped_task_drops_its_parked_future_at_the_next_pump as fn(),
            ),
            (
                "background_work::a_cancelled_task_answers_cancelled",
                background_work::a_cancelled_task_answers_cancelled as fn(),
            ),
            (
                "background_work::a_panicking_job_answers_panicked_on_the_owner_thread",
                background_work::a_panicking_job_answers_panicked_on_the_owner_thread as fn(),
            ),
            (
                "background_work::a_panicking_log_of_a_panicked_job_still_answers_panicked",
                background_work::a_panicking_log_of_a_panicked_job_still_answers_panicked as fn(),
            ),
            (
                "background_work::a_refused_spawn_answers_refused_at_the_next_pump",
                background_work::a_refused_spawn_answers_refused_at_the_next_pump as fn(),
            ),
            (
                "background_work::a_task_cancelled_while_its_job_runs_answers_cancelled",
                background_work::a_task_cancelled_while_its_job_runs_answers_cancelled as fn(),
            ),
            (
                "background_work::a_replaced_waker_that_cancels_as_it_drops_does_not_deadlock",
                background_work::a_replaced_waker_that_cancels_as_it_drops_does_not_deadlock
                    as fn(),
            ),
            (
                "background_work::a_future_whose_poll_panicked_is_kept_not_dropped",
                background_work::a_future_whose_poll_panicked_is_kept_not_dropped as fn(),
            ),
            (
                "background_work::work_handed_to_on_complete_is_cancelled_when_its_runtime_ends",
                background_work::work_handed_to_on_complete_is_cancelled_when_its_runtime_ends
                    as fn(),
            ),
        ],
    );
}
#[path = "activity_results.rs"]
mod activity_results;
#[path = "capability_seam.rs"]
mod capability_seam;

#[test]
fn capability_seam() {
    run_table(
        "capability_seam",
        &[
            (
                "capability_seam::a_runtime_with_no_provider_answers_not_registered",
                capability_seam::a_runtime_with_no_provider_answers_not_registered as fn(),
            ),
            (
                "capability_seam::a_provider_refusal_reaches_the_widget_unchanged",
                capability_seam::a_provider_refusal_reaches_the_widget_unchanged as fn(),
            ),
            (
                "capability_seam::a_headless_window_serves_only_the_assets_its_test_names",
                capability_seam::a_headless_window_serves_only_the_assets_its_test_names as fn(),
            ),
            (
                "capability_seam::copy_and_paste_round_trip_through_the_headless_clipboard",
                capability_seam::copy_and_paste_round_trip_through_the_headless_clipboard as fn(),
            ),
            (
                "capability_seam::a_refused_write_answers_its_refusal",
                capability_seam::a_refused_write_answers_its_refusal as fn(),
            ),
            (
                "capability_seam::a_scripted_write_step_refuses_that_write_alone",
                capability_seam::a_scripted_write_step_refuses_that_write_alone as fn(),
            ),
            (
                "capability_seam::every_ok_answer_to_a_scripted_write_lands_its_text",
                capability_seam::every_ok_answer_to_a_scripted_write_lands_its_text as fn(),
            ),
            (
                "capability_seam::the_scripted_clipboard_keeps_one_order_across_reads_and_writes",
                capability_seam::the_scripted_clipboard_keeps_one_order_across_reads_and_writes
                    as fn(),
            ),
            (
                "capability_seam::a_tests_observer_and_two_holds_leave_the_clipboard_serving",
                capability_seam::a_tests_observer_and_two_holds_leave_the_clipboard_serving
                    as fn(),
            ),
            (
                "capability_seam::a_tests_script_hold_and_the_clipboards_hold_share_one_count",
                capability_seam::a_tests_script_hold_and_the_clipboards_hold_share_one_count
                    as fn(),
            ),
            (
                "capability_seam::the_primary_selections_held_reads_share_the_scripts_count",
                capability_seam::the_primary_selections_held_reads_share_the_scripts_count
                    as fn(),
            ),
            (
                "capability_seam::a_double_torn_down_with_its_reads_held_answers_none_of_them",
                capability_seam::a_double_torn_down_with_its_reads_held_answers_none_of_them
                    as fn(),
            ),
            (
                "capability_seam::a_concealed_write_reaches_the_host_marked",
                capability_seam::a_concealed_write_reaches_the_host_marked as fn(),
            ),
            (
                "capability_seam::an_answer_from_another_thread_settles_at_an_owner_turn",
                capability_seam::an_answer_from_another_thread_settles_at_an_owner_turn as fn(),
            ),
            (
                "capability_seam::a_read_pending_when_its_runtime_drops_ends_as_owner_retired",
                capability_seam::a_read_pending_when_its_runtime_drops_ends_as_owner_retired
                    as fn(),
            ),
            (
                "capability_seam::a_read_whose_answer_is_dropped_ends_as_provider_dropped",
                capability_seam::a_read_whose_answer_is_dropped_ends_as_provider_dropped as fn(),
            ),
            (
                "capability_seam::reads_asked_while_one_is_in_flight_share_its_answer",
                capability_seam::reads_asked_while_one_is_in_flight_share_its_answer as fn(),
            ),
            (
                "capability_seam::each_runtime_asks_for_its_own_read",
                capability_seam::each_runtime_asks_for_its_own_read as fn(),
            ),
            (
                "capability_seam::a_read_after_a_write_never_joins_the_read_before_it",
                capability_seam::a_read_after_a_write_never_joins_the_read_before_it as fn(),
            ),
            (
                "capability_seam::a_failed_read_reaches_every_reader_that_joined_it",
                capability_seam::a_failed_read_reaches_every_reader_that_joined_it as fn(),
            ),
            (
                "capability_seam::a_provider_sees_the_activity_the_host_offers",
                capability_seam::a_provider_sees_the_activity_the_host_offers as fn(),
            ),
            (
                "capability_seam::scripted_reads_answer_in_order_before_the_clipboards_text",
                capability_seam::scripted_reads_answer_in_order_before_the_clipboards_text
                    as fn(),
            ),
            (
                "capability_seam::an_abandoned_read_abandons_its_joiners_and_the_next_read_asks_again",
                capability_seam::an_abandoned_read_abandons_its_joiners_and_the_next_read_asks_again
                    as fn(),
            ),
            (
                "capability_seam::a_dropped_handle_ends_its_subscription",
                capability_seam::a_dropped_handle_ends_its_subscription as fn(),
            ),
            (
                "capability_seam::conflicting_registrations_fail_when_the_registry_is_built",
                capability_seam::conflicting_registrations_fail_when_the_registry_is_built
                    as fn(),
            ),
            (
                "capability_seam::an_override_answers_in_place_of_the_built_in",
                capability_seam::an_override_answers_in_place_of_the_built_in as fn(),
            ),
            (
                "capability_seam::a_capture_panicking_at_teardown_reaches_the_runtime_owner",
                capability_seam::a_capture_panicking_at_teardown_reaches_the_runtime_owner
                    as fn(),
            ),
            (
                "capability_seam::a_provider_after_a_teardown_failure_is_kept_not_dropped",
                capability_seam::a_provider_after_a_teardown_failure_is_kept_not_dropped as fn(),
            ),
            (
                "capability_seam::a_primary_read_after_a_release_never_joins_the_read_before_it",
                capability_seam::a_primary_read_after_a_release_never_joins_the_read_before_it
                    as fn(),
            ),
            (
                "capability_seam::a_primary_claim_is_asked_lazily_and_released_only_while_current",
                capability_seam::a_primary_claim_is_asked_lazily_and_released_only_while_current
                    as fn(),
            ),
            (
                "capability_seam::a_runtime_without_a_primary_selection_answers_not_registered",
                capability_seam::a_runtime_without_a_primary_selection_answers_not_registered
                    as fn(),
            ),
            (
                "capability_seam::a_claim_whose_predecessor_panics_as_it_drops_is_withdrawn",
                capability_seam::a_claim_whose_predecessor_panics_as_it_drops_is_withdrawn
                    as fn(),
            ),
        ],
    );
}
#[cfg(not(target_arch = "wasm32"))]
#[path = "capture_every.rs"]
mod capture_every;
#[path = "capture_files.rs"]
mod capture_files;
#[cfg(not(target_arch = "wasm32"))]
#[path = "capture_writer.rs"]
mod capture_writer;
#[path = "close_guard.rs"]
mod close_guard;
#[path = "controller_restart.rs"]
mod controller_restart;
#[path = "drawn_window.rs"]
mod drawn_window;
#[path = "first_frame_deferral.rs"]
mod first_frame_deferral;
#[path = "frame_capture.rs"]
mod frame_capture;
#[path = "gesture_alternatives.rs"]
mod gesture_alternatives;
#[path = "headless_host.rs"]
mod headless_host;
#[path = "input_latency.rs"]
mod input_latency;
#[path = "inspect.rs"]
mod inspect;
mod lazy_children;
#[expect(
    deprecated,
    reason = "ADR-0400: moves to Tester with its lay_out harness"
)]
#[path = "lifecycle_panic_containment.rs"]
mod lifecycle_panic_containment;
#[path = "log_capture.rs"]
mod log_capture;
#[path = "motion_gate.rs"]
mod motion_gate;
#[path = "mount_bootstrap.rs"]
mod mount_bootstrap;
#[path = "multi_presentation_clock.rs"]
mod multi_presentation_clock;
#[path = "occluded_window.rs"]
mod occluded_window;
#[path = "opened_windows.rs"]
mod opened_windows;

#[test]
fn opened_windows() {
    run_table(
        "opened_windows",
        &[
            (
                "opened_windows::a_widget_opens_a_window_that_reaches_open_with_a_handle",
                opened_windows::a_widget_opens_a_window_that_reaches_open_with_a_handle as fn(),
            ),
            (
                "opened_windows::dropping_the_open_window_asks_it_through_its_guard",
                opened_windows::dropping_the_open_window_asks_it_through_its_guard as fn(),
            ),
            (
                "opened_windows::close_now_closes_past_the_guard",
                opened_windows::close_now_closes_past_the_guard as fn(),
            ),
            (
                "opened_windows::a_quit_fails_a_pending_open_and_closes_an_open_one",
                opened_windows::a_quit_fails_a_pending_open_and_closes_an_open_one as fn(),
            ),
            (
                "opened_windows::a_root_that_panics_while_mounting_fails_as_panicked",
                opened_windows::a_root_that_panics_while_mounting_fails_as_panicked as fn(),
            ),
            (
                "opened_windows::a_window_whose_first_frame_paint_panics_fails_its_open",
                opened_windows::a_window_whose_first_frame_paint_panics_fails_its_open as fn(),
            ),
            (
                "opened_windows::dropping_an_opening_window_cancels_it",
                opened_windows::dropping_an_opening_window_cancels_it as fn(),
            ),
            (
                "opened_windows::a_drop_and_a_quit_stay_apart",
                opened_windows::a_drop_and_a_quit_stay_apart as fn(),
            ),
            (
                "opened_windows::an_open_pending_as_the_last_window_closes_fails_as_loop_gone",
                opened_windows::an_open_pending_as_the_last_window_closes_fails_as_loop_gone
                    as fn(),
            ),
        ],
    );
}

#[path = "owner_local_write_paths.rs"]
mod owner_local_write_paths;
#[path = "recompute.rs"]
mod recompute;

#[cfg(not(target_arch = "wasm32"))]
#[path = "recompute_at_the_end.rs"]
mod recompute_at_the_end;

#[test]
fn owner_local_write_paths() {
    run_table(
        "owner_local_write_paths",
        &[
            (
                "owner_local_write_paths::nested_writer_source_inside_an_event_ctx",
                owner_local_write_paths::nested_writer_source_inside_an_event_ctx as fn(),
            ),
            (
                "owner_local_write_paths::nested_write_panics_inside_an_event_ctx",
                owner_local_write_paths::nested_write_panics_inside_an_event_ctx,
            ),
            (
                "owner_local_write_paths::listener_writes_through_a_captured_writer_source",
                owner_local_write_paths::listener_writes_through_a_captured_writer_source,
            ),
            (
                "owner_local_write_paths::status_listener_writes_through_a_captured_writer_source",
                owner_local_write_paths::status_listener_writes_through_a_captured_writer_source,
            ),
            (
                "owner_local_write_paths::post_frame_callback_writes_through_a_captured_writer_source",
                owner_local_write_paths::post_frame_callback_writes_through_a_captured_writer_source,
            ),
        ],
    );
}
#[path = "destructor_panic.rs"]
mod destructor_panic;
mod ownership_table;
#[path = "paint_panic.rs"]
mod paint_panic;
#[path = "pointer_script_replay.rs"]
mod pointer_script_replay;
mod popups;
#[path = "recording.rs"]
mod recording;
#[path = "recording_vocabulary.rs"]
mod recording_vocabulary;
#[path = "recording_vocabulary_table.rs"]
mod recording_vocabulary_table;
#[expect(
    deprecated,
    reason = "ADR-0400: moves to Tester with its lay_out harness"
)]
#[path = "runtime_driver.rs"]
mod runtime_driver;
#[path = "runtime_input_lifecycle.rs"]
mod runtime_input_lifecycle;
#[path = "scenario.rs"]
mod scenario;
#[path = "scenario_frame.rs"]
mod scenario_frame;
#[path = "scenario_inspect.rs"]
mod scenario_inspect;
#[path = "scenario_layout.rs"]
mod scenario_layout;
#[path = "scenario_layout_pin.rs"]
mod scenario_layout_pin;
#[path = "scenario_macro.rs"]
mod scenario_macro;
#[path = "scenario_tree.rs"]
mod scenario_tree;
#[path = "scenario_window.rs"]
mod scenario_window;
#[path = "screen_audit.rs"]
mod screen_audit;
#[path = "scripts.rs"]
mod scripts;
#[path = "self_rescheduling_local_post_frame.rs"]
mod self_rescheduling_local_post_frame;
#[path = "settled_ticking.rs"]
mod settled_ticking;
#[path = "settledness.rs"]
mod settledness;
#[path = "tester.rs"]
#[expect(
    deprecated,
    reason = "the deprecated tester's own suite, until ADR-0400 moves its cases to `scenario::Tester`"
)]
mod tester;
#[path = "tester_scenario.rs"]
mod tester_scenario;
#[path = "tester_verbs.rs"]
mod tester_verbs;
#[path = "text_scale_audit.rs"]
mod text_scale_audit;
#[path = "text_store_kit.rs"]
mod text_store_kit;
#[path = "ticking.rs"]
mod ticking;
#[path = "timer.rs"]
mod timer;
mod trail;
#[path = "window_commands.rs"]
mod window_commands;
#[path = "window_conformance.rs"]
mod window_conformance;
#[path = "window_insets.rs"]
mod window_insets;
#[path = "window_scale_factor.rs"]
mod window_scale_factor;

/// Runs every case even after one fails, then panics listing the failing case names.
fn run_table(table: &str, cases: &[(&str, fn())]) {
    let failed: Vec<&str> = cases
        .iter()
        .filter(|(_, case)| std::panic::catch_unwind(*case).is_err())
        .map(|(name, _)| *name)
        .collect();
    assert!(failed.is_empty(), "{table}: failing cases: {failed:?}");
}

#[test]
fn headless_frame_driver_matrix() {
    run_table(
        "headless_frame_driver_matrix",
        &[
            ("controller_restart::widget_registry_adoption_preserves_its_driver_on_refusal", controller_restart::widget_registry_adoption_preserves_its_driver_on_refusal as fn()),
            ("runtime_driver::a_signal_probe_reads_and_writes_its_current_mount_after_remount", runtime_driver::a_signal_probe_reads_and_writes_its_current_mount_after_remount as fn()),
            ("first_frame_deferral::unmatched_first_frame_release_preserves_the_next_deferral", first_frame_deferral::unmatched_first_frame_release_preserves_the_next_deferral as fn()),
            ("runtime_driver::logical_render_root_tracks_replacement_and_build_recovery", runtime_driver::logical_render_root_tracks_replacement_and_build_recovery as fn()),
            ("a11y_query::a_button_in_the_render_tree_is_findable_by_role", a11y_query::a_button_in_the_render_tree_is_findable_by_role as fn()),
            ("a11y_query::a_headless_frame_fails_on_an_attribute_its_role_does_not_support", a11y_query::a_headless_frame_fails_on_an_attribute_its_role_does_not_support as fn()),
            ("a11y_query::unique_queries_preserve_subjects_and_complete_failure_diagnostics", a11y_query::unique_queries_preserve_subjects_and_complete_failure_diagnostics as fn()),
            ("mount_bootstrap::the_mount_frame_installs_the_render_root_at_the_window_size_and_paints", mount_bootstrap::the_mount_frame_installs_the_render_root_at_the_window_size_and_paints as fn()),
            ("mount_bootstrap::a_frame_with_no_work_submits_nothing_and_keeps_the_committed_geometry", mount_bootstrap::a_frame_with_no_work_submits_nothing_and_keeps_the_committed_geometry as fn()),
            ("self_rescheduling_local_post_frame::self_rescheduling_local_post_frame_callback_fires_exactly_once_per_pumped_frame", self_rescheduling_local_post_frame::self_rescheduling_local_post_frame_callback_fires_exactly_once_per_pumped_frame as fn()),
            ("self_rescheduling_local_post_frame::a_focused_text_field_settles_after_typing", self_rescheduling_local_post_frame::a_focused_text_field_settles_after_typing as fn()),
            ("self_rescheduling_local_post_frame::a_focused_text_field_runs_no_frame_while_idle", self_rescheduling_local_post_frame::a_focused_text_field_runs_no_frame_while_idle as fn()),
            ("controller_restart::starting_an_idle_bound_controller_requests_its_first_frame", controller_restart::starting_an_idle_bound_controller_requests_its_first_frame as fn()),
            ("controller_restart::adopting_a_registry_revokes_the_previous_driver_binding", controller_restart::adopting_a_registry_revokes_the_previous_driver_binding as fn()),
            ("controller_restart::second_run_ticks_from_its_own_start_not_a_stale_anchor", controller_restart::second_run_ticks_from_its_own_start_not_a_stale_anchor as fn()),
            ("pointer_script_replay::a_long_press_script_held_past_the_deadline_fires_it", pointer_script_replay::a_long_press_script_held_past_the_deadline_fires_it as fn()),
            ("pointer_script_replay::the_same_script_released_before_the_deadline_does_not", pointer_script_replay::the_same_script_released_before_the_deadline_does_not as fn()),
            ("headless_host::a_repeating_frame_failure_backs_off_but_keeps_retrying", headless_host::a_repeating_frame_failure_backs_off_but_keeps_retrying as fn()),
            ("headless_host::a_single_frame_failure_redraws_without_input", headless_host::a_single_frame_failure_redraws_without_input as fn()),
            ("headless_host::a_pointer_move_does_not_bypass_the_backoff", headless_host::a_pointer_move_does_not_bypass_the_backoff as fn()),
            ("headless_host::a_failure_streak_past_thirty_three_keeps_the_one_second_cap", headless_host::a_failure_streak_past_thirty_three_keeps_the_one_second_cap as fn()),
        ],
    );
}

#[test]
fn containment_and_isolation_matrix() {
    run_table(
        "containment_and_isolation_matrix",
        &[
            ("runtime_input_lifecycle::keyboard_coalesced_prefix_survives_reentrant_capture_release", runtime_input_lifecycle::keyboard_coalesced_prefix_survives_reentrant_capture_release as fn()),
            ("runtime_input_lifecycle::keyboard_barrier_keeps_frozen_coalesced_motion_before_reentrant_replacement", runtime_input_lifecycle::keyboard_barrier_keeps_frozen_coalesced_motion_before_reentrant_replacement as fn()),
            ("runtime_input_lifecycle::runtime_keyboard_barrier_preserves_scale_contacts_and_continuity", runtime_input_lifecycle::runtime_keyboard_barrier_preserves_scale_contacts_and_continuity as fn()),
            ("runtime_input_lifecycle::pointer_frame_settles_a_pinch_once_for_both_contacts", runtime_input_lifecycle::pointer_frame_settles_a_pinch_once_for_both_contacts as fn()),
            ("runtime_input_lifecycle::keyboard_motion_barrier_uses_resolved_focus_owner_during_reentrant_focus_change", runtime_input_lifecycle::keyboard_motion_barrier_uses_resolved_focus_owner_during_reentrant_focus_change as fn()),
            ("runtime_input_lifecycle::ime_commit_observes_preceding_measured_motion", runtime_input_lifecycle::ime_commit_observes_preceding_measured_motion as fn()),
            ("runtime_input_lifecycle::ime_commit_survives_competing_motion_and_owner_failures", runtime_input_lifecycle::ime_commit_survives_competing_motion_and_owner_failures as fn()),
            ("runtime_input_lifecycle::keyboard_reads_all_frozen_contacts_after_sibling_failure", runtime_input_lifecycle::keyboard_reads_all_frozen_contacts_after_sibling_failure as fn()),
            ("runtime_input_lifecycle::keyboard_barrier_keeps_reentrant_contact_motion_for_the_next_round", runtime_input_lifecycle::keyboard_barrier_keeps_reentrant_contact_motion_for_the_next_round as fn()),
            ("runtime_input_lifecycle::mouse_motion_precedes_keyboard_without_a_frame", runtime_input_lifecycle::mouse_motion_precedes_keyboard_without_a_frame as fn()),
            ("runtime_input_lifecycle::touch_motion_precedes_keyboard_without_a_frame", runtime_input_lifecycle::touch_motion_precedes_keyboard_without_a_frame as fn()),
            ("runtime_input_lifecycle::resampled_mouse_motion_precedes_keyboard_without_a_frame", runtime_input_lifecycle::resampled_mouse_motion_precedes_keyboard_without_a_frame as fn()),
            ("runtime_input_lifecycle::resampled_touch_motion_precedes_keyboard_without_a_frame", runtime_input_lifecycle::resampled_touch_motion_precedes_keyboard_without_a_frame as fn()),
            ("runtime_input_lifecycle::motion_failure_keeps_following_keyboard_and_contact_terminal", runtime_input_lifecycle::motion_failure_keeps_following_keyboard_and_contact_terminal as fn()),
            ("runtime_input_lifecycle::keyboard_failure_keeps_preceding_motion_and_contact_terminal", runtime_input_lifecycle::keyboard_failure_keeps_preceding_motion_and_contact_terminal as fn()),
            ("runtime_input_lifecycle::motion_failure_precedes_competing_keyboard_failure_and_recovers", runtime_input_lifecycle::motion_failure_precedes_competing_keyboard_failure_and_recovers as fn()),
            ("runtime_input_lifecycle::held_replay_preserves_hardware_history_and_drag_velocity", runtime_input_lifecycle::held_replay_preserves_hardware_history_and_drag_velocity as fn()),
            ("runtime_input_lifecycle::a_secondary_contact_move_is_delivered_by_the_next_frame", runtime_input_lifecycle::a_secondary_contact_move_is_delivered_by_the_next_frame as fn()),
            ("runtime_input_lifecycle::host_pause_discards_a_queued_hover_before_resume", runtime_input_lifecycle::host_pause_discards_a_queued_hover_before_resume as fn()),
            ("runtime_input_lifecycle::window_blur_keeps_a_queued_hover", runtime_input_lifecycle::window_blur_keeps_a_queued_hover as fn()),
            ("runtime_input_lifecycle::a_secondary_layout_refreshes_its_stationary_hover", runtime_input_lifecycle::a_secondary_layout_refreshes_its_stationary_hover as fn()),
            ("runtime_input_lifecycle::a_secondary_deferred_arena_verdict_is_delivered_by_the_next_frame", runtime_input_lifecycle::a_secondary_deferred_arena_verdict_is_delivered_by_the_next_frame as fn()),
            ("runtime_input_lifecycle::host_pause_discards_a_hover_held_before_the_first_commit", runtime_input_lifecycle::host_pause_discards_a_hover_held_before_the_first_commit as fn()),
            ("runtime_input_lifecycle::host_pause_keeps_a_completed_held_tap_for_the_first_commit", runtime_input_lifecycle::host_pause_keeps_a_completed_held_tap_for_the_first_commit as fn()),
            ("runtime_input_lifecycle::a_panicking_primary_motion_does_not_erase_the_secondary_motion", runtime_input_lifecycle::a_panicking_primary_motion_does_not_erase_the_secondary_motion as fn()),
            ("runtime_input_lifecycle::competing_frame_motion_failures_preserve_the_first_and_recover", runtime_input_lifecycle::competing_frame_motion_failures_preserve_the_first_and_recover as fn()),
            ("runtime_input_lifecycle::a_panicking_pause_diagnostic_cannot_skip_motion_drain", runtime_input_lifecycle::a_panicking_pause_diagnostic_cannot_skip_motion_drain as fn()),
            ("runtime_input_lifecycle::a_cancel_failure_precedes_a_pause_diagnostic_failure_and_recovers", runtime_input_lifecycle::a_cancel_failure_precedes_a_pause_diagnostic_failure_and_recovers as fn()),
            ("lifecycle_panic_containment::lifecycle_panic_containment_init_state_paints_exact_error_slot", lifecycle_panic_containment::lifecycle_panic_containment_init_state_paints_exact_error_slot as fn()),
            ("multi_presentation_clock::two_presentations_at_independent_scripted_cadences_tick_and_advance_independently", multi_presentation_clock::two_presentations_at_independent_scripted_cadences_tick_and_advance_independently as fn()),
            ("window_scale_factor::the_largest_ratio_a_screen_can_have_is_a_scale_the_window_takes", window_scale_factor::the_largest_ratio_a_screen_can_have_is_a_scale_the_window_takes as fn()),
            ("window_scale_factor::rescaling_a_secondary_window_updates_only_its_semantics_bounds",window_scale_factor::rescaling_a_secondary_window_updates_only_its_semantics_bounds as fn()),
            ("window_scale_factor::rescaling_the_primary_window_updates_only_its_semantics_bounds", window_scale_factor::rescaling_the_primary_window_updates_only_its_semantics_bounds as fn()),
            ("window_scale_factor::a_secondary_window_publishes_its_own_media_query", window_scale_factor::a_secondary_window_publishes_its_own_media_query as fn()),
            ("window_scale_factor::a_window_opened_at_a_scale_presents_at_it_from_its_first_frame", window_scale_factor::a_window_opened_at_a_scale_presents_at_it_from_its_first_frame as fn()),
            ("window_insets::a_keyboard_motion_lays_out_each_frame_at_its_time", window_insets::a_keyboard_motion_lays_out_each_frame_at_its_time as fn()),
            ("window_insets::reported_insets_reach_their_media_query_fields", window_insets::reported_insets_reach_their_media_query_fields as fn()),
            ("window_insets::a_floating_keyboard_reaches_the_media_query_as_a_frame", window_insets::a_floating_keyboard_reaches_the_media_query_as_a_frame as fn()),
            ("window_insets::a_window_opened_under_a_floating_keyboard_reads_its_frame", window_insets::a_window_opened_under_a_floating_keyboard_reads_its_frame as fn()),
            ("window_insets::a_widget_reading_only_the_floating_keyboard_hears_it_come_and_go", window_insets::a_widget_reading_only_the_floating_keyboard_hears_it_come_and_go as fn()),
        ],
    );
}

/// A capture of a panicking `on_complete` closure is kept through the
/// unwind; dropped there, its own panicking `Drop` would abort the process,
/// so the case runs in a child process.
#[test]
fn background_work_callback_keeps_its_captures() {
    if std::env::var(background_work::CALLBACK_UNWIND_CHILD).is_ok() {
        background_work::an_on_complete_panic_keeps_its_captures();
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().expect("test executable"))
        .args([
            "--exact",
            "background_work_callback_keeps_its_captures",
            "--test-threads=1",
        ])
        .env(background_work::CALLBACK_UNWIND_CHILD, "1")
        .env("RUST_BACKTRACE", "0")
        .output()
        .expect("child test process");
    assert!(
        output.status.success(),
        "the child aborted: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn motion_gate_rules() {
    run_table(
        "motion_gate_rules",
        &[
            (
                "motion_gate::a_padding_change_jumps_unless_it_animates",
                motion_gate::a_padding_change_jumps_unless_it_animates as fn(),
            ),
            (
                "motion_gate::an_opacity_change_snaps_unless_it_fades",
                motion_gate::an_opacity_change_snaps_unless_it_fades as fn(),
            ),
            (
                "motion_gate::a_node_that_appears_at_once_pops_in_and_one_that_enters_does_not",
                motion_gate::a_node_that_appears_at_once_pops_in_and_one_that_enters_does_not
                    as fn(),
            ),
            (
                "motion_gate::a_node_that_vanishes_pops_out",
                motion_gate::a_node_that_vanishes_pops_out as fn(),
            ),
            (
                "motion_gate::an_opacity_dip_that_comes_back_flickers",
                motion_gate::an_opacity_dip_that_comes_back_flickers as fn(),
            ),
            (
                "motion_gate::a_bouncy_spring_overshoots_and_a_critical_one_does_not",
                motion_gate::a_bouncy_spring_overshoots_and_a_critical_one_does_not as fn(),
            ),
            (
                "motion_gate::motion_still_running_at_the_end_never_settles",
                motion_gate::motion_still_running_at_the_end_never_settles as fn(),
            ),
            (
                "motion_gate::frames_asked_for_after_the_motion_ends_wake_after_end",
                motion_gate::frames_asked_for_after_the_motion_ends_wake_after_end as fn(),
            ),
            (
                "motion_gate::a_blink_through_opacity_zero_flickers",
                motion_gate::a_blink_through_opacity_zero_flickers as fn(),
            ),
            (
                "motion_gate::wakes_after_end_reads_what_the_window_shows",
                motion_gate::wakes_after_end_reads_what_the_window_shows as fn(),
            ),
            (
                "motion_gate::a_finding_is_charged_to_the_outermost_node_that_shows_it",
                motion_gate::a_finding_is_charged_to_the_outermost_node_that_shows_it as fn(),
            ),
            (
                "motion_gate::the_allowlist_covers_with_a_reason_and_refuses_rows_that_match_nothing",
                motion_gate::the_allowlist_covers_with_a_reason_and_refuses_rows_that_match_nothing
                    as fn(),
            ),
            (
                "motion_gate::a_page_under_a_popup_stays_presented",
                motion_gate::a_page_under_a_popup_stays_presented as fn(),
            ),
            (
                "motion_gate::a_drag_step_moves_on_its_direct_frame",
                motion_gate::a_drag_step_moves_on_its_direct_frame as fn(),
            ),
            (
                "motion_gate::a_motion_track_is_recorded_where_it_is_shown",
                motion_gate::a_motion_track_is_recorded_where_it_is_shown as fn(),
            ),
            (
                "motion_gate::a_finding_names_the_node_where_it_was",
                motion_gate::a_finding_names_the_node_where_it_was as fn(),
            ),
            (
                "motion_gate::presented_nodes_compose_opacity_and_clip",
                motion_gate::presented_nodes_compose_opacity_and_clip as fn(),
            ),
        ],
    );
}
