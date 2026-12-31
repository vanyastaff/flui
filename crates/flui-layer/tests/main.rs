//! Public-API contracts of the compositor tree.

#![allow(
    clippy::disallowed_methods,
    reason = "tests of this crate that ask for what production may not are not moved yet (ADR-0634 §3)"
)]

/// Counts what each test thread asks of the heap, so a contract can hold an
/// allocation-free path (`scene_reclaim`).
#[global_allocator]
static ALLOCATOR: flui_foundation::testing::heap::CountingAllocator =
    flui_foundation::testing::heap::CountingAllocator;

#[path = "annotations.rs"]
mod annotations;
#[path = "camera_damage.rs"]
mod camera_damage;
#[path = "clip_shapes.rs"]
mod clip_shapes;
#[path = "clipped_ink.rs"]
mod clipped_ink;
#[path = "composite.rs"]
mod composite;
#[path = "external_surface.rs"]
mod external_surface;
#[path = "filter_closure.rs"]
mod filter_closure;
#[path = "filter_damage.rs"]
mod filter_damage;
#[path = "follower.rs"]
mod follower;
#[path = "inspect.rs"]
mod inspect;
#[path = "leader_placement.rs"]
mod leader_placement;
#[path = "native_views.rs"]
mod native_views;
#[path = "pending_log.rs"]
mod pending_log;

mod popup_changes;
#[path = "region.rs"]
mod region;
#[path = "scene.rs"]
mod scene;
#[path = "scene_bounds.rs"]
mod scene_bounds;
#[path = "scene_cull.rs"]
mod scene_cull;
#[path = "scene_damage.rs"]
mod scene_damage;
#[path = "scene_effect_update.rs"]
mod scene_effect_update;
#[path = "scene_links.rs"]
mod scene_links;
#[path = "scene_reclaim.rs"]
mod scene_reclaim;
#[path = "splice.rs"]
mod splice;
#[path = "texture_registry.rs"]
mod texture_registry;
#[path = "track.rs"]
mod track;
#[path = "track_damage.rs"]
mod track_damage;
#[path = "watched_leaders.rs"]
mod watched_leaders;

/// Each row is a plain function; a failing row is named.
fn run_rows(family: &str, rows: &[(&str, fn())]) {
    let failed: Vec<&str> = rows
        .iter()
        .filter(|(_, row)| std::panic::catch_unwind(row).is_err())
        .map(|(name, _)| *name)
        .collect();
    assert!(failed.is_empty(), "{family}: failed rows {failed:?}");
}

/// A scene reports the annotations it places at a point, topmost first,
/// through offsets, transforms, followers and clips.
#[test]
fn annotation_lookup() {
    use annotations as a;
    run_rows(
        "annotation_lookup",
        &[
            ("topmost_first", a::topmost_first),
            (
                "a_popups_regions_are_not_the_windows",
                a::a_popups_regions_are_not_the_windows,
            ),
            (
                "offsets_and_transforms_map_the_point",
                a::offsets_and_transforms_map_the_point,
            ),
            (
                "clips_hide_what_they_exclude",
                a::clips_hide_what_they_exclude,
            ),
            (
                "singular_transforms_hide_their_subtree",
                a::singular_transforms_hide_their_subtree,
            ),
            (
                "a_transform_of_no_depth_shows_its_subtree",
                a::a_transform_of_no_depth_shows_its_subtree,
            ),
            (
                "perspective_hides_what_lies_behind_the_camera",
                a::perspective_hides_what_lies_behind_the_camera,
            ),
            (
                "other_types_and_regions_elsewhere_are_skipped",
                a::other_types_and_regions_elsewhere_are_skipped,
            ),
        ],
    );
}

/// A follower lands on its leader through every transform on both chains,
/// hides with its leader's clips when asked, and resolves to nothing rather
/// than to a degenerate transform.
#[test]
fn follower_resolution() {
    use follower as f;
    run_rows(
        "follower_resolution",
        &[
            (
                "linked_across_offset_branches_sums_both_chains",
                f::linked_across_offset_branches_sums_both_chains,
            ),
            (
                "a_scaled_leader_scales_the_follower",
                f::a_scaled_leader_scales_the_follower,
            ),
            (
                "a_rotated_leader_rotates_the_follower",
                f::a_rotated_leader_rotates_the_follower,
            ),
            (
                "a_follower_under_a_scaled_parent_undoes_its_scale",
                f::a_follower_under_a_scaled_parent_undoes_its_scale,
            ),
            (
                "a_leader_inside_another_follower_resolves_through_it",
                f::a_leader_inside_another_follower_resolves_through_it,
            ),
            (
                "a_singular_transform_on_a_chain_resolves_to_nothing",
                f::a_singular_transform_on_a_chain_resolves_to_nothing,
            ),
            (
                "a_non_finite_transform_on_a_chain_resolves_to_nothing",
                f::a_non_finite_transform_on_a_chain_resolves_to_nothing,
            ),
            (
                "followers_nested_past_the_limit_resolve_to_nothing",
                f::followers_nested_past_the_limit_resolve_to_nothing,
            ),
            (
                "a_cycle_through_leaders_resolves_to_nothing",
                f::a_cycle_through_leaders_resolves_to_nothing,
            ),
            (
                "hide_ends_at_the_page_of_a_popup",
                f::hide_ends_at_the_page_of_a_popup,
            ),
            (
                "hide_follows_the_anchor_through_the_leader_clip",
                f::hide_follows_the_anchor_through_the_leader_clip,
            ),
            (
                "a_clip_at_the_common_ancestor_is_not_consulted",
                f::a_clip_at_the_common_ancestor_is_not_consulted,
            ),
            (
                "a_clip_under_a_transform_tests_the_mapped_anchor",
                f::a_clip_under_a_transform_tests_the_mapped_anchor,
            ),
            (
                "a_scaled_follower_parent_keeps_the_affine_shape",
                f::a_scaled_follower_parent_keeps_the_affine_shape,
            ),
            (
                "the_clip_test_reads_the_anchor_where_nested_turns_show_it",
                f::the_clip_test_reads_the_anchor_where_nested_turns_show_it,
            ),
            (
                "a_follower_stands_where_nested_turns_show_its_leader",
                f::a_follower_stands_where_nested_turns_show_its_leader,
            ),
            (
                "a_follower_stands_past_the_end_of_its_leaders_range",
                f::a_follower_stands_past_the_end_of_its_leaders_range,
            ),
            (
                "an_end_of_a_leader_without_parts_is_the_whole_leader",
                f::an_end_of_a_leader_without_parts_is_the_whole_leader,
            ),
            (
                "hide_tests_the_end_a_follower_hangs_from",
                f::hide_tests_the_end_a_follower_hangs_from,
            ),
            (
                "an_end_turns_and_scales_with_its_leader",
                f::an_end_turns_and_scales_with_its_leader,
            ),
            (
                "leaders_that_differ_in_one_input_are_unequal",
                f::leaders_that_differ_in_one_input_are_unequal,
            ),
            (
                "an_unlinked_follower_takes_the_unlinked_contract",
                f::an_unlinked_follower_takes_the_unlinked_contract,
            ),
            (
                "leader_inside_the_follower_subtree_falls_back_to_unlinked",
                f::leader_inside_the_follower_subtree_falls_back_to_unlinked,
            ),
        ],
    );
}

