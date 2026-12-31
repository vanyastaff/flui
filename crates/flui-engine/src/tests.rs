//! Unit and GPU readback test suites for `flui-engine`.

pub(crate) mod blend_oracle;
pub(crate) mod gaussian;
#[cfg(feature = "testing")]
pub(crate) mod readback_dump;
pub(crate) mod retained_capture;
pub(crate) mod superellipse;
pub(crate) mod support;

#[cfg(feature = "testing")]
mod area_mesh_readback;
mod background_readback;
mod broken_border_readback;
mod camera_damage_readback;
mod card_batching;
mod clip_layer_readback;
mod coverage_blend_readback;
mod cut_corner_readback;
mod damage_readback;
mod decoration_edge_readback;
mod filter_damage_readback;
mod frame_fault_readback;
mod gradient_blend_readback;
mod gradient_paint_alpha_readback;
mod gradient_ramp_readback;
mod gradient_text_readback;
mod grid_seam_readback;
mod layer_blend;
mod layer_effect;
mod layer_walk_readback;
mod lens_readback;
#[cfg(feature = "testing")]
mod letters_along_readback;
#[cfg(feature = "testing")]
mod line_mesh_readback;
#[cfg(feature = "testing")]
mod line_pattern_readback;
mod mesh_gradient_readback;
mod mesh_surface_readback;
pub(crate) mod native_view_readback;
mod painter_reports;
mod paragraph_readback;
mod popup_readback;
mod stroke_width_readback;
mod subtree_filter_readback;
#[cfg(feature = "testing")]
mod tile_seam_readback;
#[cfg(feature = "testing")]
mod track_damage_readback;
mod version_readback;

#[cfg(feature = "testing")]
mod aa_oracle;
#[cfg(feature = "testing")]
mod atlas_blend_readback;
#[cfg(feature = "testing")]
mod atlas_readback;
#[cfg(feature = "testing")]
mod blend_group_readback;
#[cfg(feature = "testing")]
mod blur_filter;
#[cfg(feature = "testing")]
mod card_scene_readback;
#[cfg(feature = "testing")]
mod clip_mask_tiles;
#[cfg(feature = "testing")]
mod color_filter_chain_readback;
#[cfg(feature = "testing")]
mod color_lut_filter;
#[cfg(feature = "testing")]
mod color_matrix_filter;
#[cfg(feature = "testing")]
mod colour_glyph_readback;
#[cfg(feature = "testing")]
mod compositing_readback;
#[cfg(feature = "testing")]
mod cubic_resample_readback;
#[cfg(feature = "testing")]
mod dashed_stroke_readback;
#[cfg(feature = "testing")]
mod edge_rects_readback;
#[cfg(feature = "testing")]
mod elliptical_stroke_readback;
#[cfg(feature = "testing")]
mod fragment_program_readback;
#[cfg(feature = "testing")]
mod frame_fills_readback;
#[cfg(feature = "testing")]
mod glyph_key_readback;
#[cfg(feature = "testing")]
mod gradient_oklab_readback;
#[cfg(feature = "testing")]
mod gradient_tiles_readback;
#[cfg(feature = "testing")]
mod hard_tiles_readback;
#[cfg(feature = "testing")]
mod hdr_readback;
#[cfg(feature = "testing")]
mod image_range_readback;
mod image_sides_readback;
#[cfg(feature = "testing")]
mod in_place_retained_readback;
#[cfg(feature = "testing")]
mod inset_shadow_readback;
#[cfg(feature = "testing")]
mod ktx2_readback;
#[cfg(feature = "testing")]
mod memory_ledger;
#[cfg(feature = "testing")]
mod mipmap_readback;
#[cfg(feature = "testing")]
mod mode_filter_readback;
#[cfg(feature = "testing")]
mod morphology_filter;
#[cfg(feature = "testing")]
mod nearest_readback;
#[cfg(feature = "testing")]
mod path_coverage_readback;
#[cfg(feature = "testing")]
mod path_shadow_readback;
#[cfg(feature = "testing")]
mod path_tiles_readback;
mod plane_parts_readback;
#[cfg(feature = "testing")]
mod program_image_readback;
#[cfg(feature = "testing")]
mod projective_layer_readback;
#[cfg(feature = "testing")]
mod random_scenes;
#[cfg(feature = "testing")]
mod resident_path_readback;
#[cfg(feature = "testing")]
mod rsuperellipse_readback;
#[cfg(feature = "testing")]
mod run_order_readback;
#[cfg(feature = "testing")]
mod sample_pass_readback;
#[cfg(feature = "testing")]
mod scene3d_bent_readback;
#[cfg(feature = "testing")]
mod scene3d_composite_readback;
#[cfg(feature = "testing")]
mod scene3d_cutout_readback;
#[cfg(feature = "testing")]
mod scene3d_images_readback;
#[cfg(feature = "testing")]
mod scene3d_lights_readback;
#[cfg(feature = "testing")]
mod scene3d_materials_readback;
#[cfg(feature = "testing")]
mod scene3d_readback;
#[cfg(feature = "testing")]
mod scene3d_second_uvs_readback;
#[cfg(feature = "testing")]
mod scene3d_shadows_readback;
#[cfg(feature = "testing")]
mod scene3d_unlit_readback;
#[cfg(feature = "testing")]
mod scene3d_vertex_colors_readback;
#[cfg(feature = "testing")]
mod scene3d_wrap_readback;
#[cfg(feature = "testing")]
mod sdf_line_readback;
#[cfg(feature = "testing")]
mod sdf_shader_cost;
#[cfg(feature = "testing")]
mod shader_fill_readback;
#[cfg(feature = "testing")]
mod shader_tiles_readback;
#[cfg(feature = "testing")]
mod shape_shadow_readback;
#[cfg(feature = "testing")]
mod single_coverage_stroke_readback;
#[cfg(feature = "testing")]
mod soft_surface_readback;
#[cfg(feature = "testing")]
mod stroke_tiles_readback;
#[cfg(feature = "testing")]
mod surface_levels_readback;
#[cfg(feature = "testing")]
mod svg_glyph_readback;
#[cfg(feature = "testing")]
mod text_stripes_readback;
#[cfg(feature = "testing")]
mod text_zoom_readback;
#[cfg(feature = "testing")]
mod texture_generations;
#[cfg(feature = "testing")]
mod thin_letter_readback;
