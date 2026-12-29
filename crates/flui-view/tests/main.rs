//! Single-binary consolidation of flui-view's root integration tests.
//!
//! Each former standalone test target linked the full dependency stack
//! separately; compiling them as modules of one `view_it` binary cuts
//! link time and `target/` disk. Source files stay in place (see
//! `autotests = false` + `[[test]]` in `Cargo.toml`), so file-relative
//! paths (`include_str!`, `#[path]`) and manifest-relative paths
//! (trybuild's `tests/ui/`) keep working unchanged.
//!
//! Convention: tests that WRITE process-global state (e.g. the
//! error-view builder) live in their own [[test]] target instead —
//! process isolation beats opt-in locking. See error_view_recovery.

#![allow(
    clippy::disallowed_methods,
    reason = "test code catches a panic to assert on it (ADR-0303 §5)"
)]
#[path = "agent_wake.rs"]
mod agent_wake;
#[path = "ancestor_finders.rs"]
mod ancestor_finders;
#[path = "support/async_snapshot_recovery.rs"]
mod async_snapshot_recovery;
#[path = "build_owner_tests.rs"]
mod build_owner_tests;
#[cfg(feature = "testing")]
mod build_profile;
#[path = "build_totals.rs"]
mod build_totals;
#[path = "support/child_payload_recovery.rs"]
mod child_payload_recovery;
#[path = "child_views.rs"]
mod child_views;
#[path = "creation_site.rs"]
mod creation_site;
#[path = "dense_reconcile_containment.rs"]
mod dense_reconcile_containment;
#[path = "dense_update_containment.rs"]
mod dense_update_containment;
#[path = "derive_hygiene.rs"]
mod derive_hygiene;
#[path = "derived_equality.rs"]
mod derived_equality;
#[path = "derived_key.rs"]
mod derived_key;
mod drop_state;
mod failed_creations;
mod failed_inserts;
mod failed_removals;
mod failing_global_keys;
#[path = "finalize_rebuild.rs"]
mod finalize_rebuild;
mod first_build;
#[path = "flush_registry.rs"]
mod flush_registry;
#[path = "global_key.rs"]
mod global_key;
#[path = "global_key_duplication.rs"]
mod global_key_duplication;
#[path = "global_key_moves.rs"]
mod global_key_moves;
#[path = "global_key_reparent.rs"]
mod global_key_reparent;
#[path = "inherited_dependency.rs"]
mod inherited_dependency;
#[path = "inspect_reentry.rs"]
mod inspect_reentry;
mod interrupted_lazy_service;
mod interrupted_reconcile;
mod lazy_items_in_walks;
#[path = "lazy_keyed_residents.rs"]
mod lazy_keyed_residents;
mod lazy_places;
mod lazy_residency;
mod lazy_rows;
mod lazy_service;
#[path = "lazy_update_containment.rs"]
mod lazy_update_containment;
#[path = "support/lifecycle_hook_payload_retirement.rs"]
mod lifecycle_hook_payload_retirement;
#[path = "lifecycle_panic_containment.rs"]
mod lifecycle_panic_containment;
#[path = "support/lifecycle_recovery.rs"]
mod lifecycle_recovery;
#[path = "lifecycle_tests.rs"]
mod lifecycle_tests;
#[path = "notifications.rs"]
mod notifications;
mod panicking_subscriber;
#[path = "presentation_capabilities.rs"]
mod presentation_capabilities;
#[path = "provided_values.rs"]
mod provided_values;
// Its one test is the debug-only refusal; release builds compile it out.
#[cfg(debug_assertions)]
#[path = "orphaned_render_mount.rs"]
mod orphaned_render_mount;
#[path = "support/owner_key_lookup_reentry.rs"]
mod owner_key_lookup_reentry;
#[path = "support/owner_key_retirement.rs"]
mod owner_key_retirement;
mod pending_layout_marks;
#[path = "persist.rs"]
mod persist;
#[path = "production_reconcile_emits.rs"]
mod production_reconcile_emits;
#[path = "reconcile_capture.rs"]
mod reconcile_capture;
#[path = "recorder.rs"]
mod recorder;
#[path = "recovered_panic_context.rs"]
mod recovered_panic_context;
#[path = "recovered_panics.rs"]
mod recovered_panics;
#[path = "reload.rs"]
mod reload;
#[path = "render_mount.rs"]
mod render_mount;
#[path = "render_update_borrow.rs"]
mod render_update_borrow;
mod retired_elements;
#[path = "route_path.rs"]
mod route_path;
#[path = "runtime_seam.rs"]
mod runtime_seam;
#[path = "seam_record.rs"]
mod seam_record;
#[path = "signal_reads.rs"]
mod signal_reads;
#[path = "sliver_layout_builder.rs"]
mod sliver_layout_builder;
#[path = "stateful_render_view.rs"]
mod stateful_render_view;
#[path = "stateless_stateful_tests.rs"]
mod stateless_stateful_tests;
#[path = "support/static_children_retirement.rs"]
mod static_children_retirement;
#[path = "trybuild_ui.rs"]
mod trybuild_ui;
#[path = "unmount_hook.rs"]
mod unmount_hook;
#[path = "window_handle.rs"]
mod window_handle;
#[path = "windows.rs"]
mod windows;
#[path = "writer_source.rs"]
mod writer_source;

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
fn dense_and_production_reconcile_matrix() {
    run_table(
        "dense_and_production_reconcile_matrix",
        &[
            ("dense_reconcile_containment::dense_mount_panic_substitutes_at_exact_slot_and_preserves_topology", dense_reconcile_containment::dense_mount_panic_substitutes_at_exact_slot_and_preserves_topology as fn()),
            ("dense_reconcile_containment::repeated_dense_mount_panics_do_not_accumulate_ghosts", dense_reconcile_containment::repeated_dense_mount_panics_do_not_accumulate_ghosts as fn()),
            ("dense_update_containment::phase_one_did_update_view_panic_substitutes_at_same_slot", dense_update_containment::phase_one_did_update_view_panic_substitutes_at_same_slot as fn()),
            ("dense_update_containment::phase_five_a_shifted_suffix_update_panic_uses_final_slot", dense_update_containment::phase_five_a_shifted_suffix_update_panic_uses_final_slot as fn()),
            ("lazy_keyed_residents::evicting_keyed_residents_copies_no_key", lazy_keyed_residents::evicting_keyed_residents_copies_no_key as fn()),
            ("lazy_keyed_residents::keyed_lazy_items_mount_update_and_move_without_copying_a_key", lazy_keyed_residents::keyed_lazy_items_mount_update_and_move_without_copying_a_key as fn()),
            ("lazy_update_containment::lazy_render_create_panic_substitutes_at_its_logical_index", lazy_update_containment::lazy_render_create_panic_substitutes_at_its_logical_index as fn()),
            ("lazy_update_containment::lazy_render_update_panic_substitutes_at_its_logical_index", lazy_update_containment::lazy_render_update_panic_substitutes_at_its_logical_index as fn()),
            ("lazy_update_containment::lazy_error_view_that_fails_too_leaves_its_index_to_the_item", lazy_update_containment::lazy_error_view_that_fails_too_leaves_its_index_to_the_item as fn()),
            #[cfg(feature = "testing")]
            ("production_reconcile_emits::object_keys_follow_retained_allocations_through_reorder", production_reconcile_emits::object_keys_follow_retained_allocations_through_reorder as fn()),
            #[cfg(feature = "testing")]
            ("production_reconcile_emits::active_global_key_move_through_build_scope_updates_render_parent_links", production_reconcile_emits::active_global_key_move_through_build_scope_updates_render_parent_links as fn()),
            #[cfg(feature = "testing")]
            ("production_reconcile_emits::a_failed_first_build_emits_the_child_and_then_its_substitute", production_reconcile_emits::a_failed_first_build_emits_the_child_and_then_its_substitute as fn()),
            #[cfg(feature = "testing")]
            ("production_reconcile_emits::a_keyed_filter_hashes_each_key_once_for_its_index", production_reconcile_emits::a_keyed_filter_hashes_each_key_once_for_its_index as fn()),
            #[cfg(feature = "testing")]
            ("production_reconcile_emits::a_dropped_child_is_named_by_what_it_was", production_reconcile_emits::a_dropped_child_is_named_by_what_it_was as fn()),
        ],
    );
}