/// External surfaces: one pending frame per texture of either kind, and an
/// access that ends once on every exit, outside the registry's lock.
#[test]
fn external_surface() {
    use external_surface as t;
    run_rows(
        "external_surface",
        &[
            (
                "a_surface_goes_out_once_and_ends_when_the_backend_lets_go",
                t::a_surface_goes_out_once_and_ends_when_the_backend_lets_go,
            ),
            (
                "a_newer_frame_of_either_kind_replaces_a_waiting_surface",
                t::a_newer_frame_of_either_kind_replaces_a_waiting_surface,
            ),
            (
                "held_updates_keep_one_entry_per_texture_across_kinds",
                t::held_updates_keep_one_entry_per_texture_across_kinds,
            ),
            (
                "a_large_held_buffer_keeps_one_entry_per_texture_across_kinds",
                t::a_large_held_buffer_keeps_one_entry_per_texture_across_kinds,
            ),
            (
                "dropping_the_registration_ends_its_waiting_surface",
                t::dropping_the_registration_ends_its_waiting_surface,
            ),
            (
                "the_end_reports_what_became_of_the_surface",
                t::the_end_reports_what_became_of_the_surface,
            ),
            (
                "an_end_callback_may_reach_the_registry_and_its_panic_is_contained",
                t::an_end_callback_may_reach_the_registry_and_its_panic_is_contained,
            ),
        ],
    );
}

/// External textures: unique ids, newest-frame delivery, retirement and the
/// wake that asks for the frame that delivers them.
#[test]
fn texture_registry() {
    use texture_registry as t;
    run_rows(
        "texture_registry",
        &[
            ("ids_are_never_reissued", t::ids_are_never_reissued),
            (
                "the_backend_takes_the_newest_frame_once",
                t::the_backend_takes_the_newest_frame_once,
            ),
            (
                "dropping_a_registration_retires_it",
                t::dropping_a_registration_retires_it,
            ),
            (
                "the_wake_may_reach_the_registry",
                t::the_wake_may_reach_the_registry,
            ),
            (
                "a_panicking_wake_keeps_the_frame_pending",
                t::a_panicking_wake_keeps_the_frame_pending,
            ),
            (
                "merged_updates_keep_the_newest_frame_and_every_retirement",
                t::merged_updates_keep_the_newest_frame_and_every_retirement,
            ),
            (
                "a_frame_nothing_draws_owes_no_publication",
                t::a_frame_nothing_draws_owes_no_publication,
            ),
            (
                "taking_into_a_kept_buffer_folds_as_merge",
                t::taking_into_a_kept_buffer_folds_as_merge,
            ),
        ],
    );
}

/// A damage region holds at most eight disjoint rects, merges a ninth into
/// the cheapest pair, merges two that share a side into the box they tile,
/// and escalates a non-finite rect to `Full`, whose first
/// reason survives a union (ADR-0304 §5); a rect enclosing the pixels a caller
/// marked takes them with no margin.
#[test]
fn region_contract() {
    use region as r;
    run_rows(
        "region_contract",
        &[
            (
                "a_ninth_rect_merges_the_cheapest_pair",
                r::a_ninth_rect_merges_the_cheapest_pair,
            ),
            (
                "rects_that_share_a_side_merge",
                r::rects_that_share_a_side_merge,
            ),
            (
                "merged_rects_stay_pairwise_disjoint",
                r::merged_rects_stay_pairwise_disjoint,
            ),
            (
                "a_non_finite_rect_escalates_to_full",
                r::a_non_finite_rect_escalates_to_full,
            ),
            (
                "full_keeps_its_first_reason",
                r::full_keeps_its_first_reason,
            ),
            (
                "an_enclosing_rect_takes_its_whole_pixels_without_a_margin",
                r::an_enclosing_rect_takes_its_whole_pixels_without_a_margin,
            ),
        ],
    );
}

/// A patch applies all or nothing: a cycle, a stale or unknown id, a node
/// named twice or a retired node still named refuses it and leaves the
/// version as it was (ADR-0304 §3).
#[test]
fn scene_apply_contract() {
    use scene as s;
    run_rows(
        "scene_apply_contract",
        &[
            (
                "a_popup_view_keeps_a_finite_corner",
                s::a_popup_view_keeps_a_finite_corner,
            ),
            (
                "a_version_finds_the_page_of_a_popup",
                s::a_version_finds_the_page_of_a_popup,
            ),
            (
                "a_patch_is_empty_until_an_op_is_buffered",
                s::a_patch_is_empty_until_an_op_is_buffered,
            ),
            (
                "a_background_change_is_a_patch_and_damages_the_whole_frame",
                s::a_background_change_is_a_patch_and_damages_the_whole_frame,
            ),
            (
                "a_slot_naming_its_own_ancestor_is_refused",
                s::a_slot_naming_its_own_ancestor_is_refused,
            ),
            (
                "a_stale_generation_is_refused",
                s::a_stale_generation_is_refused,
            ),
            (
                "a_node_named_by_two_slots_is_refused",
                s::a_node_named_by_two_slots_is_refused,
            ),
            (
                "a_refused_patch_leaves_the_version_and_log_unchanged",
                s::a_refused_patch_leaves_the_version_and_log_unchanged,
            ),
            (
                "an_id_never_published_is_unknown",
                s::an_id_never_published_is_unknown,
            ),
            (
                "a_node_of_another_owner_is_refused",
                s::a_node_of_another_owner_is_refused,
            ),
            (
                "the_root_stays_and_placements_are_finite",
                s::the_root_stays_and_placements_are_finite,
            ),
            (
                "the_indexes_follow_publish_and_retire",
                s::the_indexes_follow_publish_and_retire,
            ),
            (
                "a_content_truncated_to_a_mark_drops_what_followed_it",
                s::a_content_truncated_to_a_mark_drops_what_followed_it,
            ),
            (
                "a_version_flattens_to_the_tree_it_paints",
                s::a_version_flattens_to_the_tree_it_paints,
            ),
            ("a_version_is_send_and_sync", s::a_version_is_send_and_sync),
            (
                "a_version_counts_every_retirement_of_its_lineage",
                s::a_version_counts_every_retirement_of_its_lineage,
            ),
        ],
    );
}

