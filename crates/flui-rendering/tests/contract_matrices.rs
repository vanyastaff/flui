//! Table-driven contract matrices: one test per capability family, one row per case.

// Layout failure matrix: poisoning after bounded retries, recovery on fresh
/// invalidation, transient failures, re-entrant cycles, panic containment,
/// dirty-root preservation, cross-protocol children and invalid geometry.
#[test]
fn layout_failure_matrix() {
    let cases: &[(&str, fn())] = &[
        ("layout_poison::permanent_structural_failure_is_poisoned_after_bounded_retries", crate::layout_poison::permanent_structural_failure_is_poisoned_after_bounded_retries),
        ("layout_poison::fresh_invalidation_lifts_poison_and_layout_recovers", crate::layout_poison::fresh_invalidation_lifts_poison_and_layout_recovers),
        ("layout_poison::a_reassemble_lifts_poison_and_layout_recovers", crate::layout_poison::a_reassemble_lifts_poison_and_layout_recovers),
        ("layout_poison::a_child_inserted_under_a_poisoned_node_lifts_its_poison", crate::layout_poison::a_child_inserted_under_a_poisoned_node_lifts_its_poison),
        ("layout_poison::a_reassemble_reaches_every_node_when_a_wake_or_a_hook_panics", crate::layout_poison::a_reassemble_reaches_every_node_when_a_wake_or_a_hook_panics),
        ("layout_poison::single_transient_failure_does_not_poison", crate::layout_poison::single_transient_failure_does_not_poison),
        ("layout_poison::a_poisoned_leaf_stands_in_with_its_last_committed_size_not_zero", crate::layout_poison::a_poisoned_leaf_stands_in_with_its_last_committed_size_not_zero),
        ("layout_poison::a_recovery_below_a_relayout_boundary_lays_out_the_degraded_nodes_above_it", crate::layout_poison::a_recovery_below_a_relayout_boundary_lays_out_the_degraded_nodes_above_it),
        ("layout_poison::a_recovery_beside_a_child_that_still_fails_settles", crate::layout_poison::a_recovery_beside_a_child_that_still_fails_settles),
        ("layout_poison::a_walk_that_recovers_nothing_marks_nothing_above_its_root", crate::layout_poison::a_walk_that_recovers_nothing_marks_nothing_above_its_root),
        ("layout_poison::a_failed_layout_is_not_served_from_the_one_before_it", crate::layout_poison::a_failed_layout_is_not_served_from_the_one_before_it),
        ("layout_poison::a_degraded_node_that_loses_its_children_is_healthy_again", crate::layout_poison::a_degraded_node_that_loses_its_children_is_healthy_again),
        ("layout_poison::an_unsettled_parent_is_neither_hit_nor_published_until_it_settles", crate::layout_poison::an_unsettled_parent_is_neither_hit_nor_published_until_it_settles),
        ("layout_poison::a_failed_dirty_root_keeps_the_rest_of_its_batch", crate::layout_poison::a_failed_dirty_root_keeps_the_rest_of_its_batch),
        ("layout_poison::constraints_no_size_satisfies_are_refused_in_the_parents_name", crate::layout_poison::constraints_no_size_satisfies_are_refused_in_the_parents_name),
        ("layout_poison::an_answer_over_a_stand_in_is_asked_again_once_the_child_is_repaired", crate::layout_poison::an_answer_over_a_stand_in_is_asked_again_once_the_child_is_repaired),
        ("layout_cycle_guard::callback_reentry_poisons_structural_cycle", crate::layout_cycle_guard::callback_reentry_poisons_structural_cycle),
        ("layout_cycle_guard::drop_guard_clears_id_on_perform_layout_panic", crate::layout_cycle_guard::drop_guard_clears_id_on_perform_layout_panic),
        ("layout_dirty_root::descendant_err_preserves_parent_needs_layout", crate::layout_dirty_root::descendant_err_preserves_parent_needs_layout),
        ("cross_protocol_layout::cross_protocol_layout_sliver_child_on_box_child_returns_zero_and_poisons", crate::cross_protocol_layout::cross_protocol_layout_sliver_child_on_box_child_returns_zero_and_poisons),
        ("sliver_geometry_validation::sliver_leaf_layout_rejects_invalid_geometry_before_state_commit", crate::sliver_geometry_validation::sliver_leaf_layout_rejects_invalid_geometry_before_state_commit),
    ];
    for &(name, case) in cases {
        if let Err(payload) = std::panic::catch_unwind(case) {
            eprintln!("matrix case `{name}` failed");
            std::panic::resume_unwind(payload);
        }
    }
}

/// Frame failure matrix: paint refuses to start with layout pending, a panicking
/// effect descriptor fills its node once and leaves the next node nothing, a run reads a frame that unwound as empty, a pass that
/// unwound keeps a real repaint.
#[test]
fn frame_failure_matrix() {
    let cases: &[(&str, fn())] = &[
        ("paint_before_layout::run_paint_refuses_to_start_with_layout_work_pending", crate::paint_before_layout::run_paint_refuses_to_start_with_layout_work_pending),
        ("effect_descriptor_poison::a_panicking_descriptor_under_a_repaint_fills_its_box_once", crate::effect_descriptor_poison::a_panicking_descriptor_under_a_repaint_fills_its_box_once),
        ("effect_descriptor_poison::a_clipper_that_panics_leaves_no_effect_to_the_next_node", crate::effect_descriptor_poison::a_clipper_that_panics_leaves_no_effect_to_the_next_node),
        ("effect_descriptor_poison::a_frame_that_unwinds_reads_as_a_frame_that_painted_nothing", crate::effect_descriptor_poison::a_frame_that_unwinds_reads_as_a_frame_that_painted_nothing),
        ("retained_boundary_layers::a_pass_that_unwinds_does_not_downgrade_a_real_repaint_to_an_update", crate::retained_boundary_layers::a_pass_that_unwinds_does_not_downgrade_a_real_repaint_to_an_update),
    ];
    for &(name, case) in cases {
        if let Err(payload) = std::panic::catch_unwind(case) {
            eprintln!("matrix case `{name}` failed");
            std::panic::resume_unwind(payload);
        }
    }
}

