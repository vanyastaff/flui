//! Single-binary consolidation of flui-painting's root integration tests.
//!
//! Each former standalone test target linked the full dependency stack
//! separately; compiling them as modules of one `painting_it` binary cuts
//! link time and `target/` disk. Source files stay in place (see
//! `autotests = false` + `[[test]]` in `Cargo.toml`), so file-relative
//! paths keep working unchanged.
//!
//! Each contract family is one table test: the modules expose plain row
//! functions and the tests below run them, naming every failing row.
//!
//! Convention (mirrors `flui-view/tests/main.rs`): tests that WRITE
//! process-global state get their own [[test]] target instead: the warnings a
//! decoration gives once in a process are in `decoration_warnings`. The crate
//! keeps no process-global font state.

#![allow(
    clippy::disallowed_methods,
    reason = "tests of this crate that ask for what production may not are not moved yet (ADR-0634 §3)"
)]
#[path = "along_a_line.rs"]
mod along_a_line;
#[path = "area_mesh.rs"]
mod area_mesh;
#[path = "caret_contract.rs"]
mod caret_contract;

/// Carets, selection boxes, hit-testing and word boundaries read the layout
/// that measured and painted (ADR-0416 §1).
#[test]
fn caret_contract() {
    use caret_contract as cc;
    run_cases(
        "caret",
        &[
            ("caret_position", cc::caret_position),
            (
                "unbounded_breaking_uses_the_minimum_allocated_width",
                cc::unbounded_breaking_uses_the_minimum_allocated_width,
            ),
            (
                "centered_lines_use_the_tight_allocated_box",
                cc::centered_lines_use_the_tight_allocated_box,
            ),
            (
                "right_aligned_lines_use_the_tight_allocated_box",
                cc::right_aligned_lines_use_the_tight_allocated_box,
            ),
            (
                "loose_centered_lines_stay_inside_the_measured_box",
                cc::loose_centered_lines_stay_inside_the_measured_box,
            ),
            (
                "unbounded_centered_lines_align_without_wrapping",
                cc::unbounded_centered_lines_align_without_wrapping,
            ),
            (
                "rtl_start_aligns_each_line_right",
                cc::rtl_start_aligns_each_line_right,
            ),
            (
                "rtl_end_aligns_each_line_left",
                cc::rtl_end_aligns_each_line_left,
            ),
            (
                "native_rtl_lines_center_in_the_allocated_box",
                cc::native_rtl_lines_center_in_the_allocated_box,
            ),
            (
                "native_rtl_lines_align_to_the_right_edge",
                cc::native_rtl_lines_align_to_the_right_edge,
            ),
            (
                "a_last_kept_soft_line_retains_native_justification",
                cc::a_last_kept_soft_line_retains_native_justification,
            ),
            (
                "trailing_whitespace_does_not_shift_visible_alignment",
                cc::trailing_whitespace_does_not_shift_visible_alignment,
            ),
            (
                "justification_expands_soft_lines_but_not_the_final_line",
                cc::justification_expands_soft_lines_but_not_the_final_line,
            ),
            (
                "justification_leaves_hard_break_lines_unstretched",
                cc::justification_leaves_hard_break_lines_unstretched,
            ),
            (
                "alignment_change_replaces_cached_positions",
                cc::alignment_change_replaces_cached_positions,
            ),
            (
                "ellipsized_lines_align_only_the_kept_text",
                cc::ellipsized_lines_align_only_the_kept_text,
            ),
            (
                "a_word_never_takes_the_line_break_before_it",
                cc::a_word_never_takes_the_line_break_before_it,
            ),
            (
                "two_space_run_word_boundary",
                cc::two_space_run_word_boundary,
            ),
            (
                "byte_offsets_snap_backward_and_clamp_at_the_text_end",
                cc::byte_offsets_snap_backward_and_clamp_at_the_text_end,
            ),
            (
                "a_combining_mark_is_one_hit_target",
                cc::a_combining_mark_is_one_hit_target,
            ),
            (
                "a_zwj_family_is_one_hit_target",
                cc::a_zwj_family_is_one_hit_target,
            ),
            (
                "rtl_paragraph_carets_run_right_to_left",
                cc::rtl_paragraph_carets_run_right_to_left,
            ),
            (
                "mixed_bidi_boxes_carry_their_run_direction",
                cc::mixed_bidi_boxes_carry_their_run_direction,
            ),
            (
                "line_layouts_split_lines_by_direction_in_logical_order",
                cc::line_layouts_split_lines_by_direction_in_logical_order,
            ),
            (
                "a_trailing_newline_puts_the_caret_on_the_empty_line",
                cc::a_trailing_newline_puts_the_caret_on_the_empty_line,
            ),
            (
                "crlf_is_one_break_for_carets",
                cc::crlf_is_one_break_for_carets,
            ),
            (
                "a_vertical_tab_and_a_form_feed_are_text_of_their_line",
                cc::a_vertical_tab_and_a_form_feed_are_text_of_their_line,
            ),
            (
                "multi_line_selection_boxes_follow_their_line",
                cc::multi_line_selection_boxes_follow_their_line,
            ),
            (
                "carets_sit_on_the_painted_glyphs",
                cc::carets_sit_on_the_painted_glyphs,
            ),
            (
                "a_soft_wrap_caret_follows_its_affinity",
                cc::a_soft_wrap_caret_follows_its_affinity,
            ),
            (
                "lines_answer_their_bounds_and_the_line_of_a_caret",
                cc::lines_answer_their_bounds_and_the_line_of_a_caret,
            ),
            (
                "truncated_text_without_an_ellipsis_stays_in_its_kept_line",
                cc::truncated_text_without_an_ellipsis_stays_in_its_kept_line,
            ),
            (
                "line_metrics_index_each_line",
                cc::line_metrics_index_each_line,
            ),
            (
                "a_lam_alef_ligature_is_one_glyph_and_two_caret_stops",
                cc::a_lam_alef_ligature_is_one_glyph_and_two_caret_stops,
            ),
        ],
    );
}
#[path = "bitmap_strike.rs"]
mod bitmap_strike;
#[path = "blur_kernel.rs"]
mod blur_kernel;
#[path = "bounded_drawing.rs"]
mod bounded_drawing;
#[path = "device_kernel.rs"]
mod device_kernel;
#[path = "filter_identity.rs"]
mod filter_identity;
#[path = "filter_parameters.rs"]
mod filter_parameters;
#[path = "fragment_program.rs"]
mod fragment_program;
#[path = "glyph_key.rs"]
mod glyph_key;
#[path = "glyph_mask.rs"]
mod glyph_mask;
#[path = "local_reach.rs"]
mod local_reach;

/// Every non-colour glyph mask the rasterizer draws has one channel
/// (`GlyphContent::Mask`, `data.len() == width * height`) without stripes, and is
/// the middle one of three with them (ADR-0528 §1).
#[test]
fn glyph_masks_are_one_channel() {
    glyph_mask::glyph_masks_are_one_channel();
}

/// Red is the coverage of the left stripe of an LCD pixel, blue of the right one (ADR-0528 §1).
#[test]
fn the_left_stripe_covers_what_lies_left() {
    glyph_mask::the_left_stripe_covers_what_lies_left();
}

/// What a glyph key holds and how the rasterizer draws it: a key's size
/// step and `COLR` foreground, and a bitmap strike drawn at another size
/// than its own (ADR-0413 §2, ADR-0416 §5).
#[test]
fn glyph_raster_contract() {
    run_cases(
        "glyph_raster",
        &[
            (
                "a_strike_drawn_smaller_averages_the_texels_each_pixel_covers",
                bitmap_strike::a_strike_drawn_smaller_averages_the_texels_each_pixel_covers,
            ),
            (
                "a_strike_drawn_larger_interpolates_between_its_texels",
                bitmap_strike::a_strike_drawn_larger_interpolates_between_its_texels,
            ),
            (
                "a_key_rounds_its_size_to_the_step_and_a_size_under_half_a_step_draws_nothing",
                glyph_key::a_key_rounds_its_size_to_the_step_and_a_size_under_half_a_step_draws_nothing,
            ),
            (
                "only_a_glyph_whose_colour_paint_reads_the_foreground_is_keyed_with_it",
                glyph_key::only_a_glyph_whose_colour_paint_reads_the_foreground_is_keyed_with_it,
            ),
            (
                "the_face_names_its_color_glyphs",
                glyph_key::the_face_names_its_color_glyphs,
            ),
            (
                "a_color_image_lies_where_its_raster_lies",
                glyph_key::a_color_image_lies_where_its_raster_lies,
            ),
        ],
    );
}
#[path = "svg_glyph.rs"]
mod svg_glyph;
#[path = "svg_glyph_bounds.rs"]
mod svg_glyph_bounds;
#[path = "svg_glyph_cache.rs"]
mod svg_glyph_cache;
#[path = "svg_glyph_paint.rs"]
mod svg_glyph_paint;

/// An `SVG ` glyph is read by the bounded subset interpreter into the
/// colour-glyph canvas, its colour resolved at the raster, and draws its
/// outline where it uses more (ADR-0476).
#[test]
fn svg_glyph_contract() {
    use svg_glyph as sg;
    run_cases(
        "svg_glyph",
        &[
            (
                "an_svg_glyph_matches_its_reference",
                sg::an_svg_glyph_matches_its_reference,
            ),
            (
                "an_arc_in_an_svg_glyph_draws_its_circle",
                sg::an_arc_in_an_svg_glyph_draws_its_circle,
            ),
            (
                "each_branch_of_the_subset_draws_what_svg_specifies",
                svg_glyph_paint::each_branch_of_the_subset_draws_what_svg_specifies,
            ),
            (
                "current_color_follows_the_run",
                sg::current_color_follows_the_run,
            ),
            (
                "a_colr_paint_too_large_gives_way_to_the_svg_glyph_in_the_runs_colour",
                sg::a_colr_paint_too_large_gives_way_to_the_svg_glyph_in_the_runs_colour,
            ),
            (
                "a_palette_variable_takes_its_entry_or_fallback",
                sg::a_palette_variable_takes_its_entry_or_fallback,
            ),
            (
                "each_bound_draws_at_its_limit_and_refuses_past_it",
                svg_glyph_bounds::each_bound_draws_at_its_limit_and_refuses_past_it,
            ),
            (
                "svg_bounds_refuse_before_their_work",
                svg_glyph_bounds::svg_bounds_refuse_before_their_work,
            ),
            (
                "a_gzip_document_is_read_by_its_header",
                svg_glyph_bounds::a_gzip_document_is_read_by_its_header,
            ),
            (
                "a_glyph_of_more_passes_has_a_smaller_image_side",
                svg_glyph_bounds::a_glyph_of_more_passes_has_a_smaller_image_side,
            ),
            (
                "the_glyph_cache_keeps_512_entries",
                svg_glyph_cache::the_glyph_cache_keeps_512_entries,
            ),
            (
                "the_glyph_cache_drops_the_least_recent_past_its_bytes",
                svg_glyph_cache::the_glyph_cache_drops_the_least_recent_past_its_bytes,
            ),
            (
                "a_document_is_inflated_once_for_its_glyphs",
                svg_glyph_cache::a_document_is_inflated_once_for_its_glyphs,
            ),
            (
                "records_at_one_offset_read_the_bytes_their_lengths_name",
                svg_glyph_cache::records_at_one_offset_read_the_bytes_their_lengths_name,
            ),
            (
                "a_refusal_is_kept_before_its_event",
                svg_glyph_cache::a_refusal_is_kept_before_its_event,
            ),
            (
                "one_glyphs_refusal_leaves_its_neighbours",
                sg::one_glyphs_refusal_leaves_its_neighbours,
            ),
            (
                "a_refused_svg_glyph_is_read_once",
                sg::a_refused_svg_glyph_is_read_once,
            ),
            (
                "a_vector_colour_glyph_keeps_its_subpixel_offset",
                sg::a_vector_colour_glyph_keeps_its_subpixel_offset,
            ),
        ],
    );
}

/// A glyph converts in time linear in its paths (ADR-0476): its own
/// test, so the timing runs alone in its process under nextest.
#[test]
fn an_svg_glyph_converts_in_time_linear_in_its_paths() {
    svg_glyph::an_svg_glyph_converts_in_time_linear_in_its_paths();
}
#[path = "support/cases.rs"]
mod cases;
#[path = "clipped_extent.rs"]
mod clipped_extent;
#[path = "clippy_configuration.rs"]
mod clippy_configuration;
#[path = "color_blend.rs"]
mod color_blend;
#[path = "color_property.rs"]
mod color_property;
#[path = "color_ramp.rs"]
mod color_ramp;
#[path = "compile_fail.rs"]
mod compile_fail;
#[path = "damage_extent.rs"]
mod damage_extent;
#[path = "decoration_unit.rs"]
mod decoration_unit;
#[path = "dictionary_lines.rs"]
mod dictionary_lines;
#[path = "flutter_text_corpus.rs"]
mod flutter_text_corpus;

/// A text breaks into the lines Flutter breaks it into, and its carets and points lie as there.
#[test]
fn every_text_of_the_corpus_breaks_and_stands_as_in_flutter() {
    flutter_text_corpus::every_text_of_the_corpus_breaks_and_stands_as_in_flutter();
}
#[path = "font_assets.rs"]
mod font_assets;
#[path = "font_registration.rs"]
mod font_registration;
#[path = "support/foreign_image.rs"]
mod foreign_image;

/// The image decode property bounds the largest block a decode asks for.
#[global_allocator]
static ALLOCATOR: flui_foundation::testing::heap::CountingAllocator =
    flui_foundation::testing::heap::CountingAllocator;