/// Content versions and scene numbers never repeat across owners or
/// renewals, and a spent sequence renews the lineage instead of wrapping
/// (ADR-0304 §2, §10).
#[test]
fn content_version_contract() {
    use scene as s;
    run_rows(
        "content_version_contract",
        &[
            (
                "a_replaced_owner_never_reports_unchanged",
                s::a_replaced_owner_never_reports_unchanged,
            ),
            (
                "an_exhausted_mint_renews_the_lineage_and_publishes_full",
                s::an_exhausted_mint_renews_the_lineage_and_publishes_full,
            ),
            (
                "a_renewed_owner_numbers_its_scenes_apart",
                s::a_renewed_owner_numbers_its_scenes_apart,
            ),
        ],
    );
}

/// An apply copies table nodes in proportion to its patch and the table's
/// height, not to the scene, and rewrites only the depths and indexes the
/// patch changes (ADR-0304 §1).
#[test]
fn scene_table_cost() {
    use scene as s;
    run_rows(
        "scene_table_cost",
        &[
            (
                "an_apply_copies_the_patch_not_the_scene",
                s::an_apply_copies_the_patch_not_the_scene,
            ),
            (
                "a_republished_parent_costs_its_change_not_its_slots",
                s::a_republished_parent_costs_its_change_not_its_slots,
            ),
            (
                "a_repaint_with_the_same_links_leaves_the_indexes",
                s::a_repaint_with_the_same_links_leaves_the_indexes,
            ),
            (
                "entries_sharing_a_bucket_copy_it_once",
                s::entries_sharing_a_bucket_copy_it_once,
            ),
            (
                "wrapping_a_subtree_rewrites_its_depths",
                s::wrapping_a_subtree_rewrites_its_depths,
            ),
        ],
    );
}