#[test]
fn global_key_contract_matrix() {
    run_table(
        "global_key_contract_matrix",
        &[
            ("global_key::global_key_state_migrates_to_new_parent_slot", global_key::global_key_state_migrates_to_new_parent_slot as fn()),
            ("global_key_duplication::a_second_parent_grafts_the_same_element_rather_than_creating_another", global_key_duplication::a_second_parent_grafts_the_same_element_rather_than_creating_another as fn()),
            ("global_key_duplication::two_parents_declaring_one_key_in_one_frame_are_reported", global_key_duplication::two_parents_declaring_one_key_in_one_frame_are_reported as fn()),
            #[cfg(feature = "testing")]
            ("global_key_reparent::active_to_active_reparent_emits_from_parent_and_preserves_state", global_key_reparent::active_to_active_reparent_emits_from_parent_and_preserves_state as fn()),
        ],
    );
}

#[test]
fn lifecycle_panic_containment_matrix() {
    if let Ok(kind) = std::env::var("FLUI_OWNER_KEY_LOOKUP_REENTRY_CHILD") {
        owner_key_lookup_reentry::dispatch_child(&kind);
        return;
    }
    if let Ok(kind) = std::env::var("FLUI_OWNER_KEY_RETIREMENT_CHILD") {
        owner_key_retirement::dispatch_child(&kind);
        return;
    }
    if let Ok(kind) = std::env::var("FLUI_STATIC_CHILDREN_RETIREMENT_CHILD") {
        static_children_retirement::dispatch_child(&kind);
        return;
    }
    if let Ok(kind) = std::env::var("FLUI_CHILD_PAYLOAD_RECOVERY_CHILD") {
        child_payload_recovery::dispatch_child(&kind);
        return;
    }
    if let Ok(kind) = std::env::var("FLUI_REMOVAL_HOOK_PAYLOAD_CHILD") {
        lifecycle_hook_payload_retirement::dispatch_child(&kind);
        return;
    }
    if let Ok(kind) = std::env::var("FLUI_ASYNC_SNAPSHOT_CHILD") {
        async_snapshot_recovery::dispatch_child(&kind);
        return;
    }
    if let Ok(kind) = std::env::var("FLUI_LIFECYCLE_RECOVERY_CHILD") {
        lifecycle_recovery::dispatch_child(&kind);
        return;
    }
    if let Ok(kind) = std::env::var("FLUI_BUILD_PAYLOAD_RECOVERY_CHILD") {
        lifecycle_panic_containment::build_payload_recovery::dispatch_child(&kind);
        return;
    }
    if let Ok(kind) = std::env::var("FLUI_OBSERVER_RECOVERY_CHILD") {
        lifecycle_panic_containment::observer_recovery::dispatch_child(&kind);
        return;
    }
    run_table(
        "lifecycle_panic_containment_matrix",
        &[
            ("static_children_retirement::healthy_static_children_release_in_order", static_children_retirement::healthy_static_children_release_in_order as fn()),
            ("owner_key_lookup_reentry::key_hash_can_read_its_released_scope", owner_key_lookup_reentry::key_hash_can_read_its_released_scope as fn()),
            ("owner_key_lookup_reentry::scoped_key_equality_can_read_claim_count", owner_key_lookup_reentry::scoped_key_equality_can_read_claim_count as fn()),
            ("owner_key_lookup_reentry::key_equality_owner_release_revalidates_once", owner_key_lookup_reentry::key_equality_owner_release_revalidates_once as fn()),
            ("owner_key_lookup_reentry::repeated_key_comparison_mutation_refuses_admission", owner_key_lookup_reentry::repeated_key_comparison_mutation_refuses_admission as fn()),
            ("owner_key_lookup_reentry::unrelated_key_bucket_mutation_does_not_refuse_admission", owner_key_lookup_reentry::unrelated_key_bucket_mutation_does_not_refuse_admission as fn()),
            ("owner_key_lookup_reentry::inserted_equivalent_claim_invalidates_surviving_snapshot", owner_key_lookup_reentry::inserted_equivalent_claim_invalidates_surviving_snapshot as fn()),
            ("owner_key_lookup_reentry::replaced_owner_claim_invalidates_snapshot_identity", owner_key_lookup_reentry::replaced_owner_claim_invalidates_snapshot_identity as fn()),
            ("owner_key_lookup_reentry::equal_length_replacement_invalidates_surviving_snapshot_marker", owner_key_lookup_reentry::equal_length_replacement_invalidates_surviving_snapshot_marker as fn()),
            ("owner_key_lookup_reentry::first_snapshot_retirement_failure_destroys_independent_tail", owner_key_lookup_reentry::first_snapshot_retirement_failure_destroys_independent_tail as fn()),
            ("owner_key_lookup_reentry::second_snapshot_retirement_failure_preserves_completed_first", owner_key_lookup_reentry::second_snapshot_retirement_failure_preserves_completed_first as fn()),
            ("owner_key_lookup_reentry::snapshot_retirement_preserves_healthy_key_order", owner_key_lookup_reentry::snapshot_retirement_preserves_healthy_key_order as fn()),
            ("owner_key_lookup_reentry::key_hash_failure_leaves_existing_claim_authoritative", owner_key_lookup_reentry::key_hash_failure_leaves_existing_claim_authoritative as fn()),
            ("owner_key_lookup_reentry::key_equality_failure_leaves_existing_claim_authoritative", owner_key_lookup_reentry::key_equality_failure_leaves_existing_claim_authoritative as fn()),
            ("owner_key_lookup_reentry::passive_claim_identity_preserves_retake_and_stale_release", owner_key_lookup_reentry::passive_claim_identity_preserves_retake_and_stale_release as fn()),
            ("owner_key_lookup_reentry::lookup_admission_rollback_invokes_no_key_callbacks", owner_key_lookup_reentry::lookup_admission_rollback_invokes_no_key_callbacks as fn()),
            ("owner_key_lookup_reentry::admitted_claim_release_invokes_no_scoped_key_callbacks", owner_key_lookup_reentry::admitted_claim_release_invokes_no_scoped_key_callbacks as fn()),
            ("owner_key_lookup_reentry::missing_local_release_revalidates_scope_callback_mutation", owner_key_lookup_reentry::missing_local_release_revalidates_scope_callback_mutation as fn()),
            ("owner_key_lookup_reentry::losing_clone_retirement_preserves_competing_claim_authority", owner_key_lookup_reentry::losing_clone_retirement_preserves_competing_claim_authority as fn()),
            ("owner_key_lookup_reentry::incoming_release_withdraws_authority_before_destroying_key_owners", owner_key_lookup_reentry::incoming_release_withdraws_authority_before_destroying_key_owners as fn()),
            ("owner_key_lookup_reentry::mounted_colliding_keys_support_scope_callback_reentry", owner_key_lookup_reentry::mounted_colliding_keys_support_scope_callback_reentry as fn()),
            ("owner_key_retirement::physical_healthy_order", owner_key_retirement::physical_healthy_order as fn()),
            ("owner_key_retirement::physical_graph_failure", owner_key_retirement::physical_graph_failure as fn()),
            ("owner_key_retirement::physical_observer_failure", owner_key_retirement::physical_observer_failure as fn()),
            ("owner_key_retirement::physical_callback_failure", owner_key_retirement::physical_callback_failure as fn()),
            ("owner_key_retirement::physical_incoming_failure", owner_key_retirement::physical_incoming_failure as fn()),
            ("owner_key_retirement::key_release_healthy_order", owner_key_retirement::key_release_healthy_order as fn()),
            ("owner_key_retirement::key_release_local_failure", owner_key_retirement::key_release_local_failure as fn()),
            ("owner_key_retirement::key_release_scope_failure", owner_key_retirement::key_release_scope_failure as fn()),
            ("owner_key_retirement::key_release_incoming_failure", owner_key_retirement::key_release_incoming_failure as fn()),
            ("owner_key_retirement::key_release_reentry", owner_key_retirement::key_release_reentry as fn()),
            ("owner_key_retirement::local_clone_failure", owner_key_retirement::local_clone_failure as fn()),
            ("owner_key_retirement::scope_clone_failure", owner_key_retirement::scope_clone_failure as fn()),
            ("owner_key_retirement::scope_clone_read_reentry", owner_key_retirement::scope_clone_read_reentry as fn()),
            ("owner_key_retirement::scope_clone_competing_owner_reentry", owner_key_retirement::scope_clone_competing_owner_reentry as fn()),
            ("owner_key_retirement::rollback_invokes_no_key_callbacks", owner_key_retirement::rollback_invokes_no_key_callbacks as fn()),
            ("owner_key_retirement::key_collision_same_owner_and_stale_release", owner_key_retirement::key_collision_same_owner_and_stale_release as fn()),
            ("owner_key_retirement::reservation_verification_healthy_order", owner_key_retirement::reservation_verification_healthy_order as fn()),
            ("owner_key_retirement::reservation_storage_failure", owner_key_retirement::reservation_storage_failure as fn()),
            ("owner_key_retirement::reservation_verification_incoming_failure", owner_key_retirement::reservation_verification_incoming_failure as fn()),
            ("owner_key_retirement::displacement_verification_healthy_order", owner_key_retirement::displacement_verification_healthy_order as fn()),
            ("owner_key_retirement::local_clone_competing_owner_reentry", owner_key_retirement::local_clone_competing_owner_reentry as fn()),
            ("static_children_retirement::first_static_child_failure_destroys_successors", static_children_retirement::first_static_child_failure_destroys_successors as fn()),
            ("static_children_retirement::later_static_child_failure_destroys_mapper", static_children_retirement::later_static_child_failure_destroys_mapper as fn()),
            ("static_children_retirement::static_mapper_failure_keeps_ordinary_child_retirement", static_children_retirement::static_mapper_failure_keeps_ordinary_child_retirement as fn()),
            ("static_children_retirement::competing_static_children_and_mapper_keep_first_failure", static_children_retirement::competing_static_children_and_mapper_keep_first_failure as fn()),
            ("static_children_retirement::incoming_unwind_destroys_static_children_and_mapper", static_children_retirement::incoming_unwind_destroys_static_children_and_mapper as fn()),
            ("child_payload_recovery::create_payload_is_dropped_before_child_recovery", child_payload_recovery::create_payload_is_dropped_before_child_recovery as fn()),
            ("child_payload_recovery::mounted_payload_is_dropped_before_child_cleanup", child_payload_recovery::mounted_payload_is_dropped_before_child_cleanup as fn()),
            ("child_payload_recovery::update_payload_is_dropped_before_child_cleanup", child_payload_recovery::update_payload_is_dropped_before_child_cleanup as fn()),
            ("child_payload_recovery::create_payload_cannot_compete_with_factory_failure", child_payload_recovery::create_payload_cannot_compete_with_factory_failure as fn()),
            ("child_payload_recovery::mounted_payload_cannot_compete_with_factory_failure", child_payload_recovery::mounted_payload_cannot_compete_with_factory_failure as fn()),
            ("child_payload_recovery::update_payload_cannot_compete_with_factory_failure", child_payload_recovery::update_payload_cannot_compete_with_factory_failure as fn()),
            ("child_payload_recovery::create_and_reporting_payloads_are_dropped_independently", child_payload_recovery::create_and_reporting_payloads_are_dropped_independently as fn()),
            ("child_payload_recovery::mounted_and_reporting_payloads_are_dropped_independently", child_payload_recovery::mounted_and_reporting_payloads_are_dropped_independently as fn()),
            ("child_payload_recovery::update_and_reporting_payloads_are_dropped_independently", child_payload_recovery::update_and_reporting_payloads_are_dropped_independently as fn()),
            ("lifecycle_hook_payload_retirement::dispose_payload_is_dropped_after_containment", lifecycle_hook_payload_retirement::dispose_payload_is_dropped_after_containment as fn()),
            ("lifecycle_hook_payload_retirement::deactivate_payload_is_dropped_after_containment", lifecycle_hook_payload_retirement::deactivate_payload_is_dropped_after_containment as fn()),
            ("lifecycle_hook_payload_retirement::render_unmount_payload_is_dropped_after_containment", lifecycle_hook_payload_retirement::render_unmount_payload_is_dropped_after_containment as fn()),
            ("lifecycle_hook_payload_retirement::dispose_and_reporting_payloads_cannot_compete", lifecycle_hook_payload_retirement::dispose_and_reporting_payloads_cannot_compete as fn()),
            ("lifecycle_hook_payload_retirement::deactivate_and_reporting_payloads_cannot_compete", lifecycle_hook_payload_retirement::deactivate_and_reporting_payloads_cannot_compete as fn()),
            ("lifecycle_hook_payload_retirement::render_unmount_and_reporting_payloads_cannot_compete", lifecycle_hook_payload_retirement::render_unmount_and_reporting_payloads_cannot_compete as fn()),
            ("lifecycle_hook_payload_retirement::dispose_payload_cannot_replace_incoming_unwind", lifecycle_hook_payload_retirement::dispose_payload_cannot_replace_incoming_unwind as fn()),
            ("lifecycle_hook_payload_retirement::deactivate_payload_cannot_replace_incoming_unwind", lifecycle_hook_payload_retirement::deactivate_payload_cannot_replace_incoming_unwind as fn()),
            ("lifecycle_hook_payload_retirement::render_unmount_payload_cannot_replace_incoming_unwind", lifecycle_hook_payload_retirement::render_unmount_payload_cannot_replace_incoming_unwind as fn()),
            ("lifecycle_panic_containment::child_init_state_panic_is_replaced_in_place_and_the_build_scope_continues", lifecycle_panic_containment::child_init_state_panic_is_replaced_in_place_and_the_build_scope_continues as fn()),
            ("lifecycle_panic_containment::a_child_init_state_panic_payload_is_destroyed_under_containment", lifecycle_panic_containment::a_child_init_state_panic_payload_is_destroyed_under_containment),
            ("lifecycle_panic_containment::a_dispose_panic_during_finalize_is_contained_and_the_slot_is_freed", lifecycle_panic_containment::a_dispose_panic_during_finalize_is_contained_and_the_slot_is_freed as fn()),
            ("lifecycle_panic_containment::a_dispose_panic_on_a_global_keyed_element_still_clears_the_registry", lifecycle_panic_containment::a_dispose_panic_on_a_global_keyed_element_still_clears_the_registry as fn()),
            ("lifecycle_panic_containment::a_deactivate_panic_is_contained_and_the_element_is_still_parked_inactive", lifecycle_panic_containment::a_deactivate_panic_is_contained_and_the_element_is_still_parked_inactive as fn()),
            ("recovered_panics::a_contained_build_panic_is_recorded_once_with_its_element_and_hook", recovered_panics::a_contained_build_panic_is_recorded_once_with_its_element_and_hook as fn()),
            ("async_snapshot_recovery::future_publication_survives_old_value_retirement", async_snapshot_recovery::future_publication_survives_old_value_retirement as fn()),
            ("async_snapshot_recovery::future_publication_keeps_competing_incoming_value_alive", async_snapshot_recovery::future_publication_keeps_competing_incoming_value_alive as fn()),
            ("async_snapshot_recovery::future_retirement_panic_keeps_priority_over_rebuild_wake", async_snapshot_recovery::future_retirement_panic_keeps_priority_over_rebuild_wake as fn()),
            ("async_snapshot_recovery::stream_publication_survives_old_value_retirement", async_snapshot_recovery::stream_publication_survives_old_value_retirement as fn()),
            ("async_snapshot_recovery::stream_publication_keeps_competing_incoming_value_alive", async_snapshot_recovery::stream_publication_keeps_competing_incoming_value_alive as fn()),
            ("async_snapshot_recovery::stream_retirement_panic_keeps_priority_over_rebuild_wake", async_snapshot_recovery::stream_retirement_panic_keeps_priority_over_rebuild_wake as fn()),
            ("async_snapshot_recovery::eager_failure_destroys_the_incoming_value_with_its_owners", async_snapshot_recovery::eager_failure_destroys_the_incoming_value_with_its_owners as fn()),
            ("lifecycle_recovery::self_cancelled_callback_failure_destroys_its_capture", lifecycle_recovery::self_cancelled_callback_failure_destroys_its_capture as fn()),
            ("lifecycle_recovery::self_cancellation_drops_its_payload_and_its_capture", lifecycle_recovery::self_cancellation_drops_its_payload_and_its_capture as fn()),
            ("lifecycle_recovery::terminal_release_keeps_the_earlier_callback_failure", lifecycle_recovery::terminal_release_keeps_the_earlier_callback_failure as fn()),
            ("lifecycle_recovery::release_destroys_later_envelopes_after_first_retirement_failure", lifecycle_recovery::release_destroys_later_envelopes_after_first_retirement_failure as fn()),
            ("lifecycle_recovery::subscription_retirement_during_unwind_destroys_its_envelope", lifecycle_recovery::subscription_retirement_during_unwind_destroys_its_envelope as fn()),
            ("lifecycle_recovery::source_retirement_during_unwind_destroys_its_envelopes", lifecycle_recovery::source_retirement_during_unwind_destroys_its_envelopes as fn()),
            ("lifecycle_recovery::caught_failure_destroys_rejected_lifecycle_callback", lifecycle_recovery::caught_failure_destroys_rejected_lifecycle_callback as fn()),
            ("lifecycle_recovery::live_source_rejection_during_unwind_destroys_captures", lifecycle_recovery::live_source_rejection_during_unwind_destroys_captures as fn()),
            ("lifecycle_recovery::dead_source_rejection_during_unwind_destroys_captures", lifecycle_recovery::dead_source_rejection_during_unwind_destroys_captures as fn()),
            ("lifecycle_recovery::caught_failure_protects_nested_pending_subscription_retirement", lifecycle_recovery::caught_failure_protects_nested_pending_subscription_retirement as fn()),
            ("lifecycle_recovery::successful_lifecycle_cancellation_retires_captures_and_keeps_fifo", lifecycle_recovery::successful_lifecycle_cancellation_retires_captures_and_keeps_fifo as fn()),
            ("lifecycle_recovery::preserving_close_destroys_rejections_during_and_after_it", lifecycle_recovery::preserving_close_destroys_rejections_during_and_after_it as fn()),
            ("build_payload_recovery::aggregate_build_payload_is_dropped_before_recovery", lifecycle_panic_containment::build_payload_recovery::aggregate_build_payload_is_dropped_before_recovery as fn()),
            ("build_payload_recovery::recovery_reporting_preserves_original_attribution", lifecycle_panic_containment::build_payload_recovery::recovery_reporting_preserves_original_attribution as fn()),
            ("build_payload_recovery::original_and_reporting_payloads_are_dropped_independently", lifecycle_panic_containment::build_payload_recovery::original_and_reporting_payloads_are_dropped_independently as fn()),
            ("build_payload_recovery::recovery_factory_failure_keeps_its_authority_after_opaque_build_failure", lifecycle_panic_containment::build_payload_recovery::recovery_factory_failure_keeps_its_authority_after_opaque_build_failure as fn()),
            ("build_payload_recovery::staged_lifecycle_attribution_survives_reporting_failure", lifecycle_panic_containment::build_payload_recovery::staged_lifecycle_attribution_survives_reporting_failure as fn()),
            ("observer_recovery::emission_drops_its_payload", lifecycle_panic_containment::observer_recovery::emission_drops_its_payload as fn()),
            ("observer_recovery::emission_destroys_failed_capture_envelope", lifecycle_panic_containment::observer_recovery::emission_destroys_failed_capture_envelope as fn()),
            ("observer_recovery::emission_drops_competing_payload_and_its_captures", lifecycle_panic_containment::observer_recovery::emission_drops_competing_payload_and_its_captures as fn()),
            ("observer_recovery::emission_contains_reporting_failure", lifecycle_panic_containment::observer_recovery::emission_contains_reporting_failure as fn()),
            ("observer_recovery::emission_contains_all_opaque_obligations", lifecycle_panic_containment::observer_recovery::emission_contains_all_opaque_obligations as fn()),
            ("observer_recovery::detach_drops_its_payload", lifecycle_panic_containment::observer_recovery::detach_drops_its_payload as fn()),
            ("observer_recovery::detach_destroys_failed_capture_envelope", lifecycle_panic_containment::observer_recovery::detach_destroys_failed_capture_envelope as fn()),
            ("observer_recovery::detach_contains_all_opaque_obligations", lifecycle_panic_containment::observer_recovery::detach_contains_all_opaque_obligations as fn()),
            ("observer_recovery::replacement_preserves_its_new_observer_after_detach_failure", lifecycle_panic_containment::observer_recovery::replacement_preserves_its_new_observer_after_detach_failure as fn()),
        ],
    );
}