#[path = "glass_lens.rs"]
mod glass_lens;
#[path = "golden_store.rs"]
mod golden_store;
#[path = "host_faces_oracle.rs"]
mod host_faces_oracle;
#[path = "hue_lerp.rs"]
mod hue_lerp;
#[path = "hyphenation.rs"]
mod hyphenation;
#[path = "image_decode.rs"]
mod image_decode;
#[path = "image_gain_map.rs"]
mod image_gain_map;
#[path = "image_hdr.rs"]
mod image_hdr;
#[path = "image_orientation.rs"]
mod image_orientation;
#[path = "image_placement.rs"]
mod image_placement;
#[path = "image_profile.rs"]
mod image_profile;
#[path = "ktx2_decode.rs"]
mod ktx2_decode;
#[path = "line_mesh.rs"]
mod line_mesh;
#[path = "logical_anchors.rs"]
mod logical_anchors;
#[path = "long_text.rs"]
mod long_text;
#[path = "mesh_gradient.rs"]
mod mesh_gradient;
#[path = "support/painting_warnings.rs"]
mod painting_warnings;
#[path = "parley_metrics_oracle.rs"]
mod parley_metrics_oracle;
#[path = "parley_oracle.rs"]
mod parley_oracle;
#[path = "path_geometry.rs"]
mod path_geometry;
#[path = "perspective_refusal.rs"]
mod perspective_refusal;
#[path = "support/png_chunks.rs"]
mod png_chunks;
#[path = "recording.rs"]
mod recording;
#[path = "rich_text_example.rs"]
mod rich_text_example;
#[path = "scene3d_animations.rs"]
mod scene3d_animations;
#[path = "scene3d_bent_rays.rs"]
mod scene3d_bent_rays;
#[path = "scene3d_contract.rs"]
mod scene3d_contract;
#[path = "scene3d_cutout_rays.rs"]
mod scene3d_cutout_rays;
#[path = "scene3d_environment_map.rs"]
mod scene3d_environment_map;
#[path = "scene3d_glb_draco.rs"]
mod scene3d_glb_draco;
#[path = "scene3d_glb_layout.rs"]
mod scene3d_glb_layout;
#[path = "scene3d_glb_lights.rs"]
mod scene3d_glb_lights;
#[path = "scene3d_glb_maps.rs"]
mod scene3d_glb_maps;
#[path = "scene3d_glb_packed.rs"]
mod scene3d_glb_packed;
#[path = "scene3d_glb_quantized.rs"]
mod scene3d_glb_quantized;
#[path = "scene3d_gltf_files.rs"]
mod scene3d_gltf_files;
#[path = "scene3d_mesh_tree.rs"]
mod scene3d_mesh_tree;
#[path = "scene3d_morph_targets.rs"]
mod scene3d_morph_targets;
#[path = "scene3d_poses.rs"]
mod scene3d_poses;
#[path = "scene3d_second_uvs.rs"]
mod scene3d_second_uvs;
#[path = "scene3d_skins.rs"]
mod scene3d_skins;
#[path = "scene3d_vertex_colors.rs"]
mod scene3d_vertex_colors;

#[test]
fn scene3d_contract() {
    use scene3d_contract as s3d;
    run_cases(
        "scene3d",
        &[
            (
                "glb_roundtrip_and_malformed_chunk_rejection",
                s3d::glb_roundtrip_and_malformed_chunk_rejection,
            ),
            (
                "the_made_meshes_face_outwards_and_carry_pictures_unmirrored",
                s3d::the_made_meshes_face_outwards_and_carry_pictures_unmirrored,
            ),
            (
                "bvh_sah_split_and_watertight_raycast",
                s3d::bvh_sah_split_and_watertight_raycast,
            ),
            (
                "scene3d_draw_ops_bounds_finiteness_and_fingerprint",
                s3d::scene3d_draw_ops_bounds_finiteness_and_fingerprint,
            ),
            (
                "a_ray_answers_every_instance_nearest_first",
                s3d::a_ray_answers_every_instance_nearest_first,
            ),
            (
                "punctual_lights_and_radiance_reach_equality_and_fingerprint",
                s3d::punctual_lights_and_radiance_reach_equality_and_fingerprint,
            ),
            (
                "security_and_validator_hardening",
                s3d::security_and_validator_hardening,
            ),
            (
                "a_generated_tangent_knows_a_mirrored_mapping",
                s3d::a_generated_tangent_knows_a_mirrored_mapping,
            ),
            (
                "a_glb_base_color_factor_is_linear",
                s3d::a_glb_base_color_factor_is_linear,
            ),
            (
                "a_glb_material_takes_gltfs_defaults",
                s3d::a_glb_material_takes_gltfs_defaults,
            ),
            (
                "content_hash_follows_equality_and_every_builder",
                s3d::content_hash_follows_equality_and_every_builder,
            ),
        ],
    );
}
#[path = "inline_boxes.rs"]
mod inline_boxes;
#[path = "placeholder_spans.rs"]
mod placeholder_spans;
#[path = "shape_cache.rs"]
mod shape_cache;
#[path = "shapes_contract.rs"]
mod shapes_contract;
#[path = "shared_text.rs"]
mod shared_text;
#[path = "side_steps.rs"]
mod side_steps;
#[path = "skip_ink.rs"]
mod skip_ink;
#[path = "soft_hyphen.rs"]
mod soft_hyphen;
#[path = "text_boundaries.rs"]
mod text_boundaries;
#[path = "text_context.rs"]
mod text_context;
#[path = "text_counted_lines.rs"]
mod text_counted_lines;
#[path = "text_decorations.rs"]
mod text_decorations;
#[path = "text_fill.rs"]
mod text_fill;
#[path = "text_memory.rs"]
mod text_memory;

/// A laid-out text keeps the heap it fills, not the room of the buffers it was built in.
#[test]
fn text_memory_contract() {
    use text_memory as tm;
    run_cases(
        "text_memory",
        &[
            (
                "a_caret_places_every_line_in_a_few_blocks",
                tm::a_caret_places_every_line_in_a_few_blocks,
            ),
            (
                "a_label_holds_what_its_line_shows",
                tm::a_label_holds_what_its_line_shows,
            ),
            (
                "a_changed_label_is_shaped_in_the_contexts_buffers",
                tm::a_changed_label_is_shaped_in_the_contexts_buffers,
            ),
            (
                "a_text_measured_after_a_label_unlike_it_keeps_what_it_fills",
                tm::a_text_measured_after_a_label_unlike_it_keeps_what_it_fills,
            ),
            (
                "a_text_keeps_the_heap_it_fills",
                tm::a_text_keeps_the_heap_it_fills,
            ),
            (
                "a_new_text_asks_for_what_it_keeps",
                tm::a_new_text_asks_for_what_it_keeps,
            ),
            (
                "a_changed_text_is_shaped_where_the_last_one_was",
                tm::a_changed_text_is_shaped_where_the_last_one_was,
            ),
            (
                "a_question_before_the_layout_keeps_the_buffers",
                tm::a_question_before_the_layout_keeps_the_buffers,
            ),
            (
                "a_text_does_not_keep_the_room_of_one_unlike_it",
                tm::a_text_does_not_keep_the_room_of_one_unlike_it,
            ),
            (
                "a_text_shaped_again_keeps_the_heap_it_fills",
                tm::a_text_shaped_again_keeps_the_heap_it_fills,
            ),
            (
                "a_further_layout_is_counted_with_the_room_of_its_lines",
                tm::a_further_layout_is_counted_with_the_room_of_its_lines,
            ),
            (
                "the_cache_counts_what_its_texts_hold",
                tm::the_cache_counts_what_its_texts_hold,
            ),
        ],
    );
}

/// A text is filled with a colour or a gradient, laid over the text it was set for (ADR-0509).
#[test]
fn text_fill_contract() {
    use text_fill as tf;
    run_cases(
        "text_fill",
        &[
            (
                "a_gradient_is_laid_over_the_text_it_was_set_for",
                tf::a_gradient_is_laid_over_the_text_it_was_set_for,
            ),
            (
                "a_new_gradient_shapes_and_lays_out_nothing",
                tf::a_new_gradient_shapes_and_lays_out_nothing,
            ),
            (
                "a_colour_given_at_paint_fills_what_names_none",
                tf::a_colour_given_at_paint_fills_what_names_none,
            ),
            (
                "two_trees_over_one_shaping_keep_their_gradients",
                tf::two_trees_over_one_shaping_keep_their_gradients,
            ),
            (
                "each_word_has_the_fill_of_its_own",
                tf::each_word_has_the_fill_of_its_own,
            ),
            (
                "a_fill_no_text_shows_changes_nothing",
                tf::a_fill_no_text_shows_changes_nothing,
            ),
            (
                "a_decoration_takes_the_gradient_of_its_glyphs",
                tf::a_decoration_takes_the_gradient_of_its_glyphs,
            ),
            (
                "a_gradient_that_cannot_be_drawn_paints_its_flat_colour",
                tf::a_gradient_that_cannot_be_drawn_paints_its_flat_colour,
            ),
            ("fills_are_interpolated", tf::fills_are_interpolated),
            ("a_long_text_is_one_box", tf::a_long_text_is_one_box),
            (
                "a_long_text_is_filled_from_its_top_however_far_down",
                tf::a_long_text_is_filled_from_its_top_however_far_down,
            ),
        ],
    );
}
#[path = "text_layout_pipeline.rs"]
mod text_layout_pipeline;
#[path = "text_overflow.rs"]
mod text_overflow;

/// What does not fit its box is hidden, an ellipsis stands for it, and what the ellipsis
/// stands for has a place (ADR-0503).
#[test]
fn text_overflow_contract() {
    use text_overflow as to;
    run_cases(
        "text_overflow",
        &[
            (
                "what_is_kept_is_the_longest_that_fits",
                to::what_is_kept_is_the_longest_that_fits,
            ),
            (
                "a_cut_word_is_filled_up_to_the_ellipsis",
                to::a_cut_word_is_filled_up_to_the_ellipsis,
            ),
            (
                "a_carriage_return_takes_no_room_beside_the_ellipsis",
                to::a_carriage_return_takes_no_room_beside_the_ellipsis,
            ),
            (
                "a_box_without_room_shows_the_ellipsis_alone",
                to::a_box_without_room_shows_the_ellipsis_alone,
            ),
            (
                "the_ellipsis_stands_where_the_text_goes_on",
                to::the_ellipsis_stands_where_the_text_goes_on,
            ),
            (
                "a_cut_line_has_the_box_of_what_it_shows",
                to::a_cut_line_has_the_box_of_what_it_shows,
            ),
            (
                "the_ellipsis_is_painted_as_the_root_is",
                to::the_ellipsis_is_painted_as_the_root_is,
            ),
            (
                "what_is_drawn_behind_hanging_space_is_measured",
                to::what_is_drawn_behind_hanging_space_is_measured,
            ),
            (
                "a_box_keeps_the_lines_it_is_high_for",
                to::a_box_keeps_the_lines_it_is_high_for,
            ),
            (
                "the_ellipsis_is_the_place_of_the_hidden_text",
                to::the_ellipsis_is_the_place_of_the_hidden_text,
            ),
            (
                "a_drag_of_a_cut_label_shapes_nothing",
                to::a_drag_of_a_cut_label_shapes_nothing,
            ),
            (
                "a_drag_over_letters_set_back_hides_what_a_fresh_label_does",
                to::a_drag_over_letters_set_back_hides_what_a_fresh_label_does,
            ),
        ],
    );
}

#[path = "text_overflow_unit.rs"]
mod text_overflow_unit;
#[path = "text_paint_attributes.rs"]
mod text_paint_attributes;
#[path = "text_painter_unit.rs"]
mod text_painter_unit;
#[path = "text_probe.rs"]
mod text_probe;

/// What a measurement shapes of a text not laid out yet serves the questions after it and
/// the layout.
#[test]
fn text_probe_contract() {
    use text_probe as tp;
    run_cases(
        "text_probe",
        &[
            (
                "a_text_asked_before_its_layout_is_shaped_once",
                tp::a_text_asked_before_its_layout_is_shaped_once,
            ),
            (
                "a_label_is_shaped_again_once",
                tp::a_label_is_shaped_again_once,
            ),
            (
                "a_painter_keeps_the_lines_only_it_has",
                tp::a_painter_keeps_the_lines_only_it_has,
            ),
            (
                "a_measured_label_is_laid_out_as_it_is",
                tp::a_measured_label_is_laid_out_as_it_is,
            ),
            (
                "a_text_laid_out_answers_for_other_boxes_without_shaping",
                tp::a_text_laid_out_answers_for_other_boxes_without_shaping,
            ),
            (
                "a_text_asked_before_answers_as_a_fresh_one",
                tp::a_text_asked_before_answers_as_a_fresh_one,
            ),
            (
                "asking_moves_no_line_of_the_layout",
                tp::asking_moves_no_line_of_the_layout,
            ),
            (
                "a_change_after_a_question_is_what_the_next_one_reads",
                tp::a_change_after_a_question_is_what_the_next_one_reads,
            ),
            (
                "a_question_under_other_fonts_or_sizes_is_shaped_for_them",
                tp::a_question_under_other_fonts_or_sizes_is_shaped_for_them,
            ),
            (
                "a_refused_question_leaves_the_next_one_its_answer",
                tp::a_refused_question_leaves_the_next_one_its_answer,
            ),
            (
                "a_measured_text_is_answered_at_the_sizes_it_was_shaped_at",
                tp::a_measured_text_is_answered_at_the_sizes_it_was_shaped_at,
            ),
        ],
    );
}

#[path = "text_rewrap.rs"]
mod text_rewrap;
#[path = "values.rs"]
mod values;

use cases::run_cases;

/// The lines counted for a width from the sums of a shaped text are the lines the
/// breaker gives it there, and what was read off the lines before goes with them.
#[test]
fn text_counted_lines_contract() {
    use text_counted_lines as tc;
    run_cases(
        "text_counted_lines",
        &[
            (
                "a_text_fits_the_width_it_says_it_has",
                tc::a_text_fits_the_width_it_says_it_has,
            ),
            (
                "a_line_whose_last_space_is_shaped_again_fits_its_own_width",
                tc::a_line_whose_last_space_is_shaped_again_fits_its_own_width,
            ),
            (
                "a_caret_behind_the_last_break_is_on_the_line_it_opens",
                tc::a_caret_behind_the_last_break_is_on_the_line_it_opens,
            ),
            (
                "a_width_that_drops_lines_sets_the_ellipsis",
                tc::a_width_that_drops_lines_sets_the_ellipsis,
            ),
            (
                "an_ellipsis_alone_on_a_line_is_a_line",
                tc::an_ellipsis_alone_on_a_line_is_a_line,
            ),
            (
                "a_line_that_fits_by_a_rounding_is_as_wide_as_each_box",
                tc::a_line_that_fits_by_a_rounding_is_as_wide_as_each_box,
            ),
            (
                "what_is_drawn_beside_the_glyphs_moves_with_the_lines",
                tc::what_is_drawn_beside_the_glyphs_moves_with_the_lines,
            ),
            (
                "lines_read_at_every_width_are_placed_in_one_layout",
                tc::lines_read_at_every_width_are_placed_in_one_layout,
            ),
            (
                "placed_lines_stand_where_a_fresh_layout_has_them",
                tc::placed_lines_stand_where_a_fresh_layout_has_them,
            ),
        ],
    );
}

