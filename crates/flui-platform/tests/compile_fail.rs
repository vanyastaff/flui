//! Compiler contracts for the display and window identities, the admitted window command
//! and the published capabilities it is admitted against,
//! the owner-local window and the owner-local completion.

#[test]
fn trybuild_ui() {
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/compile_fail/display_id_cannot_be_built_from_a_number.rs");
    // `window_id_cannot_be_built_from_a_number` (ADR-0039 §4): a window id
    // comes from a host's `WindowIdMint`, never from a handle or a number.
    cases.compile_fail("tests/compile_fail/window_id_cannot_be_built_from_a_number.rs");
    // `admitted_command_has_one_constructor` (ADR-0254): a command reaches a
    // window only through `WindowCommand::admit`.
    cases.compile_fail("tests/compile_fail/admitted_command_has_one_constructor.rs");
    cases.compile_fail("tests/compile_fail/apply_takes_only_an_admitted_command.rs");
    // `published_capabilities_cannot_be_edited` (ADR-0254 §2): a reader of a
    // window's capabilities cannot switch one on and admit against the copy.
    cases.compile_fail("tests/compile_fail/published_capabilities_cannot_be_edited.rs");
    // `a_platform_window_cannot_cross_a_thread` (ADR-0254 §5): neither an
    // `Rc`, an `Arc` nor a borrow of a window reaches another thread.
    cases.compile_fail("tests/compile_fail/a_platform_window_cannot_cross_a_thread.rs");
    // `a_completion_cannot_cross_a_thread` (ADR-0152 §3).
    cases.compile_fail("tests/compile_fail/a_completion_cannot_cross_a_thread.rs");
    // Guards moved from doctests (issue #1269): each case's first line says what it holds.
    cases.compile_fail("tests/compile_fail/a_character_key_is_never_empty.rs");
    cases.compile_fail("tests/compile_fail/a_read_lock_admits_no_edit.rs");
    cases.compile_fail("tests/compile_fail/a_release_cannot_start_a_pointer_sequence.rs");
    cases.compile_fail("tests/compile_fail/a_release_does_not_repeat.rs");
    cases.compile_fail("tests/compile_fail/a_shared_window_cannot_cross_a_thread.rs");
    cases.compile_fail("tests/compile_fail/a_window_fact_is_read_from_the_snapshot.rs");
    cases.compile_fail("tests/compile_fail/a_window_is_not_any.rs");
    cases.compile_fail("tests/compile_fail/a_window_says_how_it_reveals.rs");
    cases.compile_fail("tests/compile_fail/a_window_supplies_no_accessibility_bridge.rs");
    cases.compile_fail("tests/compile_fail/a_window_takes_only_an_admitted_command.rs");
    cases.compile_fail("tests/compile_fail/drag_transport_has_no_clipboard.rs");
    cases.compile_fail("tests/compile_fail/input_capabilities_is_not_a_literal.rs");
    cases.compile_fail("tests/compile_fail/standard_range_display_takes_no_headroom.rs");
    cases.compile_fail("tests/compile_fail/storage_name_refuses_a_long_name.rs");
    cases.compile_fail("tests/compile_fail/storage_name_refuses_a_reserved_device_name.rs");
    cases.compile_fail("tests/compile_fail/storage_name_refuses_the_empty_name.rs");
    cases.compile_fail("tests/compile_fail/storage_name_refuses_upper_case.rs");
    cases.compile_fail("tests/compile_fail/transfer_request_is_made_with_its_completer.rs");
    cases.compile_fail("tests/compile_fail/unsupported_is_not_a_literal.rs");
}