// Lifecycle matrix: attach, dispose eviction, churn generations, structural
/// invalidation.
#[test]
fn lifecycle_matrix() {
    let cases: &[(&str, fn())] = &[
        ("subtree cleanup withdraws all selected handles before user code", crate::attach_detach_lifecycle::subtree_cleanup_withdraws_all_selected_handles_before_user_code),
        ("local drain failure preserves its phase tail and next frame", crate::attach_detach_lifecycle::local_drain_failure_preserves_the_phase_tail_and_next_frame),
        ("owner release withdraws peer handles before user Drop", crate::attach_detach_lifecycle::owner_release_withdraws_peer_handles_before_user_drop),
        ("local marks survive a failed wake and coalesce", crate::attach_detach_lifecycle::local_marks_survive_a_failed_wake_and_coalesce),
        ("local marks wait for a hook and end with the attachment", crate::attach_detach_lifecycle::local_marks_wait_for_a_hook_and_end_with_the_attachment),
        ("a slot bound again delivers only its own marks", crate::attach_detach_lifecycle::a_slot_bound_again_delivers_only_its_own_marks),
        ("attach_detach_lifecycle::insert_fires_exactly_one_attach_with_a_handle_bound_to_the_new_id", crate::attach_detach_lifecycle::insert_fires_exactly_one_attach_with_a_handle_bound_to_the_new_id),
        ("attach_detach_lifecycle::a_layout_mark_during_paint_is_diagnosed", crate::attach_detach_lifecycle::a_layout_mark_during_paint_is_diagnosed),
        ("attach_detach_lifecycle::a_relocated_subtree_takes_its_new_depth", crate::attach_detach_lifecycle::a_relocated_subtree_takes_its_new_depth),
        ("dispose_eviction::removing_a_subtree_evicts_its_dirty_entries", crate::dispose_eviction::removing_a_subtree_evicts_its_dirty_entries),
        ("dispose_eviction::render_tree_retirement_preserves_independent_envelopes", crate::dispose_eviction::render_tree_retirement_preserves_independent_envelopes),
        ("dispose_eviction::an_exhausted_render_slot_retires_and_its_last_id_never_resolves_again", crate::dispose_eviction::an_exhausted_render_slot_retires_and_its_last_id_never_resolves_again),
        ("dispose_eviction::a_clear_whose_destructor_panics_leaves_every_old_id_stale", crate::dispose_eviction::a_clear_whose_destructor_panics_leaves_every_old_id_stale),
        ("dispose_eviction::a_destructor_that_panics_during_removal_still_commits_the_owner", crate::dispose_eviction::a_destructor_that_panics_during_removal_still_commits_the_owner),
        ("pipeline_scenarios::repeated_churn_cycles_stay_clean_and_generations_protect_every_round", crate::pipeline_scenarios::repeated_churn_cycles_stay_clean_and_generations_protect_every_round),
        ("structural_invalidation::pure_reorder_marks_layout_only", crate::structural_invalidation::pure_reorder_marks_layout_only),
    ];
    for &(name, case) in cases {
        if let Err(payload) = std::panic::catch_unwind(|| {
            flui_foundation::testing::child::part(name, case);
        }) {
            eprintln!("matrix case `{name}` failed");
            std::panic::resume_unwind(payload);
        }
    }
}