/// A painter laid out again at another width takes the text it shaped there, and
/// lays out what a fresh shaping at that width does.
#[test]
fn text_rewrap_contract() {
    use text_rewrap as tr;
    run_cases(
        "text_rewrap",
        &[
            (
                "a_new_width_takes_the_shaped_text_without_shaping",
                tr::a_new_width_takes_the_shaped_text_without_shaping,
            ),
            (
                "new_text_at_a_new_width_is_shaped",
                tr::new_text_at_a_new_width_is_shaped,
            ),
            (
                "a_layout_broken_again_lays_out_what_a_fresh_one_does",
                tr::a_layout_broken_again_lays_out_what_a_fresh_one_does,
            ),
            (
                "a_dragged_paragraph_is_broken_only_where_sums_do_not_tell_its_lines",
                tr::a_dragged_paragraph_is_broken_only_where_sums_do_not_tell_its_lines,
            ),
            (
                "a_dragged_layout_lays_out_what_a_fresh_one_does",
                tr::a_dragged_layout_lays_out_what_a_fresh_one_does,
            ),
            (
                "words_a_line_edge_reshapes_lay_out_what_a_fresh_one_does",
                tr::words_a_line_edge_reshapes_lay_out_what_a_fresh_one_does,
            ),
            (
                "a_space_at_the_end_is_measured_at_every_width",
                tr::a_space_at_the_end_is_measured_at_every_width,
            ),
            (
                "a_width_that_moves_no_line_keeps_the_painting",
                tr::a_width_that_moves_no_line_keeps_the_painting,
            ),
            (
                "a_text_that_fits_moves_where_a_fresh_one_does",
                tr::a_text_that_fits_moves_where_a_fresh_one_does,
            ),
            (
                "any_text_dragged_lays_out_what_a_fresh_one_does",
                tr::any_text_dragged_lays_out_what_a_fresh_one_does,
            ),
            (
                "a_text_taken_to_another_box_is_what_a_fresh_one_is",
                tr::a_text_taken_to_another_box_is_what_a_fresh_one_is,
            ),
            (
                "an_ellipsis_that_hides_nothing_changes_nothing",
                tr::an_ellipsis_that_hides_nothing_changes_nothing,
            ),
            (
                "a_paragraph_nobody_reads_is_laid_out_by_addition",
                tr::a_paragraph_nobody_reads_is_laid_out_by_addition,
            ),
            (
                "a_paragraph_nobody_read_in_a_narrow_box_is_right_in_a_wide_one",
                tr::a_paragraph_nobody_read_in_a_narrow_box_is_right_in_a_wide_one,
            ),
            (
                "a_second_move_reads_where_the_lines_may_end",
                tr::a_second_move_reads_where_the_lines_may_end,
            ),
            (
                "a_line_past_the_limit_widens_nothing",
                tr::a_line_past_the_limit_widens_nothing,
            ),
            (
                "a_least_width_moves_the_size_where_no_line_moves",
                tr::a_least_width_moves_the_size_where_no_line_moves,
            ),
            (
                "a_dry_measure_answers_as_a_layout_does",
                tr::a_dry_measure_answers_as_a_layout_does,
            ),
            (
                "a_recoloured_layout_broken_again_paints_its_new_colours",
                tr::a_recoloured_layout_broken_again_paints_its_new_colours,
            ),
            (
                "a_measuring_canvas_learns_the_extent_a_drawing_has",
                tr::a_measuring_canvas_learns_the_extent_a_drawing_has,
            ),
            (
                "a_measure_collects_no_glyph",
                tr::a_measure_collects_no_glyph,
            ),
            (
                "an_end_two_pieces_from_a_kerned_letter_is_asked_of_parley",
                tr::an_end_two_pieces_from_a_kerned_letter_is_asked_of_parley,
            ),
            (
                "a_measure_of_a_gradient_copies_no_layout",
                tr::a_measure_of_a_gradient_copies_no_layout,
            ),
            (
                "a_measure_places_no_line_for_what_is_beside_its_glyphs",
                tr::a_measure_places_no_line_for_what_is_beside_its_glyphs,
            ),
            (
                "a_recolour_before_the_first_drawing_is_drawn",
                tr::a_recolour_before_the_first_drawing_is_drawn,
            ),
            (
                "a_paragraph_collects_its_glyphs_when_it_is_drawn",
                tr::a_paragraph_collects_its_glyphs_when_it_is_drawn,
            ),
            (
                "a_width_that_moves_no_line_asks_the_heap_for_nothing",
                tr::a_width_that_moves_no_line_asks_the_heap_for_nothing,
            ),
            (
                "a_subscriber_may_draw_the_text_whose_drawing_it_hears_of",
                tr::a_subscriber_may_draw_the_text_whose_drawing_it_hears_of,
            ),
        ],
    );
}

#[test]
fn path_geometry_contract() {
    run_cases(
        "path_geometry",
        &[
            (
                "length_traces_what_a_stroke_draws",
                path_geometry::length_traces_what_a_stroke_draws,
            ),
            (
                "a_half_trim_keeps_the_first_half",
                path_geometry::a_half_trim_keeps_the_first_half,
            ),
            (
                "a_trim_with_start_after_end_wraps_through_the_start",
                path_geometry::a_trim_with_start_after_end_wraps_through_the_start,
            ),
            (
                "a_trim_across_contours_keeps_each_piece_apart",
                path_geometry::a_trim_across_contours_keeps_each_piece_apart,
            ),
            (
                "degenerate_trims_are_empty_and_finite",
                path_geometry::degenerate_trims_are_empty_and_finite,
            ),
            (
                "a_quadratic_with_its_control_on_an_end_points_along_the_chord",
                path_geometry::a_quadratic_with_its_control_on_an_end_points_along_the_chord,
            ),
            (
                "a_cubic_with_controls_on_an_end_points_at_the_next_control",
                path_geometry::a_cubic_with_controls_on_an_end_points_at_the_next_control,
            ),
            (
                "a_query_answers_where_a_cut_at_its_distance_ends",
                path_geometry::a_query_answers_where_a_cut_at_its_distance_ends,
            ),
            (
                "transform_maps_the_curves_and_refuses_perspective",
                path_geometry::transform_maps_the_curves_and_refuses_perspective,
            ),
            (
                "lerp_morphs_compatible_paths_only",
                path_geometry::lerp_morphs_compatible_paths_only,
            ),
            (
                "a_drawn_rounded_rectangle_moves_without_copying_its_curves",
                path_geometry::a_drawn_rounded_rectangle_moves_without_copying_its_curves,
            ),
            (
                "a_shape_reads_alike_before_and_after_its_curves_are_built",
                path_geometry::a_shape_reads_alike_before_and_after_its_curves_are_built,
            ),
            (
                "a_path_holds_the_corners_it_is_drawn_with",
                path_geometry::a_path_holds_the_corners_it_is_drawn_with,
            ),
            (
                "a_corner_square_on_one_axis_takes_no_room_from_the_others",
                path_geometry::a_corner_square_on_one_axis_takes_no_room_from_the_others,
            ),
            (
                "a_moved_pill_keeps_radii_that_fit_its_sides",
                path_geometry::a_moved_pill_keeps_radii_that_fit_its_sides,
            ),
            (
                "boolean_union_of_dense_comb_keeps_its_crossings_and_gaps",
                path_geometry::boolean_union_of_dense_comb_keeps_its_crossings_and_gaps,
            ),
        ],
    );
}

#[path = "path_svg.rs"]
mod path_svg;

/// SVG path data becomes the curves it draws, and curves become data that reads back as them.
#[test]
fn path_svg_contract() {
    run_cases(
        "path_svg",
        &[
            (
                "each_command_reads_as_its_segment",
                path_svg::each_command_reads_as_its_segment,
            ),
            (
                "a_smooth_curve_reflects_a_curve_of_its_own_kind",
                path_svg::a_smooth_curve_reflects_a_curve_of_its_own_kind,
            ),
            (
                "a_close_returns_to_the_start_of_its_contour",
                path_svg::a_close_returns_to_the_start_of_its_contour,
            ),
            (
                "an_arc_is_the_one_its_flags_choose",
                path_svg::an_arc_is_the_one_its_flags_choose,
            ),
            (
                "an_arc_follows_its_ellipse_as_it_is_turned",
                path_svg::an_arc_follows_its_ellipse_as_it_is_turned,
            ),
            (
                "an_arc_its_radii_do_not_fit_is_still_drawn",
                path_svg::an_arc_its_radii_do_not_fit_is_still_drawn,
            ),
            (
                "an_arc_is_turned_by_what_is_left_of_its_half_turns",
                path_svg::an_arc_is_turned_by_what_is_left_of_its_half_turns,
            ),
            (
                "a_half_circle_is_two_curves_in_every_direction",
                path_svg::a_half_circle_is_two_curves_in_every_direction,
            ),
            (
                "an_all_but_straight_arc_stays_on_its_chord",
                path_svg::an_all_but_straight_arc_stays_on_its_chord,
            ),
            (
                "extreme_numbers_give_a_finite_path_or_an_error",
                path_svg::extreme_numbers_give_a_finite_path_or_an_error,
            ),
            (
                "malformed_data_is_refused",
                path_svg::malformed_data_is_refused,
            ),
            (
                "a_path_reads_back_as_it_was_written",
                path_svg::a_path_reads_back_as_it_was_written,
            ),
        ],
    );
}

#[test]
fn parley_oracle_contract() {
    run_cases(
        "parley_oracle",
        &[
            (
                "glyph_images_admit_only_complete_mask_and_color_buffers",
                parley_oracle::glyph_images_admit_only_complete_mask_and_color_buffers,
            ),
            (
                "rasterizer_matches_the_recorded_reference",
                parley_oracle::rasterizer_matches_the_recorded_reference,
            ),
            (
                "rasterizing_a_key_twice_draws_the_same_bitmap",
                parley_oracle::rasterizing_a_key_twice_draws_the_same_bitmap,
            ),
            (
                "embolden_weight_is_the_weight_the_face_lacks",
                parley_oracle::embolden_weight_is_the_weight_the_face_lacks,
            ),
            (
                "synthetic_bold_grows_a_glyph_by_the_weight_it_adds",
                parley_oracle::synthetic_bold_grows_a_glyph_by_the_weight_it_adds,
            ),
            (
                "registered_fonts_release_the_source_and_keep_rasterizing",
                parley_oracle::registered_fonts_release_the_source_and_keep_rasterizing,
            ),
            (
                "subpixel_split_is_total_across_the_float_domain",
                parley_oracle::subpixel_split_is_total_across_the_float_domain,
            ),
            (
                "placed_glyphs_omit_unrepresentable_coordinates",
                parley_oracle::placed_glyphs_omit_unrepresentable_coordinates,
            ),
            (
                "placed_glyphs_keep_representable_extremes_and_hinting",
                parley_oracle::placed_glyphs_keep_representable_extremes_and_hinting,
            ),
            (
                "placed_glyphs_keep_cancelling_vertical_coordinates",
                parley_oracle::placed_glyphs_keep_cancelling_vertical_coordinates,
            ),
            (
                "placed_glyphs_move_with_whole_pixels",
                parley_oracle::placed_glyphs_move_with_whole_pixels,
            ),
            (
                "placed_glyphs_omit_a_pen_the_split_would_saturate",
                parley_oracle::placed_glyphs_omit_a_pen_the_split_would_saturate,
            ),
        ],
    );
}

#[test]
fn color_contract() {
    run_cases(
        "color",
        &[
            (
                "fractional_channels_survive_color_operations",
                color_property::fractional_channels_survive_color_operations,
            ),
            (
                "normalized_admission_and_hashing_are_canonical",
                color_property::normalized_admission_and_hashing_are_canonical,
            ),
            (
                "color_extended_range_is_finite_and_hashable",
                color_property::color_extended_range_is_finite_and_hashable,
            ),
            #[cfg(feature = "serde")]
            (
                "color_wire_validates_normalized_units_before_narrowing",
                color_property::color_wire_validates_normalized_units_before_narrowing,
            ),
            (
                "hex_roundtrips_and_porter_duff_modes_mirror",
                color_property::hex_roundtrips_and_porter_duff_modes_mirror,
            ),
            (
                "from_hex_takes_digits_alone",
                color_property::from_hex_takes_digits_alone,
            ),
            (
                "blend_over_is_source_over_alpha_blend",
                color_blend::blend_over_is_source_over_alpha_blend,
            ),
            (
                "channels_round_to_the_nearest_step",
                color_property::channels_round_to_the_nearest_step,
            ),
            (
                "contrast_selection_uses_linear_relative_luminance",
                color_property::contrast_selection_uses_linear_relative_luminance,
            ),
            (
                "a_colour_describes_itself_by_its_exact_channels",
                color_property::a_colour_describes_itself_by_its_exact_channels,
            ),
        ],
    );
}

#[test]
fn color_lerp_is_premultiplied_oklab() {
    run_cases(
        "color_lerp",
        &[
            (
                "black_to_white_midpoint_is_oklab_mid_grey",
                color_property::black_to_white_midpoint_is_oklab_mid_grey,
            ),
            (
                "lerp_to_transparent_keeps_the_hue",
                color_property::lerp_to_transparent_keeps_the_hue,
            ),
            (
                "lerp_to_transparent_keeps_the_hue_at_vanishing_alpha",
                color_property::lerp_to_transparent_keeps_the_hue_at_vanishing_alpha,
            ),
            (
                "lerp_endpoints_are_exact",
                color_property::lerp_endpoints_are_exact,
            ),
            (
                "motion_alpha_floor_sits_on_the_samplers_grid",
                color_property::motion_alpha_floor_sits_on_the_samplers_grid,
            ),
            (
                "lerp_matches_the_exact_oklab_evaluation",
                color_property::lerp_matches_the_exact_oklab_evaluation,
            ),
            (
                "lerp_outside_the_segment_saturates_and_nan_keeps_begin",
                color_property::lerp_outside_the_segment_saturates_and_nan_keeps_begin,
            ),
        ],
    );
}

