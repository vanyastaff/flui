//! Public-API contracts of the compositor tree.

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
mod scene_chunk_update;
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

/// Every part of a boundary a cull holds lands where it asks (ADR-0304 §9).
#[test]
fn a_boundary_a_cull_holds_lands_whole() {
    scene_cull::a_boundary_a_cull_holds_lands_whole();
}

/// A cull holds no boundary that a clip around it cuts (ADR-0304 §9).
///
/// Red-check: hold a boundary by what a clip left of it.
/// ```diff
/// src/scene/cull.rs
/// -    let held = reach == drawn && self.any_rect(|rect| contains(rect, reach));
/// +    let held = self.any_rect(|rect| contains(rect, reach));
/// ```
#[test]
fn a_clip_that_cuts_a_list_keeps_it_from_being_held() {
    scene_cull::a_clip_that_cuts_a_list_keeps_it_from_being_held();
}

/// A walk may go from under an effect to a child beside it without asking about the child's slot.
///
/// Red-check: enter the child from the space the walk stands in.
/// ```diff
/// src/scene/cull.rs
/// -self.leave_to(under);
/// ```
#[test]
fn a_child_beside_a_clip_is_not_cut_by_it() {
    scene_cull::a_child_beside_a_clip_is_not_cut_by_it();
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

/// Sampling tracks at a raster tick allocates nothing (ADR-0439, "Targets").
#[test]
fn sampling_a_track_allocates_nothing() {
    track::sampling_a_track_allocates_nothing();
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