/// A patch damages the footprint of its operations under the version before
/// and after it, resolves followers after them and closes over what filters
/// read (ADR-0304 §4, §6).
#[test]
fn scene_patch_damage() {
    use scene_damage as d;
    run_rows(
        "scene_patch_damage",
        &[
            (
                "a_place_damages_the_subtree_under_both_placements",
                d::a_place_damages_the_subtree_under_both_placements,
            ),
            (
                "lines_of_a_width_of_the_screen_are_damaged_as_wide_as_they_are",
                d::lines_of_a_width_of_the_screen_are_damaged_as_wide_as_they_are,
            ),
            (
                "an_effect_chain_change_damages_every_slot_under_it",
                d::an_effect_chain_change_damages_every_slot_under_it,
            ),
            (
                "a_follower_resolves_after_its_leaders_boundary_moves_parents",
                d::a_follower_resolves_after_its_leaders_boundary_moves_parents,
            ),
            (
                "a_patch_that_changes_no_pixel_damages_nothing",
                d::a_patch_that_changes_no_pixel_damages_nothing,
            ),
            (
                "damage_under_a_backdrop_takes_what_it_reads",
                d::damage_under_a_backdrop_takes_what_it_reads,
            ),
            (
                "a_texture_frame_damages_the_footprint_of_its_users",
                d::a_texture_frame_damages_the_footprint_of_its_users,
            ),
            (
                "a_frame_s_damage_is_composed_in_one_place",
                d::a_frame_s_damage_is_composed_in_one_place,
            ),
            (
                "a_version_draws_only_the_textures_of_attached_users",
                d::a_version_draws_only_the_textures_of_attached_users,
            ),
            (
                "an_unattached_leader_never_shadows_the_attached_one",
                d::an_unattached_leader_never_shadows_the_attached_one,
            ),
            (
                "a_layer_that_clips_nothing_keeps_the_damage_outside_it",
                d::a_layer_that_clips_nothing_keeps_the_damage_outside_it,
            ),
            (
                "a_follower_whose_leader_leaves_damages_both_places",
                d::a_follower_whose_leader_leaves_damages_both_places,
            ),
            (
                "an_effect_replaced_beside_followers_moves_none",
                d::an_effect_replaced_beside_followers_moves_none,
            ),
            (
                "an_effect_replaced_over_a_nested_leader_moves_its_follower",
                d::an_effect_replaced_over_a_nested_leader_moves_its_follower,
            ),
            (
                "a_boundary_slotted_or_left_out_moves_its_followers",
                d::a_boundary_slotted_or_left_out_moves_its_followers,
            ),
            (
                "a_follower_that_starts_to_hide_moves_the_followers_of_what_it_holds",
                d::a_follower_that_starts_to_hide_moves_the_followers_of_what_it_holds,
            ),
            (
                "a_hidden_follower_moves_the_bound_that_holds_it",
                d::a_hidden_follower_moves_the_bound_that_holds_it,
            ),
            (
                "a_patch_off_every_chain_resolves_no_follower",
                d::a_patch_off_every_chain_resolves_no_follower,
            ),
            (
                "damage_under_one_backdrop_group_member_takes_every_member",
                d::damage_under_one_backdrop_group_member_takes_every_member,
            ),
            (
                "a_magnifier_damages_its_sampling_fringe",
                d::a_magnifier_damages_its_sampling_fringe,
            ),
            (
                "a_magnifier_reads_a_partly_covered_source_pixel_whole",
                d::a_magnifier_reads_a_partly_covered_source_pixel_whole,
            ),
            (
                "a_follower_at_the_nesting_limit_damages_what_it_draws",
                d::a_follower_at_the_nesting_limit_damages_what_it_draws,
            ),
            (
                "nested_filter_kernels_add_along_the_chain",
                d::nested_filter_kernels_add_along_the_chain,
            ),
            (
                "nested_followers_resolve_below_their_common_ancestor",
                d::nested_followers_resolve_below_their_common_ancestor,
            ),
            (
                "a_deep_effect_chain_applies_without_recursion",
                d::a_deep_effect_chain_applies_without_recursion,
            ),
            (
                "a_clip_over_a_shrunk_filter_keeps_its_kernel",
                d::a_clip_over_a_shrunk_filter_keeps_its_kernel,
            ),
            (
                "a_clip_over_a_shrunk_slotted_filter_keeps_its_kernel",
                d::a_clip_over_a_shrunk_slotted_filter_keeps_its_kernel,
            ),
            (
                "filter_inputs_are_read_once_the_damage_reaches_them",
                d::filter_inputs_are_read_once_the_damage_reaches_them,
            ),
            (
                "sibling_followers_pair_in_one_pass_over_their_links",
                d::sibling_followers_pair_in_one_pass_over_their_links,
            ),
            (
                "a_clip_on_the_leaders_branch_that_hides_its_follower_damages_it",
                d::a_clip_on_the_leaders_branch_that_hides_its_follower_damages_it,
            ),
            (
                "a_range_that_ends_elsewhere_damages_the_follower_at_its_end",
                d::a_range_that_ends_elsewhere_damages_the_follower_at_its_end,
            ),
            (
                "a_hidden_follower_hides_the_followers_of_the_leader_inside_it",
                d::a_hidden_follower_hides_the_followers_of_the_leader_inside_it,
            ),
            (
                "a_motion_flip_damages_the_scope_once",
                d::a_motion_flip_damages_the_scope_once,
            ),
            (
                "a_popups_subtree_reaches_nothing_of_its_window",
                d::a_popups_subtree_reaches_nothing_of_its_window,
            ),
            (
                "a_page_changes_as_a_recording_leaves_its_effect",
                popup_changes::a_page_changes_as_a_recording_leaves_its_effect,
            ),
            (
                "what_is_over_the_popups_is_on_the_pages_it_meets",
                popup_changes::what_is_over_the_popups_is_on_the_pages_it_meets,
            ),
            (
                "what_is_over_a_popup_is_in_the_order_of_the_window",
                popup_changes::what_is_over_a_popup_is_in_the_order_of_the_window,
            ),
            (
                "a_page_under_a_scale_is_whole_for_what_is_over_it",
                popup_changes::a_page_under_a_scale_is_whole_for_what_is_over_it,
            ),
            (
                "what_moves_over_a_popup_moves_its_page",
                popup_changes::what_moves_over_a_popup_moves_its_page,
            ),
            (
                "a_texture_draws_the_page_it_is_on",
                popup_changes::a_texture_draws_the_page_it_is_on,
            ),
            (
                "a_page_follows_what_moves_it_from_the_window",
                popup_changes::a_page_follows_what_moves_it_from_the_window,
            ),
            (
                "a_follower_on_a_page_is_found_past_one_that_arrives",
                popup_changes::a_follower_on_a_page_is_found_past_one_that_arrives,
            ),
            (
                "a_popup_on_the_page_of_another_is_no_part_of_it",
                popup_changes::a_popup_on_the_page_of_another_is_no_part_of_it,
            ),
            (
                "a_popup_shown_by_another_node_has_another_page",
                popup_changes::a_popup_shown_by_another_node_has_another_page,
            ),
            (
                "damage_under_a_popup_counts_toward_its_surface",
                popup_changes::damage_under_a_popup_counts_toward_its_surface,
            ),
            (
                "a_repaint_inside_a_mesh_surface_damages_its_viewport",
                d::a_repaint_inside_a_mesh_surface_damages_its_viewport,
            ),
            (
                "a_moving_link_adds_a_pixel_to_every_footprint_below_it",
                d::a_moving_link_adds_a_pixel_to_every_footprint_below_it,
            ),
            (
                "damage_under_a_fractional_clip_edge_takes_the_shared_pixel",
                d::damage_under_a_fractional_clip_edge_takes_the_shared_pixel,
            ),
            (
                "a_clip_in_a_nodes_own_content_keeps_the_pixel_it_shares",
                d::a_clip_in_a_nodes_own_content_keeps_the_pixel_it_shares,
            ),
            (
                "a_clip_in_a_nodes_own_content_under_a_scale_below_1_keeps_the_pixel_it_shares",
                d::a_clip_in_a_nodes_own_content_under_a_scale_below_1_keeps_the_pixel_it_shares,
            ),
            (
                "a_node_with_a_perspective_is_entered_by_every_cull",
                d::a_node_with_a_perspective_is_entered_by_every_cull,
            ),
            (
                "a_layer_over_a_turned_clip_damages_the_pixels_beside_what_it_shows",
                d::a_layer_over_a_turned_clip_damages_the_pixels_beside_what_it_shows,
            ),
            (
                "a_follower_over_a_content_clip_takes_the_scale_it_resolves_to",
                d::a_follower_over_a_content_clip_takes_the_scale_it_resolves_to,
            ),
            (
                "a_child_under_a_content_clip_grows_its_parent_by_the_pixel_it_shares",
                d::a_child_under_a_content_clip_grows_its_parent_by_the_pixel_it_shares,
            ),
            (
                "a_moved_clip_in_a_nodes_own_content_damages_the_pixel_it_shared",
                d::a_moved_clip_in_a_nodes_own_content_damages_the_pixel_it_shared,
            ),
            (
                "a_repaint_in_a_scrolled_viewport_damages_only_what_it_shows",
                d::a_repaint_in_a_scrolled_viewport_damages_only_what_it_shows,
            ),
            (
                "an_ancestor_scale_below_1_keeps_the_pixel_a_content_clip_shares",
                d::an_ancestor_scale_below_1_keeps_the_pixel_a_content_clip_shares,
            ),
            (
                "a_blur_under_a_scale_of_the_axes_apart_is_scaled_with_its_box",
                d::a_blur_under_a_scale_of_the_axes_apart_is_scaled_with_its_box,
            ),
            (
                "a_filter_under_a_shrinking_ancestor_damages_its_shrunk_kernel",
                d::a_filter_under_a_shrinking_ancestor_damages_its_shrunk_kernel,
            ),
        ],
    );
}