#[test]
fn value_contract() {
    run_cases(
        "value",
        &[
            (
                "text_styles_interpolate_magnitudes_and_switch_the_rest",
                values::text_styles_interpolate_magnitudes_and_switch_the_rest,
            ),
            (
                "a_style_copy_and_merge_share_its_font_lists",
                values::a_style_copy_and_merge_share_its_font_lists,
            ),
            (
                "a_style_property_is_set_replaced_inherited_and_cleared",
                values::a_style_property_is_set_replaced_inherited_and_cleared,
            ),
            (
                "a_common_style_allocates_nothing",
                values::a_common_style_allocates_nothing,
            ),
            (
                "a_shared_style_compares_as_one_made_alike",
                values::a_shared_style_compares_as_one_made_alike,
            ),
            #[cfg(feature = "serde")]
            (
                "a_style_serializes_as_its_properties",
                values::a_style_serializes_as_its_properties,
            ),
            (
                "spoken_text_compares_without_being_built",
                values::spoken_text_compares_without_being_built,
            ),
            #[cfg(feature = "serde")]
            (
                "a_spans_rare_parts_are_serialized_and_printed_as_its_own",
                values::a_spans_rare_parts_are_serialized_and_printed_as_its_own,
            ),
            (
                "image_transforms_refuse_what_they_cannot_invert",
                values::image_transforms_refuse_what_they_cannot_invert,
            ),
            (
                "color_matrix_checks_intermediate_overflow",
                values::color_matrix_checks_intermediate_overflow,
            ),
            (
                "radial_overshoot_refuses_coincident_nonzero_circles",
                values::radial_overshoot_refuses_coincident_nonzero_circles,
            ),
            (
                "gradient_geometry_rejects_invalid_inputs_before_equal_shortcuts",
                values::gradient_geometry_rejects_invalid_inputs_before_equal_shortcuts,
            ),
            (
                "gradient_geometry_checks_intermediate_and_output_overflow",
                values::gradient_geometry_checks_intermediate_and_output_overflow,
            ),
            (
                "gradient_packing_preserves_extrapolated_geometry",
                values::gradient_packing_preserves_extrapolated_geometry,
            ),
            (
                "decoration_gradient_falls_back_after_bounds_scaling",
                values::decoration_gradient_falls_back_after_bounds_scaling,
            ),
            (
                "lerp_endpoints_keep_a_gradient_fallback_and_an_image_blend",
                values::lerp_endpoints_keep_a_gradient_fallback_and_an_image_blend,
            ),
            (
                "decoration_gradient_centers_fall_back_after_bounds_scaling",
                values::decoration_gradient_centers_fall_back_after_bounds_scaling,
            ),
            (
                "decoration_silhouette_and_terminal_fallback",
                values::decoration_silhouette_and_terminal_fallback,
            ),
            (
                "decoration_endpoint_ramp_preserves_stop_limit",
                values::decoration_endpoint_ramp_preserves_stop_limit,
            ),
            (
                "decoration_linear_overshoot_resolves_in_small_box",
                values::decoration_linear_overshoot_resolves_in_small_box,
            ),
            (
                "gradient_domains_keep_zero_radii_and_signed_angles",
                values::gradient_domains_keep_zero_radii_and_signed_angles,
            ),
            (
                "gradient_geometry_preserves_overshoot",
                values::gradient_geometry_preserves_overshoot,
            ),
            (
                "decoration_gradient_geometry_preserves_overshoot",
                values::decoration_gradient_geometry_preserves_overshoot,
            ),
            (
                "decoration_tween_moves_color_radius_and_shadow",
                values::decoration_tween_moves_color_radius_and_shadow,
            ),
            (
                "nan_gradient_interpolation_is_rejected",
                values::nan_gradient_interpolation_is_rejected,
            ),
            (
                "an_interpolated_gradient_keeps_its_hard_edges",
                values::an_interpolated_gradient_keeps_its_hard_edges,
            ),
            (
                "a_font_weight_is_any_css_weight",
                values::a_font_weight_is_any_css_weight,
            ),
            (
                "a_one_sided_focal_point_lerps_to_the_other_center",
                values::a_one_sided_focal_point_lerps_to_the_other_center,
            ),
            (
                "an_arc_joins_an_open_contour_and_starts_a_closed_one_fresh",
                values::an_arc_joins_an_open_contour_and_starts_a_closed_one_fresh,
            ),
            (
                "cubic_resampler_validates_bounds_and_canonicalizes_negative_zero",
                values::cubic_resampler_validates_bounds_and_canonicalizes_negative_zero,
            ),
            (
                "rsuperellipse_paths_preserve_split_bounds_and_degenerate_corners",
                values::rsuperellipse_paths_preserve_split_bounds_and_degenerate_corners,
            ),
            (
                "dash_pattern_is_valid_checks_odd_cycle_overflow_and_zero_dashes",
                values::dash_pattern_is_valid_checks_odd_cycle_overflow_and_zero_dashes,
            ),
            #[cfg(feature = "serde")]
            (
                "deserialized_paths_keep_geometry_authoritative",
                values::deserialized_paths_keep_geometry_authoritative,
            ),
            #[cfg(feature = "serde")]
            (
                "serialized_factory_paths_preserve_their_shapes",
                values::serialized_factory_paths_preserve_their_shapes,
            ),
            #[cfg(feature = "serde")]
            (
                "deserialized_images_validate_rgba_dimensions_and_data",
                values::deserialized_images_validate_rgba_dimensions_and_data,
            ),
            #[cfg(feature = "serde")]
            (
                "a_ktx2_image_round_trips_through_serde",
                values::a_ktx2_image_round_trips_through_serde,
            ),
            #[cfg(feature = "serde")]
            (
                "a_lerp_serializes_its_gradient_fallback_but_not_its_image_blend",
                values::a_lerp_serializes_its_gradient_fallback_but_not_its_image_blend,
            ),
        ],
    );
}

/// An op recorded under a transform with a perspective row is refused by its
/// kind and counted, and the refusal follows the matrix (ADR-0465 §2).
#[test]
fn perspective_refusal_contract() {
    use perspective_refusal as pr;
    run_cases(
        "perspective_refusal",
        &[
            (
                "a_canvas_op_under_a_perspective_row_is_refused_by_its_kind",
                pr::a_canvas_op_under_a_perspective_row_is_refused_by_its_kind,
            ),
            (
                "every_transform_operation_that_leaves_a_perspective_row_refuses_the_next_op",
                pr::every_transform_operation_that_leaves_a_perspective_row_refuses_the_next_op,
            ),
            (
                "a_non_finite_op_under_a_perspective_row_counts_under_perspective",
                pr::a_non_finite_op_under_a_perspective_row_counts_under_perspective,
            ),
            (
                "a_perspective_flag_follows_the_matrix_through_save_restore_and_cancellation",
                pr::a_perspective_flag_follows_the_matrix_through_save_restore_and_cancellation,
            ),
            (
                "refused_ops_under_a_perspective_row_are_recorded_under_the_identity",
                pr::refused_ops_under_a_perspective_row_are_recorded_under_the_identity,
            ),
            (
                "a_save_layer_under_a_perspective_row_composites_nothing",
                pr::a_save_layer_under_a_perspective_row_composites_nothing,
            ),
            (
                "a_difference_clip_under_a_perspective_row_hides_what_follows_until_restore",
                pr::a_difference_clip_under_a_perspective_row_hides_what_follows_until_restore,
            ),
            (
                "a_color_fill_under_a_perspective_row_is_refused_by_its_kind",
                pr::a_color_fill_under_a_perspective_row_is_refused_by_its_kind,
            ),
            (
                "a_decoration_refused_under_a_perspective_row_counts_one_refusal",
                pr::a_decoration_refused_under_a_perspective_row_counts_one_refusal,
            ),
            (
                "refused_ops_count_a_perspective_refusal_in_every_reader",
                pr::refused_ops_count_a_perspective_refusal_in_every_reader,
            ),
        ],
    );
}

#[test]
fn color_ramp_contract() {
    use color_ramp as cr;
    let rows: &[(&str, fn())] = &[
        (
            "a_ramp_puts_its_stops_in_order",
            cr::a_ramp_puts_its_stops_in_order,
        ),
        (
            "colors_with_no_places_stand_at_even_steps",
            cr::colors_with_no_places_stand_at_even_steps,
        ),
        (
            "a_ramp_has_a_color_everywhere",
            cr::a_ramp_has_a_color_everywhere,
        ),
        ("a_ramp_blends_in_its_space", cr::a_ramp_blends_in_its_space),
        (
            "a_transparent_stop_shows_its_color_only_in_straight_alpha",
            cr::a_transparent_stop_shows_its_color_only_in_straight_alpha,
        ),
        (
            "encoded_stops_blend_to_the_ramps_color",
            cr::encoded_stops_blend_to_the_ramps_color,
        ),
        (
            "a_blend_leaves_srgb_no_further_than_its_ends",
            cr::a_blend_leaves_srgb_no_further_than_its_ends,
        ),
        (
            "a_ramp_on_its_way_to_another_changes_its_space_half_way",
            cr::a_ramp_on_its_way_to_another_changes_its_space_half_way,
        ),
        (
            "ramps_that_blend_otherwise_are_told_apart",
            cr::ramps_that_blend_otherwise_are_told_apart,
        ),
        #[cfg(feature = "serde")]
        ("a_stored_ramp_is_read_back", cr::a_stored_ramp_is_read_back),
    ];
    run_cases("color_ramp", rows);
}

#[test]
fn recording_contract() {
    run_cases(
        "recording",
        &[
            (
                "save_restore_tracks_the_save_count",
                recording::save_restore_tracks_the_save_count,
            ),
            (
                "shear_factors_map_the_named_axes_in_recorded_commands",
                recording::shear_factors_map_the_named_axes_in_recorded_commands,
            ),
            #[cfg(debug_assertions)]
            (
                "finish_panics_in_debug_on_unrestored_save",
                recording::finish_panics_in_debug_on_unrestored_save,
            ),
            (
                "isolated_append_preserves_bounds_and_scopes_the_run",
                recording::isolated_append_preserves_bounds_and_scopes_the_run,
            ),
            (
                "isolated_append_scopes_only_a_run_that_changes_replay_state",
                recording::isolated_append_scopes_only_a_run_that_changes_replay_state,
            ),
            (
                "an_isolated_first_run_of_one_command_spills_once",
                recording::an_isolated_first_run_of_one_command_spills_once,
            ),
            (
                "ops_under_one_transform_share_its_entry",
                recording::ops_under_one_transform_share_its_entry,
            ),
            (
                "appended_commands_keep_their_transforms",
                recording::appended_commands_keep_their_transforms,
            ),
            (
                "interning_shares_arc_for_identical_paints",
                recording::interning_shares_arc_for_identical_paints,
            ),
            (
                "interning_many_paints_deduplicates_across_signed_zero_and_shaders",
                recording::interning_many_paints_deduplicates_across_signed_zero_and_shaders,
            ),
            (
                "a_taken_recording_shares_its_plain_paints_with_the_next",
                recording::a_taken_recording_shares_its_plain_paints_with_the_next,
            ),
            (
                "a_page_of_plain_paints_is_shared_by_the_recordings_after",
                recording::a_page_of_plain_paints_is_shared_by_the_recordings_after,
            ),
            (
                "a_run_is_recorded_into_the_buffers_of_the_one_before",
                recording::a_run_is_recorded_into_the_buffers_of_the_one_before,
            ),
            (
                "a_kept_run_fills_its_buffers",
                recording::a_kept_run_fills_its_buffers,
            ),
            (
                "a_taken_recording_lets_go_of_a_heavy_frames_room",
                recording::a_taken_recording_lets_go_of_a_heavy_frames_room,
            ),
            (
                "a_canvas_records_into_a_buffer_it_was_handed",
                recording::a_canvas_records_into_a_buffer_it_was_handed,
            ),
            (
                "re_recording_a_warm_list_with_payloads_allocates_nothing",
                recording::re_recording_a_warm_list_with_payloads_allocates_nothing,
            ),
            (
                "appended_payloads_follow_their_commands",
                recording::appended_payloads_follow_their_commands,
            ),
            (
                "a_command_describes_itself_wherever_its_payload_sits",
                recording::a_command_describes_itself_wherever_its_payload_sits,
            ),
            (
                "a_texture_reads_by_the_order_it_was_met",
                recording::a_texture_reads_by_the_order_it_was_met,
            ),
            (
                "a_fingerprint_reads_what_the_commands_draw",
                recording::a_fingerprint_reads_what_the_commands_draw,
            ),
            (
                "paint_fingerprint_distinguishes_extended_colours",
                recording::paint_fingerprint_distinguishes_extended_colours,
            ),
            (
                "a_recording_moves_with_its_start_until_the_painter_uses_where_it_is",
                recording::a_recording_moves_with_its_start_until_the_painter_uses_where_it_is,
            ),
            (
                "a_list_draws_as_another_that_holds_the_same_values",
                recording::a_list_draws_as_another_that_holds_the_same_values,
            ),
            (
                "a_comparison_allocates_only_for_the_room_its_values_take",
                recording::a_comparison_allocates_only_for_the_room_its_values_take,
            ),
            (
                "a_comparison_reads_no_paragraph_both_lists_draw",
                recording::a_comparison_reads_no_paragraph_both_lists_draw,
            ),
            (
                "a_finished_display_list_is_sendable_to_another_thread",
                recording::a_finished_display_list_is_sendable_to_another_thread,
            ),
            (
                "a_non_finite_op_is_refused_by_kind",
                recording::a_non_finite_op_is_refused_by_kind,
            ),
            (
                "a_destructor_that_panics_during_reset_leaves_the_canvas_empty",
                recording::a_destructor_that_panics_during_reset_leaves_the_canvas_empty,
            ),
            (
                "a_measure_hands_back_what_a_callers_code_may_drop",
                recording::a_measure_hands_back_what_a_callers_code_may_drop,
            ),
            (
                "a_list_tells_which_paragraphs_another_holds",
                recording::a_list_tells_which_paragraphs_another_holds,
            ),
            (
                "a_painter_that_reads_or_replaces_a_measure_is_told_of",
                recording::a_painter_that_reads_or_replaces_a_measure_is_told_of,
            ),
            (
                "a_count_a_shadow_may_not_be_in_is_told_of",
                recording::a_count_a_shadow_may_not_be_in_is_told_of,
            ),
            (
                "a_count_of_what_is_beside_glyphs_is_told_of",
                recording::a_count_of_what_is_beside_glyphs_is_told_of,
            ),
            (
                "a_buffer_handed_to_a_measure_leaves_its_extent",
                recording::a_buffer_handed_to_a_measure_leaves_its_extent,
            ),
            (
                "a_measuring_canvas_keeps_room_up_to_a_bound",
                recording::a_measuring_canvas_keeps_room_up_to_a_bound,
            ),
            (
                "a_destructor_that_panics_during_clear_leaves_the_list_empty",
                recording::a_destructor_that_panics_during_clear_leaves_the_list_empty,
            ),
            (
                "a_balanced_recording_is_silent_at_the_default_filter",
                recording::a_balanced_recording_is_silent_at_the_default_filter,
            ),
        ],
    );
}

