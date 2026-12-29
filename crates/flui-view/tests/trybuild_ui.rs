//! Diagnostic snapshots for view compiler contracts.
//!
//! Each negative fixture compares rustc output with its sibling `.stderr`.
//! Inspect the diagnostic before accepting a snapshot change: a missing import
//! or unrelated error is not evidence for the contract the fixture guards.
//! Passing callers under `tests/ui_pass/` exercise valid public paths.

#[test]
fn ui_tests() {
    let t = trybuild::TestCases::new();
    t.pass("tests/ui_pass/state_and_depth.rs");
    t.compile_fail("tests/ui/apply_view_has_no_presentation_capabilities.rs");
    t.compile_fail("tests/ui/writer_source_minting_is_private.rs");
    t.compile_fail("tests/ui/element_depth_minting_is_private.rs");
    t.compile_fail("tests/ui/element_depth_rejects_raw_stamping.rs");
    // `#[diagnostic::on_unimplemented]` on the view traits: the message a
    // framework user sees must name the derive/impl they are missing, not
    // the blanket impl the compiler walked through. The expected stderr also
    // lists the crate's own `View` impls, so adding one to flui-view means
    // regenerating it with `TRYBUILD=overwrite`.
    t.compile_fail("tests/ui/not_a_view.rs");
    // The sealed-trait snapshot lists every missing `BuildContext` method
    // (E0046), so adding a method to the trait means regenerating it.
    t.compile_fail("tests/ui/build_context_is_sealed.rs");
    // ADR-0085 §2: a read scope yields neither its graph nor its sink, so an
    // application cannot record an untyped field set as a dependency (ADR-0549 §1).
    t.compile_fail("tests/ui/scope_ref_exposes_no_graph.rs");
    // The build context lends no lock handle on the element tree or owner.
    t.compile_fail("tests/ui/build_context_lends_no_lock.rs");
    t.compile_fail("tests/ui/depend_on_inherited_fields_needs_token.rs");
    // ADR-0086: the typed signal write. The snapshots are the record of what
    // a user sees for each mistake; the pilot record in ADR-0086 §9 grades
    // them.
    t.compile_fail("tests/ui/signal_write_through_build_context.rs");
    t.compile_fail("tests/ui/signal_write_through_the_graph.rs");
    t.compile_fail("tests/ui/signal_write_without_a_writer.rs");
    t.compile_fail("tests/ui/unit_closure_where_event_context_expected.rs");
    t.compile_fail("tests/ui/let_bound_event_closure_without_helper.rs");
    t.compile_fail("tests/ui/writer_escapes_the_dispatch.rs");
    // A `#[view(...)]` the derive could not act on is refused, not ignored.
    t.compile_fail("tests/ui/view_attribute_placement.rs");
    t.compile_fail("tests/ui/view_key_field_is_not_a_key.rs");
    // A model's field that cannot be compared is reported at the field, and a field set
    // carries 64 fields (ADR-0549 §3).
    t.compile_fail("tests/ui/observable_field_is_not_partial_eq.rs");
    t.compile_fail("tests/ui/observable_of_more_than_64_fields_is_refused.rs");
    // ADR-0448 §2: a `ViewValue` type holds no field that cannot compare by value.
    t.compile_fail("tests/ui/view_value_field_is_a_cell.rs");
    // Guards moved from doctests (issue #1269): each case's first line says what it holds.
    t.compile_fail("tests/ui/build_context_has_no_rebuild_handle.rs");
    t.compile_fail("tests/ui/build_context_has_no_window.rs");
    t.compile_fail("tests/ui/build_context_has_no_windows.rs");
    t.compile_fail("tests/ui/build_context_has_no_writer_source.rs");
    t.compile_fail("tests/ui/build_context_lends_no_graph.rs");
    t.compile_fail("tests/ui/build_context_reaches_no_capability.rs");
    t.compile_fail("tests/ui/depend_on_field_takes_its_own_providers_field.rs");
    t.compile_fail("tests/ui/field_of_another_model_is_refused.rs");
    t.compile_fail("tests/ui/field_mask_of_another_type_is_refused.rs");
    // ADR-0549 §2: a read signal has no write, a tracked model no whole mutable borrow, and a
    // model handle does not cross a thread.
    t.compile_fail("tests/ui/read_signal_has_no_write.rs");
    t.compile_fail("tests/ui/tracked_model_lends_no_whole_mutable_borrow.rs");
    t.compile_fail("tests/ui/a_field_does_not_cross_a_thread.rs");
    t.compile_fail("tests/ui/scene_frame_is_unsafe.rs");
}
