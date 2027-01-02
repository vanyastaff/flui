//! Single-binary consolidation of flui-painting's root integration tests.
//!
//! Each former standalone test target linked the full dependency stack
//! separately; compiling them as modules of one `painting_it` binary cuts
//! link time and `target/` disk. Source files stay in place (see
//! `autotests = false` + `[[test]]` in `Cargo.toml`), so file-relative
//! paths keep working unchanged.
//!
//! Convention (mirrors `flui-view/tests/main.rs`): tests that WRITE
//! process-global state get their own [[test]] target instead: the warnings a
//! decoration gives once in a process are in `decoration_warnings`. The crate
//! keeps no process-global font state.

#[path = "along_a_line.rs"]
mod along_a_line;
#[path = "area_mesh.rs"]
mod area_mesh;
#[path = "bitmap_strike.rs"]
mod bitmap_strike;
#[path = "blur_kernel.rs"]
mod blur_kernel;
#[path = "bounded_drawing.rs"]
mod bounded_drawing;
#[path = "caret_contract.rs"]
mod caret_contract;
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

#[path = "svg_glyph.rs"]
mod svg_glyph;
#[path = "svg_glyph_bounds.rs"]
mod svg_glyph_bounds;
#[path = "svg_glyph_cache.rs"]
mod svg_glyph_cache;
#[path = "svg_glyph_paint.rs"]
mod svg_glyph_paint;

/// A glyph converts in time linear in its paths (ADR-0476): its own
/// test, so the timing runs alone in its process under nextest.
#[test]
fn an_svg_glyph_converts_in_time_linear_in_its_paths() {
    svg_glyph::an_svg_glyph_converts_in_time_linear_in_its_paths();
}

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
#[path = "drawn_faces.rs"]
mod drawn_faces;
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
#[path = "common/foreign_image.rs"]
mod foreign_image;

/// The image decode property bounds the largest block a decode asks for.
#[global_allocator]
static ALLOCATOR: flui_foundation::testing::heap::CountingAllocator =
    flui_foundation::testing::heap::CountingAllocator;

#[path = "baseline_shift.rs"]
mod baseline_shift;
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
#[path = "inline_boxes.rs"]
mod inline_boxes;
#[path = "ktx2_decode.rs"]
mod ktx2_decode;
#[path = "laid_out_text.rs"]
mod laid_out_text;
#[path = "line_mesh.rs"]
mod line_mesh;
#[path = "logical_anchors.rs"]
mod logical_anchors;
#[path = "long_text.rs"]
mod long_text;
#[path = "mesh_gradient.rs"]
mod mesh_gradient;
#[path = "common/painting_warnings.rs"]
mod painting_warnings;
#[path = "parley_metrics_oracle.rs"]
mod parley_metrics_oracle;
#[path = "parley_oracle.rs"]
mod parley_oracle;
#[path = "path_geometry.rs"]
mod path_geometry;
#[path = "path_svg.rs"]
mod path_svg;
#[path = "perspective_refusal.rs"]
mod perspective_refusal;
#[path = "placeholder_spans.rs"]
mod placeholder_spans;
#[path = "common/png_chunks.rs"]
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
#[path = "text_indent.rs"]
mod text_indent;
#[path = "text_language.rs"]
mod text_language;
#[path = "text_layout_pipeline.rs"]
mod text_layout_pipeline;
#[path = "text_memory.rs"]
mod text_memory;
#[path = "text_overflow.rs"]
mod text_overflow;
#[path = "text_overflow_unit.rs"]
mod text_overflow_unit;
#[path = "text_paint_attributes.rs"]
mod text_paint_attributes;
#[path = "text_painter_unit.rs"]
mod text_painter_unit;
#[path = "text_probe.rs"]
mod text_probe;
#[path = "text_rewrap.rs"]
mod text_rewrap;
#[path = "text_wrap.rs"]
mod text_wrap;
#[path = "values.rs"]
mod values;
#[path = "word_break.rs"]
mod word_break;