/// A filter that changes no pixel is known by its value (ADR-0447 §1).
#[test]
fn filter_identity_contract() {
    run_cases(
        "filter_identity",
        &[
            (
                "a_colour_filter_is_an_identity_at_one_value_of_its_kind",
                filter_identity::a_colour_filter_is_an_identity_at_one_value_of_its_kind,
            ),
            (
                "an_image_filter_is_an_identity_at_one_value_of_its_kind",
                filter_identity::an_image_filter_is_an_identity_at_one_value_of_its_kind,
            ),
        ],
    );
}

/// The numbers a filter holds are finite, however they reach it (ADR-0447 §8).
#[test]
fn filter_parameters_contract() {
    run_cases(
        "filter_parameters",
        &[
            (
                "a_filter_parameter_that_is_not_finite_is_refused",
                filter_parameters::a_filter_parameter_that_is_not_finite_is_refused,
            ),
            #[cfg(feature = "serde")]
            (
                "a_filter_parameter_that_is_not_finite_fails_its_read",
                filter_parameters::a_filter_parameter_that_is_not_finite_fails_its_read,
            ),
            (
                "a_negative_length_filters_nothing",
                filter_parameters::a_negative_length_filters_nothing,
            ),
            (
                "a_unit_amount_past_an_end_is_that_end",
                filter_parameters::a_unit_amount_past_an_end_is_that_end,
            ),
            (
                "every_adjustment_of_a_finite_amount_gives_a_finite_matrix",
                filter_parameters::every_adjustment_of_a_finite_amount_gives_a_finite_matrix,
            ),
            (
                "a_filter_parameter_built_from_nan_panics_naming_try_new",
                filter_parameters::a_filter_parameter_built_from_nan_panics_naming_try_new,
            ),
        ],
    );
}

/// The kernel a blur and a morphology are drawn with under a map (ADR-0447 §5).
#[test]
fn device_kernel_contract() {
    run_cases(
        "device_kernel",
        &[
            (
                "a_kernel_is_mapped_axis_by_axis",
                device_kernel::a_kernel_is_mapped_axis_by_axis,
            ),
            (
                "a_kernel_is_exact_up_to_rounding",
                device_kernel::a_kernel_is_exact_up_to_rounding,
            ),
            (
                "the_drawn_kernel_bounds_the_stated_one",
                device_kernel::the_drawn_kernel_bounds_the_stated_one,
            ),
        ],
    );
}

/// How far a filter draws past its input holds under any map above it, so a scene stores it once
/// (ADR-0447 §6).
#[test]
fn local_reach_contract() {
    run_cases(
        "local_reach",
        &[
            (
                "the_linear_bound_covers_the_renderer_reach_at_every_sigma",
                local_reach::the_linear_bound_covers_the_renderer_reach_at_every_sigma,
            ),
            (
                "a_composition_folds_the_reach_of_its_stages",
                local_reach::a_composition_folds_the_reach_of_its_stages,
            ),
            (
                "a_filter_no_length_bounds_has_no_reach",
                local_reach::a_filter_no_length_bounds_has_no_reach,
            ),
            (
                "the_margin_covers_the_drawn_kernel_under_any_turn",
                local_reach::the_margin_covers_the_drawn_kernel_under_any_turn,
            ),
        ],
    );
}

/// A blur draws the sigma it is given, whatever it is halved.
#[test]
fn blur_kernel_contract() {
    run_cases(
        "blur_kernel",
        &[
            (
                "the_levels_and_the_gaussian_draw_the_sigma_asked_for",
                blur_kernel::the_levels_and_the_gaussian_draw_the_sigma_asked_for,
            ),
            (
                "a_blur_is_halved_while_a_texel_and_a_half_of_sigma_is_left",
                blur_kernel::a_blur_is_halved_while_a_texel_and_a_half_of_sigma_is_left,
            ),
            (
                "a_sigma_outside_the_drawn_range_is_none_or_the_largest",
                blur_kernel::a_sigma_outside_the_drawn_range_is_none_or_the_largest,
            ),
            (
                "a_reach_grows_with_sigma_within_five_of_it",
                blur_kernel::a_reach_grows_with_sigma_within_five_of_it,
            ),
            (
                "the_passes_of_a_kernel_draw_its_covariance",
                blur_kernel::the_passes_of_a_kernel_draw_its_covariance,
            ),
            (
                "a_kernel_reads_within_its_reach",
                blur_kernel::a_kernel_reads_within_its_reach,
            ),
            (
                "a_long_streak_takes_few_fetches",
                blur_kernel::a_long_streak_takes_few_fetches,
            ),
            (
                "a_kernel_the_axes_hold_takes_no_line",
                blur_kernel::a_kernel_the_axes_hold_takes_no_line,
            ),
        ],
    );
}

#[test]
fn damage_extent_contract() {
    run_cases(
        "damage_extent",
        &[
            (
                "a_color_fill_makes_the_extent_unbounded",
                damage_extent::a_color_fill_makes_the_extent_unbounded,
            ),
            (
                "paragraph_extent_covers_every_rasterized_glyph",
                damage_extent::paragraph_extent_covers_every_rasterized_glyph,
            ),
            (
                "a_mark_off_the_baseline_takes_the_ink_with_it",
                damage_extent::a_mark_off_the_baseline_takes_the_ink_with_it,
            ),
            (
                "an_ink_box_is_the_faces_bounds_about_the_pens",
                damage_extent::an_ink_box_is_the_faces_bounds_about_the_pens,
            ),
            (
                "stroke_and_shadow_extents_cover_their_outsets",
                damage_extent::stroke_and_shadow_extents_cover_their_outsets,
            ),
            (
                "a_shadows_extent_is_carried_by_a_scale_of_the_axes_apart",
                damage_extent::a_shadows_extent_is_carried_by_a_scale_of_the_axes_apart,
            ),
            (
                "a_border_extent_is_its_outer_edge",
                damage_extent::a_border_extent_is_its_outer_edge,
            ),
            (
                "a_box_shadow_extent_is_its_moved_silhouette_and_its_blur",
                damage_extent::a_box_shadow_extent_is_its_moved_silhouette_and_its_blur,
            ),
            (
                "a_mask_filters_extent_holds_its_blur",
                damage_extent::a_mask_filters_extent_holds_its_blur,
            ),
            (
                "fill_style_lines_and_points_reach_their_stroke_width",
                damage_extent::fill_style_lines_and_points_reach_their_stroke_width,
            ),
            (
                "a_mitred_join_extent_reaches_its_miter_limit",
                damage_extent::a_mitred_join_extent_reaches_its_miter_limit,
            ),
            (
                "an_extent_past_the_f64_range_is_unbounded",
                damage_extent::an_extent_past_the_f64_range_is_unbounded,
            ),
            (
                "atlas_extent_covers_the_sprite_destination",
                damage_extent::atlas_extent_covers_the_sprite_destination,
            ),
            (
                "a_bounded_save_layer_extent_is_its_mapped_bounds",
                damage_extent::a_bounded_save_layer_extent_is_its_mapped_bounds,
            ),
            (
                "every_blend_mode_is_classified_by_its_cpu_blend",
                damage_extent::every_blend_mode_is_classified_by_its_cpu_blend,
            ),
            (
                "transparent_black_predicates",
                damage_extent::transparent_black_predicates,
            ),
        ],
    );
}

/// What a drawing with a stated bound reaches, leaves and is refused for.
#[test]
fn bounded_drawing_contract() {
    run_cases(
        "bounded_drawing",
        &[
            (
                "a_bounded_drawing_reaches_its_bound_whether_drawn_or_measured",
                bounded_drawing::a_bounded_drawing_reaches_its_bound_whether_drawn_or_measured,
            ),
            (
                "a_bounded_drawing_is_a_scope_of_its_canvas",
                bounded_drawing::a_bounded_drawing_is_a_scope_of_its_canvas,
            ),
            (
                "a_bounded_drawing_that_starts_the_canvas_anew_is_refused_and_leaves_it_so",
                bounded_drawing::a_bounded_drawing_that_starts_the_canvas_anew_is_refused_and_leaves_it_so,
            ),
            (
                "a_count_after_a_bounded_drawing_is_in_doubt",
                bounded_drawing::a_count_after_a_bounded_drawing_is_in_doubt,
            ),
            (
                "a_bound_adds_no_volatile_part_and_no_empty_drawing",
                bounded_drawing::a_bound_adds_no_volatile_part_and_no_empty_drawing,
            ),
            #[cfg(debug_assertions)]
            (
                "a_bound_its_ink_leaves_is_refused",
                bounded_drawing::a_bound_its_ink_leaves_is_refused,
            ),
            #[cfg(debug_assertions)]
            (
                "each_side_a_shape_leaves_its_bound_by_is_told",
                bounded_drawing::each_side_a_shape_leaves_its_bound_by_is_told,
            ),
            (
                "a_bound_that_holds_is_never_refused",
                bounded_drawing::a_bound_that_holds_is_never_refused,
            ),
            (
                "a_text_states_its_ink_where_its_lines_tell_it",
                bounded_drawing::a_text_states_its_ink_where_its_lines_tell_it,
            ),
            (
                "a_blur_leaves_its_shape_by_the_reach_of_its_sigma",
                bounded_drawing::a_blur_leaves_its_shape_by_the_reach_of_its_sigma,
            ),
        ],
    );
}

/// What a recording's own clips cut of its damage extent.
#[test]
fn clipped_extent_contract() {
    run_cases(
        "clipped_extent",
        &[
            (
                "a_clip_cuts_how_far_a_draw_reaches",
                clipped_extent::a_clip_cuts_how_far_a_draw_reaches,
            ),
            (
                "a_clip_cuts_only_what_is_drawn_under_it",
                clipped_extent::a_clip_cuts_only_what_is_drawn_under_it,
            ),
            (
                "a_refused_clip_leaves_nothing_to_reach",
                clipped_extent::a_refused_clip_leaves_nothing_to_reach,
            ),
            (
                "a_clip_cuts_the_volatile_extent",
                clipped_extent::a_clip_cuts_the_volatile_extent,
            ),
            (
                "a_pixel_shared_by_ink_and_clip_is_in_the_extent",
                clipped_extent::a_pixel_shared_by_ink_and_clip_is_in_the_extent,
            ),
            (
                "ink_beside_a_clip_reaches_a_strip_of_it",
                clipped_extent::ink_beside_a_clip_reaches_a_strip_of_it,
            ),
            (
                "a_blurred_draw_reaches_no_more_than_its_clip",
                clipped_extent::a_blurred_draw_reaches_no_more_than_its_clip,
            ),
            (
                "a_measure_cuts_as_a_recording_does",
                clipped_extent::a_measure_cuts_as_a_recording_does,
            ),
        ],
    );
}

/// One placement contract for image render objects and decoration images:
/// fit, alignment and repetition in logical units, or a nine-slice.
#[test]
fn image_placement_contract() {
    use image_placement as ip;
    run_cases(
        "image_placement",
        &[
            (
                "sliced_corners_keep_their_logical_size",
                ip::sliced_corners_keep_their_logical_size as fn(),
            ),
            (
                "sliced_corners_shrink_together_in_a_small_box",
                ip::sliced_corners_shrink_together_in_a_small_box,
            ),
            (
                "an_invalid_slice_paints_nothing",
                ip::an_invalid_slice_paints_nothing,
            ),
            (
                "fit_width_and_height_crop_at_the_alignment",
                ip::fit_width_and_height_crop_at_the_alignment,
            ),
            (
                "a_fractional_alignment_places_between_edges",
                ip::a_fractional_alignment_places_between_edges,
            ),
            (
                "an_unrepresentable_alignment_paints_nothing",
                ip::an_unrepresentable_alignment_paints_nothing,
            ),
            (
                "repetition_tiles_at_the_logical_size",
                ip::repetition_tiles_at_the_logical_size,
            ),
        ],
    );
}

