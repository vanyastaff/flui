//! Compiler contracts for owner-local recognizers and gesture extension points.

#[test]
fn trybuild_ui() {
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/compile_fail/after_route_lifecycle_kernel_is_unavailable.rs");
    cases.compile_fail("tests/compile_fail/recognizer_stays_on_its_thread.rs");
    cases.compile_fail("tests/compile_fail/builder_stays_on_its_thread.rs");
    cases.compile_fail("tests/compile_fail/recognizer_set_stays_on_its_thread.rs");
    // ADR-0323 §5: the resampler's queue is owner-thread state.
    cases.compile_fail("tests/compile_fail/a_resampler_stays_on_its_thread.rs");
    cases.compile_fail("tests/compile_fail/focus_identity_cannot_be_minted.rs");
    cases.compile_fail("tests/compile_fail/recognizer_details_are_non_exhaustive.rs");
    cases.compile_fail("tests/compile_fail/remaining_recognizer_details_are_non_exhaustive.rs");
    cases.compile_fail("tests/compile_fail/tap_drag_details_are_non_exhaustive.rs");
    cases.compile_fail("tests/compile_fail/haptics_host_is_configured_before_its_handles.rs");
    cases.compile_fail("tests/compile_fail/a_recognizer_names_what_it_must_implement.rs");
    // `a_clipboard_handle_stays_on_its_thread` (ADR-0152 §3).
    cases.compile_fail("tests/compile_fail/a_clipboard_handle_stays_on_its_thread.rs");
    cases.pass("tests/compile_pass/dyn_compatible_extension_points.rs");
    cases.pass("tests/compile_pass/open_arena_member.rs");
    cases.pass("tests/compile_pass/allocated_interaction_identities.rs");
    cases.pass("tests/compile_pass/scale_pan_or_scale.rs");
    cases.pass("tests/compile_pass/gesture_detail_constructors.rs");
    cases.pass("tests/compile_pass/owner_local_captures.rs");
    cases.compile_fail("tests/compile_fail/a_focus_identity_is_not_a_pointer_id.rs");
}