#[test]
fn element_lifecycle_and_dependency_matrix() {
    run_table(
        "element_lifecycle_and_dependency_matrix",
        &[
            ("lifecycle_tests::test_stateful_element_multiple_deactivate_activate_cycles", lifecycle_tests::test_stateful_element_multiple_deactivate_activate_cycles as fn()),
            ("stateless_stateful_tests::an_update_before_the_first_build_creates_the_state_from_the_newest_view", stateless_stateful_tests::an_update_before_the_first_build_creates_the_state_from_the_newest_view as fn()),
            ("stateless_stateful_tests::a_retry_after_a_failed_init_state_creates_the_state_from_the_newest_view", stateless_stateful_tests::a_retry_after_a_failed_init_state_creates_the_state_from_the_newest_view as fn()),
            ("stateless_stateful_tests::apply_view_runs_once_per_changed_configuration_before_the_build", stateless_stateful_tests::apply_view_runs_once_per_changed_configuration_before_the_build as fn()),
            ("stateless_stateful_tests::stateful_activate_and_deactivate_require_completed_init_state", stateless_stateful_tests::stateful_activate_and_deactivate_require_completed_init_state as fn()),
            ("notifications::dispatch_notification_calls_handler_and_stops_on_true", notifications::dispatch_notification_calls_handler_and_stops_on_true as fn()),
            ("ancestor_finders::find_ancestor_view_returns_nearest_match", ancestor_finders::find_ancestor_view_returns_nearest_match as fn()),
            ("inherited_dependency::inherited_update_notifies_dependents", inherited_dependency::inherited_update_notifies_dependents as fn()),
            ("inherited_dependency::missing_inherited_reads_refresh_lifecycle_and_survive_build_recovery", inherited_dependency::missing_inherited_reads_refresh_lifecycle_and_survive_build_recovery),
            ("inherited_dependency::unmounted_dependent_is_removed_from_provider_before_next_notification", inherited_dependency::unmounted_dependent_is_removed_from_provider_before_next_notification as fn()),
            ("inherited_dependency::a_provider_with_many_dependents_keeps_exactly_the_mounted_ones", inherited_dependency::a_provider_with_many_dependents_keeps_exactly_the_mounted_ones as fn()),
            ("inherited_dependency::dependents_that_come_after_others_left_follow_the_ones_that_stayed", inherited_dependency::dependents_that_come_after_others_left_follow_the_ones_that_stayed as fn()),
            ("inherited_dependency::a_failing_frame_request_while_a_provider_notifies_keeps_its_subtree", inherited_dependency::a_failing_frame_request_while_a_provider_notifies_keeps_its_subtree),
            ("provided_values::provided_value_change_notifies_like_inherited_element", provided_values::provided_value_change_notifies_like_inherited_element as fn()),
            ("provided_values::provided_value_follows_a_moved_subtree", provided_values::provided_value_follows_a_moved_subtree),
            ("provided_values::provided_value_unmount_releases_dependents", provided_values::provided_value_unmount_releases_dependents),
            ("provided_values::provided_set_change_rescopes_the_subtree", provided_values::provided_set_change_rescopes_the_subtree),
            ("provided_values::readers_of_a_gone_type_wake_in_child_order", provided_values::readers_of_a_gone_type_wake_in_child_order),
            ("provided_values::a_provider_any_number_of_providers_up_is_found_and_the_nearest_shadows_it", provided_values::a_provider_any_number_of_providers_up_is_found_and_the_nearest_shadows_it),
            ("provided_values::a_subtree_moved_to_another_depth_reads_its_new_ancestry", provided_values::a_subtree_moved_to_another_depth_reads_its_new_ancestry),
            ("provided_values::a_provide_panic_is_recorded_and_keeps_the_frame", provided_values::a_provide_panic_is_recorded_and_keeps_the_frame),
            ("provided_values::a_replaced_value_that_panics_in_drop_keeps_its_notification", provided_values::a_replaced_value_that_panics_in_drop_keeps_its_notification),
            ("provided_values::a_signal_read_in_provide_republishes_on_write", provided_values::a_signal_read_in_provide_republishes_on_write),
            ("provided_values::a_type_published_twice_keeps_the_last", provided_values::a_type_published_twice_keeps_the_last),
            ("provided_values::a_failure_after_provide_ends_the_build_phase", provided_values::a_failure_after_provide_ends_the_build_phase),
            ("provided_values::a_reader_activated_again_runs_did_change_dependencies", provided_values::a_reader_activated_again_runs_did_change_dependencies),
            ("provided_values::a_reader_woken_while_inactive_builds_when_it_is_activated", provided_values::a_reader_woken_while_inactive_builds_when_it_is_activated),
            ("provided_values::a_scope_refresh_wakes_the_readers_that_looked_a_provider_up", provided_values::a_scope_refresh_wakes_the_readers_that_looked_a_provider_up),
            ("provided_values::a_provide_change_builds_its_dependents_after_the_siblings_its_reconcile_queued", provided_values::a_provide_change_builds_its_dependents_after_the_siblings_its_reconcile_queued),
            ("provided_values::the_first_provide_of_an_element_mints_its_source_in_the_armed_build", provided_values::the_first_provide_of_an_element_mints_its_source_in_the_armed_build),
            ("provided_values::a_lookup_in_apply_view_stands_until_its_reader_is_deactivated", provided_values::a_lookup_in_apply_view_stands_until_its_reader_is_deactivated),
            ("provided_values::a_lookup_that_reads_no_field_is_woken_when_what_it_finds_moves", provided_values::a_lookup_that_reads_no_field_is_woken_when_what_it_finds_moves),
            ("build_owner_tests::build_owners_have_isolated_focus_managers", build_owner_tests::build_owners_have_isolated_focus_managers as fn()),
            ("build_owner_tests::test_build_scope_processes_in_depth_order", build_owner_tests::test_build_scope_processes_in_depth_order as fn()),
            ("build_owner_tests::clean_binding_frames_report_no_builds", build_owner_tests::clean_binding_frames_report_no_builds as fn()),
            ("build_owner_tests::dropping_an_owner_with_an_observer_detaches_it_once", build_owner_tests::dropping_an_owner_with_an_observer_detaches_it_once as fn()),
            ("recorder::a_recorder_records_each_lifecycle_call_and_runs_its_hooks", recorder::a_recorder_records_each_lifecycle_call_and_runs_its_hooks as fn()),
            ("recorder::an_updated_recorder_records_into_the_new_recording_with_the_new_hooks", recorder::an_updated_recorder_records_into_the_new_recording_with_the_new_hooks),
        ],
    );
}