// Semantics assembly matrix: clipping, exclusion, explicit child nodes, merge
/// boundaries and identity stability under reorder.
#[test]
fn semantics_assembly_matrix() {
    let cases: &[(&str, fn())] = &[
        ("semantics_assembly::a_semantics_clip_drops_a_child_that_falls_entirely_outside_it", crate::semantics_assembly::a_semantics_clip_drops_a_child_that_falls_entirely_outside_it),
        ("semantics_assembly::an_identifier_names_the_node_its_configuration_forms_or_joins", crate::semantics_assembly::an_identifier_names_the_node_its_configuration_forms_or_joins),
        ("semantics_assembly::an_annotation_around_a_control_alone_names_the_controls_node", crate::semantics_assembly::an_annotation_around_a_control_alone_names_the_controls_node),
        ("semantics_assembly::a_change_below_a_named_control_keeps_the_annotation_on_its_node", crate::semantics_assembly::a_change_below_a_named_control_keeps_the_annotation_on_its_node),
        ("semantics_assembly::a_table_shape_the_role_drops_bounds_no_cell", crate::semantics_assembly::a_table_shape_the_role_drops_bounds_no_cell),
        ("semantics_assembly::describing_marked_subtrees_again_refuses_like_the_whole_tree", crate::semantics_assembly::describing_marked_subtrees_again_refuses_like_the_whole_tree),
        ("semantics_assembly::a_panicking_semantics_callback_leaves_the_phase", crate::semantics_assembly::a_panicking_semantics_callback_leaves_the_phase),
        ("semantics_assembly::a_failing_semantics_transition_keeps_it", crate::semantics_assembly::a_failing_semantics_transition_keeps_it),
        ("semantics_assembly::a_removed_root_empties_the_semantics_tree", crate::semantics_assembly::a_removed_root_empties_the_semantics_tree),
        ("semantics_assembly::a_run_keeps_its_identity_through_an_edit", crate::semantics_assembly::a_run_keeps_its_identity_through_an_edit),
        ("semantics_assembly::a_run_that_left_comes_back_as_a_new_one", crate::semantics_assembly::a_run_that_left_comes_back_as_a_new_one),
        ("semantics_assembly::a_field_that_left_gives_its_identities_back", crate::semantics_assembly::a_field_that_left_gives_its_identities_back),
        ("semantics_assembly::excludes_semantics_subtree_drops_descendant_content", crate::semantics_assembly::excludes_semantics_subtree_drops_descendant_content),
        ("semantics_assembly::explicit_child_nodes_forms_direct_contributors", crate::semantics_assembly::explicit_child_nodes_forms_direct_contributors),
        ("semantics_assembly::merge_semantics_boundary_collapses_plain_children_into_one_node", crate::semantics_assembly::merge_semantics_boundary_collapses_plain_children_into_one_node),
        ("semantics_assembly::nested_merge_semantics_keeps_its_own_node", crate::semantics_assembly::nested_merge_semantics_keeps_its_own_node),
        ("semantics_assembly::sibling_insert_and_reorder_preserve_existing_accessibility_ids", crate::semantics_assembly::sibling_insert_and_reorder_preserve_existing_accessibility_ids),
        ("semantics_assembly::a_handler_that_panics_as_it_is_replaced_leaves_the_next_pass_whole", crate::semantics_assembly::a_handler_that_panics_as_it_is_replaced_leaves_the_next_pass_whole),
        ("semantics_assembly::a_subscriber_reads_the_window_while_a_tree_defect_is_reported", crate::semantics_assembly::a_subscriber_reads_the_window_while_a_tree_defect_is_reported),
        ("semantics_assembly::a_custom_action_without_a_label_is_reported_on_the_node_it_forms", crate::semantics_assembly::a_custom_action_without_a_label_is_reported_on_the_node_it_forms),
        ("semantics_assembly::a_retiring_semantics_owner_leaves_its_findings_to_the_pipeline", crate::semantics_assembly::a_retiring_semantics_owner_leaves_its_findings_to_the_pipeline),
    ];
    for &(name, case) in cases {
        if let Err(payload) = std::panic::catch_unwind(case) {
            eprintln!("matrix case `{name}` failed");
            std::panic::resume_unwind(payload);
        }
    }
}