#[test]
fn decoration_contract() {
    run_cases(
        "decoration",
        &[
            (
                "decoration_unit::circular_hit_testing_preserves_finite_distance_ranges",
                decoration_unit::circular_hit_testing_preserves_finite_distance_ranges as fn(),
            ),
            (
                "hidden_uniform_rectangle_borders_do_not_paint",
                decoration_unit::hidden_uniform_rectangle_borders_do_not_paint,
            ),
            (
                "hidden_uniform_circle_borders_do_not_paint",
                decoration_unit::hidden_uniform_circle_borders_do_not_paint,
            ),
            (
                "a_long_broken_side_is_drawn_in_parts",
                decoration_unit::a_long_broken_side_is_drawn_in_parts,
            ),
            (
                "a_broken_border_needs_room_for_its_sides",
                decoration_unit::a_broken_border_needs_room_for_its_sides,
            ),
            (
                "a_broken_border_is_a_line_in_the_middle_of_its_band",
                decoration_unit::a_broken_border_is_a_line_in_the_middle_of_its_band,
            ),
            (
                "a_broken_side_keeps_its_style_until_half_way",
                decoration_unit::a_broken_side_keeps_its_style_until_half_way,
            ),
            (
                "a_border_is_drawn_in_its_gradient",
                decoration_unit::a_border_is_drawn_in_its_gradient,
            ),
            (
                "the_gradient_of_a_border_blends_with_a_colour",
                decoration_unit::the_gradient_of_a_border_blends_with_a_colour,
            ),
            (
                "hidden_table_borders_do_not_paint",
                decoration_unit::hidden_table_borders_do_not_paint,
            ),
            (
                "a_line_between_rows_stays_inside_the_outer_sides",
                decoration_unit::a_line_between_rows_stays_inside_the_outer_sides,
            ),
            (
                "hidden_edges_do_not_shorten_visible_neighboring_edges",
                decoration_unit::hidden_edges_do_not_shorten_visible_neighboring_edges,
            ),
            (
                "paint_order_is_shadow_background_border",
                decoration_unit::paint_order_is_shadow_background_border,
            ),
            (
                "a_lerped_decoration_crossfades_its_images",
                decoration_unit::a_lerped_decoration_crossfades_its_images,
            ),
            (
                "hit_test_respects_rounded_corners",
                decoration_unit::hit_test_respects_rounded_corners,
            ),
            (
                "circle_uniform_border_is_a_stroked_circle_not_a_drrect",
                decoration_unit::circle_uniform_border_is_a_stroked_circle_not_a_drrect,
            ),
            (
                "inset_shadow_paints_inside_padding_box_below_border",
                decoration_unit::inset_shadow_paints_inside_padding_box_below_border,
            ),
            (
                "an_inset_silhouette_drawn_by_itself_is_fitted_to_its_sides",
                decoration_unit::an_inset_silhouette_drawn_by_itself_is_fitted_to_its_sides,
            ),
            (
                "an_outer_shadow_keeps_its_offset_blur_and_color",
                decoration_unit::an_outer_shadow_keeps_its_offset_blur_and_color,
            ),
            (
                "a_shadow_spread_shapes_its_corners_by_the_css_curve",
                decoration_unit::a_shadow_spread_shapes_its_corners_by_the_css_curve,
            ),
            (
                "overlapping_radii_are_fitted_once_for_every_edge",
                decoration_unit::overlapping_radii_are_fitted_once_for_every_edge,
            ),
            (
                "a_circle_border_of_sides_that_differ_is_one_band",
                decoration_unit::a_circle_border_of_sides_that_differ_is_one_band,
            ),
            (
                "a_side_below_zero_leaves_the_hole_in_its_box",
                decoration_unit::a_side_below_zero_leaves_the_hole_in_its_box,
            ),
            (
                "a_border_of_several_colors_is_one_band_where_its_sides_meet",
                decoration_unit::a_border_of_several_colors_is_one_band_where_its_sides_meet,
            ),
            (
                "a_table_border_of_two_colors_has_round_corners",
                decoration_unit::a_table_border_of_two_colors_has_round_corners,
            ),
            (
                "a_circle_cuts_its_image_where_it_stands",
                decoration_unit::a_circle_cuts_its_image_where_it_stands,
            ),
            (
                "decoration_image_filter_quality_propagates_to_display_list",
                decoration_unit::decoration_image_filter_quality_propagates_to_display_list,
            ),
            (
                "a_border_stands_where_its_alignment_says",
                decoration_unit::a_border_stands_where_its_alignment_says,
            ),
            (
                "each_side_of_a_border_has_its_own_alignment",
                decoration_unit::each_side_of_a_border_has_its_own_alignment,
            ),
            (
                "a_border_around_a_small_box_may_be_wider_than_it",
                decoration_unit::a_border_around_a_small_box_may_be_wider_than_it,
            ),
            (
                "a_side_that_fades_in_keeps_its_alignment",
                decoration_unit::a_side_that_fades_in_keeps_its_alignment,
            ),
            (
                "a_rounded_box_cuts_its_image",
                decoration_unit::a_rounded_box_cuts_its_image,
            ),
            (
                "a_decoration_stays_in_the_bounds_it_states",
                decoration_unit::a_decoration_stays_in_the_bounds_it_states,
            ),
            (
                "a_decorations_gradient_paints_over_an_opaque_paint",
                decoration_unit::a_decorations_gradient_paints_over_an_opaque_paint,
            ),
            (
                "a_fill_becomes_a_gradient_without_going_out",
                decoration_unit::a_fill_becomes_a_gradient_without_going_out,
            ),
            (
                "decorations_of_the_same_parts_blend_evenly",
                decoration_unit::decorations_of_the_same_parts_blend_evenly,
            ),
        ],
    );
}

#[test]
fn text_contract() {
    run_cases(
        "text",
        &[
            ("exact_profiles_reach_every_measurement_and_painted_run", text_layout_pipeline::exact_profiles_reach_every_measurement_and_painted_run),
            ("a_limit_holds_every_kind_of_sizing_to_its_factor", text_layout_pipeline::a_limit_holds_every_kind_of_sizing_to_its_factor),
            ("exact_frontier_is_complete_and_does_not_publish_stale_geometry", text_layout_pipeline::exact_frontier_is_complete_and_does_not_publish_stale_geometry),
            ("captured_answers_reach_retained_clones_without_reshaping_old_geometry", text_layout_pipeline::captured_answers_reach_retained_clones_without_reshaping_old_geometry),
            ("captured_live_geometry_rejects_conflicts_after_warm_eviction", text_layout_pipeline::captured_live_geometry_rejects_conflicts_after_warm_eviction),
            ("captured_cohorts_converge_beyond_warm_capacity_and_retire_history", text_layout_pipeline::captured_cohorts_converge_beyond_warm_capacity_and_retire_history),
            ("captured_cohorts_do_not_pin_other_attempts_history", text_layout_pipeline::captured_cohorts_do_not_pin_other_attempts_history),
            ("a_reused_attempt_allocation_retains_nothing_for_the_retired_attempts_policies", text_layout_pipeline::a_reused_attempt_allocation_retains_nothing_for_the_retired_attempts_policies),
            ("captured_attempts_retain_nested_sources_across_frontiers", text_layout_pipeline::captured_attempts_retain_nested_sources_across_frontiers),
            ("fixed_and_linear_attempts_retain_multiple_nested_sources", text_layout_pipeline::fixed_and_linear_attempts_retain_multiple_nested_sources),
            ("captured_debug_releases_infrastructure_before_formatter_reentry", text_layout_pipeline::captured_debug_releases_infrastructure_before_formatter_reentry),
            ("captured_cache_hits_pin_the_current_attempt_before_font_invalidation", text_layout_pipeline::captured_cache_hits_pin_the_current_attempt_before_font_invalidation),
            (
                "changing_to_an_invalid_scale_cannot_reuse_successful_geometry",
                text_layout_pipeline::changing_to_an_invalid_scale_cannot_reuse_successful_geometry,
            ),
            (
                "authored_font_size_overflow_is_an_ordinary_error",
                text_layout_pipeline::authored_font_size_overflow_is_an_ordinary_error,
            ),
            (
                "scaled_font_size_overflow_is_an_ordinary_error",
                text_layout_pipeline::scaled_font_size_overflow_is_an_ordinary_error,
            ),
            (
                "font_size_narrowing_to_zero_is_an_ordinary_error",
                text_layout_pipeline::font_size_narrowing_to_zero_is_an_ordinary_error,
            ),
            ("root_word_spacing_reaches_measurement_paint_and_carets", text_painter_unit::root_word_spacing_reaches_measurement_paint_and_carets),
            ("span_word_spacing_reaches_measurement_paint_and_carets", text_painter_unit::span_word_spacing_reaches_measurement_paint_and_carets),
            ("font_features_change_the_measured_and_painted_glyphs", text_painter_unit::font_features_change_the_measured_and_painted_glyphs),
            ("an_invalid_open_type_tag_is_refused_when_built", text_painter_unit::an_invalid_open_type_tag_is_refused_when_built),
            ("font_variations_select_the_painted_run_instance", text_painter_unit::font_variations_select_the_painted_run_instance),
            ("text_weight_adjustment_shapes_once_and_restores_authored_weights", text_painter_unit::text_weight_adjustment_shapes_once_and_restores_authored_weights),
            ("invalid_font_variations_do_not_replace_valid_settings", text_painter_unit::invalid_font_variations_do_not_replace_valid_settings),
            (
                "styled_text_pipeline",
                text_layout_pipeline::full_pipeline_with_styled_text,
            ),
            ("a_reshaped_painter_keeps_nothing_of_its_previous_text", text_painter_unit::a_reshaped_painter_keeps_nothing_of_its_previous_text),
            ("a_truncated_layout_caches_the_authored_intrinsic_widths", text_painter_unit::a_truncated_layout_caches_the_authored_intrinsic_widths),
            (
                "an_empty_paragraph_measures_a_line_of_its_style",
                text_painter_unit::an_empty_paragraph_measures_a_line_of_its_style,
            ),
            (
                "truncated_paragraph_paints_what_it_measured",
                text_overflow_unit::a_truncated_paragraph_paints_exactly_the_lines_it_measured,
            ),
            (
                "a_recolour_paints_what_a_fresh_layout_paints",
                text_overflow_unit::a_recolour_paints_what_a_fresh_layout_paints,
            ),
            (
                "every_style_and_span_field_is_classified_by_what_the_shaped_paragraph_holds",
                text_overflow_unit::every_style_and_span_field_is_classified_by_what_the_shaped_paragraph_holds,
            ),
            (
                "bidirectional_text_lays_out",
                rich_text_example::example_bidirectional_text,
            ),
        ],
    );
}

/// A painter measures on Parley through the context it is lent, and its cache
/// answers only for the fonts that measured it (ADR-0416 §1, §3);
/// UI runtimes' contexts over one collection shape in parallel and share its faces
/// (§2–§3).
#[test]
fn text_context_contract() {
    use text_painter_unit::parley_measurement as pm;
    run_cases(
        "text_context",
        &[
            (
                "aligned_extreme_text_keeps_finite_paint_bounds",
                text_context::aligned_extreme_text_keeps_finite_paint_bounds,
            ),
            (
                "direct_shape_zero_size_is_an_ordinary_error",
                text_context::direct_shape_zero_size_is_an_ordinary_error,
            ),
            (
                "direct_shape_negative_size_is_an_ordinary_error",
                text_context::direct_shape_negative_size_is_an_ordinary_error,
            ),
            (
                "direct_shape_nonfinite_size_is_an_ordinary_error",
                text_context::direct_shape_nonfinite_size_is_an_ordinary_error,
            ),
            (
                "direct_shape_finite_size_cannot_publish_nonfinite_metrics",
                text_context::direct_shape_finite_size_cannot_publish_nonfinite_metrics,
            ),
            (
                "a_root_style_no_span_uses_adds_no_line_height",
                pm::a_root_style_no_span_uses_adds_no_line_height,
            ),
            (
                "measurement_follows_the_context_it_is_given",
                pm::measurement_follows_the_context_it_is_given,
            ),
            (
                "intrinsic_widths_follow_the_context_they_are_asked_through",
                pm::intrinsic_widths_follow_the_context_they_are_asked_through,
            ),
            (
                "a_registration_on_the_collection_invalidates_the_painter_cache",
                pm::a_registration_on_the_collection_invalidates_the_painter_cache,
            ),
            (
                "collection_handles_are_shared_and_counted",
                text_context::collection_handles_are_shared_and_counted,
            ),
            (
                "two_ui_runtimes_shape_in_parallel",
                text_context::two_ui_runtimes_shape_in_parallel,
            ),
            (
                "runs_between_rows_are_the_ones_that_ink_there",
                text_context::runs_between_rows_are_the_ones_that_ink_there,
            ),
            (
                "a_face_registered_after_the_fork_shapes_in_every_ui_runtime",
                text_context::a_face_registered_after_the_fork_shapes_in_every_ui_runtime,
            ),
        ],
    );
}

/// Underlines and overlines leave the glyphs that cross them free (ADR-0552).
#[test]
fn skip_ink_contract() {
    use skip_ink as si;
    run_cases(
        "skip_ink",
        &[
            (
                "an_underline_leaves_the_ink_that_crosses_it_free",
                si::an_underline_leaves_the_ink_that_crosses_it_free,
            ),
            (
                "a_line_is_whole_where_it_is_asked_to_be",
                si::a_line_is_whole_where_it_is_asked_to_be,
            ),
            (
                "letters_that_are_all_tails_keep_a_line",
                si::letters_that_are_all_tails_keep_a_line,
            ),
            (
                "a_thick_line_runs_on_under_letters_without_a_tail",
                si::a_thick_line_runs_on_under_letters_without_a_tail,
            ),
            (
                "a_line_runs_on_under_scripts_set_close_to_it",
                si::a_line_runs_on_under_scripts_set_close_to_it,
            ),
            (
                "every_style_leaves_a_tail_free",
                si::every_style_leaves_a_tail_free,
            ),
            (
                "a_long_text_breaks_its_lines_as_a_short_one_does",
                si::a_long_text_breaks_its_lines_as_a_short_one_does,
            ),
            (
                "leaving_glyphs_free_switches_at_the_midpoint",
                si::leaving_glyphs_free_switches_at_the_midpoint,
            ),
        ],
    );
}

/// A style's decoration draws its lines where the font puts them, in
/// CSS's order, and a byte range draws the same lines (ADR-0310).
#[test]
fn text_decorations_contract() {
    use text_decorations as td;
    run_cases(
        "text_decorations",
        &[
            (
                "an_underline_lies_where_the_font_puts_it",
                td::an_underline_lies_where_the_font_puts_it,
            ),
            (
                "a_line_through_is_drawn_over_the_glyphs",
                td::a_line_through_is_drawn_over_the_glyphs,
            ),
            ("each_style_draws_its_shape", td::each_style_draws_its_shape),
            (
                "trailing_whitespace_and_breaks_are_not_decorated",
                td::trailing_whitespace_and_breaks_are_not_decorated,
            ),
            (
                "an_underline_runs_straight_under_a_script",
                td::an_underline_runs_straight_under_a_script,
            ),
            (
                "a_decoration_only_change_repaints_without_relayout",
                td::a_decoration_only_change_repaints_without_relayout,
            ),
            (
                "a_decoration_takes_its_glyphs_colour_unless_it_names_one",
                td::a_decoration_takes_its_glyphs_colour_unless_it_names_one,
            ),
            (
                "a_recoloured_decoration_takes_its_glyphs_new_colour",
                td::a_recoloured_decoration_takes_its_glyphs_new_colour,
            ),
            (
                "a_child_clears_an_inherited_decoration",
                td::a_child_clears_an_inherited_decoration,
            ),
            (
                "adjacent_spans_with_one_decoration_draw_one_line",
                td::adjacent_spans_with_one_decoration_draw_one_line,
            ),
            (
                "a_range_decoration_is_the_spans_decoration",
                td::a_range_decoration_is_the_spans_decoration,
            ),
            (
                "a_thickness_scales_the_fonts",
                td::a_thickness_scales_the_fonts,
            ),
            (
                "a_decoration_thickness_is_bounded",
                td::a_decoration_thickness_is_bounded,
            ),
            (
                "decorations_interpolate_their_colour_and_thickness",
                td::decorations_interpolate_their_colour_and_thickness,
            ),
            (
                "a_pattern_far_from_the_origin_is_drawn_in_bounded_steps",
                td::a_pattern_far_from_the_origin_is_drawn_in_bounded_steps,
            ),
        ],
    );
}
/// Backgrounds, shadows and their blur reach the display list as a
/// paragraph paints them (ADR-0309).
#[test]
fn text_paint_attributes_contract() {
    use text_paint_attributes as tpa;
    run_cases(
        "text_paint_attributes",
        &[
            (
                "span_shadows_and_backgrounds_reach_the_display_list",
                tpa::span_shadows_and_backgrounds_reach_the_display_list,
            ),
            (
                "a_shadow_only_change_repaints_without_relayout",
                tpa::a_shadow_only_change_repaints_without_relayout,
            ),
            (
                "refused_shadows_are_dropped_and_the_rest_painted",
                tpa::refused_shadows_are_dropped_and_the_rest_painted,
            ),
            (
                "a_span_without_a_glyph_leaves_the_next_its_shadow",
                tpa::a_span_without_a_glyph_leaves_the_next_its_shadow,
            ),
            (
                "blur_sigma_converts_and_bounds_a_blur_radius",
                tpa::blur_sigma_converts_and_bounds_a_blur_radius,
            ),
            (
                "synthetic_bold_adds_the_weight_the_face_lacks",
                tpa::synthetic_bold_adds_the_weight_the_face_lacks,
            ),
            (
                "synthetic_bold_advances_each_cluster_by_its_growth",
                tpa::synthetic_bold_advances_each_cluster_by_its_growth,
            ),
            (
                "a_face_with_no_css_weight_class_is_not_emboldened",
                tpa::a_face_with_no_css_weight_class_is_not_emboldened,
            ),
            (
                "a_text_shadow_extent_covers_its_blur",
                tpa::a_text_shadow_extent_covers_its_blur,
            ),
        ],
    );
}