#[test]
fn close_guard_matrix() {
    run_table(
        "close_guard_matrix",
        &[
            (
                "lifecycle_tests::releasing_the_last_hold_queues_one_close",
                lifecycle_tests::releasing_the_last_hold_queues_one_close as fn(),
            ),
            (
                "lifecycle_tests::a_repeated_request_records_one_close",
                lifecycle_tests::a_repeated_request_records_one_close as fn(),
            ),
            (
                "lifecycle_tests::a_hold_and_a_decision_refuse_by_reason",
                lifecycle_tests::a_hold_and_a_decision_refuse_by_reason as fn(),
            ),
            (
                "lifecycle_tests::a_recorded_close_runs_when_the_last_hold_goes_unless_kept_open",
                lifecycle_tests::a_recorded_close_runs_when_the_last_hold_goes_unless_kept_open
                    as fn(),
            ),
            (
                "lifecycle_tests::a_cancelled_logoff_withdraws_only_the_session_entry",
                lifecycle_tests::a_cancelled_logoff_withdraws_only_the_session_entry as fn(),
            ),
            (
                "lifecycle_tests::an_undelivered_signal_keeps_the_due_close",
                lifecycle_tests::an_undelivered_signal_keeps_the_due_close as fn(),
            ),
            (
                "lifecycle_tests::a_change_recorded_under_a_hold_wakes_on_the_owner_turn",
                lifecycle_tests::a_change_recorded_under_a_hold_wakes_on_the_owner_turn as fn(),
            ),
            (
                "lifecycle_tests::a_change_taken_across_the_release_wakes_on_the_owner_turn",
                lifecycle_tests::a_change_taken_across_the_release_wakes_on_the_owner_turn
                    as fn(),
            ),
            (
                "lifecycle_tests::discarding_a_recorded_close_makes_it_due",
                lifecycle_tests::discarding_a_recorded_close_makes_it_due as fn(),
            ),
            (
                "lifecycle_tests::a_window_close_outranks_a_recorded_quit",
                lifecycle_tests::a_window_close_outranks_a_recorded_quit as fn(),
            ),
            (
                "lifecycle_tests::an_owners_close_is_a_record_apart_from_a_quit",
                lifecycle_tests::an_owners_close_is_a_record_apart_from_a_quit as fn(),
            ),
            (
                "lifecycle_tests::an_older_resolution_leaves_a_newer_record",
                lifecycle_tests::an_older_resolution_leaves_a_newer_record as fn(),
            ),
        ],
    );
}