// Paint matrix: fragment snapshots, device pixel ratio, animated opacity and
/// retained boundary layers.
#[test]
fn paint_matrix() {
    let cases: &[(&str, fn())] = &[
        ("paint_fragment_snapshot::clip_rect_object_brackets_child_in_clip_layer", crate::paint_fragment_snapshot::clip_rect_object_brackets_child_in_clip_layer),
        ("paint_fragment_snapshot::a_picture_run_holds_one_render_objects_output", crate::paint_fragment_snapshot::a_picture_run_holds_one_render_objects_output),
        ("paint_fragment_snapshot::repaint_boundary_child_splits_into_rebased_offset_layer", crate::paint_fragment_snapshot::repaint_boundary_child_splits_into_rebased_offset_layer),
        ("paint_fragment_snapshot::children_painted_in_order_record_one_marker", crate::paint_fragment_snapshot::children_painted_in_order_record_one_marker),
        ("dpr_pipeline::paint_root_carries_the_dpr_scale_and_ops_stay_logical", crate::dpr_pipeline::paint_root_carries_the_dpr_scale_and_ops_stay_logical),
        ("dpr_pipeline::a_replaced_owner_keeps_the_cells_ratio", crate::dpr_pipeline::a_replaced_owner_keeps_the_cells_ratio),
        ("dpr_pipeline::an_installed_semantics_owner_takes_the_pipelines_ratio", crate::dpr_pipeline::an_installed_semantics_owner_takes_the_pipelines_ratio),
        ("animation_pipeline::animated_opacity_layer_follows_and_zero_alpha_skips", crate::animation_pipeline::animated_opacity_layer_follows_and_zero_alpha_skips),
        ("retained_boundary_layers::a_retained_frame_matches_what_a_full_repaint_produces", crate::retained_boundary_layers::a_retained_frame_matches_what_a_full_repaint_produces),
        ("retained_boundary_layers::an_alpha_change_updates_the_layer_without_repainting_the_subtree", crate::retained_boundary_layers::an_alpha_change_updates_the_layer_without_repainting_the_subtree),
        ("retained_boundary_layers::the_content_of_a_clean_boundary_is_not_repainted", crate::retained_boundary_layers::the_content_of_a_clean_boundary_is_not_repainted),
        ("retained_boundary_layers::a_boundary_removed_before_its_patch_applies_retires_every_node_under_it", crate::retained_boundary_layers::a_boundary_removed_before_its_patch_applies_retires_every_node_under_it),
        ("retained_boundary_layers::a_frame_without_a_root_forgets_the_scene_it_cannot_paint", crate::retained_boundary_layers::a_frame_without_a_root_forgets_the_scene_it_cannot_paint),
        ("paint_reach::a_clip_that_does_not_bound_the_children_hides_none_of_them", crate::paint_reach::a_clip_that_does_not_bound_the_children_hides_none_of_them),
        ("paint_reach::a_hidden_repaint_boundary_is_left_out_with_its_layer", crate::paint_reach::a_hidden_repaint_boundary_is_left_out_with_its_layer),
        ("paint_reach::a_strip_that_fills_a_clip_of_its_own_is_left_out", crate::paint_reach::a_strip_that_fills_a_clip_of_its_own_is_left_out),
        ("paint_reach::a_strip_that_rules_a_line_as_wide_on_any_screen_is_not_left_out", crate::paint_reach::a_strip_that_rules_a_line_as_wide_on_any_screen_is_not_left_out),
        ("paint_reach::a_change_inside_a_hidden_repaint_boundary_is_painted_by_the_parent", crate::paint_reach::a_change_inside_a_hidden_repaint_boundary_is_painted_by_the_parent),
        ("paint_reach::a_boundary_left_out_at_one_place_is_placed_at_another", crate::paint_reach::a_boundary_left_out_at_one_place_is_placed_at_another),
        ("paint_reach::a_row_whose_boundary_moved_its_ink_is_walked_again", crate::paint_reach::a_row_whose_boundary_moved_its_ink_is_walked_again),
        ("paint_reach::a_boundary_whose_ink_leaves_the_clip_is_left_out_by_the_next_frame", crate::paint_reach::a_boundary_whose_ink_leaves_the_clip_is_left_out_by_the_next_frame),
        ("paint_reach::a_boundary_that_changes_with_its_parent_is_placed_by_its_new_reach", crate::paint_reach::a_boundary_that_changes_with_its_parent_is_placed_by_its_new_reach),
        ("paint_reach::a_layer_update_under_a_hidden_child_shows_once_the_child_is_in_view", crate::paint_reach::a_layer_update_under_a_hidden_child_shows_once_the_child_is_in_view),
        ("paint_reach::a_layer_update_below_a_hidden_child_of_a_boundary_is_served_by_a_paint", crate::paint_reach::a_layer_update_below_a_hidden_child_of_a_boundary_is_served_by_a_paint),
        ("paint_reach::a_hidden_child_that_changes_is_painted_and_shown_only_if_it_reaches_the_clip", crate::paint_reach::a_hidden_child_that_changes_is_painted_and_shown_only_if_it_reaches_the_clip),
        ("paint_reach::a_scroll_brings_in_what_was_left_out_and_leaves_out_what_it_hides", crate::paint_reach::a_scroll_brings_in_what_was_left_out_and_leaves_out_what_it_hides),
        ("paint_reach::a_child_a_clip_hides_is_left_out_of_the_scene_and_of_the_next_paint", crate::paint_reach::a_child_a_clip_hides_is_left_out_of_the_scene_and_of_the_next_paint),
        ("measured_children::a_hidden_child_that_owes_a_paint_is_measured_and_not_drawn", crate::measured_children::a_hidden_child_that_owes_a_paint_is_measured_and_not_drawn),
        ("measured_children::a_child_no_measure_answers_for_is_measured_once", crate::measured_children::a_child_no_measure_answers_for_is_measured_once),
        ("measured_children::a_paint_that_panics_out_of_view_is_caught_once", crate::measured_children::a_paint_that_panics_out_of_view_is_caught_once),
        ("measured_children::a_box_around_a_boundary_that_leaves_the_scene_keeps_its_ink", crate::measured_children::a_box_around_a_boundary_that_leaves_the_scene_keeps_its_ink),
        ("measured_children::a_reach_too_far_to_keep_leaves_no_older_one", crate::measured_children::a_reach_too_far_to_keep_leaves_no_older_one),
        ("measured_children::a_child_painted_after_its_measure_shows_what_it_draws_now", crate::measured_children::a_child_painted_after_its_measure_shows_what_it_draws_now),
        ("measured_children::a_measure_no_bound_came_of_is_not_repeated_below", crate::measured_children::a_measure_no_bound_came_of_is_not_repeated_below),
        ("measured_children::a_hidden_child_is_measured_again_once_a_paint_could_bound_it", crate::measured_children::a_hidden_child_is_measured_again_once_a_paint_could_bound_it),
        ("measured_children::a_row_that_draws_only_around_the_window_is_left_out_of_it", crate::measured_children::a_row_that_draws_only_around_the_window_is_left_out_of_it),
        ("measured_children::a_row_that_reads_back_its_drawing_is_painted", crate::measured_children::a_row_that_reads_back_its_drawing_is_painted),
        ("measured_children::a_row_that_asks_where_its_drawing_is_is_measured_under_its_own_clip", crate::measured_children::a_row_that_asks_where_its_drawing_is_is_measured_under_its_own_clip),
        ("measured_children::a_hidden_row_keeps_the_order_it_paints_its_children_in", crate::measured_children::a_hidden_row_keeps_the_order_it_paints_its_children_in),
        ("measured_children::a_measure_follows_the_scopes_a_row_paints_in", crate::measured_children::a_measure_follows_the_scopes_a_row_paints_in),
        ("measured_children::a_row_a_track_moves_is_painted_wherever_it_is_laid_out", crate::measured_children::a_row_a_track_moves_is_painted_wherever_it_is_laid_out),
        ("measured_children::a_measure_stops_at_what_the_scene_reads", crate::measured_children::a_measure_stops_at_what_the_scene_reads),
        ("measured_children::a_measure_of_a_row_walks_only_its_changed_children", crate::measured_children::a_measure_of_a_row_walks_only_its_changed_children),
        ("measured_children::a_child_too_far_to_keep_is_not_measured_again", crate::measured_children::a_child_too_far_to_keep_is_not_measured_again),
        ("measured_children::a_pending_layer_update_is_measured_once", crate::measured_children::a_pending_layer_update_is_measured_once),
        ("measured_children::a_strip_that_places_its_ink_is_painted_when_a_measure_finds_out", crate::measured_children::a_strip_that_places_its_ink_is_painted_when_a_measure_finds_out),
        ("measured_children::a_canvas_a_painter_left_saved_is_not_the_next_ones", crate::measured_children::a_canvas_a_painter_left_saved_is_not_the_next_ones),
        ("measured_children::a_panic_only_a_measure_meets_is_nobodys", crate::measured_children::a_panic_only_a_measure_meets_is_nobodys),
        ("measured_children::a_poisoned_row_is_painted_not_measured", crate::measured_children::a_poisoned_row_is_painted_not_measured),
        ("measured_children::a_panic_after_a_run_that_was_read_back_is_reported", crate::measured_children::a_panic_after_a_run_that_was_read_back_is_reported),
        ("bounded_drawings::a_measure_takes_the_bound_of_a_drawing_and_does_not_run_it", crate::bounded_drawings::a_measure_takes_the_bound_of_a_drawing_and_does_not_run_it),
        ("bounded_drawings::what_a_bounded_drawing_reads_does_not_unbound_its_row", crate::bounded_drawings::what_a_bounded_drawing_reads_does_not_unbound_its_row),
        ("bounded_drawings::a_canvas_opened_after_a_bounded_drawing_counts_in_doubt", crate::bounded_drawings::a_canvas_opened_after_a_bounded_drawing_counts_in_doubt),
        ("bounded_drawings::a_bounded_drawing_that_panics_is_reported_once_however_often_it_hides", crate::bounded_drawings::a_bounded_drawing_that_panics_is_reported_once_however_often_it_hides),
        ("bounded_drawings::a_bound_of_a_row_that_panics_is_not_the_next_ones", crate::bounded_drawings::a_bound_of_a_row_that_panics_is_not_the_next_ones),
        #[cfg(debug_assertions)]
        ("bounded_drawings::a_bound_its_ink_leaves_fails_the_paint_of_its_row", crate::bounded_drawings::a_bound_its_ink_leaves_fails_the_paint_of_its_row),
        ("bounded_drawings::a_mended_strip_under_a_row_that_panics_is_painted_once_the_row_is", crate::bounded_drawings::a_mended_strip_under_a_row_that_panics_is_painted_once_the_row_is),
        ("bounded_drawings::a_bounded_painter_shapes_its_text_where_it_shows", crate::bounded_drawings::a_bounded_painter_shapes_its_text_where_it_shows),
        ("measured_children::a_hidden_row_with_an_invisible_child_is_measured", crate::measured_children::a_hidden_row_with_an_invisible_child_is_measured),
        ("measured_children::a_row_that_draws_by_where_it_is_is_painted_wherever_that_is", crate::measured_children::a_row_that_draws_by_where_it_is_is_painted_wherever_that_is),
        ("measured_children::a_reach_measured_among_siblings_is_forgotten_by_a_measure_as_an_only_child", crate::measured_children::a_reach_measured_among_siblings_is_forgotten_by_a_measure_as_an_only_child),
        ("hidden_blocks::a_row_measured_with_its_column_out_of_view_shows_when_it_is_back", crate::hidden_blocks::a_row_measured_with_its_column_out_of_view_shows_when_it_is_back),
        ("hidden_blocks::a_repaint_of_a_long_column_looks_at_the_rows_of_the_blocks_in_view", crate::hidden_blocks::a_repaint_of_a_long_column_looks_at_the_rows_of_the_blocks_in_view),
        ("hidden_blocks::a_row_that_changes_as_a_measure_of_its_column_panics_shows", crate::hidden_blocks::a_row_that_changes_as_a_measure_of_its_column_panics_shows),
        ("hidden_blocks::a_row_that_changed_while_it_was_not_painted_is_looked_at_when_it_is", crate::hidden_blocks::a_row_that_changed_while_it_was_not_painted_is_looked_at_when_it_is),
        ("hidden_blocks::a_row_a_new_pixel_ratio_brings_into_view_shows", crate::hidden_blocks::a_row_a_new_pixel_ratio_brings_into_view_shows),
        ("hidden_blocks::a_row_that_changed_places_before_a_failed_layout_shows", crate::hidden_blocks::a_row_that_changed_places_before_a_failed_layout_shows),
        ("hidden_blocks::a_column_that_stepped_over_its_rows_still_reaches_them", crate::hidden_blocks::a_column_that_stepped_over_its_rows_still_reaches_them),
        ("left_out_children::a_transform_that_shrinks_leaves_out_the_same_clean_child", crate::left_out_children::a_transform_that_shrinks_leaves_out_the_same_clean_child),
        ("left_out_children::between_clips_that_share_no_point_a_transform_shows_nothing", crate::left_out_children::between_clips_that_share_no_point_a_transform_shows_nothing),
        ("left_out_children::a_child_that_holds_an_empty_boundary_below_a_transform_stays", crate::left_out_children::a_child_that_holds_an_empty_boundary_below_a_transform_stays),
        ("left_out_children::a_child_taken_out_at_one_place_leaves_no_count_behind", crate::left_out_children::a_child_taken_out_at_one_place_leaves_no_count_behind),
        ("left_out_children::a_boundary_reaches_as_far_as_what_shows_of_it", crate::left_out_children::a_boundary_reaches_as_far_as_what_shows_of_it),
        ("left_out_children::what_a_row_recorded_for_no_scene_drops_with_the_pipeline_free", crate::left_out_children::what_a_row_recorded_for_no_scene_drops_with_the_pipeline_free),
        ("left_out_boundaries::an_opacity_in_view_is_patched_beside_a_left_out_boundary", crate::left_out_boundaries::an_opacity_in_view_is_patched_beside_a_left_out_boundary),
        ("left_out_boundaries::a_boundary_served_alone_and_then_hidden_takes_what_it_slots_along", crate::left_out_boundaries::a_boundary_served_alone_and_then_hidden_takes_what_it_slots_along),
        ("left_out_boundaries::a_boundary_moved_out_of_a_removed_one_to_where_it_is_hidden_leaves_the_scene", crate::left_out_boundaries::a_boundary_moved_out_of_a_removed_one_to_where_it_is_hidden_leaves_the_scene),
        ("left_out_boundaries::a_boundary_removed_between_a_pass_and_its_scene_retires_what_the_scene_holds", crate::left_out_boundaries::a_boundary_removed_between_a_pass_and_its_scene_retires_what_the_scene_holds),
        ("left_out_boundaries::a_boundary_marked_below_one_that_moves_is_painted_where_it_lands", crate::left_out_boundaries::a_boundary_marked_below_one_that_moves_is_painted_where_it_lands),
        ("left_out_boundaries::boundaries_that_trade_places_out_of_view_stand_nowhere", crate::left_out_boundaries::boundaries_that_trade_places_out_of_view_stand_nowhere),
        ("left_out_boundaries::a_boundary_marked_before_it_came_up_is_painted_before_those_below_it", crate::left_out_boundaries::a_boundary_marked_before_it_came_up_is_painted_before_those_below_it),
        ("paint_reach::a_layout_that_fails_below_a_hidden_child_still_owes_its_paint", crate::paint_reach::a_layout_that_fails_below_a_hidden_child_still_owes_its_paint),
        ("paint_reach::a_hidden_child_stays_under_a_scope_that_pins_or_moves_it", crate::paint_reach::a_hidden_child_stays_under_a_scope_that_pins_or_moves_it),
        ("paint_reach::a_hidden_group_stays_while_a_child_of_it_is_not_laid_out", crate::paint_reach::a_hidden_group_stays_while_a_child_of_it_is_not_laid_out),
        ("paint_reach::a_hidden_child_a_layout_grew_is_painted_again", crate::paint_reach::a_hidden_child_a_layout_grew_is_painted_again),
        ("paint_reach::a_boundary_below_a_refused_patch_is_placed_by_the_reach_it_has", crate::paint_reach::a_boundary_below_a_refused_patch_is_placed_by_the_reach_it_has),
        ("paint_reach::a_parent_under_no_clip_seals_no_run_for_a_child", crate::paint_reach::a_parent_under_no_clip_seals_no_run_for_a_child),
        ("paint_reach::a_paint_that_unwinds_forgets_every_reach", crate::paint_reach::a_paint_that_unwinds_forgets_every_reach),
        ("paint_reach::a_pixel_ratio_change_forgets_the_reaches_of_the_old_recordings", crate::paint_reach::a_pixel_ratio_change_forgets_the_reaches_of_the_old_recordings),
        ("paint_reach::a_clip_hides_what_is_a_unit_past_it_at_every_pixel_ratio", crate::paint_reach::a_clip_hides_what_is_a_unit_past_it_at_every_pixel_ratio),
        ("paint_reach::a_child_left_out_at_one_place_is_painted_with_its_effect_at_another", crate::paint_reach::a_child_left_out_at_one_place_is_painted_with_its_effect_at_another),
        ("paint_reach::an_effect_update_is_served_for_a_child_also_left_out_elsewhere", crate::paint_reach::an_effect_update_is_served_for_a_child_also_left_out_elsewhere),
        ("paint_reach::a_child_that_replaces_the_canvas_transform_is_never_left_out", crate::paint_reach::a_child_that_replaces_the_canvas_transform_is_never_left_out),
        ("paint_reach::a_hidden_child_the_scene_reads_besides_its_pixels_stays_in_it", crate::paint_reach::a_hidden_child_the_scene_reads_besides_its_pixels_stays_in_it),
        ("paint_reach::a_reach_kept_among_siblings_is_forgotten_by_a_paint_as_an_only_child", crate::paint_reach::a_reach_kept_among_siblings_is_forgotten_by_a_paint_as_an_only_child),
        ("paint_reach::only_a_parent_of_several_children_leaves_one_out", crate::paint_reach::only_a_parent_of_several_children_leaves_one_out),
        ("paint_reach::a_child_under_its_own_transform_is_not_hidden_by_where_it_was_laid_out", crate::paint_reach::a_child_under_its_own_transform_is_not_hidden_by_where_it_was_laid_out),
        ("paint_reach::a_clip_hides_through_a_group_that_keeps_the_reach_of_what_it_skipped", crate::paint_reach::a_clip_hides_through_a_group_that_keeps_the_reach_of_what_it_skipped),
        ("paint_reach::a_clipped_subtree_reaches_as_far_as_its_clip", crate::paint_reach::a_clipped_subtree_reaches_as_far_as_its_clip),
        ("paint_reach::a_hidden_row_that_holds_a_repaint_boundary_is_left_out_whole", crate::paint_reach::a_hidden_row_that_holds_a_repaint_boundary_is_left_out_whole),
        ("paint_reach::a_clip_hides_only_what_is_painted_inside_it", crate::paint_reach::a_clip_hides_only_what_is_painted_inside_it),
        ("paint_reach::a_rounded_clip_hides_what_is_outside_it_unless_it_clips_nothing", crate::paint_reach::a_rounded_clip_hides_what_is_outside_it_unless_it_clips_nothing),
        ("paint_reach::a_transform_effect_that_comes_or_goes_cuts_the_runs_below_it_again", crate::paint_reach::a_transform_effect_that_comes_or_goes_cuts_the_runs_below_it_again),
        ("paint_reach::a_clip_that_is_an_effect_leaves_no_child_out", crate::paint_reach::a_clip_that_is_an_effect_leaves_no_child_out),
        ("paint_reach::a_map_above_a_clip_changes_none_of_the_children_it_hides", crate::paint_reach::a_map_above_a_clip_changes_none_of_the_children_it_hides),
        ("retained_boundary_layers::a_removed_root_takes_its_scene_with_it", crate::retained_boundary_layers::a_removed_root_takes_its_scene_with_it),
        ("retained_boundary_layers::a_removed_root_retires_the_scene_a_pass_that_unwound_left_unrecorded", crate::retained_boundary_layers::a_removed_root_retires_the_scene_a_pass_that_unwound_left_unrecorded),
    ];
    for &(name, case) in cases {
        if let Err(payload) = std::panic::catch_unwind(case) {
            eprintln!("matrix case `{name}` failed");
            std::panic::resume_unwind(payload);
        }
    }
}