/// A golden is held against its reference on the adapter its record names,
/// within the record's tolerance, and blessed only there (ADR-0400 §6).
#[test]
fn golden_store_contract() {
    use golden_store as gs;
    run_cases(
        "golden_store",
        &[
            (
                "a_frame_within_the_tolerance_matches_and_one_beyond_differs",
                gs::a_frame_within_the_tolerance_matches_and_one_beyond_differs,
            ),
            (
                "an_exact_record_refuses_a_change_of_one",
                gs::an_exact_record_refuses_a_change_of_one,
            ),
            (
                "a_mismatch_writes_the_actual_expected_and_diff_images",
                gs::a_mismatch_writes_the_actual_expected_and_diff_images,
            ),
            (
                "a_missing_reference_differs_and_writes_only_the_actual",
                gs::a_missing_reference_differs_and_writes_only_the_actual,
            ),
            (
                "a_reference_of_another_size_differs",
                gs::a_reference_of_another_size_differs,
            ),
            (
                "another_adapter_cannot_verify_and_blesses_nothing",
                gs::another_adapter_cannot_verify_and_blesses_nothing,
            ),
            (
                "another_adapter_is_held_to_look_alike_where_the_record_says_how",
                gs::another_adapter_is_held_to_look_alike_where_the_record_says_how,
            ),
            (
                "a_bless_rewrites_only_a_changed_reference",
                gs::a_bless_rewrites_only_a_changed_reference,
            ),
            (
                "a_name_or_size_outside_the_rules_is_refused",
                gs::a_name_or_size_outside_the_rules_is_refused,
            ),
            (
                "a_record_that_is_missing_or_misspelled_is_refused",
                gs::a_record_that_is_missing_or_misspelled_is_refused,
            ),
            (
                "a_store_begins_with_the_adapter_of_its_first_run",
                gs::a_store_begins_with_the_adapter_of_its_first_run,
            ),
            (
                "a_reference_that_does_not_decode_is_an_error",
                gs::a_reference_that_does_not_decode_is_an_error,
            ),
            (
                "a_png_is_written_at_its_size_or_refused",
                gs::a_png_is_written_at_its_size_or_refused,
            ),
        ],
    );
}

/// Encoded bytes nobody vouches for decode within the limit or fail typed
/// (`Image::decode`, `Image::decode_at`).
#[test]
fn image_decode_contract() {
    run_cases(
        "image_decode",
        &[
            (
                "each_format_decodes_to_its_pixels",
                image_decode::each_format_decodes_to_its_pixels,
            ),
            (
                "a_jpeg_decodes_to_its_pixels_at_any_width",
                image_decode::a_jpeg_decodes_to_its_pixels_at_any_width,
            ),
            (
                "a_jpeg_cut_short_stays_opaque",
                image_decode::a_jpeg_cut_short_stays_opaque,
            ),
            (
                "each_png_form_decodes_to_its_pixels",
                image_decode::each_png_form_decodes_to_its_pixels,
            ),
            (
                "a_header_past_the_limit_is_refused_before_decoding",
                image_decode::a_header_past_the_limit_is_refused_before_decoding,
            ),
            (
                "a_header_at_the_limit_asks_for_one_block_of_the_limit",
                image_decode::a_header_at_the_limit_asks_for_one_block_of_the_limit,
            ),
            (
                "a_sixteen_bit_header_is_measured_at_its_own_depth",
                image_decode::a_sixteen_bit_header_is_measured_at_its_own_depth,
            ),
            (
                "arbitrary_bytes_decode_or_fail_typed",
                image_decode::arbitrary_bytes_decode_or_fail_typed,
            ),
            (
                "a_decode_at_a_size_keeps_it_and_reports_its_source",
                image_decode::a_decode_at_a_size_keeps_it_and_reports_its_source,
            ),
            (
                "a_reduction_weighs_each_colour_by_its_alpha",
                image_decode::a_reduction_weighs_each_colour_by_its_alpha,
            ),
            (
                "a_slight_reduction_filters_instead_of_picking",
                image_decode::a_slight_reduction_filters_instead_of_picking,
            ),
            (
                "a_translucent_colour_survives_a_reduction",
                image_decode::a_translucent_colour_survives_a_reduction,
            ),
            (
                "a_halving_averages_whole_blocks",
                image_decode::a_halving_averages_whole_blocks,
            ),
            (
                "a_decode_at_of_malformed_bytes_fails_before_asking_a_size",
                image_decode::a_decode_at_of_malformed_bytes_fails_before_asking_a_size,
            ),
            (
                "an_rgb_header_is_measured_as_its_rgba8_copy",
                image_decode::an_rgb_header_is_measured_as_its_rgba8_copy,
            ),
            (
                "a_reduction_of_a_large_block_keeps_its_colour",
                image_decode::a_reduction_of_a_large_block_keeps_its_colour,
            ),
            (
                "a_step_is_the_smallest_power_of_the_fourth_root_of_a_half_that_covers",
                image_decode::a_step_is_the_smallest_power_of_the_fourth_root_of_a_half_that_covers,
            ),
            (
                "a_request_size_stays_within_the_source",
                image_decode::a_request_size_stays_within_the_source,
            ),
        ],
    );
}

/// An image's ICC profile converts into the working encoding at decode, and a
/// refused one decodes as sRGB (ADR-0470 §3).
#[test]
fn image_profile_contract() {
    run_cases(
        "image_profile",
        &[
            (
                "an_icc_tagged_png_converts_at_decode",
                image_profile::an_icc_tagged_png_converts_at_decode,
            ),
            (
                "a_large_tagged_image_converts_as_a_small_one",
                image_profile::a_large_tagged_image_converts_as_a_small_one,
            ),
            (
                "a_lone_wide_colour_keeps_an_image_wide",
                image_profile::a_lone_wide_colour_keeps_an_image_wide,
            ),
            (
                "a_refused_profile_decodes_as_srgb",
                image_profile::a_refused_profile_decodes_as_srgb,
            ),
            (
                "a_float_image_is_bounded_at_its_stored_depth",
                image_profile::a_float_image_is_bounded_at_its_stored_depth,
            ),
            (
                "a_float_image_refuses_a_channel_that_is_not_finite",
                image_profile::a_float_image_refuses_a_channel_that_is_not_finite,
            ),
            (
                "a_reduced_icc_tagged_png_converts_at_its_size",
                image_profile::a_reduced_icc_tagged_png_converts_at_its_size,
            ),
            (
                "a_grey_profile_converts_at_decode",
                image_profile::a_grey_profile_converts_at_decode,
            ),
            (
                "a_float_sky_projects_its_own_radiance",
                image_profile::a_float_sky_projects_its_own_radiance,
            ),
            #[cfg(feature = "serde")]
            (
                "an_image_serde_form_carries_its_pixels",
                image_profile::an_image_serde_form_carries_its_pixels,
            ),
        ],
    );
}

/// A PQ or HLG image decodes scene-referred relative to 203-nit white, and a PNG's
/// `cICP` names its colour before its profile does (ADR-0477 §1).
#[test]
fn image_hdr_contract() {
    run_cases(
        "image_hdr",
        &[
            (
                "a_pq_image_decodes_relative_to_203_nits",
                image_hdr::a_pq_image_decodes_relative_to_203_nits,
            ),
            (
                "an_hlg_image_applies_its_ootf",
                image_hdr::an_hlg_image_applies_its_ootf,
            ),
            (
                "a_cicp_tagged_png_converts_at_decode",
                image_hdr::a_cicp_tagged_png_converts_at_decode,
            ),
            (
                "pq_and_hlg_convert_from_each_primaries",
                image_hdr::pq_and_hlg_convert_from_each_primaries,
            ),
        ],
    );
}

/// A JPEG's gain map is kept beside its base, and a refused one keeps the base
/// (ADR-0477 §1).
#[test]
fn image_gain_map_contract() {
    run_cases(
        "image_gain_map",
        &[
            (
                "a_gain_mapped_jpeg_keeps_its_map_and_metadata",
                image_gain_map::a_gain_mapped_jpeg_keeps_its_map_and_metadata,
            ),
            (
                "a_refused_gain_map_keeps_its_base",
                image_gain_map::a_refused_gain_map_keeps_its_base,
            ),
            (
                "a_gain_map_outside_its_ranges_is_refused",
                image_gain_map::a_gain_map_outside_its_ranges_is_refused,
            ),
            (
                "an_image_with_a_range_is_a_new_image_of_pixels",
                image_gain_map::an_image_with_a_range_is_a_new_image_of_pixels,
            ),
        ],
    );
}

/// An image decodes the way its Exif says to show it: its pixels, its size, a
/// reduction and its gain map (ADR-0422 §7).
#[test]
fn image_orientation_contract() {
    run_cases(
        "image_orientation",
        &[
            (
                "each_orientation_shows_its_pixels_in_place",
                image_orientation::each_orientation_shows_its_pixels_in_place,
            ),
            (
                "a_large_image_turns_whole",
                image_orientation::a_large_image_turns_whole,
            ),
            (
                "a_turned_image_reduces_to_the_size_it_is_shown_at",
                image_orientation::a_turned_image_reduces_to_the_size_it_is_shown_at,
            ),
            (
                "a_converted_image_turns_too",
                image_orientation::a_converted_image_turns_too,
            ),
            (
                "a_models_texture_stays_as_it_is_stored",
                image_orientation::a_models_texture_stays_as_it_is_stored,
            ),
            (
                "a_gain_map_turns_with_its_base",
                image_orientation::a_gain_map_turns_with_its_base,
            ),
        ],
    );
}

/// A text context keeps a paragraph laid out a second time, by every field of
/// its spec, and a third layout shares the kept layout instead of shaping;
/// registrations and memory pressure drop what it keeps.
#[test]
fn shape_cache_contract() {
    use shape_cache as sc;
    run_cases(
        "shape_cache",
        &[
            (
                "a_paragraph_laid_out_a_third_time_is_not_shaped",
                sc::a_paragraph_laid_out_a_third_time_is_not_shaped,
            ),
            (
                "a_paragraph_seen_once_is_not_kept",
                sc::a_paragraph_seen_once_is_not_kept,
            ),
            (
                "a_kept_text_is_shaped_again_only_for_other_glyphs",
                sc::a_kept_text_is_shaped_again_only_for_other_glyphs,
            ),
            (
                "a_height_keys_only_a_paragraph_that_reads_it",
                sc::a_height_keys_only_a_paragraph_that_reads_it,
            ),
            (
                "a_text_is_kept_the_second_time_it_is_shaped_in_any_box",
                sc::a_text_is_kept_the_second_time_it_is_shaped_in_any_box,
            ),
            (
                "a_kept_text_lays_out_what_one_shaped_for_its_box_does",
                sc::a_kept_text_lays_out_what_one_shaped_for_its_box_does,
            ),
            (
                "a_text_cut_from_a_kept_one_is_cut_right_at_every_width",
                sc::a_text_cut_from_a_kept_one_is_cut_right_at_every_width,
            ),
            (
                "a_kept_label_shares_its_glyphs_in_every_box_it_fits",
                sc::a_kept_label_shares_its_glyphs_in_every_box_it_fits,
            ),
            (
                "a_text_is_found_while_any_of_its_layouts_is_kept",
                sc::a_text_is_found_while_any_of_its_layouts_is_kept,
            ),
            (
                "a_text_in_a_new_box_shares_the_layout_it_fits",
                sc::a_text_in_a_new_box_shares_the_layout_it_fits,
            ),
            (
                "a_text_is_kept_in_so_many_boxes",
                sc::a_text_is_kept_in_so_many_boxes,
            ),
            (
                "the_lines_of_a_label_are_kept_whoever_holds_it",
                sc::the_lines_of_a_label_are_kept_whoever_holds_it,
            ),
            (
                "a_measured_label_is_kept_where_it_is_laid_out",
                sc::a_measured_label_is_kept_where_it_is_laid_out,
            ),
            (
                "a_gradient_is_counted_in_every_box",
                sc::a_gradient_is_counted_in_every_box,
            ),
            (
                "a_painting_is_kept_in_gradients_its_text_is_counted_for",
                sc::a_painting_is_kept_in_gradients_its_text_is_counted_for,
            ),
            (
                "pages_shown_in_turn_each_have_the_whole_bound",
                sc::pages_shown_in_turn_each_have_the_whole_bound,
            ),
            (
                "a_page_past_the_bound_comes_back_with_the_bounds_worth",
                sc::a_page_past_the_bound_comes_back_with_the_bounds_worth,
            ),
            (
                "pages_past_the_bound_shown_in_turn_each_keep_the_bounds_worth",
                sc::pages_past_the_bound_shown_in_turn_each_keep_the_bounds_worth,
            ),
            (
                "a_trim_comes_down_to_the_bound_past_a_page_on_screen",
                sc::a_trim_comes_down_to_the_bound_past_a_page_on_screen,
            ),
            (
                "texts_measured_and_dropped_do_not_pile_up_before_a_trim",
                sc::texts_measured_and_dropped_do_not_pile_up_before_a_trim,
            ),
            (
                "a_paragraph_whose_lines_moved_is_held_until_it_has_a_copy",
                sc::a_paragraph_whose_lines_moved_is_held_until_it_has_a_copy,
            ),
            (
                "a_shaping_kept_in_several_boxes_is_counted_once",
                sc::a_shaping_kept_in_several_boxes_is_counted_once,
            ),
            (
                "a_trim_takes_no_more_of_shared_shapings_than_it_has_to",
                sc::a_trim_takes_no_more_of_shared_shapings_than_it_has_to,
            ),
            (
                "a_paragraph_a_painter_holds_never_leaves",
                sc::a_paragraph_a_painter_holds_never_leaves,
            ),
            (
                "a_paragraph_past_the_count_waits_for_room",
                sc::a_paragraph_past_the_count_waits_for_room,
            ),
            (
                "a_registered_face_drops_the_kept_paragraphs",
                sc::a_registered_face_drops_the_kept_paragraphs,
            ),
            (
                "reclaim_drops_the_kept_paragraphs",
                sc::reclaim_drops_the_kept_paragraphs,
            ),
            (
                "a_long_paragraph_is_not_kept",
                sc::a_long_paragraph_is_not_kept,
            ),
            (
                "a_paragraph_whose_painting_passes_the_entry_size_is_not_kept",
                sc::a_paragraph_whose_painting_passes_the_entry_size_is_not_kept,
            ),
            (
                "the_least_recently_used_paragraph_leaves_first",
                sc::the_least_recently_used_paragraph_leaves_first,
            ),
            (
                "a_fresh_context_counts_its_first_shaping",
                sc::a_fresh_context_counts_its_first_shaping,
            ),
            (
                "two_paragraphs_in_turn_are_both_kept",
                sc::two_paragraphs_in_turn_are_both_kept,
            ),
            (
                "a_kept_ellipsized_paragraph_stays_truncated",
                sc::a_kept_ellipsized_paragraph_stays_truncated,
            ),
            (
                "the_bytes_bound_evicts_before_the_count",
                sc::the_bytes_bound_evicts_before_the_count,
            ),
            (
                "a_relayout_builds_into_the_layout_it_replaces",
                sc::a_relayout_builds_into_the_layout_it_replaces,
            ),
            (
                "a_paragraph_back_after_forty_others_is_kept",
                sc::a_paragraph_back_after_forty_others_is_kept,
            ),
            (
                "a_page_of_labels_shown_again_is_not_shaped",
                sc::a_page_of_labels_shown_again_is_not_shaped,
            ),
            (
                "the_painters_of_a_kept_paragraph_share_its_glyphs",
                sc::the_painters_of_a_kept_paragraph_share_its_glyphs,
            ),
            (
                "a_kept_paragraph_in_another_colour_is_painted_apart",
                sc::a_kept_paragraph_in_another_colour_is_painted_apart,
            ),
            (
                "same_text_with_distinct_styles_coexists_in_shape_cache",
                sc::same_text_with_distinct_styles_coexists_in_shape_cache,
            ),
            (
                "oversized_offer_does_not_evict_live_entries",
                sc::oversized_offer_does_not_evict_live_entries,
            ),
        ],
    );
}