/// The owner publishes against the acknowledged version, and its damage is
/// every change since: folded at sixteen entries, never lost, full across a
/// surface change or a lineage (ADR-0304 §7).
#[test]
fn pending_log_contract() {
    use pending_log as p;
    run_rows(
        "pending_log_contract",
        &[
            (
                "a_full_log_folds_its_two_oldest_entries",
                p::a_full_log_folds_its_two_oldest_entries,
            ),
            (
                "damage_from_an_older_base_covers_the_newer_one",
                p::damage_from_an_older_base_covers_the_newer_one,
            ),
            (
                "a_base_from_another_lineage_renders_full",
                p::a_base_from_another_lineage_renders_full,
            ),
            (
                "a_lost_completion_over_reports_and_never_under_reports",
                p::a_lost_completion_over_reports_and_never_under_reports,
            ),
            (
                "a_surface_change_in_the_log_publishes_full",
                p::a_surface_change_in_the_log_publishes_full,
            ),
            (
                "a_released_content_drops_after_the_owner_is_released",
                p::a_released_content_drops_after_the_owner_is_released,
            ),
            (
                "a_fold_releases_its_contents_after_the_owner_is_released",
                p::a_fold_releases_its_contents_after_the_owner_is_released,
            ),
            (
                "a_recreated_surface_of_the_same_size_draws_in_full",
                p::a_recreated_surface_of_the_same_size_draws_in_full,
            ),
        ],
    );
}

/// A foreground filter is damaged by the kernel its lengths draw under the maps above it, and by
/// its clips alone where nothing else bounds what it draws.
#[test]
fn filter_damage_contract() {
    use filter_damage as f;
    run_rows(
        "filter_damage",
        &[
            (
                "a_filter_that_changes_nothing_widens_no_damage",
                f::a_filter_that_changes_nothing_widens_no_damage,
            ),
            (
                "a_stored_bound_covers_a_blur_under_any_map_above_it",
                f::a_stored_bound_covers_a_blur_under_any_map_above_it,
            ),
            (
                "a_clip_that_misses_a_programs_input_keeps_what_it_draws_under_a_turn",
                f::a_clip_that_misses_a_programs_input_keeps_what_it_draws_under_a_turn,
            ),
            (
                "a_tiled_blurs_footprint_is_what_its_clips_allow",
                f::a_tiled_blurs_footprint_is_what_its_clips_allow,
            ),
            (
                "damage_beside_a_clipped_tint_stays_partial",
                f::damage_beside_a_clipped_tint_stays_partial,
            ),
            (
                "damage_beside_a_clipped_tiled_blur_stays_partial",
                f::damage_beside_a_clipped_tiled_blur_stays_partial,
            ),
            (
                "a_repaint_inside_a_mask_damages_the_masks_box_alone",
                f::a_repaint_inside_a_mask_damages_the_masks_box_alone,
            ),
            (
                "damage_that_meets_a_tiled_blur_takes_its_clips",
                f::damage_that_meets_a_tiled_blur_takes_its_clips,
            ),
        ],
    );
}

/// The patch damage covers the full diff on 10 000 random cases and misses
/// it once a patch drops one operation's footprint (ADR-0304 §11).
#[test]
fn patch_damage_covers_diff_damage() {
    scene_damage::patch_damage_covers_diff_damage();
}

/// A boundary's stored bounds are what one patch of the same scene stores,
/// on 4 000 random trees of six patches each (ADR-0304 §4).
#[test]
fn stored_bounds_are_a_function_of_the_version() {
    scene_bounds::stored_bounds_are_a_function_of_the_version();
}

/// What a boundary drew once weighs on no later footprint, and an effect
/// update keeps the children its content slots (ADR-0304 §3, §4).
#[test]
fn scene_bounds_follow_the_scene() {
    use scene_bounds as b;
    run_rows(
        "scene_bounds_follow_the_scene",
        &[
            (
                "a_track_leaves_its_ancestors_bounded",
                b::a_track_leaves_its_ancestors_bounded,
            ),
            (
                "a_child_that_drew_back_shrinks_its_ancestors",
                b::a_child_that_drew_back_shrinks_its_ancestors,
            ),
            (
                "rows_under_one_effect_keep_the_lists_bound",
                b::rows_under_one_effect_keep_the_lists_bound,
            ),
            (
                "rows_under_effects_of_their_own_keep_the_lists_bound",
                b::rows_under_effects_of_their_own_keep_the_lists_bound,
            ),
            (
                "a_row_that_draws_nothing_leaves_the_lists_clip_its_kernel",
                b::a_row_that_draws_nothing_leaves_the_lists_clip_its_kernel,
            ),
            ("a_reach_past_f64_is_none", b::a_reach_past_f64_is_none),
            (
                "a_long_list_keeps_its_bound_as_its_rows_change",
                b::a_long_list_keeps_its_bound_as_its_rows_change,
            ),
            (
                "a_run_across_the_end_of_an_effect_keeps_both_sides",
                b::a_run_across_the_end_of_an_effect_keeps_both_sides,
            ),
            (
                "long_lists_past_those_kept_keep_their_own_bounds",
                b::long_lists_past_those_kept_keep_their_own_bounds,
            ),
            (
                "a_patch_over_a_list_reads_only_what_it_has_to",
                b::a_patch_over_a_list_reads_only_what_it_has_to,
            ),
            (
                "a_stored_bound_keeps_the_strip_of_a_clip_nearest_to_what_it_cuts",
                b::a_stored_bound_keeps_the_strip_of_a_clip_nearest_to_what_it_cuts,
            ),
            (
                "how_far_a_turned_pixel_stands_is_kept_in_pixels",
                b::how_far_a_turned_pixel_stands_is_kept_in_pixels,
            ),
            (
                "an_effect_update_still_holds_its_children",
                b::an_effect_update_still_holds_its_children,
            ),
        ],
    );
}

/// Damage read through each node's chain folded once equals damage read
/// entry by entry on 2 000 random cases (ADR-0304 §4).
#[test]
fn shared_chain_reads_damage_as_each_entry_read_alone() {
    scene_damage::shared_chain_reads_damage_as_each_entry_read_alone();
}