// Layout protocol matrix: intrinsics memoization, viewport and sliver layout.
#[test]
fn layout_protocol_matrix() {
    let cases: &[(&str, fn())] = &[
        ("layout_dirty_root::moved_nodes_lay_out_parents_before_children", crate::layout_dirty_root::moved_nodes_lay_out_parents_before_children),
        ("layout_dirty_root::sibling_layout_marks_share_one_ancestor_walk", crate::layout_dirty_root::sibling_layout_marks_share_one_ancestor_walk),
        ("layout_dirty_root::a_moved_node_marks_its_new_ancestors", crate::layout_dirty_root::a_moved_node_marks_its_new_ancestors),
        ("layout_dirty_root::a_relayout_acquires_only_the_nodes_it_reaches", crate::layout_dirty_root::a_relayout_acquires_only_the_nodes_it_reaches),
        ("intrinsics_cache::intrinsic_walk_memoizes_every_level", crate::intrinsics_cache::intrinsic_walk_memoizes_every_level),
        ("intrinsics_cache::a_reassemble_forgets_a_memoized_intrinsic", crate::intrinsics_cache::a_reassemble_forgets_a_memoized_intrinsic),
        ("intrinsics_cache::a_panicking_reassemble_hook_leaves_every_node_reassembled", crate::intrinsics_cache::a_panicking_reassemble_hook_leaves_every_node_reassembled),
        ("intrinsics_cache::a_reassemble_with_semantics_on_reaches_every_node_when_its_wake_panics", crate::intrinsics_cache::a_reassemble_with_semantics_on_reaches_every_node_when_its_wake_panics),
        ("baseline_reads::a_baseline_moved_below_a_relayout_boundary_moves_its_reader", crate::baseline_reads::a_baseline_moved_below_a_relayout_boundary_moves_its_reader),
        ("render_viewport::viewport_lays_out_forward_slivers_and_applies_content_dimensions", crate::render_viewport::viewport_lays_out_forward_slivers_and_applies_content_dimensions),
        ("render_viewport::viewport_positions_first_sliver_for_axis_and_growth_matrix", crate::render_viewport::viewport_positions_first_sliver_for_axis_and_growth_matrix),
        ("render_viewport::a_position_seeded_past_content_that_fits_is_clamped_by_its_first_layout", crate::render_viewport::a_position_seeded_past_content_that_fits_is_clamped_by_its_first_layout),
        ("render_viewport::a_position_applies_its_first_extents_although_they_equal_its_initial_ones", crate::render_viewport::a_position_applies_its_first_extents_although_they_equal_its_initial_ones),
        ("render_viewport::a_position_seeded_with_a_nan_starts_at_zero", crate::render_viewport::a_position_seeded_with_a_nan_starts_at_zero),
        ("render_viewport::a_sliver_reports_its_painted_area_as_an_input_region", crate::render_viewport::a_sliver_reports_its_painted_area_as_an_input_region),
        ("sliver_direction_matrix::sliver_direction_matrix_eight_by_three", crate::sliver_direction_matrix::sliver_direction_matrix_eight_by_three),
        ("sliver_fill_remaining::sliver_fill_remaining_with_scrollable_sizes_child_to_remaining_paint_extent", crate::sliver_fill_remaining::sliver_fill_remaining_with_scrollable_sizes_child_to_remaining_paint_extent),
        ("sliver_fixed_extent_list::sliver_fixed_extent_list_sizes_children_to_item_extent", crate::sliver_fixed_extent_list::sliver_fixed_extent_list_sizes_children_to_item_extent),
        ("sliver_grid::sliver_grid_golden_geometry", crate::sliver_grid::sliver_grid_golden_geometry),
        ("sliver_to_box_adapter::sliver_to_box_adapter_lays_out_box_child_and_commits_geometry", crate::sliver_to_box_adapter::sliver_to_box_adapter_lays_out_box_child_and_commits_geometry),
    ];
    for &(name, case) in cases {
        if let Err(payload) = std::panic::catch_unwind(case) {
            eprintln!("matrix case `{name}` failed");
            std::panic::resume_unwind(payload);
        }
    }
}

