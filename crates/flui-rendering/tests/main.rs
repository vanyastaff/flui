//! Single-binary consolidation of the flui-rendering integration tests.
//!
//! Each root test file is compiled as a module of one `rendering_it` test
//! binary instead of one binary per file, cutting link time and disk usage.
//! Files stay in place so relative data paths keep working. Scaffolding
//! shared across the modules lives in [`common`].

#![allow(
    clippy::disallowed_methods,
    reason = "tests of this crate that ask for what production may not are not moved yet (ADR-0634 §3)"
)]
mod common;
mod contract_matrices;

#[path = "animation_pipeline.rs"]
mod animation_pipeline;
#[path = "attach_detach_lifecycle.rs"]
mod attach_detach_lifecycle;
#[path = "baseline_reads.rs"]
mod baseline_reads;
#[path = "bounded_drawings.rs"]
mod bounded_drawings;
#[path = "box_predictions.rs"]
mod box_predictions;
#[path = "composite_scopes.rs"]
mod composite_scopes;
#[path = "cross_protocol_layout.rs"]
mod cross_protocol_layout;
#[path = "custom_paint_text.rs"]
mod custom_paint_text;
#[path = "dispose_eviction.rs"]
mod dispose_eviction;
#[path = "dpr_pipeline.rs"]
mod dpr_pipeline;
mod drafts;
#[path = "effect_descriptor_poison.rs"]
mod effect_descriptor_poison;
mod filter_reach;
mod hidden_blocks;
#[path = "hit_test_pipeline.rs"]
mod hit_test_pipeline;
#[path = "intrinsics_cache.rs"]
mod intrinsics_cache;
#[path = "layout_cycle_guard.rs"]
mod layout_cycle_guard;
#[path = "layout_dirty_root.rs"]
mod layout_dirty_root;
mod moved_space;
mod own_moves;
mod shown_box;
#[path = "snapshot_paints.rs"]
mod snapshot_paints;
#[path = "subscriber_panics.rs"]
mod subscriber_panics;
#[path = "text_contrast.rs"]
mod text_contrast;

#[path = "cell_update.rs"]
mod cell_update;
#[path = "frame_unwind.rs"]
mod frame_unwind;

mod follower_places;
#[path = "leader_watch.rs"]
mod leader_watch;

#[path = "child_geometry.rs"]
mod child_geometry;
#[path = "child_parent_data.rs"]
mod child_parent_data;
mod child_transforms;
#[path = "layout_poison.rs"]
mod layout_poison;
mod lazy_demand;
mod left_out_boundaries;
mod left_out_children;
#[path = "mark_wakes.rs"]
mod mark_wakes;
mod measured_children;
#[path = "nan_layout_keys.rs"]
mod nan_layout_keys;

#[path = "render_inspect_reentry.rs"]
mod render_inspect_reentry;

#[path = "retained_boundary_layers.rs"]
mod retained_boundary_layers;

#[path = "nested_boundary_capture.rs"]
mod nested_boundary_capture;

#[path = "boundary_contents.rs"]
mod boundary_contents;

#[path = "described_scroll_position.rs"]
mod described_scroll_position;
#[path = "kept_laid_out.rs"]
mod kept_laid_out;
#[path = "kept_runs.rs"]
mod kept_runs;
#[path = "kept_semantics.rs"]
mod kept_semantics;
#[path = "kept_under_clips.rs"]
mod kept_under_clips;
mod label_parts;
mod nested_turns;
#[path = "paint_before_layout.rs"]
mod paint_before_layout;
#[path = "paint_fragment_snapshot.rs"]
mod paint_fragment_snapshot;
#[path = "paint_panic.rs"]
mod paint_panic;
#[path = "paint_reach.rs"]
mod paint_reach;
#[path = "pipeline_scenarios.rs"]
mod pipeline_scenarios;
#[path = "presented_placement.rs"]
mod presented_placement;
mod presents_to_semantics;
mod random_edits;
mod reading_rank;
#[path = "regions_among_children.rs"]
mod regions_among_children;
#[path = "render_viewport.rs"]
mod render_viewport;
#[path = "resized_scroll_position.rs"]
mod resized_scroll_position;
mod revealed_size;
#[path = "sealed_ids.rs"]
mod sealed_ids;
#[path = "seam_records.rs"]
mod seam_records;
#[path = "semantics_assembly.rs"]
mod semantics_assembly;
#[path = "settled_tracks.rs"]
mod settled_tracks;
#[path = "sliver_direction_matrix.rs"]
mod sliver_direction_matrix;
#[path = "sliver_fill_remaining.rs"]
mod sliver_fill_remaining;
#[path = "sliver_fixed_extent_list.rs"]
mod sliver_fixed_extent_list;
#[path = "sliver_geometry_validation.rs"]
mod sliver_geometry_validation;
#[path = "sliver_grid.rs"]
mod sliver_grid;
#[path = "sliver_hit_direction_matrix.rs"]
mod sliver_hit_direction_matrix;
#[path = "sliver_to_box_adapter.rs"]
mod sliver_to_box_adapter;
#[path = "strategies.rs"]
mod strategies;
#[path = "structural_invalidation.rs"]
mod structural_invalidation;
#[path = "subtree_removal.rs"]
mod subtree_removal;
#[path = "text_context.rs"]
mod text_context;
#[path = "transform_to.rs"]
mod transform_to;

#[path = "numerical_geometry.rs"]
mod numerical_geometry;

/// Execute every named scenario before reporting failures. A failed row's
/// payload is discarded under containment (ADR-0281).
pub(crate) fn run_table(cases: &[(&str, fn())]) {
    let mut failures = Vec::new();
    for &(name, case) in cases {
        if let Err(payload) =
            std::panic::catch_unwind(|| flui_foundation::testing::child::part(name, case))
        {
            failures.push(name);
            flui_foundation::panic::discard_payload(payload);
        }
    }
    assert!(failures.is_empty(), "failed numerical cases: {failures:?}");
}

#[path = "leaf_payload.rs"]
mod leaf_payload;

#[path = "layout_record.rs"]
mod layout_record;

#[path = "virtualizer.rs"]
mod virtualizer;

#[path = "frame_reads.rs"]
mod frame_reads;

#[path = "configured_objects.rs"]
mod configured_objects;
mod one_body_layout;
mod presented_child;
mod several_children;
mod taken_over;
#[path = "tracked_values.rs"]
mod tracked_values;
mod transform_extents;
mod unpainted_marks;
mod what_a_layout_leaves;
#[path = "work_track.rs"]
mod work_track;