/// A placed boundary lands through the chain of its own parent (ADR-0304 §4).
#[test]
fn a_row_is_damaged_where_its_own_list_showed_it() {
    scene_damage::a_row_is_damaged_where_its_own_list_showed_it();
}

/// A scene version resolves followers and leaders as the tree it flattens to
/// does (ADR-0304 §8).
#[test]
fn a_version_resolves_links_and_annotations_as_its_flattened_tree_does() {
    scene_links::a_version_resolves_links_and_annotations_as_its_flattened_tree_does();
}

/// A composited-layer update shares its content's stream and damages and
/// bounds what a content built afresh with its layers would (ADR-0304 §2,
/// §4).
///
/// Each row runs twice: as production damages an effect update, reading the
/// inside and the chain both versions share once, and reading each
/// version's own. Both damage and publish the same, read for read: the
/// sharing conditions are pinned by this equivalence, since the other
/// operations of a patch cover most of what a wrongly shared read misses.
#[test]
fn scene_effect_update() {
    use scene_effect_update as u;
    let rows: [(&str, u::Row); 6] = [
        (
            "an_effect_update_over_a_moved_slot_folds_each_inside",
            u::an_effect_update_over_a_moved_slot_folds_each_inside,
        ),
        (
            "a_nested_effect_update_damages_its_scope_and_moves_the_bounds",
            u::a_nested_effect_update_damages_its_scope_and_moves_the_bounds,
        ),
        (
            "an_outer_effect_update_damages_its_unchanged_descendants",
            u::an_outer_effect_update_damages_its_unchanged_descendants,
        ),
        (
            "an_effect_update_equals_a_content_built_afresh",
            u::an_effect_update_equals_a_content_built_afresh,
        ),
        (
            "an_update_of_an_effect_and_its_descendant_folds_each_inside",
            u::an_update_of_an_effect_and_its_descendant_folds_each_inside,
        ),
        (
            "an_effect_update_of_a_reparented_boundary_reads_each_versions_chain",
            u::an_effect_update_of_a_reparented_boundary_reads_each_versions_chain,
        ),
    ];
    for (name, row) in rows {
        let (mut shared, mut unshared) = (u::Run::shared(), u::Run::unshared());
        row(&mut shared);
        row(&mut unshared);
        assert!(!shared.seen.is_empty(), "{name}: the row reads its damage");
        assert_eq!(shared.seen, unshared.seen, "{name}");
    }
}

/// A cull steps over whole siblings only, and over nothing that could have
/// landed in its rect (ADR-0304 §9).
#[test]
fn a_cull_steps_over_only_what_cannot_land_in_its_rect() {
    scene_cull::a_cull_steps_over_only_what_cannot_land_in_its_rect();
}

/// A cull asked in walk order answers each entry as one asked about that entry
/// alone (ADR-0304 §9).
#[test]
fn a_cull_asked_in_walk_order_answers_as_one_asked_alone() {
    scene_cull::a_cull_asked_in_walk_order_answers_as_one_asked_alone();
}

/// A walk under a region's cull reaches what its rects' walks reach together
/// (ADR-0304 §9).
#[test]
fn a_region_cull_reaches_what_its_rects_reach() {
    scene_cull::a_region_cull_reaches_what_its_rects_reach();
}

/// An address is read through its node's placement, and one that names no entry
/// is not stepped over (ADR-0304 §9).
#[test]
fn an_address_is_read_where_its_node_stands() {
    scene_cull::an_address_is_read_where_its_node_stands();
}

/// An effect is stepped over with everything under it where what they draw
/// together cannot land in the rect (ADR-0304 §9).
#[test]
fn an_effect_is_stepped_over_with_its_scope() {
    scene_cull::an_effect_is_stepped_over_with_its_scope();
}

/// A clip that cuts part of what it holds is entered in every pixel both touch
/// (ADR-0304 §9).
#[test]
fn a_clip_is_entered_in_a_pixel_beside_what_it_shows() {
    scene_cull::a_clip_is_entered_in_a_pixel_beside_what_it_shows();
}

/// No reader of a scene loses a pixel where ink and its clip meet, however the two are turned
/// (ADR-0304 §4).
#[test]
fn a_pixel_that_shows_ink_through_a_clip_is_never_lost() {
    clipped_ink::a_pixel_that_shows_ink_through_a_clip_is_never_lost();
}

/// Nor one while a motion track turns or scales the two (ADR-0517).
///
/// Red-check: a clip in a motion cuts where the motion is told from alone
/// ```diff
/// src/scene/geometry/chain.rs
/// -                    let past = self.carried + self.spans;
/// +                    let past = self.carried;
/// ```
///
/// Red-check: so does one above an effect that goes
/// ```diff
/// src/scene/geometry/chain.rs
/// -            Link::Clip(..) => ctms.push((ctm, carried + spans)),
/// +            Link::Clip(..) => ctms.push((ctm, carried)),
/// ```
#[test]
fn a_pixel_that_shows_ink_through_a_clip_in_a_motion_is_never_lost() {
    clipped_ink::a_pixel_that_shows_ink_through_a_clip_in_a_motion_is_never_lost();
}

/// A blur a clip cuts is spent there, beside ink that has no bound too (ADR-0517).
#[test]
fn a_blur_beside_ink_without_a_bound_ends_at_the_clip() {
    clipped_ink::a_blur_beside_ink_without_a_bound_ends_at_the_clip();
}

/// A cull flattens each turn out of the plane as the renderer does (ADR-0437).
#[test]
fn nested_turns_land_what_they_hold_on_the_plane() {
    scene_cull::nested_turns_land_what_they_hold_on_the_plane();
}

/// Many siblings, chunks or effects, take a test per block of them
/// (ADR-0304 §9).
#[test]
fn many_siblings_take_a_test_per_block() {
    scene_cull::many_siblings_take_a_test_per_block();
}

/// A content updated an effect at a time is culled as one built anew
/// (ADR-0304 §9).
#[test]
fn an_updated_content_is_culled_as_one_built_anew() {
    scene_cull::an_updated_content_is_culled_as_one_built_anew();
}

/// A cull reads an effect where an update of it alone moved it
/// (ADR-0304 §9, ADR-0367).
#[test]
fn a_cull_reads_an_effect_where_an_update_moved_it() {
    scene_cull::a_cull_reads_an_effect_where_an_update_moved_it();
}