/// `HslColor` and `HsvColor` interpolate the hue along the shorter arc and a
/// colourless end borrows the other end's hue (`hsl_hsv.rs`).
#[test]
fn hue_lerp_takes_the_shorter_arc() {
    run_cases(
        "hue_lerp",
        &[
            (
                "the_hue_takes_the_shorter_arc",
                hue_lerp::the_hue_takes_the_shorter_arc,
            ),
            (
                "a_colourless_end_takes_the_other_ends_hue",
                hue_lerp::a_colourless_end_takes_the_other_ends_hue,
            ),
            (
                "overshoot_wraps_the_hue_and_saturates_the_channels",
                hue_lerp::overshoot_wraps_the_hue_and_saturates_the_channels,
            ),
            (
                "the_ends_are_exact_and_nan_keeps_the_start",
                hue_lerp::the_ends_are_exact_and_nan_keeps_the_start,
            ),
            (
                "a_colourless_end_is_returned_as_stored",
                hue_lerp::a_colourless_end_is_returned_as_stored,
            ),
            (
                "turns_and_half_turns_keep_the_shorter_arc",
                hue_lerp::turns_and_half_turns_keep_the_shorter_arc,
            ),
            (
                "overshoot_holds_a_borrowed_hue_and_clamps_every_channel",
                hue_lerp::overshoot_holds_a_borrowed_hue_and_clamps_every_channel,
            ),
        ],
    );
}

/// A text laid out in blocks answers what it answers as one paragraph (ADR-0492).
#[test]
fn long_text_contract() {
    use long_text as lt;
    run_cases(
        "long_text",
        &[
            (
                "a_long_text_answers_as_one_paragraph_does",
                lt::a_long_text_answers_as_one_paragraph_does,
            ),
            (
                "an_edited_text_is_the_text_laid_out_afresh",
                lt::an_edited_text_is_the_text_laid_out_afresh,
            ),
            (
                "an_edit_shapes_only_the_blocks_it_touches",
                lt::an_edit_shapes_only_the_blocks_it_touches,
            ),
            (
                "typing_on_and_on_stays_in_a_block_or_two",
                lt::typing_on_and_on_stays_in_a_block_or_two,
            ),
            (
                "an_edit_at_an_end_or_a_cut_is_laid_out_afresh",
                lt::an_edit_at_an_end_or_a_cut_is_laid_out_afresh,
            ),
            (
                "blocks_that_fit_in_one_become_one",
                lt::blocks_that_fit_in_one_become_one,
            ),
            (
                "a_block_that_changes_is_laid_out_into_its_own_buffers",
                lt::a_block_that_changes_is_laid_out_into_its_own_buffers,
            ),
            (
                "a_new_widest_line_breaks_the_touched_block_alone",
                lt::a_new_widest_line_breaks_the_touched_block_alone,
            ),
            (
                "a_setting_that_shapes_lays_every_block_out",
                lt::a_setting_that_shapes_lays_every_block_out,
            ),
            (
                "a_refused_layout_leaves_none_to_read",
                lt::a_refused_layout_leaves_none_to_read,
            ),
            (
                "an_edge_belongs_to_the_line_below_it",
                lt::an_edge_belongs_to_the_line_below_it,
            ),
            (
                "a_dry_measurement_is_what_a_layout_gives",
                lt::a_dry_measurement_is_what_a_layout_gives,
            ),
            (
                "a_dry_measurement_shapes_what_no_layout_holds",
                lt::a_dry_measurement_shapes_what_no_layout_holds,
            ),
            (
                "a_layout_that_is_kept_hands_its_sizes_to_the_attempt",
                lt::a_layout_that_is_kept_hands_its_sizes_to_the_attempt,
            ),
            (
                "a_colour_set_after_a_layout_is_the_one_painted",
                lt::a_colour_set_after_a_layout_is_the_one_painted,
            ),
            (
                "blocks_are_painted_as_one_paragraph",
                lt::blocks_are_painted_as_one_paragraph,
            ),
            (
                "a_viewport_paints_the_blocks_it_shows",
                lt::a_viewport_paints_the_blocks_it_shows,
            ),
            (
                "a_measured_view_reaches_where_it_is_drawn_and_collects_no_glyph",
                lt::a_measured_view_reaches_where_it_is_drawn_and_collects_no_glyph,
            ),
            (
                "lines_far_down_keep_their_distances_at_any_scale",
                lt::lines_far_down_keep_their_distances_at_any_scale,
            ),
            (
                "a_line_is_painted_where_it_lies_however_far_down",
                lt::a_line_is_painted_where_it_lies_however_far_down,
            ),
            (
                "ink_that_reaches_into_view_is_painted",
                lt::ink_that_reaches_into_view_is_painted,
            ),
        ],
    );
}

#[path = "text_language.rs"]
mod text_language;

/// A text is drawn in the forms of its language (ADR-0574).
#[test]
fn text_language_contract() {
    use text_language as tl;
    run_cases(
        "text language",
        &[
            (
                "a_language_picks_its_glyph_forms",
                tl::a_language_picks_its_glyph_forms,
            ),
            (
                "a_language_is_part_of_what_a_text_is_found_by",
                tl::a_language_is_part_of_what_a_text_is_found_by,
            ),
            (
                "a_language_moves_no_line_end",
                tl::a_language_moves_no_line_end,
            ),
            ("a_tag_is_parsed_or_refused", tl::a_tag_is_parsed_or_refused),
            (
                "a_painter_is_set_a_language",
                tl::a_painter_is_set_a_language,
            ),
            (
                "a_measurement_gives_a_text_its_language",
                tl::a_measurement_gives_a_text_its_language,
            ),
            #[cfg(feature = "serde")]
            (
                "a_style_is_written_with_its_language",
                tl::a_style_is_written_with_its_language,
            ),
        ],
    );
}

/// Gradients and decoration images whose anchors follow the text direction (ADR-0579 §2).
#[test]
fn logical_anchors_contract() {
    run_cases(
        "logical_anchors",
        &[
            (
                "a_gradient_resolves_the_anchors_that_follow_the_text",
                logical_anchors::a_gradient_resolves_the_anchors_that_follow_the_text,
            ),
            (
                "a_gradient_of_either_kind_of_anchor_becomes_one_of_both",
                logical_anchors::a_gradient_of_either_kind_of_anchor_becomes_one_of_both,
            ),
            (
                "a_decoration_image_resolves_its_alignment",
                logical_anchors::a_decoration_image_resolves_its_alignment,
            ),
            (
                "a_logical_decoration_resolves_every_part",
                logical_anchors::a_logical_decoration_resolves_every_part,
            ),
            (
                "a_physical_decoration_keeps_its_size",
                logical_anchors::a_physical_decoration_keeps_its_size,
            ),
            #[cfg(feature = "serde")]
            (
                "a_decoration_is_stored_in_either_frame",
                logical_anchors::a_decoration_is_stored_in_either_frame,
            ),
        ],
    );
}

#[path = "baseline_shift.rs"]
mod baseline_shift;

/// Text off the baseline of its line stands where its font says and parts no lines (ADR-0580).
#[test]
fn baseline_shift_contract() {
    use baseline_shift as bs;
    run_cases(
        "baseline shift",
        &[
            (
                "a_script_stands_where_its_font_says",
                bs::a_script_stands_where_its_font_says,
            ),
            (
                "a_font_that_says_no_script_is_not_asked",
                bs::a_font_that_says_no_script_is_not_asked,
            ),
            (
                "a_script_does_not_move_the_lines",
                bs::a_script_does_not_move_the_lines,
            ),
            (
                "a_script_asks_the_font_it_is_drawn_in",
                bs::a_script_asks_the_font_it_is_drawn_in,
            ),
            (
                "a_script_asks_the_face_of_its_weight",
                bs::a_script_asks_the_face_of_its_weight,
            ),
            (
                "a_cut_line_is_as_high_as_the_whole",
                bs::a_cut_line_is_as_high_as_the_whole,
            ),
            (
                "a_shift_by_hand_is_interpolated",
                bs::a_shift_by_hand_is_interpolated,
            ),
            (
                "a_paragraph_shifts_what_no_span_does",
                bs::a_paragraph_shifts_what_no_span_does,
            ),
            (
                "a_shift_that_is_no_number_is_refused",
                bs::a_shift_that_is_no_number_is_refused,
            ),
        ],
    );
}
#[path = "text_wrap.rs"]
mod text_wrap;

/// The lines of a balanced text are about as long as each other (ADR-0581).
#[test]
fn text_wrap_contract() {
    use text_wrap as tw;
    run_cases(
        "text_wrap",
        &[
            (
                "balanced_lines_are_as_many_and_as_short_as_they_can_be",
                tw::balanced_lines_are_as_many_and_as_short_as_they_can_be,
            ),
            (
                "balanced_lines_stay_while_the_box_has_as_many",
                tw::balanced_lines_stay_while_the_box_has_as_many,
            ),
            (
                "some_lines_are_not_balanced",
                tw::some_lines_are_not_balanced,
            ),
            (
                "balanced_lines_are_no_higher",
                tw::balanced_lines_are_no_higher,
            ),
            (
                "a_lower_box_balances_as_a_fresh_layout_does",
                tw::a_lower_box_balances_as_a_fresh_layout_does,
            ),
            (
                "a_text_an_ellipsis_leaves_whole_is_balanced",
                tw::a_text_an_ellipsis_leaves_whole_is_balanced,
            ),
            (
                "balanced_lines_are_aligned_in_their_box",
                tw::balanced_lines_are_aligned_in_their_box,
            ),
            (
                "a_dragged_heading_is_balanced_by_sums",
                tw::a_dragged_heading_is_balanced_by_sums,
            ),
            (
                "a_dragged_balanced_text_is_what_a_fresh_one_is",
                tw::a_dragged_balanced_text_is_what_a_fresh_one_is,
            ),
        ],
    );
}
#[path = "text_indent.rs"]
mod text_indent;

/// Lines that stand in from the side they start at (ADR-0584).
#[test]
fn text_indent_contract() {
    use text_indent as ti;
    run_cases(
        "text_indent",
        &[
            (
                "an_indent_moves_the_lines_it_names",
                ti::an_indent_moves_the_lines_it_names,
            ),
            (
                "an_indent_is_from_the_side_the_text_starts_at",
                ti::an_indent_is_from_the_side_the_text_starts_at,
            ),
            (
                "an_indented_text_fits_the_widths_it_says",
                ti::an_indented_text_fits_the_widths_it_says,
            ),
            ("a_cut_line_stands_in", ti::a_cut_line_stands_in),
            (
                "the_caret_of_an_empty_text_stands_in",
                ti::the_caret_of_an_empty_text_stands_in,
            ),
            (
                "a_dragged_indented_paragraph_asks_nothing_of_parley",
                ti::a_dragged_indented_paragraph_asks_nothing_of_parley,
            ),
            (
                "an_indent_that_is_no_length_is_refused",
                ti::an_indent_that_is_no_length_is_refused,
            ),
            (
                "the_narrowest_box_has_room_for_what_stands_in",
                ti::the_narrowest_box_has_room_for_what_stands_in,
            ),
            (
                "an_empty_line_stands_in_past_a_narrow_box",
                ti::an_empty_line_stands_in_past_a_narrow_box,
            ),
            (
                "a_text_is_kept_apart_from_the_same_one_with_another_indent",
                ti::a_text_is_kept_apart_from_the_same_one_with_another_indent,
            ),
            (
                "balanced_and_hyphenated_lines_stand_in",
                ti::balanced_and_hyphenated_lines_stand_in,
            ),
        ],
    );
}
#[path = "word_break.rs"]
mod word_break;