// Hit-test matrix: box protocol hit paths, sliver hit directions, transform
/// accumulation.
#[test]
fn hit_test_matrix() {
    let cases: &[(&str, fn())] = &[
        (
            "hit_test_pipeline::plane_unprojection_preserves_admitted_anisotropic_transforms",
            crate::hit_test_pipeline::plane_unprojection_preserves_admitted_anisotropic_transforms,
        ),
        (
            "hit_test_pipeline::perspective_container_hits_its_actual_child_plane",
            crate::hit_test_pipeline::perspective_container_hits_its_actual_child_plane,
        ),
        (
            "hit_test_pipeline::perspective_flow_hits_its_actual_child_plane",
            crate::hit_test_pipeline::perspective_flow_hits_its_actual_child_plane,
        ),
        (
            "hit_test_pipeline::perspective_transform_unprojects_to_the_child_plane",
            crate::hit_test_pipeline::perspective_transform_unprojects_to_the_child_plane,
        ),
        (
            "hit_test_pipeline::perspective_transform_refuses_hidden_and_degenerate_planes",
            crate::hit_test_pipeline::perspective_transform_refuses_hidden_and_degenerate_planes,
        ),
        (
            "hit_test_pipeline::nested_tiny_transforms_emit_the_correct_local_hit_point",
            crate::hit_test_pipeline::nested_tiny_transforms_emit_the_correct_local_hit_point,
        ),
        (
            "hit_test_pipeline::singular_node_transform_refuses_before_hit_and_preserves_sibling",
            crate::hit_test_pipeline::singular_node_transform_refuses_before_hit_and_preserves_sibling,
        ),
        (
            "hit_test_pipeline::nonfinite_node_transform_refuses_before_hit_and_preserves_sibling",
            crate::hit_test_pipeline::nonfinite_node_transform_refuses_before_hit_and_preserves_sibling,
        ),
        (
            "hit_test_pipeline::singular_context_transform_refuses_before_hit_and_preserves_sibling",
            crate::hit_test_pipeline::singular_context_transform_refuses_before_hit_and_preserves_sibling,
        ),
        (
            "hit_test_pipeline::nonfinite_context_transform_refuses_before_hit_and_preserves_sibling",
            crate::hit_test_pipeline::nonfinite_context_transform_refuses_before_hit_and_preserves_sibling,
        ),
        (
            "hit_test_pipeline::flex_lays_out_and_hits_children_at_layout_offsets",
            crate::hit_test_pipeline::flex_lays_out_and_hits_children_at_layout_offsets,
        ),
        (
            "hit_test_pipeline::a_hit_test_counts_the_nodes_it_enters",
            crate::hit_test_pipeline::a_hit_test_counts_the_nodes_it_enters,
        ),
        (
            "hit_test_pipeline::a_node_that_stays_in_its_size_is_not_hit_outside_it",
            crate::hit_test_pipeline::a_node_that_stays_in_its_size_is_not_hit_outside_it,
        ),
        (
            "hit_test_pipeline::a_declaring_node_with_a_hit_transform_is_a_debug_assertion",
            crate::hit_test_pipeline::a_declaring_node_with_a_hit_transform_is_a_debug_assertion,
        ),
        (
            "hit_test_pipeline::padding_child_hits_leaf_first_at_laid_out_offset",
            crate::hit_test_pipeline::padding_child_hits_leaf_first_at_laid_out_offset,
        ),
        (
            "hit_test_pipeline::a_subtree_walk_hits_in_its_roots_local_coordinates",
            crate::hit_test_pipeline::a_subtree_walk_hits_in_its_roots_local_coordinates,
        ),
        (
            "hit_test_pipeline::a_subtree_walk_from_an_unreached_root_hits_nothing",
            crate::hit_test_pipeline::a_subtree_walk_from_an_unreached_root_hits_nothing,
        ),
        (
            "hit_test_pipeline::a_subtree_walk_from_under_a_hidden_follower_hits_nothing",
            crate::hit_test_pipeline::a_subtree_walk_from_under_a_hidden_follower_hits_nothing,
        ),
        (
            "hit_test_pipeline::a_subtree_walk_hits_nothing_only_where_the_window_does_not_show_it",
            crate::hit_test_pipeline::a_subtree_walk_hits_nothing_only_where_the_window_does_not_show_it,
        ),
        (
            "hit_test_pipeline::the_hit_revision_moves_only_with_what_a_hit_test_reads",
            crate::hit_test_pipeline::the_hit_revision_moves_only_with_what_a_hit_test_reads,
        ),
        (
            "hit_test_pipeline::transform_child_hits_through_inverse_matrix",
            crate::hit_test_pipeline::transform_child_hits_through_inverse_matrix,
        ),
        (
            "sliver_hit_direction_matrix::sliver_hit_direction_matrix_through_box_host",
            crate::sliver_hit_direction_matrix::sliver_hit_direction_matrix_through_box_host,
        ),
        (
            "transform_to::transform_to_accumulates_offsets_through_a_plain_chain",
            crate::transform_to::transform_to_accumulates_offsets_through_a_plain_chain,
        ),
        (
            "hit_test_pipeline::caught_offset_scope_restores_hit_coordinates",
            crate::hit_test_pipeline::caught_offset_scope_restores_hit_coordinates,
        ),
        (
            "hit_test_pipeline::caught_matrix_scope_restores_hit_coordinates",
            crate::hit_test_pipeline::caught_matrix_scope_restores_hit_coordinates,
        ),
        (
            "hit_test_pipeline::caught_nested_scope_restores_hit_coordinates",
            crate::hit_test_pipeline::caught_nested_scope_restores_hit_coordinates,
        ),
        (
            "hit_test_pipeline::caught_child_offset_scope_restores_hit_coordinates",
            crate::hit_test_pipeline::caught_child_offset_scope_restores_hit_coordinates,
        ),
        (
            "hit_test_pipeline::caught_driver_node_scope_restores_hit_coordinates",
            crate::hit_test_pipeline::caught_driver_node_scope_restores_hit_coordinates,
        ),
        (
            "hit_test_pipeline::caught_zero_offset_driver_node_scope_restores_hit_coordinates",
            crate::hit_test_pipeline::caught_zero_offset_driver_node_scope_restores_hit_coordinates,
        ),
        (
            "hit_test_pipeline::a_contained_hit_panic_retains_the_discarded_entries",
            crate::hit_test_pipeline::a_contained_hit_panic_retains_the_discarded_entries,
        ),
        (
            "hit_test_pipeline::a_contained_hit_panic_rolls_back_the_barrier_its_subtree_hit",
            crate::hit_test_pipeline::a_contained_hit_panic_rolls_back_the_barrier_its_subtree_hit,
        ),
        (
            "hit_test_pipeline::a_rejected_slop_rewalk_retains_its_entries_behind_an_earlier_panic",
            crate::hit_test_pipeline::a_rejected_slop_rewalk_retains_its_entries_behind_an_earlier_panic,
        ),
        (
            "hit_test_pipeline::default_parent_hit_test_reaches_its_children",
            crate::hit_test_pipeline::default_parent_hit_test_reaches_its_children,
        ),
        (
            "hit_test_pipeline::a_panicking_hit_test_is_a_miss_and_the_first_panic_resumes_after_the_path",
            crate::hit_test_pipeline::a_panicking_hit_test_is_a_miss_and_the_first_panic_resumes_after_the_path,
        ),
    ];
    crate::run_table(cases);
}
