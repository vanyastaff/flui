//! The counts each perf scenario is held to: one file per scenario in
//! `crates/flui-widgets/perf/baseline/`, compared and blessed by
//! `flui_testing::perf::Baselines` as `FLUI_PERF_BASELINE` says.
//!
//! Unset, a scenario holds only its own budget assertions, which hold on
//! every host and with any feature set. `perf.yml`'s `perf-counts` job, run on
//! request, runs `check` on the work and heap counters, on Linux and with the
//! features and opt-level of `flui_testing::perf::BLESS_COMMAND`, which is
//! where they were blessed: the heap counters move with the allocator's
//! platform and with the features that change what a frame builds. Its
//! `perf-gates` job checks and blesses the `instructions` lines, in release
//! under callgrind.

use flui_testing::perf::Baselines;

/// Every scenario that may hold a file, kept sorted.
const SCENARIOS: &[&str] = &[
    "buttons_rebuilt",
    "caret_blink_in_10k_list",
    "column_of_texts_scroll",
    "filter_3000_equal_rows",
    "filter_3000_keyed_rows",
    "filter_3000_memo_rows",
    "full_reassemble",
    "gesture_detectors_rebuilt",
    "hover_3000_rows",
    "hover_300_rows",
    "idle_frame_retained_scene",
    "key_in_a_long_field",
    "key_in_a_short_field",
    "label_change_kept",
    "label_change_large",
    "label_change_small",
    "list_10k_scroll_one_screen",
    "list_10k_scroll_warm",
    "list_10k_scroll_within_a_row",
    "list_of_texts_scroll",
    "list_scroll_under_a_pinned_header",
    "moving_gradient_heading",
    "not_shown_retry",
    "raw_button_over_text",
    "replace_one_of_3000_equal_rows",
    "scroll_steps_heard_by_a_listener",
    "scrolled_page_steps",
    "semantics_action_over_text",
    "setting_600_readers_set_state",
    "setting_600_readers_signal",
    "slide_transition_tick",
    "sort_3000_equal_rows",
    "spinner_among_100_observed_rows",
    "spinner_among_300_observed_rows",
    "spinner_over_1000_rows",
    "spinner_over_100_marked_rows",
    "spinner_over_100_observed_rows",
    "spinner_over_100_rows",
    "spinner_over_300_marked_rows",
    "spinner_over_300_observed_rows",
    "texture_frame",
    "time_line_2000_nodes",
    "varied_extent_list_eager_layout",
    "wheel_scroll_within_an_item",
];

/// This target's baseline files.
pub(crate) fn baselines() -> Baselines {
    Baselines::new(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("perf/baseline"),
        SCENARIOS,
    )
}

/// The directory holds a file for each scenario of [`SCENARIOS`] and no other,
/// and each one parses.
#[test]
fn every_baseline_file_is_a_scenario() {
    baselines().assert_files_are_scenarios();
}