/// `ContentBuilder::truncate` refuses a mark while an effect opened after it is open
/// (ADR-0490 §3).
#[test]
#[should_panic(expected = "BUG: a content is truncated to a mark with an effect opened after it")]
fn a_content_is_not_truncated_under_an_effect_opened_after_the_mark() {
    scene::a_content_is_not_truncated_under_an_effect_opened_after_the_mark();
}

/// `ContentBuilder::truncate` refuses a mark that is not a place of its content
/// (ADR-0490 §3).
#[test]
#[should_panic(expected = "BUG: a content is truncated to a mark that is not a place of it")]
fn a_content_is_not_truncated_to_a_mark_of_another_content() {
    scene::a_content_is_not_truncated_to_a_mark_of_another_content();
}

/// A motion track is a pure function of time: a spring's exact response and a cubic Bézier
/// easing, the layers that carry them, and the scene's account of when they settle
/// (ADR-0439).
#[test]
fn motion_tracks() {
    use track as t;
    run_rows(
        "motion_tracks",
        &[
            (
                "a_spring_follows_its_equation_in_every_damping_case",
                t::a_spring_follows_its_equation_in_every_damping_case,
            ),
            (
                "a_spring_holds_its_rest_from_the_time_it_settles",
                t::a_spring_holds_its_rest_from_the_time_it_settles,
            ),
            (
                "a_spring_released_within_its_rest_distance_is_settled_at_once",
                t::a_spring_released_within_its_rest_distance_is_settled_at_once,
            ),
            (
                "a_retargeted_track_keeps_value_and_velocity",
                t::a_retargeted_track_keeps_value_and_velocity,
            ),
            (
                "a_bezier_track_follows_its_curve",
                t::a_bezier_track_follows_its_curve,
            ),
            (
                "a_scaled_track_draws_its_motion_in_the_new_unit",
                t::a_scaled_track_draws_its_motion_in_the_new_unit,
            ),
            (
                "a_refused_track_names_its_reason",
                t::a_refused_track_names_its_reason,
            ),
            (
                "a_scale_and_a_turn_go_about_their_point",
                t::a_scale_and_a_turn_go_about_their_point,
            ),
            (
                "a_tracked_layer_samples_its_matrix_and_alpha",
                t::a_tracked_layer_samples_its_matrix_and_alpha,
            ),
            (
                "a_scene_reports_when_its_last_track_settles",
                t::a_scene_reports_when_its_last_track_settles,
            ),
            (
                "a_repeating_track_is_even_however_long_it_runs",
                t::a_repeating_track_is_even_however_long_it_runs,
            ),
            (
                "a_stepped_track_changes_on_the_nanosecond",
                t::a_stepped_track_changes_on_the_nanosecond,
            ),
            (
                "a_repeating_track_is_refused_scaled_and_ended",
                t::a_repeating_track_is_refused_scaled_and_ended,
            ),
            (
                "a_scene_tells_when_all_but_the_endless_rest",
                t::a_scene_tells_when_all_but_the_endless_rest,
            ),
        ],
    );
}

/// Sampling tracks at a raster tick allocates nothing (ADR-0439, "Targets").
#[test]
fn sampling_a_track_allocates_nothing() {
    track::sampling_a_track_allocates_nothing();
}

/// A change under a perspective damages the box the camera shows it in (ADR-0437).
#[test]
fn camera_damage() {
    use camera_damage as d;
    run_rows(
        "camera_damage",
        &[
            (
                "a_change_under_a_camera_damages_where_it_is_shown",
                d::a_change_under_a_camera_damages_where_it_is_shown,
            ),
            (
                "another_box_of_a_card_damages_all_of_it",
                d::another_box_of_a_card_damages_all_of_it,
            ),
            (
                "a_card_that_turns_damages_both_its_places",
                d::a_card_that_turns_damages_both_its_places,
            ),
            (
                "a_clip_and_a_blur_under_a_camera_are_read_flat",
                d::a_clip_and_a_blur_under_a_camera_are_read_flat,
            ),
            (
                "a_card_behind_the_camera_damages_nothing",
                d::a_card_behind_the_camera_damages_nothing,
            ),
            (
                "ink_just_past_a_clip_under_a_camera_is_damaged",
                d::ink_just_past_a_clip_under_a_camera_is_damaged,
            ),
            (
                "a_card_flipped_by_half_a_turn_is_seen_through_a_camera",
                d::a_card_flipped_by_half_a_turn_is_seen_through_a_camera,
            ),
            (
                "a_follower_through_a_camera_damages_where_it_is_shown",
                d::a_follower_through_a_camera_damages_where_it_is_shown,
            ),
            (
                "a_page_that_holds_a_card_damages_where_it_shows",
                d::a_page_that_holds_a_card_damages_where_it_shows,
            ),
            (
                "the_clips_around_a_card_page_cut_its_damage",
                d::the_clips_around_a_card_page_cut_its_damage,
            ),
            (
                "a_filter_on_a_card_takes_the_damage_it_reads",
                d::a_filter_on_a_card_takes_the_damage_it_reads,
            ),
            (
                "a_plane_with_a_whole_part_is_drawn_anew_as_a_whole",
                d::a_plane_with_a_whole_part_is_drawn_anew_as_a_whole,
            ),
            (
                "glass_on_a_plane_drawn_in_parts_takes_them_all",
                d::glass_on_a_plane_drawn_in_parts_takes_them_all,
            ),
            (
                "what_stands_beside_a_card_counts_with_the_page_alone",
                d::what_stands_beside_a_card_counts_with_the_page_alone,
            ),
            (
                "a_card_page_with_no_bound_damages_the_window",
                d::a_card_page_with_no_bound_damages_the_window,
            ),
        ],
    );
}