#[test]
fn signal_read_and_write_matrix() {
    if signal_reads::run_released_loan_child() {
        return;
    }
    run_table(
        "signal_read_and_write_matrix",
        &[
            (
                "signal_reads::explicit_release_allows_destructor_reentry_and_slot_reuse",
                signal_reads::explicit_release_allows_destructor_reentry_and_slot_reuse as fn(),
            ),
            (
                "signal_reads::owner_release_commits_the_batch_before_the_first_destructor_failure",
                signal_reads::owner_release_commits_the_batch_before_the_first_destructor_failure,
            ),
            (
                "signal_reads::owner_release_refuses_signals_its_destructors_reintroduce",
                signal_reads::owner_release_refuses_signals_its_destructors_reintroduce,
            ),
            (
                "signal_reads::owner_release_bounds_a_destructor_that_always_recreates_itself",
                signal_reads::owner_release_bounds_a_destructor_that_always_recreates_itself,
            ),
            (
                "signal_reads::a_panicking_refusal_diagnostic_cannot_unwind_into_a_retained_value",
                signal_reads::a_panicking_refusal_diagnostic_cannot_unwind_into_a_retained_value,
            ),
            (
                "signal_reads::release_during_unwind_preserves_the_primary_failure",
                signal_reads::release_during_unwind_preserves_the_primary_failure,
            ),
            (
                "signal_reads::released_update_reports_ordinary_retirement_failure",
                signal_reads::released_update_reports_ordinary_retirement_failure as fn(),
            ),
            (
                "signal_reads::released_read_reports_ordinary_retirement_failure",
                signal_reads::released_read_reports_ordinary_retirement_failure as fn(),
            ),
            (
                "signal_reads::released_update_destroys_its_value_before_resuming_failure",
                signal_reads::released_update_destroys_its_value_before_resuming_failure as fn(),
            ),
            (
                "signal_reads::released_read_destroys_its_value_before_resuming_failure",
                signal_reads::released_read_destroys_its_value_before_resuming_failure as fn(),
            ),
            (
                "signal_reads::released_update_runs_nested_release_obligations",
                signal_reads::released_update_runs_nested_release_obligations as fn(),
            ),
            (
                "signal_reads::released_read_runs_nested_release_obligations",
                signal_reads::released_read_runs_nested_release_obligations as fn(),
            ),
            (
                "signal_reads::a_read_in_build_subscribes_through_the_production_context",
                signal_reads::a_read_in_build_subscribes_through_the_production_context as fn(),
            ),
            (
                "signal_reads::changing_read_sets_preserves_peer_rebuild_order",
                signal_reads::changing_read_sets_preserves_peer_rebuild_order as fn(),
            ),
            (
                "signal_reads::a_partially_committed_panicking_update_rebuilds_its_mounted_reader",
                signal_reads::a_partially_committed_panicking_update_rebuilds_its_mounted_reader
                    as fn(),
            ),
            (
                "signal_reads::a_field_write_wakes_the_readers_of_that_field_alone",
                signal_reads::a_field_write_wakes_the_readers_of_that_field_alone as fn(),
            ),
            (
                "signal_reads::a_model_read_depends_on_the_fields_it_asked_for",
                signal_reads::a_model_read_depends_on_the_fields_it_asked_for as fn(),
            ),
            (
                "signal_reads::a_read_inside_a_read_of_one_model_succeeds_and_a_write_inside_it_is_refused",
                signal_reads::a_read_inside_a_read_of_one_model_succeeds_and_a_write_inside_it_is_refused
                    as fn(),
            ),
            (
                "signal_reads::a_tracked_update_that_panics_marks_the_fields_it_borrowed",
                signal_reads::a_tracked_update_that_panics_marks_the_fields_it_borrowed as fn(),
            ),
            (
                "signal_reads::a_field_and_a_read_signal_compare_by_slot_and_field",
                signal_reads::a_field_and_a_read_signal_compare_by_slot_and_field as fn(),
            ),
            (
                "signal_reads::an_uncompared_field_counts_as_changed_in_every_comparison",
                signal_reads::an_uncompared_field_counts_as_changed_in_every_comparison as fn(),
            ),
            (
                "signal_reads::a_field_less_visible_than_its_struct_has_its_constant_alone",
                signal_reads::a_field_less_visible_than_its_struct_has_its_constant_alone as fn(),
            ),
            (
                "signal_reads::a_field_named_as_a_method_of_its_model_has_its_constant_alone",
                signal_reads::a_field_named_as_a_method_of_its_model_has_its_constant_alone
                    as fn(),
            ),
            (
                "signal_reads::a_field_write_no_reader_names_asks_for_no_frame",
                signal_reads::a_field_write_no_reader_names_asks_for_no_frame as fn(),
            ),
            (
                "signal_reads::a_field_whose_last_reader_left_costs_one_frame_and_then_none",
                signal_reads::a_field_whose_last_reader_left_costs_one_frame_and_then_none
                    as fn(),
            ),
            (
                "signal_reads::a_write_nobody_reads_asks_for_no_frame",
                signal_reads::a_write_nobody_reads_asks_for_no_frame as fn(),
            ),
            (
                "signal_reads::a_write_after_the_last_reader_left_asks_for_no_frame",
                signal_reads::a_write_after_the_last_reader_left_asks_for_no_frame as fn(),
            ),
            (
                "signal_reads::a_pending_mark_is_pending_build_work",
                signal_reads::a_pending_mark_is_pending_build_work as fn(),
            ),
            (
                "signal_reads::a_signals_readers_build_ahead_of_the_inbox_ids_of_their_absorb",
                signal_reads::a_signals_readers_build_ahead_of_the_inbox_ids_of_their_absorb
                    as fn(),
            ),
            (
                "signal_reads::the_readers_of_two_sources_build_in_the_order_the_sources_were_marked",
                signal_reads::the_readers_of_two_sources_build_in_the_order_the_sources_were_marked
                    as fn(),
            ),
            (
                "signal_reads::a_write_before_a_frame_request_that_panics_is_built_by_the_next_frame",
                signal_reads::a_write_before_a_frame_request_that_panics_is_built_by_the_next_frame
                    as fn(),
            ),
            (
                "signal_reads::a_signal_read_in_a_lifecycle_hook_subscribes_nothing",
                signal_reads::a_signal_read_in_a_lifecycle_hook_subscribes_nothing as fn(),
            ),
            (
                "signal_reads::a_write_between_a_read_and_the_next_pop_wakes_the_reader",
                signal_reads::a_write_between_a_read_and_the_next_pop_wakes_the_reader as fn(),
            ),
            (
                "writer_source::writer_source_from_init_state_writes_and_rebuilds_the_reader",
                writer_source::writer_source_from_init_state_writes_and_rebuilds_the_reader
                    as fn(),
            ),
        ],
    );
}

// Keys and stream builders carry no thread bound (ADR-0323 §4).
#[path = "owner_local.rs"]
mod owner_local;