/// A tick damages where its tracks had each layer and where they have it, and the bounds a
/// version stores hold at every tick (ADR-0530).
#[test]
fn track_damage() {
    use track_damage as d;
    run_rows(
        "track_damage",
        &[
            (
                "a_tick_damages_what_its_tracks_changed",
                d::a_tick_damages_what_its_tracks_changed,
            ),
            (
                "a_tick_leaves_out_the_way_between",
                d::a_tick_leaves_out_the_way_between,
            ),
            (
                "a_fade_and_a_clipped_slide_damage_what_they_show",
                d::a_fade_and_a_clipped_slide_damage_what_they_show,
            ),
            (
                "corners_damage_their_boxes_alone",
                d::corners_damage_their_boxes_alone,
            ),
            (
                "sides_damage_strips_along_their_way",
                d::sides_damage_strips_along_their_way,
            ),
            (
                "corners_that_differ_damage_their_own_places",
                d::corners_that_differ_damage_their_own_places,
            ),
            (
                "a_tick_closes_over_the_backdrops_it_meets",
                d::a_tick_closes_over_the_backdrops_it_meets,
            ),
            (
                "a_follower_stands_where_its_leader_stops",
                d::a_follower_stands_where_its_leader_stops,
            ),
            (
                "a_slide_under_a_perspective_damages_where_it_is_shown",
                d::a_slide_under_a_perspective_damages_where_it_is_shown,
            ),
            (
                "a_bound_holds_a_turn_and_a_scale_at_every_time",
                d::a_bound_holds_a_turn_and_a_scale_at_every_time,
            ),
            (
                "a_scale_about_the_middle_is_bounded_by_its_largest_box",
                d::a_scale_about_the_middle_is_bounded_by_its_largest_box,
            ),
            (
                "a_tracks_extent_holds_its_motion",
                d::a_tracks_extent_holds_its_motion,
            ),
        ],
    );
}

/// A tick's damage allocates nothing in a scratch that has the room.
#[test]
fn a_warm_ticks_damage_allocates_nothing() {
    track_damage::a_warm_ticks_damage_allocates_nothing();
}

/// Warm `LayerDiffer::diff` over 200 boundaries allocates zero heap blocks.
#[test]
fn warm_layer_differ_over_200_boundaries_allocates_zero_heap() {
    scene_damage::warm_layer_differ_over_200_boundaries_allocates_zero_heap();
}

/// A version places a leader on the surface through its chain, a follower's
/// resolved placement included, cuts it by every clip on the chain, and
/// gives no placement where the chain or a clip has none on the surface.
#[test]
fn leader_placement() {
    use leader_placement as p;
    run_rows(
        "leader_placement",
        &[
            ("no_clip_on_the_chain", p::no_clip_on_the_chain),
            (
                "a_popup_gives_its_page_past_the_clips_above",
                p::a_popup_gives_its_page_past_the_clips_above,
            ),
            (
                "a_scale_above_a_popup_moves_its_corner_alone",
                p::a_scale_above_a_popup_moves_its_corner_alone,
            ),
            (
                "a_follower_on_the_chain_places_the_leader_and_its_clip",
                p::a_follower_on_the_chain_places_the_leader_and_its_clip,
            ),
            (
                "a_hidden_follower_gives_no_placement",
                p::a_hidden_follower_gives_no_placement,
            ),
            (
                "clips_that_leave_nothing_give_the_zero_rect",
                p::clips_that_leave_nothing_give_the_zero_rect,
            ),
            (
                "a_chain_or_clip_with_no_place_on_the_surface_gives_no_placement",
                p::a_chain_or_clip_with_no_place_on_the_surface_gives_no_placement,
            ),
            (
                "a_link_with_no_leader_gives_no_placement",
                p::a_link_with_no_leader_gives_no_placement,
            ),
            (
                "nested_turns_place_the_leader_and_its_clip_where_they_are_drawn",
                p::nested_turns_place_the_leader_and_its_clip_where_they_are_drawn,
            ),
            (
                "clips_cut_along_each_axis_alike",
                p::clips_cut_along_each_axis_alike,
            ),
            (
                "nested_followers_place_the_leader_to_the_depth_its_origin_resolves",
                p::nested_followers_place_the_leader_to_the_depth_its_origin_resolves,
            ),
            (
                "a_clip_under_a_perspective_covers_its_projected_corners",
                p::a_clip_under_a_perspective_covers_its_projected_corners,
            ),
            (
                "a_clip_with_a_corner_past_the_finite_gives_no_placement",
                p::a_clip_with_a_corner_past_the_finite_gives_no_placement,
            ),
            (
                "a_clip_projected_onto_a_line_covers_nothing",
                p::a_clip_projected_onto_a_line_covers_nothing,
            ),
        ],
    );
}

/// Each new version names the watched leaders it may draw elsewhere: those under what it
/// changed, and no other.
#[test]
fn watched_leaders() {
    use watched_leaders as w;
    run_rows(
        "watched_leaders",
        &[
            (
                "a_patch_names_the_leaders_under_the_effects_it_changed",
                w::a_patch_names_the_leaders_under_the_effects_it_changed,
            ),
            (
                "a_patch_names_the_leaders_under_what_it_changed",
                w::a_patch_names_the_leaders_under_what_it_changed,
            ),
            (
                "a_leader_is_named_as_it_comes_and_goes",
                w::a_leader_is_named_as_it_comes_and_goes,
            ),
            (
                "a_leader_let_go_leaves_nothing_of_the_nodes_over_it",
                w::a_leader_let_go_leaves_nothing_of_the_nodes_over_it,
            ),
            (
                "a_leader_another_chain_places_is_named_each_time",
                w::a_leader_another_chain_places_is_named_each_time,
            ),
            (
                "a_version_out_of_turn_names_every_leader",
                w::a_version_out_of_turn_names_every_leader,
            ),
            (
                "no_patch_moves_a_leader_it_does_not_name",
                w::no_patch_moves_a_leader_it_does_not_name,
            ),
        ],
    );
}

/// A content of many effects updated a few at a time equals it built anew with the same layers
/// ([`scene_effect_update::updates_of_a_crowded_content_equal_it_built_anew`]).
#[test]
fn updates_of_a_crowded_content_equal_it_built_anew() {
    for mut run in [
        scene_effect_update::Run::shared(),
        scene_effect_update::Run::unshared(),
    ] {
        scene_effect_update::updates_of_a_crowded_content_equal_it_built_anew(&mut run);
    }
}

/// An update of many effects is applied in the room of the last one
/// ([`scene_effect_update::an_update_of_many_effects_is_applied_in_kept_room`]).
#[test]
fn an_update_of_many_effects_is_applied_in_kept_room() {
    for mut run in [
        scene_effect_update::Run::shared(),
        scene_effect_update::Run::unshared(),
    ] {
        scene_effect_update::an_update_of_many_effects_is_applied_in_kept_room(&mut run);
    }
}
