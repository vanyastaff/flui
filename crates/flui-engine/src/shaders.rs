//! WGSL shader text for the wgpu backend.
//!
//! Every shader a pipeline compiles is a constant of this module, and nothing
//! outside it includes a shader file. The text is linked into every
//! application, so it is there once and holds code alone: `build.rs` writes
//! each file of `src/shaders/` without its comments, indentation and blank
//! lines, the two macros below, which stay private to this module, include
//! those copies, and a shader of several files is a [`ShaderText`] that names
//! them.
//!
//! A constant is one file, an assembly of several whose order is load-bearing,
//! or a module that imports a shared one (`import package::color_filter::…;`),
//! which `build.rs` resolves with WESL first. They are declared through
//! `shader_texts!` and `coverage_shaders!`, which list them for the tests at
//! the end of this file: a shader added here is checked without being added
//! to a list.

mod blend_mode;
pub(crate) mod keys;
#[cfg(test)]
mod stripped;
mod text;

#[cfg(all(test, feature = "testing"))]
pub(crate) use blend_mode::ALL_BLEND_MODES;
pub(crate) use blend_mode::blend_mode_number;

pub(crate) use keys::CoverageShaderSources;
pub(crate) use text::ShaderText;

/// The code of `src/shaders/$path` (`"effects/blit.wgsl"`), as `build.rs`
/// strips it of comments, indentation and blank lines.
macro_rules! wgsl_source {
    ($path:literal) => {
        ShaderText::Piece(include_str!(concat!(env!("OUT_DIR"), "/wgsl/", $path)))
    };
}

/// The plain WGSL `build.rs` composed from the WESL module at `$path` under
/// `src/shaders/` (`"effects/resample"` is `effects/resample.wgsl`), stripped the same
/// way.
///
/// Only the modules `build.rs` lists in `WESL_ENTRIES` exist; any other path
/// fails to compile with a missing-file error.
macro_rules! composed_wgsl {
    ($path:literal) => {
        ShaderText::Piece(include_str!(concat!(
            env!("OUT_DIR"),
            "/shaders/",
            $path,
            ".wgsl"
        )))
    };
}

/// The texts one after the other, as one [`ShaderText`]. WGSL has no include
/// directive, but its module-scope declarations are order-independent, so
/// this is the whole mechanism.
macro_rules! assembly {
    ($($text:expr),+ $(,)?) => {
        ShaderText::Assembly(&[$($text),+])
    };
}

/// Declares each shader text as a `pub(crate) const` and lists all of them, by
/// name, in `TEXTS` for the tests.
macro_rules! shader_texts {
    ($($(#[$attribute:meta])* $name:ident = $text:expr;)+) => {
        $($(#[$attribute])* pub(crate) const $name: ShaderText = $text;)+

        /// Every shader text above, by its constant's name.
        #[cfg(test)]
        const TEXTS: &[(&str, ShaderText)] = &[$((stringify!($name), $name)),+];
    };
}

/// Declares each coverage-correct shader as a `pub(crate) const` and lists all
/// of them, by name, in `COVERAGE_SHADERS` for the tests.
macro_rules! coverage_shaders {
    ($($(#[$attribute:meta])* $name:ident = $sources:expr;)+) => {
        $($(#[$attribute])* pub(crate) const $name: CoverageShaderSources = $sources;)+

        /// Every coverage-correct shader above, by its constant's name.
        #[cfg(test)]
        const COVERAGE_SHADERS: &[(&str, CoverageShaderSources)] =
            &[$((stringify!($name), $name)),+];
    };
}

// Clips
//
// Every shader that cuts its draws begins with one of these preludes: the distance fields and what
// cuts a draw, so the same `ClipRRect` cuts every kind of draw alike. Arcs read the clip table like
// every other instanced shape (ADR-0427 §2).

/// The distance fields every shape is drawn and cut by.
const SDF: ShaderText = wgsl_source!("include/sdf.wgsl");

/// The shape a draw is cut by.
const CLIP_SHAPE: ShaderText = wgsl_source!("include/clip_shape.wgsl");

/// What reads the mask bound to a pass.
const CLIP_MASK_READ: ShaderText = wgsl_source!("include/clip_mask_read.wgsl");

/// The clip of a draw by its shape and by the mask of its pass, which the piece before it reads.
const CLIP: ShaderText = wgsl_source!("include/clip.wgsl");

/// A draw is cut by the shape it carries, or by the mask bound to its pass.
const CLIP_CARRIED: ShaderText = assembly![SDF, CLIP_SHAPE, CLIP_MASK_READ, CLIP];

/// A draw is cut by the shape it carries alone, in a pass that binds no mask.
const CLIP_CARRIED_ONLY: ShaderText = assembly![
    SDF,
    CLIP_SHAPE,
    wgsl_source!("include/clip_mask_none.wgsl"),
    CLIP
];

/// A draw is cut by the mask of its pass alone.
const CLIP_MASKED: ShaderText = assembly![
    SDF,
    CLIP_SHAPE,
    CLIP_MASK_READ,
    wgsl_source!("include/clip_masked.wgsl")
];

/// Nothing cuts a draw but its scissor.
const CLIP_NONE: ShaderText =
    assembly![SDF, CLIP_SHAPE, wgsl_source!("include/clip_unclipped.wgsl")];

/// The table an instance finds the shape it carries in.
const CLIP_TABLE: ShaderText = wgsl_source!("include/clip_table.wgsl");

// Pieces that several shaders share

/// The scissor of an early-Z draw, in texels.
const TEXEL_SCISSOR: ShaderText = wgsl_source!("include/texel_scissor.wgsl");
/// The ring and the middle a box is drawn in.
const BOX_PARTS: ShaderText = wgsl_source!("include/box_parts.wgsl");
/// The two parts of a box that a gradient fills, or its mesh.
const GRADIENT_BOX: ShaderText = wgsl_source!("gradients/box.wgsl");

/// The `ShadedFragment` contract of a coverage-correct shader.
const COVERAGE: ShaderText = wgsl_source!("include/coverage.wgsl");

/// The same contract of a shader whose colour is premultiplied.
const COVERAGE_PREMULTIPLIED: ShaderText = wgsl_source!("include/coverage_premultiplied.wgsl");

/// The entry point that folds a fragment's coverage into its colour.
const FRAGMENT_FOLDED: ShaderText = wgsl_source!("include/fragment_folded.wgsl");

/// The entry point that gives the blender the source and the weight of what is under it.
const FRAGMENT_WEIGHTED: ShaderText = wgsl_source!("include/fragment_weighted.wgsl");

/// The numbers of the modes it weighs.
const WEIGHTED_MODES: ShaderText = wgsl_source!("include/weighted_modes.wgsl");

/// The entry point that keeps the paint of a shader fill and its coverage apart.
const FRAGMENT_ISOLATED: ShaderText = wgsl_source!("include/fragment_isolated.wgsl");

/// The weights of the cubic kernels.
const CUBIC: ShaderText = wgsl_source!("cubic.wgsl");

/// The texels a cubic kernel weighs.
const CUBIC_FETCH: ShaderText = wgsl_source!("include/cubic_fetch.wgsl");

/// The read of an image the sampler tiles, for a paint and for a slot of a program.
const TILED_READ: ShaderText = wgsl_source!("include/tiled_read.wgsl");

/// How a glyph is read off the atlas in its colour, in group 1.
const GLYPH_PAGE: ShaderText = assembly![
    wgsl_source!("include/glyph_coverage.wgsl"),
    wgsl_source!("include/glyph_page.wgsl")
];

/// The word of a letter that holds its page and its clip.
const GLYPH_LETTER: ShaderText = wgsl_source!("include/glyph_letter.wgsl");

/// What opens a shader whose fragments write a second blend source.
const DUAL_SOURCE: ShaderText = ShaderText::Piece("enable dual_source_blending;\n");

/// The entry point of glyphs in one coverage.
const FRAGMENT_GLYPH: ShaderText = wgsl_source!("include/fragment_glyph.wgsl");

/// The entry point of glyphs some of which take the stripes of the display (ADR-0528 §3).
const FRAGMENT_STRIPES: ShaderText = wgsl_source!("include/fragment_stripes.wgsl");

/// Shared `Image` range bindings (`binding(3)` gain map and `binding(4)` 6x1
/// parameters texture in `$group`) plus `include/image_sample.wgsl` (ADR-0477 §2).
macro_rules! image_sample_in_group {
    ($group:literal) => {
        assembly![
            ShaderText::Piece(concat!(
                "@group(",
                $group,
                ") @binding(3) var image_gain_map: texture_2d<f32>;\n@group(",
                $group,
                ") @binding(4) var image_range_params: texture_2d<f32>;\n",
            )),
            wgsl_source!("include/image_sample.wgsl")
        ]
    };
}

/// Where a point lies along a gradient and the colour there, the stops bound in `$group` at
/// `$binding`.
macro_rules! gradient_lookup {
    ($group:literal, $binding:literal) => {
        assembly![
            ShaderText::Piece(concat!(
                "@group(",
                $group,
                ") @binding(",
                $binding,
                ")\nvar gradient_stops: texture_2d<f32>;\n"
            )),
            wgsl_source!("gradients/stops.wgsl"),
            wgsl_source!("gradients/parameter.wgsl"),
        ]
    };
}

/// The assemblies of `texture_image.wgsl`, which draws a texture over an affine quad: how a
/// point of it is read, and whether a colour filter follows.
///
/// - `sampled`: the sampler interpolates the texels (`texture_sampled.wgsl`).
/// - `walked`: the shader weighs them one by one (`texture_walked.wgsl`).
macro_rules! texture_shader {
    ($read:ident, $source:ident) => {
        CoverageShaderSources {
            folded: assembly![
                CLIP_CARRIED,
                CLIP_TABLE,
                texture_shader!(@image $read, $source),
                ShaderText::Piece(
                    "@fragment fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> { return folded_image(input); }\n\
                     @fragment fn fs_screen(input: VertexOutput) -> @location(0) vec4<f32> { return folded_image_within_one(input); }\n",
                ),
            ],
            weighted: assembly![
                DUAL_SOURCE,
                CLIP_CARRIED,
                CLIP_TABLE,
                texture_shader!(@image $read, $source),
                COVERAGE_PREMULTIPLIED,
                wgsl_source!("texture_weighted.wgsl"),
                texture_shader!(@weigh $source),
            ],
            isolation: Some(assembly![
                CLIP_MASKED,
                texture_shader!(@image $read, $source),
                wgsl_source!("texture_isolation.wgsl"),
            ]),
        }
    };
    (@image $read:ident, $source:ident) => {
        assembly![
            CUBIC,
            CUBIC_FETCH,
            wgsl_source!("texture_instanced.wgsl"),
            texture_shader!(@source $source),
            texture_shader!(@read $read),
            image_sample_in_group!(1),
            wgsl_source!("texture_image.wgsl"),
        ]
    };
    (@weigh unfiltered) => {
        assembly![WEIGHTED_MODES, FRAGMENT_WEIGHTED]
    };
    // The filter blends by every mode, and declares their numbers.
    (@weigh filtered) => {
        FRAGMENT_WEIGHTED
    };
    (@source unfiltered) => {
        wgsl_source!("image_source_unfiltered.wgsl")
    };
    (@source filtered) => {
        composed_wgsl!("image_source_filter")
    };
    (@read sampled) => {
        wgsl_source!("texture_sampled.wgsl")
    };
    (@read walked) => {
        wgsl_source!("texture_walked.wgsl")
    };
}

/// The header of a gradient among the stops of the `gradient_lookup!` before it, and the
/// colour it has at a place in its box.
const GRADIENT_HEADER: ShaderText = wgsl_source!("gradients/header.wgsl");

/// The colour of an image at each pixel of a shape, which another piece gives with its coverage.
const IMAGE_FILL: ShaderText = assembly![
    CLIP_CARRIED,
    CUBIC,
    CUBIC_FETCH,
    TILED_READ,
    image_sample_in_group!(1),
    COVERAGE_PREMULTIPLIED,
    wgsl_source!("image_shader.wgsl"),
    FRAGMENT_FOLDED,
    FRAGMENT_ISOLATED,
];

/// How much of a pixel the tiles of a path cover, their pieces in the `path_sheet` that another
/// piece declares.
const PATH_PIECES: ShaderText = wgsl_source!("include/path_coverage.wgsl");

/// [`PATH_PIECES`] with the sheet at group 3.
const PATH_COVERAGE: ShaderText = assembly![wgsl_source!("include/path_sheet.wgsl"), PATH_PIECES];

/// How a mesh's vertex colour combines with what its paint is.
const VERTEX_BLEND: ShaderText = wgsl_source!("include/vertex_blend.wgsl");

/// What fills a path with one colour.
const PATH_FILL_COLOR: ShaderText = wgsl_source!("path_fill_color.wgsl");

/// What fills a path with a gradient. Its stops are in group 2, which is the isolation
/// mapping's where a path is isolated: one in a gradient never is.
const PATH_FILL_GRADIENT: ShaderText = assembly![
    gradient_lookup!(2, 0),
    GRADIENT_HEADER,
    wgsl_source!("path_fill_gradient.wgsl"),
];

// Coverage-correct assemblies
//
// Every shader whose blend mode is chosen per draw comes in up to three assemblies
// differing only in the fragment entry point. A device without
// `wgpu::Features::DUAL_SOURCE_BLENDING` cannot compile the
// weighted one at all: naga rejects `@blend_src` without the matching
// validator capability. The owning pipeline cache picks between them per
// device and per blend mode: `PipelineVariants` for the tessellated shape,
// `GradientPipelines` for the three gradients, `TextureCompositePipelines` for images
// (`texture_shader!`).
//
// The pieces are the same in every assembly and in the same order: the clip
// block, the `ShadedFragment` contract, the module's own vertex stage and
// `shadeFragment`, and finally one of the three entry points. The module
// supplies `VertexOutput`, `shadeFragment` and `vertexStage`, a plain function
// that both `vs_main` and `vs_isolation` call (WGSL forbids calling an entry
// point); the macro supplies `weightedBlendMode`, where the weighted entry
// reads the draw's mode: a shape's in the high bits of its batch clip uniform, a gradient's
// instance flags; `include/coverage.wgsl` and the entry-point files supply
// everything else.

/// The three assemblies of one coverage-correct shader from the module's own
/// source, its isolation vertex entry, and the line its weighted assembly
/// reads the draw's mode with.
///
/// A macro rather than hand-written assemblies because the order of the pieces
/// is load-bearing in one non-obvious way: the `enable` directive must precede
/// every declaration in the module, and the clip block that would otherwise
/// come first opens with a `const`.
macro_rules! coverage_correct_shader {
    // A gradient: the module, after the stops and clip table it reads.
    (gradient $module:literal, $vertex:literal) => {
        coverage_correct_shader!(
            @of assembly![CLIP_CARRIED, CLIP_TABLE],
            assembly![COVERAGE, gradient_lookup!(1, 0), BOX_PARTS, GRADIENT_BOX, wgsl_source!($module)],
            [$vertex],
            "fn weightedBlendMode(input: VertexOutput) -> u32 { return gradientBlendMode(input.clip_and_flags.y); }\n"
        )
    };
    // A path: the pieces that fill it, which declare its `VertexOutput`, and the module.
    // Without an isolation entry it is a shader no draw isolates.
    ($([$($fill:expr),+])? $module:literal $(, $vertex:literal)?) => {
        coverage_correct_shader!(
            @of CLIP_CARRIED,
            assembly![COVERAGE, $($($fill,)+)? wgsl_source!($module)],
            [$($vertex)?],
            "fn weightedBlendMode(input: VertexOutput) -> u32 { return clip.kind >> CLIP_MODE_SHIFT; }\n"
        )
    };
    (@isolation $shaded:expr, []) => {
        None
    };
    (@isolation $shaded:expr, [$vertex:literal]) => {
        Some(assembly![
            CLIP_MASKED,
            $shaded,
            wgsl_source!("include/fragment_isolation.wgsl"),
            ShaderText::Piece($vertex),
        ])
    };
    (@of $clip:expr, $shaded:expr, $vertex:tt, $mode_reader:literal) => {
        CoverageShaderSources {
            folded: assembly![$clip, $shaded, FRAGMENT_FOLDED],
            isolation: coverage_correct_shader!(@isolation $shaded, $vertex),
            weighted: assembly![
                DUAL_SOURCE,
                $clip,
                $shaded,
                ShaderText::Piece($mode_reader),
                WEIGHTED_MODES,
                FRAGMENT_WEIGHTED
            ],
        }
    };
}

coverage_shaders! {
    /// Tessellated shape shader: folded, weighted and isolation assemblies.
    ///
    /// Tessellated geometry has no instances to hang a clip slot on, so its clip
    /// arrives in a per-batch uniform rather than per instance; the clip block is
    /// the same either way.
    SHAPE = coverage_correct_shader!(
        [wgsl_source!("path_vertex_color.wgsl")] "shape.wgsl",
        "@vertex fn vs_isolation(input: VertexInput) -> VertexOutput { return isolateVertex(vertexStage(input)); }\n"
    );

    /// Instanced tessellated shape shader for GPU-resident path meshes
    /// (ADR-0466 §2): folded, weighted and isolation assemblies.
    SHAPE_INSTANCED = coverage_correct_shader!(
        [wgsl_source!("path_vertex_color.wgsl"), PATH_FILL_COLOR] "shape_instanced.wgsl",
        "@vertex fn vs_isolation(input: VertexInput, instance: InstanceInput) -> VertexOutput { return isolateVertex(vertexStage(input, instance)); }\n"
    );

    /// [`SHAPE_INSTANCED`] in a gradient, for the outlines of [`PATH_TILES_GRADIENT`] in a
    /// frame that draws its paths from triangles (ADR-0515): folded and weighted assemblies.
    SHAPE_INSTANCED_GRADIENT = coverage_correct_shader!(
        [wgsl_source!("shape_instanced_gradient.wgsl"), PATH_FILL_GRADIENT] "shape_instanced.wgsl"
    );

    /// A path drawn as tiles at one sample (ADR-0512): folded and weighted assemblies. What
    /// would need its coverage apart on a device with one blend source is drawn from triangles.
    PATH_TILES = coverage_correct_shader!(
        [PATH_COVERAGE, wgsl_source!("path_tiles_color.wgsl"), PATH_FILL_COLOR] "path_tiles.wgsl"
    );

    /// [`PATH_TILES`] in a gradient.
    PATH_TILES_GRADIENT = coverage_correct_shader!(
        [PATH_COVERAGE, wgsl_source!("path_tiles_gradient.wgsl"), PATH_FILL_GRADIENT] "path_tiles.wgsl"
    );

    /// Instanced linear gradient shader: folded, weighted and isolation assemblies.
    LINEAR_GRADIENT = coverage_correct_shader!(
        gradient "gradients/linear.wgsl",
        "@vertex fn vs_isolation(input: VertexInput, instance: InstanceInput) -> VertexOutput { return isolateVertex(vertexStage(input, instance)); }\n"
    );

    /// Instanced radial gradient shader: folded, weighted and isolation assemblies.
    RADIAL_GRADIENT = coverage_correct_shader!(
        gradient "gradients/radial.wgsl",
        "@vertex fn vs_isolation(input: VertexInput, instance: InstanceInput) -> VertexOutput { return isolateVertex(vertexStage(input, instance)); }\n"
    );

    /// Instanced sweep gradient shader: folded, weighted and isolation assemblies.
    SWEEP_GRADIENT = coverage_correct_shader!(
        gradient "gradients/sweep.wgsl",
        "@vertex fn vs_isolation(input: VertexInput, instance: InstanceInput) -> VertexOutput { return isolateVertex(vertexStage(input, instance)); }\n"
    );

    /// Images, layers and external textures whose texels the sampler interpolates.
    TEXTURE_SAMPLED = texture_shader!(sampled, unfiltered);

    /// [`TEXTURE_SAMPLED`] with a colour filter.
    TEXTURE_SAMPLED_FILTERED = texture_shader!(sampled, filtered);

    /// Images whose texels the shader weighs one by one.
    TEXTURE_WALKED = texture_shader!(walked, unfiltered);

    /// [`TEXTURE_WALKED`] with a colour filter.
    TEXTURE_WALKED_FILTERED = texture_shader!(walked, filtered);
}

shader_texts! {
    /// Instanced rectangle rendering shader.
    RECT_INSTANCED = assembly![
        CLIP_CARRIED,
        CLIP_TABLE,
        BOX_PARTS,
        wgsl_source!("rect_instanced.wgsl")
    ];
    /// Instanced rectangle fast-path shader (no per-fragment clip evaluation).
    RECT_INSTANCED_UNCLIPPED = assembly![
        CLIP_NONE,
        BOX_PARTS,
        wgsl_source!("rect_instanced.wgsl")
    ];
    /// Instanced rounded box with four elliptical corners (ADR-0427 §1).
    RECT_ELLIPTICAL = assembly![
        CLIP_CARRIED,
        CLIP_TABLE,
        BOX_PARTS,
        wgsl_source!("rect_elliptical.wgsl")
    ];
    /// Strictly-opaque axis-aligned rectangle shader for Early-Z front-to-back pass.
    RECT_OPAQUE_Z = wgsl_source!("rect_opaque_z.wgsl");
    /// Compact 68-byte axis-aligned rounded box or band for early-Z pass 2
    /// in a segment with no clip table.
    RECT_ROUNDED_Z = assembly![
        CLIP_NONE,
        TEXEL_SCISSOR,
        BOX_PARTS,
        wgsl_source!("rect_rounded_z.wgsl")
    ];
    /// [`RECT_ROUNDED_Z`] reading the segment's clip table (ADR-0427 §3).
    RECT_ROUNDED_Z_CLIPPED = assembly![
        CLIP_CARRIED_ONLY,
        CLIP_TABLE,
        TEXEL_SCISSOR,
        BOX_PARTS,
        wgsl_source!("rect_rounded_z.wgsl")
    ];
    /// Instanced arc rendering shader.
    ARC_INSTANCED = assembly![
        CLIP_CARRIED,
        CLIP_TABLE,
        wgsl_source!("arc_instanced.wgsl")
    ];
    /// The shadow of a box, a circle or a superellipse in one instance (ADR-0479).
    SHADOW = assembly![
        CLIP_CARRIED,
        CLIP_TABLE,
        wgsl_source!("effects/shadow.wgsl")
    ];
    /// [`SHADOW`] under no clip but a scissor.
    SHADOW_UNCLIPPED = assembly![
        CLIP_NONE,
        wgsl_source!("effects/shadow.wgsl")
    ];
    /// A two-plane Y'CbCr texture sampled in place and converted at the draw
    /// (`pipelines::external_yuv`, ADR-0444). Its group 1 holds the planes, not
    /// an image's range, and no `Image` reaches it.
    TEXTURE_YUV = assembly![
        CLIP_CARRIED,
        CLIP_TABLE,
        wgsl_source!("texture_instanced.wgsl"),
        wgsl_source!("texture_yuv.wgsl")
    ];
    /// A pane of glass that bends the backdrop it shows (`record::lens`, ADR-0576).
    TEXTURE_LENS = assembly![
        CLIP_CARRIED,
        CLIP_TABLE,
        wgsl_source!("texture_instanced.wgsl"),
        wgsl_source!("texture_lens.wgsl")
    ];
    /// A layer, a filter or a shadow mixed with a copy of what is under it (`DrawRun::ReadingImage`).
    TEXTURE_READING = assembly![
        CLIP_CARRIED,
        CLIP_TABLE,
        BLEND_MATH,
        texture_shader!(@image sampled, unfiltered),
        wgsl_source!("texture_reading.wgsl")
    ];
    /// Letters on whole device pixels (`GlyphInstance`).
    GLYPH_INSTANCED = assembly![
        CLIP_CARRIED,
        CLIP_TABLE,
        GLYPH_PAGE,
        GLYPH_LETTER,
        wgsl_source!("glyph_instanced.wgsl"),
        FRAGMENT_GLYPH
    ];
    /// [`GLYPH_INSTANCED`] with no clip.
    GLYPH_INSTANCED_UNCLIPPED = assembly![
        CLIP_NONE,
        GLYPH_PAGE,
        GLYPH_LETTER,
        wgsl_source!("glyph_instanced.wgsl"),
        FRAGMENT_GLYPH
    ];
    /// Glyphs that a map of their own places (`PlacedGlyphInstance`).
    GLYPH_PLACED = assembly![
        CLIP_CARRIED,
        CLIP_TABLE,
        GLYPH_PAGE,
        wgsl_source!("glyph_placed.wgsl"),
        FRAGMENT_GLYPH
    ];
    /// [`GLYPH_PLACED`] outside of any clip slot.
    GLYPH_PLACED_UNCLIPPED = assembly![
        CLIP_NONE,
        GLYPH_PAGE,
        wgsl_source!("glyph_placed.wgsl"),
        FRAGMENT_GLYPH
    ];
    /// The glyphs of a text with a gradient, those in a colour of their own among them
    /// (ADR-0509 §5).
    GLYPH_GRADIENT = assembly![
        CLIP_CARRIED,
        CLIP_TABLE,
        GLYPH_PAGE,
        gradient_lookup!(1, 4),
        GRADIENT_HEADER,
        wgsl_source!("glyph_gradient.wgsl"),
        FRAGMENT_GLYPH
    ];
    /// The letters of early-Z pass 2 (`CompactGlyphInstance`) in a
    /// segment with no clip table.
    GLYPH_COMPACT_Z = assembly![
        CLIP_NONE,
        TEXEL_SCISSOR,
        GLYPH_PAGE,
        GLYPH_LETTER,
        wgsl_source!("glyph_compact_z.wgsl"),
        FRAGMENT_GLYPH
    ];
    /// [`GLYPH_COMPACT_Z`] reading the segment's clip table (ADR-0427 §3).
    GLYPH_COMPACT_Z_CLIPPED = assembly![
        CLIP_CARRIED_ONLY,
        CLIP_TABLE,
        TEXEL_SCISSOR,
        GLYPH_PAGE,
        GLYPH_LETTER,
        wgsl_source!("glyph_compact_z.wgsl"),
        FRAGMENT_GLYPH
    ];
    /// [`GLYPH_INSTANCED`] in a window whose display has stripes.
    GLYPH_INSTANCED_STRIPES = assembly![
        DUAL_SOURCE,
        CLIP_CARRIED,
        CLIP_TABLE,
        GLYPH_PAGE,
        GLYPH_LETTER,
        wgsl_source!("glyph_instanced.wgsl"),
        FRAGMENT_STRIPES
    ];
    /// [`GLYPH_INSTANCED_UNCLIPPED`] in a window whose display has stripes.
    GLYPH_INSTANCED_UNCLIPPED_STRIPES = assembly![
        DUAL_SOURCE,
        CLIP_NONE,
        GLYPH_PAGE,
        GLYPH_LETTER,
        wgsl_source!("glyph_instanced.wgsl"),
        FRAGMENT_STRIPES
    ];
    /// [`GLYPH_PLACED`] in a window whose display has stripes.
    GLYPH_PLACED_STRIPES = assembly![
        DUAL_SOURCE,
        CLIP_CARRIED,
        CLIP_TABLE,
        GLYPH_PAGE,
        wgsl_source!("glyph_placed.wgsl"),
        FRAGMENT_STRIPES
    ];
    /// [`GLYPH_PLACED_UNCLIPPED`] in a window whose display has stripes.
    GLYPH_PLACED_UNCLIPPED_STRIPES = assembly![
        DUAL_SOURCE,
        CLIP_NONE,
        GLYPH_PAGE,
        wgsl_source!("glyph_placed.wgsl"),
        FRAGMENT_STRIPES
    ];
    /// [`GLYPH_GRADIENT`] in a window whose display has stripes.
    GLYPH_GRADIENT_STRIPES = assembly![
        DUAL_SOURCE,
        CLIP_CARRIED,
        CLIP_TABLE,
        GLYPH_PAGE,
        gradient_lookup!(1, 4),
        GRADIENT_HEADER,
        wgsl_source!("glyph_gradient.wgsl"),
        FRAGMENT_STRIPES
    ];
    /// [`GLYPH_COMPACT_Z`] in a window whose display has stripes.
    GLYPH_COMPACT_Z_STRIPES = assembly![
        DUAL_SOURCE,
        CLIP_NONE,
        TEXEL_SCISSOR,
        GLYPH_PAGE,
        GLYPH_LETTER,
        wgsl_source!("glyph_compact_z.wgsl"),
        FRAGMENT_STRIPES
    ];
    /// [`GLYPH_COMPACT_Z_CLIPPED`] in a window whose display has stripes.
    GLYPH_COMPACT_Z_CLIPPED_STRIPES = assembly![
        DUAL_SOURCE,
        CLIP_CARRIED_ONLY,
        CLIP_TABLE,
        TEXEL_SCISSOR,
        GLYPH_PAGE,
        GLYPH_LETTER,
        wgsl_source!("glyph_compact_z.wgsl"),
        FRAGMENT_STRIPES
    ];
    /// Unclipped folded linear gradient shader for Early-Z pass.
    LINEAR_GRADIENT_UNCLIPPED = assembly![
        CLIP_NONE,
        COVERAGE,
        gradient_lookup!(1, 0),
        BOX_PARTS,
        GRADIENT_BOX,
        wgsl_source!("gradients/linear.wgsl"),
        FRAGMENT_FOLDED,
    ];

    // Single files and composed modules, each compiled by one pipeline.

    /// The clip mask's shader (`replay::clip_mask`).
    CLIP_MASK = wgsl_source!("clip_mask.wgsl");
    /// The portable coverage composite (`replay::portable_coverage`).
    PORTABLE_COVERAGE = composed_wgsl!("portable_coverage");
    /// Fullscreen blit of an intermediate texture onto the surface (`blit`).
    BLIT = wgsl_source!("effects/blit.wgsl");
    /// Seeds a four-sample attachment from its target's image (`replay::sample_pass`).
    SAMPLE_SEED = wgsl_source!("effects/sample_seed.wgsl");
    /// A partial frame's clear of its damage, blending off
    /// (`replay::background_clear`).
    BACKGROUND_CLEAR = wgsl_source!("effects/background_clear.wgsl");
    /// Premultiplied box/bilinear mipmap downsample (`resources::mipmap`).
MIPMAP_DOWNSAMPLE = wgsl_source!("effects/mipmap_downsample.wgsl");
    /// Presentation blit with conversion to the surface's gamut and transfer
    /// function (`blit::transform`).
    PRESENT_TRANSFORM = wgsl_source!("effects/present_transform.wgsl");
    /// Post-composition debug overlay quads (`blit::overlay`, ADR-0459 §4).
    DEBUG_OVERLAY = wgsl_source!("effects/debug_overlay.wgsl");
    /// A path shadow's silhouette mask, separable Gaussian and tinted tile
    /// (`replay::path_shadow`).
    PATH_SHADOW = wgsl_source!("effects/path_shadow.wgsl");
    /// The mask of a path shadow from the tiles of its path (`replay::path_shadow`).
    PATH_SHADOW_TILES = assembly![
        PATH_PIECES,
        wgsl_source!("effects/path_shadow_tiles.wgsl")
    ];
    /// The halvings, the Gaussian and the doublings of a blur (`filters::blur`).
    BLUR = wgsl_source!("effects/blur.wgsl");
    /// 1D per-channel RGBA8 lookup table filter (`filters::lut`).
    LUT_1D = wgsl_source!("effects/lut_1d.wgsl");
    /// 3D trilinear RGBA8 lookup cube filter (`filters::lut`).
    LUT_3D = wgsl_source!("effects/lut_3d.wgsl");
    /// A tiled and transformed `Shader::Image` over a box or a mesh (`pipelines::fragment_program`).
    IMAGE_SHADER = assembly![
        IMAGE_FILL,
        VERTEX_BLEND,
        wgsl_source!("image_shader_shape.wgsl"),
    ];
    /// [`IMAGE_SHADER`] over the tiles of a path (ADR-0555).
    IMAGE_SHADER_TILES = assembly![
        IMAGE_FILL,
        PATH_COVERAGE,
        wgsl_source!("image_shader_tiles.wgsl"),
    ];
    /// A gradient over a vertex mesh (`pipelines::fragment_program`).
    MESH_GRADIENT = assembly![
        CLIP_CARRIED,
        gradient_lookup!(1, 0),
        GRADIENT_HEADER,
        VERTEX_BLEND,
        COVERAGE_PREMULTIPLIED,
        wgsl_source!("mesh_gradient.wgsl"),
        FRAGMENT_FOLDED,
        FRAGMENT_ISOLATED,
    ];
    /// A gradient over a grid of coloured points (`pipelines::fragment_program`, ADR-0571).
    GRADIENT_PATCHES = assembly![
        CLIP_CARRIED,
        gradient_lookup!(1, 0),
        COVERAGE_PREMULTIPLIED,
        wgsl_source!("gradient_patches.wgsl"),
        FRAGMENT_FOLDED,
        FRAGMENT_ISOLATED,
    ];
    /// Separable dilate or erode (`filters::morphology`).
    MORPHOLOGY = wgsl_source!("effects/morphology.wgsl");
    /// A source resampled through an affine or projective map (`filters::resample`).
    RESAMPLE = composed_wgsl!("effects/resample");
    /// Advanced blend-mode composite (`filters::advanced_blend`).
    ADVANCED_BLEND = composed_wgsl!("advanced_blend");
    /// Fused multi-stage colour-filter chain (`filters::color_chain`).
    COLOR_CHAIN = composed_wgsl!("effects/color_chain");
    /// Per-pixel 5×4 colour-matrix filter (`filters::color_matrix`).
    COLOR_MATRIX = composed_wgsl!("effects/color_matrix");
    /// The `Depth32Float` pass of the shadows of every light (`scene3d`).
    SCENE3D_SHADOW_DEPTH = wgsl_source!("scene3d/shadow_depth.wgsl");
    /// The same of cut-outs, whose alpha it reads (`scene3d`).
    SCENE3D_SHADOW_CUTOUT = wgsl_source!("scene3d/shadow_cutout.wgsl");
    /// Cook-Torrance GGX PBR microfacet shader (`scene3d`).
    SCENE3D_PBR = assembly![
        image_sample_in_group!(1),
        wgsl_source!("scene3d/pbr.wgsl"),
    ];
    /// 2D-in-3D perspective `Mat4` card + `WBOIT` accumulation (`scene3d`).
    SCENE3D_PROJECTIVE_CARD = assembly![
        image_sample_in_group!(0),
        wgsl_source!("scene3d/projective_card.wgsl"),
    ];
    /// `WBOIT` fullscreen revealage resolve pass (`scene3d`).
    SCENE3D_WBOIT_RESOLVE = wgsl_source!("scene3d/wboit_resolve.wgsl");
}

/// The module of blend formulas and mode numbers, which the composed shaders import.
const BLEND_MATH: ShaderText = wgsl_source!("blend_math.wgsl");

/// `glyph_coverage` of the glyph shaders under a compute entry point that
/// evaluates it for each `(coverage, r, g, b)` of `inputs`, so a test reads
/// what the shader does with an instance's colour (`resources::glyph_coverage`).
#[cfg(all(test, feature = "testing"))]
pub(crate) const GLYPH_COVERAGE_PROBE: ShaderText = assembly![
    wgsl_source!("include/glyph_coverage.wgsl"),
    ShaderText::Piece("@group(0) @binding(0) var<storage, read> inputs: array<vec4<f32>>;\n"),
    ShaderText::Piece("@group(0) @binding(1) var<storage, read_write> outputs: array<f32>;\n"),
    ShaderText::Piece(
        "@compute @workgroup_size(64) fn probe(@builtin(global_invocation_id) id: vec3<u32>) {\n"
    ),
    ShaderText::Piece(
        "if (id.x < arrayLength(&inputs)) { let p = inputs[id.x]; outputs[id.x] = glyph_coverage(p.x, luma(p.yzw)); }\n"
    ),
    ShaderText::Piece("}\n"),
];

/// Host prefix of a `FragmentProgram`'s WGSL body over a box, triangles or a mask.
pub(crate) const FRAGMENT_PROGRAM_PREFIX: ShaderText = assembly![
    PROGRAM_HOST_BELOW,
    wgsl_source!("fragment_program_shape.wgsl"),
    PROGRAM_HOST,
];

/// Host prefix of a `FragmentProgram`'s WGSL body over a vertex mesh, whose vertices hold a `uv`
/// and a colour. It declares names a program sees in the prefix of a shape and [`VERTEX_BLEND`]'s: `flui-painting`
/// keeps a program from declaring any of them.
pub(crate) const FRAGMENT_PROGRAM_VERTICES_PREFIX: ShaderText = assembly![
    PROGRAM_HOST_BELOW,
    VERTEX_BLEND,
    wgsl_source!("fragment_program_vertices.wgsl"),
    PROGRAM_HOST,
];

/// Host prefix of a `FragmentProgram`'s WGSL body over the tiles of a path (ADR-0555).
pub(crate) const FRAGMENT_PROGRAM_TILES_PREFIX: ShaderText = assembly![
    PROGRAM_HOST_BELOW,
    PATH_COVERAGE,
    wgsl_source!("fragment_program_tiles.wgsl"),
    PROGRAM_HOST,
];

/// What the host of a program calls.
const PROGRAM_HOST_BELOW: ShaderText =
    assembly![CLIP_CARRIED, COVERAGE, CUBIC, CUBIC_FETCH, TILED_READ,];

const PROGRAM_HOST: ShaderText = wgsl_source!("fragment_program_host.wgsl");

/// Stripped fragment entry suffix appended after a `FragmentProgram`'s WGSL body.
pub(crate) const FRAGMENT_PROGRAM_SUFFIX: ShaderText =
    assembly![FRAGMENT_FOLDED, FRAGMENT_ISOLATED];

/// The `clamp_plus` override of `ADVANCED_BLEND`, `TEXTURE_READING` and the portable coverage
/// composite for a pipeline that writes `format`: `Plus` clamps its sum to
/// `1.0` on a unit-range target and keeps a sum above it on a float target
/// (`Rgba16Float` extended-range output), where alpha alone stays clamped.
pub(crate) const fn clamp_plus_constant(
    format: wgpu::TextureFormat,
) -> &'static [(&'static str, f64)] {
    if is_extended_range(format) {
        &[("clamp_plus", 0.0)]
    } else {
        &[("clamp_plus", 1.0)]
    }
}

/// Whether a target of `format` holds values above 1.0, and its blender takes them.
pub(crate) const fn is_extended_range(format: wgpu::TextureFormat) -> bool {
    use wgpu::TextureFormat as F;
    matches!(
        format,
        F::R16Float
            | F::Rg16Float
            | F::Rgba16Float
            | F::R32Float
            | F::Rg32Float
            | F::Rgba32Float
            | F::Rg11b10Ufloat
    )
}

/// The value of `const name: u32 = <value>u;` in `shader`.
#[cfg(test)]
pub(crate) fn wgsl_u32_const(shader: ShaderText, name: &str) -> u32 {
    let declaration = format!("const {name}: u32 = ");
    shader
        .wgsl()
        .lines()
        .find_map(|line| line.trim().strip_prefix(declaration.as_str()))
        .and_then(|value| {
            value
                .trim_end_matches(';')
                .trim_end_matches('u')
                .parse()
                .ok()
        })
        .unwrap_or_else(|| panic!("the shader declares {name}"))
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, path::Path};

    use super::{
        COVERAGE_SHADERS, FRAGMENT_PROGRAM_PREFIX, FRAGMENT_PROGRAM_SUFFIX,
        FRAGMENT_PROGRAM_TILES_PREFIX, FRAGMENT_PROGRAM_VERTICES_PREFIX, ShaderText, TEXTS,
    };

    /// Every shader of the engine's own, by the name a failure reports.
    fn shaders() -> Vec<(String, ShaderText)> {
        let mut shaders: Vec<(String, ShaderText)> = TEXTS
            .iter()
            .map(|(name, shader)| ((*name).to_owned(), *shader))
            .collect();
        for (name, sources) in COVERAGE_SHADERS {
            shaders.push((format!("{name}.folded"), sources.folded));
            shaders.push((format!("{name}.weighted"), sources.weighted));
            if let Some(isolation) = sources.isolation {
                shaders.push((format!("{name}.isolation"), isolation));
            }
        }
        shaders
    }

    /// Every text a pipeline can compile, by the name a failure reports.
    fn compiled_texts() -> Vec<(String, String)> {
        let mut texts: Vec<(String, String)> = shaders()
            .into_iter()
            .map(|(name, shader)| (name, shader.to_string()))
            .collect();
        // The host's part of an application's fragment program, around a body of its own.
        for (name, prefix) in [
            ("FRAGMENT_PROGRAM", FRAGMENT_PROGRAM_PREFIX),
            ("FRAGMENT_PROGRAM_TILES", FRAGMENT_PROGRAM_TILES_PREFIX),
            (
                "FRAGMENT_PROGRAM_VERTICES",
                FRAGMENT_PROGRAM_VERTICES_PREFIX,
            ),
        ] {
            texts.push((
                name.to_owned(),
                format!(
                    "{prefix}\
                     fn flui_fragment(_c: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {{\n\
                     return textureSampleLevel(flui_slot_tex_0, flui_slot_sampler_0, uv, 0.0);\n\
                     }}\n\
                     {FRAGMENT_PROGRAM_SUFFIX}"
                ),
            ));
        }
        texts
    }

    /// The shader text is linked into every application, so what several shaders share is in it
    /// once: no piece holds a copy of another.
    ///
    /// Red-check: make `CLIP_CARRIED` one `ShaderText::Piece` of a `concat!` of its four files.
    /// ```diff
    /// src/shaders.rs
    /// -const CLIP_CARRIED: ShaderText = assembly![SDF, CLIP_SHAPE, CLIP_MASK_READ, CLIP];
    /// +const CLIP_CARRIED: ShaderText = ShaderText::Piece(concat!(
    /// +    include_str!(concat!(env!("OUT_DIR"), "/wgsl/include/sdf.wgsl")),
    /// +    include_str!(concat!(env!("OUT_DIR"), "/wgsl/include/clip_shape.wgsl")),
    /// +    include_str!(concat!(env!("OUT_DIR"), "/wgsl/include/clip_mask_read.wgsl")),
    /// +    include_str!(concat!(env!("OUT_DIR"), "/wgsl/include/clip.wgsl")),
    /// +));
    /// ```
    #[test]
    fn a_piece_of_a_shader_is_linked_once() {
        fn collect(text: ShaderText, pieces: &mut BTreeSet<&'static str>) {
            match text {
                ShaderText::Piece(piece) => {
                    pieces.insert(piece);
                }
                ShaderText::Assembly(texts) => {
                    for text in texts {
                        collect(*text, pieces);
                    }
                }
            }
        }

        let mut pieces = BTreeSet::new();
        for (_, shader) in shaders() {
            collect(shader, &mut pieces);
        }
        collect(FRAGMENT_PROGRAM_PREFIX, &mut pieces);
        collect(FRAGMENT_PROGRAM_TILES_PREFIX, &mut pieces);
        collect(FRAGMENT_PROGRAM_VERTICES_PREFIX, &mut pieces);
        collect(FRAGMENT_PROGRAM_SUFFIX, &mut pieces);
        assert!(pieces.len() > 60, "{} pieces", pieces.len());
        let first_line = |piece: &'static str| piece.lines().next().unwrap_or_default();
        for piece in &pieces {
            for other in &pieces {
                assert!(
                    piece == other || !piece.contains(other),
                    "the piece that begins {:?} copies the one that begins {:?}",
                    first_line(piece),
                    first_line(other),
                );
            }
        }
    }

    /// The shader text is linked into every application, so it carries code
    /// and nothing for a reader: `build.rs` strips each source and each
    /// composed shader, and the pieces an assembly adds are written the same
    /// way.
    #[test]
    fn a_pipeline_compiles_shader_code_without_comments_indentation_or_blank_lines() {
        for (name, text) in compiled_texts() {
            for line in text.lines() {
                assert!(!line.contains("//"), "{name} keeps a comment: {line:?}");
                assert_eq!(line, line.trim(), "{name} keeps a line's indentation");
                assert!(!line.is_empty(), "{name} keeps a blank line");
            }
        }
    }

    /// The unparenthesized operator mixes of `text` that WGSL's grammar has no
    /// rule for: `&`, `|` or `^` beside any other operator, a shift beside
    /// arithmetic, one comparison beside another, `&&` beside `||`. A word
    /// right before a `<` opens a template, as the shaders are formatted.
    fn ungrouped_mixes(text: &str) -> Vec<String> {
        const LOGIC: [&str; 2] = ["&&", "||"];
        const COMPARISONS: [&str; 6] = ["<=", ">=", "==", "!=", "<", ">"];
        // The longest first.
        const OPERATORS: [&str; 28] = [
            "<<=", ">>=", "&&", "||", "<<", ">>", "<=", ">=", "==", "!=", "->", "+=", "-=", "*=",
            "/=", "%=", "&=", "|=", "^=", "+", "-", "*", "/", "%", "&", "|", "^", "=",
        ];
        fn is_mixed(run: &[&str]) -> bool {
            let has = |op: &str| run.contains(&op);
            let bitwise = ["&", "|", "^"];
            run.iter()
                .any(|op| bitwise.contains(op) && run.iter().any(|other| other != op))
                || (has("&&") && has("||"))
                || run
                    .split(|op| LOGIC.contains(op) || COMPARISONS.contains(op))
                    .any(|part| part.len() > 1 && part.iter().any(|op| ["<<", ">>"].contains(op)))
                || run
                    .split(|op| LOGIC.contains(op))
                    .any(|part| part.iter().filter(|op| COMPARISONS.contains(op)).count() > 1)
        }

        let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '.';
        let mut mixes = Vec::new();
        // The binary operators so far of each open bracket's expression, and
        // whether an operand stands right before the cursor.
        let mut open: Vec<Vec<&str>> = vec![Vec::new()];
        let mut after_operand = false;
        let mut at = 0;
        while let Some(next) = text[at..].chars().next() {
            let rest = &text[at..];
            let mut length = next.len_utf8();
            if is_word(next) {
                length = rest.find(|c| !is_word(c)).unwrap_or(rest.len());
                after_operand = !["return", "if"].contains(&&rest[..length]);
                if rest[length..].starts_with('<') && !rest[length..].starts_with("<<") {
                    let mut depth = 0;
                    length += rest[length..]
                        .find(|c| {
                            depth += i32::from(c == '<') - i32::from(c == '>');
                            depth == 0
                        })
                        .map_or(0, |end| end + 1);
                }
            } else if ['(', '['].contains(&next) {
                open.push(Vec::new());
                after_operand = false;
            } else if ['!', '~'].contains(&next) && !rest.starts_with("!=") {
                after_operand = false;
            } else if !next.is_whitespace() {
                let operator = OPERATORS
                    .iter()
                    .chain(&["<", ">"])
                    .find(|operator| rest.starts_with(**operator));
                length = operator.map_or(length, |operator| operator.len());
                let token = &rest[..length];
                let is_binary = operator.is_some()
                    && token != "->"
                    && (!token.ends_with('=') || COMPARISONS.contains(&token));
                if is_binary {
                    if after_operand && let Some(run) = open.last_mut() {
                        run.push(token);
                    }
                    after_operand = false;
                } else {
                    let closes = [")", "]"].contains(&token);
                    let run = if closes {
                        open.pop()
                    } else {
                        open.last_mut().map(std::mem::take)
                    };
                    if run.is_some_and(|run| is_mixed(&run)) {
                        let line = text[..at].rfind('\n').map_or(0, |end| end + 1);
                        mixes.push(text[line..].lines().next().unwrap_or_default().to_owned());
                    }
                    after_operand = closes;
                }
            }
            at += length;
        }
        mixes
    }

    /// Chrome reads WGSL by the specification's grammar, which wants
    /// parentheses where naga goes by precedence: a comparison beside a bare
    /// `&` compiles on every other host and leaves the web without the shader.
    #[test]
    fn a_shader_groups_the_operators_wgsl_does_not_rank() {
        for (text, mixed) in [
            ("let a = near >= from & near <= to;", true),
            ("let a = (near >= from) & (near <= to);", false),
            ("if a && b || c {", true),
            ("if a && (b || c) {", false),
            ("let a = x + y << 2u;", true),
            ("let a = x << 2u < y + 1u;", false),
            ("let a = f(x + 1u) & vec2<bool>(y) & !z;", false),
            ("return -x * f(&p, 1u | y);", false),
            ("let a = f(1u | y & z);", true),
            ("let a = b & !z == c;", true),
            ("let a = b < c == d;", true),
            ("let a = b < c && d != e;", false),
        ] {
            assert_eq!(!ungrouped_mixes(text).is_empty(), mixed, "{text}");
        }
        for (name, text) in compiled_texts() {
            assert_eq!(ungrouped_mixes(&text), [""; 0], "{name}");
        }
    }

    /// Whether only a device with `DUAL_SOURCE_BLENDING` compiles `text`.
    #[cfg(not(target_arch = "wasm32"))]
    fn has_second_source(text: &str) -> bool {
        text.starts_with("enable dual_source_blending;")
    }

    /// Stripping removes nothing a shader needs: each text still parses, on a
    /// host with no GPU to compile it.
    /// The texts are the same on every target, and naga's WGSL front is not in a wasm32
    /// build, whose WebGPU backend hands the browser the text.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn every_shader_text_parses_and_validates_as_wgsl() {
        use wgpu::naga::valid::{Capabilities, ValidationFlags, Validator};

        for (name, text) in compiled_texts() {
            let module = match wgpu::naga::front::wgsl::parse_str(&text) {
                Ok(module) => module,
                Err(error) => panic!("{name} does not parse:\n{}", error.emit_to_string(&text)),
            };
            let capabilities = if has_second_source(&text) {
                Capabilities::DUAL_SOURCE_BLENDING
            } else {
                Capabilities::empty()
            };
            let mut validator = Validator::new(ValidationFlags::all(), capabilities);
            if let Err(error) = validator.validate(&module) {
                panic!(
                    "{name} fails naga validation:\n{}",
                    error.emit_to_string(&text)
                );
            }
        }
    }

    /// No shader copies a whole struct out of an array indexed at run time where the struct holds a matrix or
    /// goes on to a function. The compiler of Adreno drivers (Galaxy S21, Android 15) crashes on the first, and
    /// the application with it as soon as the warm-up reaches the pipeline; the second comes out with wrong
    /// numbers. Read each member where it is used.
    ///
    /// Red-check: write `let stage = u.stages[i];` in `effects/color_chain.wgsl` and read its members.
    /// ```diff
    /// src/shaders/effects/color_chain.wgsl
    /// -        if u.stages[i].kind == 1u {
    /// +        let stage = u.stages[i];
    /// +        if stage.kind == 1u {
    /// ```
    ///
    /// ```diff
    /// src/shaders/include/clip_table.wgsl
    /// -            coverage = clipShapeCoverage(clipInTable(clip_id), world_pos);
    /// +            coverage = clipShapeCoverage(clip_table.entries[min(clip_id, CLIP_ENTRIES - 1u)], world_pos);
    /// ```
    #[test]
    fn no_shader_copies_a_struct_out_of_an_indexed_array() {
        use wgpu::naga::{Block, Expression, Function, Handle, Module, Statement, TypeInner};

        fn holds_a_matrix(module: &Module, ty: Handle<wgpu::naga::Type>) -> bool {
            match &module.types[ty].inner {
                TypeInner::Matrix { .. } => true,
                TypeInner::Array { base, .. } => holds_a_matrix(module, *base),
                TypeInner::Struct { members, .. } => {
                    (members.iter()).any(|member| holds_a_matrix(module, member.ty))
                }
                _ => false,
            }
        }

        // Whether `block`, or a block inside it, hands `value` to a call, or on to one by a variable or as
        // what the function returns.
        fn hands_on(block: &Block, value: Handle<Expression>) -> bool {
            block.iter().any(|statement| match statement {
                Statement::Call { arguments, .. } => arguments.contains(&value),
                Statement::Store { value: kept, .. } => *kept == value,
                Statement::Return { value: returned } => *returned == Some(value),
                Statement::Block(inner) => hands_on(inner, value),
                Statement::If { accept, reject, .. } => {
                    hands_on(accept, value) || hands_on(reject, value)
                }
                Statement::Switch { cases, .. } => {
                    cases.iter().any(|case| hands_on(&case.body, value))
                }
                Statement::Loop {
                    body, continuing, ..
                } => hands_on(body, value) || hands_on(continuing, value),
                _ => false,
            })
        }

        // The type `pointer` leads to within a global, and whether the way there has an index.
        fn pointee(
            module: &Module,
            function: &Function,
            pointer: Handle<Expression>,
        ) -> Option<(Handle<wgpu::naga::Type>, bool)> {
            match function.expressions[pointer] {
                Expression::GlobalVariable(global) => {
                    Some((module.global_variables[global].ty, false))
                }
                Expression::Access { base, .. } => {
                    let (ty, _) = pointee(module, function, base)?;
                    match module.types[ty].inner {
                        TypeInner::Array { base, .. } => Some((base, true)),
                        _ => None,
                    }
                }
                Expression::AccessIndex { base, index } => {
                    let (ty, is_indexed) = pointee(module, function, base)?;
                    match &module.types[ty].inner {
                        TypeInner::Array { base, .. } => Some((*base, is_indexed)),
                        TypeInner::Struct { members, .. } => {
                            Some((members[index as usize].ty, is_indexed))
                        }
                        _ => None,
                    }
                }
                _ => None,
            }
        }

        let mut indexed_loads = 0;
        for (name, text) in compiled_texts() {
            let module = wgpu::naga::front::wgsl::parse_str(&text)
                .unwrap_or_else(|error| panic!("{name} does not parse: {error}"));
            let entries = module.entry_points.iter().map(|entry| &entry.function);
            let functions = module.functions.iter().map(|(_, function)| function);
            for function in functions.chain(entries) {
                for (value, expression) in function.expressions.iter() {
                    let Expression::Load { pointer } = *expression else {
                        continue;
                    };
                    let Some((ty, true)) = pointee(&module, function, pointer) else {
                        continue;
                    };
                    indexed_loads += 1;
                    let is_whole = matches!(module.types[ty].inner, TypeInner::Struct { .. });
                    assert!(
                        !(is_whole
                            && (holds_a_matrix(&module, ty) || hands_on(&function.body, value))),
                        "{name} copies a `{}` out of an indexed array in `{}`",
                        module.types[ty].name.as_deref().unwrap_or("struct"),
                        function.name.as_deref().unwrap_or("an entry point"),
                    );
                }
            }
        }
        assert!(indexed_loads > 0, "some shader reads an indexed array");
    }

    /// GLES 3.0 and WebGL2 compile what naga writes of a text as GLSL ES 3.00, which lacks some
    /// of what WGSL has (a query of a texture's level count, for one), and WebGL2 and a GLES over
    /// ANGLE bind only uniform blocks of whole 16-byte rows. A pipeline whose text either refuses
    /// is not built there, and its draws leave nothing.
    ///
    /// The texts are the same on every target, and naga writes GLSL only in a build whose wgpu has
    /// a GLES backend: always on Linux and Android, on Windows under `gles`, never on Apple.
    #[cfg(any(
        target_os = "linux",
        target_os = "android",
        all(target_os = "windows", feature = "gles"),
    ))]
    #[test]
    fn every_shader_text_is_accepted_by_gles_3_0_and_webgl2() {
        use wgpu::naga::back::{PipelineConstants, glsl, pipeline_constants::process_overrides};
        use wgpu::naga::proc::BoundsCheckPolicies;
        use wgpu::naga::valid::{Capabilities, ValidationFlags, Validator};
        use wgpu::naga::{AddressSpace, ShaderStage};

        let mut refused = Vec::new();
        for (name, text) in compiled_texts() {
            // Texts with a second blend source are for pipelines that only a device with
            // `DUAL_SOURCE_BLENDING` builds.
            if has_second_source(&text) {
                continue;
            }
            let module = wgpu::naga::front::wgsl::parse_str(&text).expect("every text parses");
            let info = Validator::new(ValidationFlags::all(), Capabilities::empty())
                .validate(&module)
                .expect("every text validates");
            for (_, variable) in module.global_variables.iter() {
                if variable.space != AddressSpace::Uniform {
                    continue;
                }
                let bytes = module.types[variable.ty].inner.size(module.to_ctx());
                if !bytes.is_multiple_of(16) {
                    refused.push(format!("{name}: {:?} is {bytes} bytes", variable.name));
                }
            }
            for entry in &module.entry_points {
                if entry.stage == ShaderStage::Compute {
                    continue;
                }
                let (module, info) = process_overrides(
                    &module,
                    &info,
                    Some((entry.stage, entry.name.as_str())),
                    &PipelineConstants::default(),
                )
                .expect("a text's overrides have defaults");
                let options = glsl::Options {
                    version: glsl::Version::Embedded {
                        version: 300,
                        is_webgl: true,
                    },
                    ..Default::default()
                };
                let pipeline = glsl::PipelineOptions {
                    shader_stage: entry.stage,
                    entry_point: entry.name.clone(),
                    multiview: None,
                };
                let mut output = String::new();
                let written = glsl::Writer::new(
                    &mut output,
                    &module,
                    &info,
                    &options,
                    &pipeline,
                    BoundsCheckPolicies::default(),
                )
                .and_then(|mut writer| writer.write());
                if let Err(error) = written {
                    refused.push(format!("{name}.{}: {error}", entry.name));
                }
            }
        }
        assert!(refused.is_empty(), "{refused:#?}");
    }

    /// The glyph shaders read an MSDF slot over the distance range the atlas
    /// generated it with: their `MSDF_PX_RANGE` is
    /// `GlyphContent::MSDF_PX_RANGE`. It reads the texts through naga's WGSL
    /// front, which a wasm32 build leaves out.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn msdf_px_range_matches_the_atlas() {
        use flui_painting::glyphs::GlyphContent;
        use wgpu::naga::{Expression, Literal};

        let mut glyph_shaders = Vec::new();
        for (name, text) in compiled_texts() {
            let module = wgpu::naga::front::wgsl::parse_str(&text).expect("every text parses");
            for (_, constant) in module.constants.iter() {
                if constant.name.as_deref() != Some("MSDF_PX_RANGE") {
                    continue;
                }
                let Expression::Literal(Literal::F32(range)) =
                    module.global_expressions[constant.init]
                else {
                    panic!("{name}'s MSDF_PX_RANGE is not an f32 literal");
                };
                assert_eq!(range, GlyphContent::MSDF_PX_RANGE, "{name}");
                glyph_shaders.push(name.clone());
            }
        }
        for shader in [
            "GLYPH_INSTANCED",
            "GLYPH_PLACED",
            "GLYPH_COMPACT_Z",
            "GLYPH_GRADIENT",
        ] {
            assert!(
                glyph_shaders.iter().any(|name| name.starts_with(shader)),
                "{shader} declares MSDF_PX_RANGE: {glyph_shaders:?}"
            );
        }
    }

    /// No implicit-derivative operation (`textureSample`, `textureSampleBias`,
    /// `dpdx`, `dpdy`, `fwidth`) is evaluated inside a loop, directly or
    /// through a helper. The validation above runs naga's uniformity analysis,
    /// which records nothing for a `break` or `continue` taken under a
    /// per-fragment condition, so a derivative after one inside a loop passes
    /// naga and fails Tint, the compiler of every browser. A loop samples at an
    /// explicit level (`textureSampleLevel`, `textureLoad`) instead.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn no_shader_evaluates_implicit_derivatives_inside_a_loop() {
        use wgpu::naga::{Block, Expression, Function, Handle, Module, SampleLevel, Statement};

        fn expr_uses_implicit_derivatives(expr: &Expression) -> bool {
            matches!(
                expr,
                Expression::Derivative { .. }
                    | Expression::ImageSample {
                        level: SampleLevel::Auto | SampleLevel::Bias(_),
                        ..
                    }
            )
        }

        fn function_uses_implicit_derivatives(
            module: &Module,
            handle: Handle<Function>,
            visiting: &mut Vec<Handle<Function>>,
        ) -> bool {
            if visiting.contains(&handle) {
                return false;
            }
            visiting.push(handle);
            let func = &module.functions[handle];
            let direct = func
                .expressions
                .iter()
                .any(|(_, expr)| expr_uses_implicit_derivatives(expr));
            let result = direct || block_calls_derivative_fn(module, &func.body, visiting);
            visiting.pop();
            result
        }

        fn block_calls_derivative_fn(
            module: &Module,
            block: &Block,
            visiting: &mut Vec<Handle<Function>>,
        ) -> bool {
            for stmt in block {
                let hit = match stmt {
                    Statement::Block(inner) => block_calls_derivative_fn(module, inner, visiting),
                    Statement::If { accept, reject, .. } => {
                        block_calls_derivative_fn(module, accept, visiting)
                            || block_calls_derivative_fn(module, reject, visiting)
                    }
                    Statement::Switch { cases, .. } => cases
                        .iter()
                        .any(|case| block_calls_derivative_fn(module, &case.body, visiting)),
                    Statement::Loop {
                        body, continuing, ..
                    } => {
                        block_calls_derivative_fn(module, body, visiting)
                            || block_calls_derivative_fn(module, continuing, visiting)
                    }
                    Statement::Call { function, .. } => {
                        function_uses_implicit_derivatives(module, *function, visiting)
                    }
                    _ => false,
                };
                if hit {
                    return true;
                }
            }
            false
        }

        fn check_block(
            shader_name: &str,
            fn_name: &str,
            module: &Module,
            func: &Function,
            block: &Block,
            in_loop: bool,
        ) {
            for stmt in block {
                match stmt {
                    Statement::Block(inner) => {
                        check_block(shader_name, fn_name, module, func, inner, in_loop);
                    }
                    Statement::If { accept, reject, .. } => {
                        check_block(shader_name, fn_name, module, func, accept, in_loop);
                        check_block(shader_name, fn_name, module, func, reject, in_loop);
                    }
                    Statement::Switch { cases, .. } => {
                        for case in cases {
                            check_block(shader_name, fn_name, module, func, &case.body, in_loop);
                        }
                    }
                    Statement::Loop {
                        body, continuing, ..
                    } => {
                        check_block(shader_name, fn_name, module, func, body, true);
                        check_block(shader_name, fn_name, module, func, continuing, true);
                    }
                    Statement::Emit(range) if in_loop => {
                        for handle in range.clone() {
                            let expr = &func.expressions[handle];
                            assert!(
                                !expr_uses_implicit_derivatives(expr),
                                "{shader_name} ({fn_name}) evaluates implicit-derivative expression {expr:?} inside a loop"
                            );
                        }
                    }
                    Statement::Call { function, .. } if in_loop => {
                        let mut visiting = Vec::new();
                        assert!(
                            !function_uses_implicit_derivatives(module, *function, &mut visiting),
                            "{shader_name} ({fn_name}) calls helper {:?} that evaluates implicit derivatives inside a loop",
                            module.functions[*function].name
                        );
                    }
                    _ => {}
                }
            }
        }

        for (name, text) in compiled_texts() {
            let module = wgpu::naga::front::wgsl::parse_str(&text).expect("valid WGSL");
            for (_, func) in module.functions.iter() {
                let fn_name = func.name.as_deref().unwrap_or("<unnamed>");
                check_block(&name, fn_name, &module, func, &func.body, false);
            }
            for ep in &module.entry_points {
                check_block(
                    &name,
                    &ep.name,
                    &module,
                    &ep.function,
                    &ep.function.body,
                    false,
                );
            }
        }
    }

    /// Every implicit-derivative operation (`dpdx`, `dpdy`, `fwidth`,
    /// `textureSample`, `textureSampleBias`) in every fragment entry point runs
    /// in WebGPU / Chromium Tint uniform control flow: `@fragment` inputs
    /// (`@interpolate(flat)` included) are non-uniform, and a `discard` or a
    /// non-uniform early `return` makes control flow after it non-uniform for
    /// the rest of the entry point.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn every_implicit_derivative_runs_in_tint_uniform_control_flow() {
        use wgpu::naga::{
            AddressSpace, Block, Expression, Function, Handle, LocalVariable, Module, SampleLevel,
            ShaderStage, Statement, StorageAccess, SwitchValue,
        };

        #[derive(Clone, Copy)]
        struct BlockFlow {
            end_cf_uniform: bool,
            always_exits: bool,
            always_returns: bool,
            may_discard: bool,
            may_non_uniform_return: bool,
            may_non_uniform_break: bool,
            may_non_uniform_continue: bool,
        }

        fn uses_implicit_derivatives(expr: &Expression) -> bool {
            matches!(
                expr,
                Expression::Derivative { .. }
                    | Expression::ImageSample {
                        level: SampleLevel::Auto | SampleLevel::Bias(_),
                        ..
                    }
            )
        }

        fn root_local_var(
            func: &Function,
            mut ptr: Handle<Expression>,
        ) -> Option<(Handle<LocalVariable>, bool)> {
            let mut indices_uniform = true;
            loop {
                match func.expressions[ptr] {
                    Expression::LocalVariable(lv) => return Some((lv, indices_uniform)),
                    Expression::AccessIndex { base, .. } => ptr = base,
                    Expression::Access { base, .. } => {
                        indices_uniform = false;
                        ptr = base;
                    }
                    _ => return None,
                }
            }
        }

        fn expr_is_uniform(
            module: &Module,
            func: &Function,
            arg_uniform: &[bool],
            local_uniform: &[bool],
            handle: Handle<Expression>,
        ) -> bool {
            match &func.expressions[handle] {
                Expression::Literal(_)
                | Expression::Constant(_)
                | Expression::Override(_)
                | Expression::ZeroValue(_) => true,
                Expression::FunctionArgument(index) => {
                    arg_uniform.get(*index as usize).copied().unwrap_or(false)
                }
                Expression::GlobalVariable(gv) => match module.global_variables[*gv].space {
                    AddressSpace::Uniform | AddressSpace::Handle | AddressSpace::Immediate => true,
                    AddressSpace::Storage { access } => !access.contains(StorageAccess::STORE),
                    _ => false,
                },
                Expression::LocalVariable(lv) => {
                    local_uniform.get(lv.index()).copied().unwrap_or(false)
                }
                Expression::Load { pointer } => {
                    expr_is_uniform(module, func, arg_uniform, local_uniform, *pointer)
                }
                Expression::AccessIndex { base, .. }
                | Expression::Splat { value: base, .. }
                | Expression::Swizzle { vector: base, .. }
                | Expression::Unary { expr: base, .. }
                | Expression::As { expr: base, .. }
                | Expression::ImageQuery { image: base, .. }
                | Expression::ArrayLength(base) => {
                    expr_is_uniform(module, func, arg_uniform, local_uniform, *base)
                }
                Expression::Access { base, index } => {
                    expr_is_uniform(module, func, arg_uniform, local_uniform, *base)
                        && expr_is_uniform(module, func, arg_uniform, local_uniform, *index)
                }
                Expression::Compose { components, .. } => components
                    .iter()
                    .all(|c| expr_is_uniform(module, func, arg_uniform, local_uniform, *c)),
                Expression::Binary { left, right, .. } => {
                    expr_is_uniform(module, func, arg_uniform, local_uniform, *left)
                        && expr_is_uniform(module, func, arg_uniform, local_uniform, *right)
                }
                Expression::Select {
                    condition,
                    accept,
                    reject,
                } => {
                    expr_is_uniform(module, func, arg_uniform, local_uniform, *condition)
                        && expr_is_uniform(module, func, arg_uniform, local_uniform, *accept)
                        && expr_is_uniform(module, func, arg_uniform, local_uniform, *reject)
                }
                Expression::Math {
                    arg,
                    arg1,
                    arg2,
                    arg3,
                    ..
                } => [Some(*arg), *arg1, *arg2, *arg3]
                    .into_iter()
                    .flatten()
                    .all(|a| expr_is_uniform(module, func, arg_uniform, local_uniform, a)),
                _ => false,
            }
        }

        #[expect(
            clippy::too_many_arguments,
            reason = "recursive AST walker threads module, function, uniformity tables and block"
        )]
        fn check_block_flow(
            shader_name: &str,
            fn_name: &str,
            module: &Module,
            func: &Function,
            arg_uniform: &[bool],
            local_uniform: &mut [bool],
            block: &Block,
            cf_uniform: bool,
        ) -> Result<BlockFlow, String> {
            let mut live_cf = cf_uniform;
            let mut always_exits = false;
            let mut always_returns = false;
            let mut may_discard = false;
            let mut may_non_uniform_return = false;
            let mut may_non_uniform_break = false;
            let mut may_non_uniform_continue = false;

            for stmt in block {
                match stmt {
                    Statement::Emit(range) => {
                        for handle in range.clone() {
                            let expr = &func.expressions[handle];
                            if uses_implicit_derivatives(expr) && !live_cf {
                                return Err(format!(
                                    "{shader_name} ({fn_name}) evaluates implicit-derivative {expr:?} in non-uniform control flow"
                                ));
                            }
                        }
                    }
                    Statement::Store { pointer, value } => {
                        let val_u = live_cf
                            && expr_is_uniform(module, func, arg_uniform, local_uniform, *value);
                        if let Some((lv, idx_u)) = root_local_var(func, *pointer)
                            && (!val_u || !idx_u)
                        {
                            local_uniform[lv.index()] = false;
                        }
                    }
                    Statement::Kill => {
                        may_discard = true;
                        live_cf = false;
                    }
                    Statement::Return { .. } => {
                        if !live_cf {
                            may_non_uniform_return = true;
                        }
                        always_exits = true;
                        always_returns = true;
                        break;
                    }
                    Statement::Break => {
                        if !live_cf {
                            may_non_uniform_break = true;
                        }
                        always_exits = true;
                        break;
                    }
                    Statement::Continue => {
                        if !live_cf {
                            may_non_uniform_continue = true;
                        }
                        always_exits = true;
                        break;
                    }
                    Statement::Block(inner) => {
                        let sub = check_block_flow(
                            shader_name,
                            fn_name,
                            module,
                            func,
                            arg_uniform,
                            local_uniform,
                            inner,
                            live_cf,
                        )?;
                        may_discard |= sub.may_discard;
                        may_non_uniform_return |= sub.may_non_uniform_return;
                        may_non_uniform_break |= sub.may_non_uniform_break;
                        may_non_uniform_continue |= sub.may_non_uniform_continue;
                        if sub.always_exits {
                            always_exits = true;
                            always_returns = sub.always_returns;
                            break;
                        }
                        live_cf = sub.end_cf_uniform;
                    }
                    Statement::If {
                        condition,
                        accept,
                        reject,
                    } => {
                        let cond_u = live_cf
                            && expr_is_uniform(
                                module,
                                func,
                                arg_uniform,
                                local_uniform,
                                *condition,
                            );
                        let sub_a = check_block_flow(
                            shader_name,
                            fn_name,
                            module,
                            func,
                            arg_uniform,
                            local_uniform,
                            accept,
                            cond_u,
                        )?;
                        let sub_b = check_block_flow(
                            shader_name,
                            fn_name,
                            module,
                            func,
                            arg_uniform,
                            local_uniform,
                            reject,
                            cond_u,
                        )?;
                        may_discard |= sub_a.may_discard || sub_b.may_discard;
                        may_non_uniform_return |=
                            sub_a.may_non_uniform_return || sub_b.may_non_uniform_return;
                        may_non_uniform_break |=
                            sub_a.may_non_uniform_break || sub_b.may_non_uniform_break;
                        may_non_uniform_continue |=
                            sub_a.may_non_uniform_continue || sub_b.may_non_uniform_continue;
                        if sub_a.always_returns && sub_b.always_returns {
                            always_exits = true;
                            always_returns = true;
                            break;
                        }
                        if sub_a.always_exits && sub_b.always_exits {
                            always_exits = true;
                            break;
                        }
                        let a_fallthrough_ok = sub_a.always_exits || sub_a.end_cf_uniform;
                        let b_fallthrough_ok = sub_b.always_exits || sub_b.end_cf_uniform;
                        if sub_a.may_discard
                            || sub_b.may_discard
                            || sub_a.may_non_uniform_return
                            || sub_b.may_non_uniform_return
                            || sub_a.may_non_uniform_break
                            || sub_b.may_non_uniform_break
                            || sub_a.may_non_uniform_continue
                            || sub_b.may_non_uniform_continue
                            || !a_fallthrough_ok
                            || !b_fallthrough_ok
                        {
                            live_cf = false;
                        }
                    }
                    Statement::Switch { selector, cases } => {
                        let sel_u = live_cf
                            && expr_is_uniform(module, func, arg_uniform, local_uniform, *selector);
                        let mut case_entry_cf = sel_u;
                        let mut switch_disrupted = !live_cf;
                        let has_default = cases.iter().any(|c| c.value == SwitchValue::Default);
                        let mut all_chains_return = has_default;
                        for case in cases {
                            let sub = check_block_flow(
                                shader_name,
                                fn_name,
                                module,
                                func,
                                arg_uniform,
                                local_uniform,
                                &case.body,
                                case_entry_cf,
                            )?;
                            may_discard |= sub.may_discard;
                            may_non_uniform_return |= sub.may_non_uniform_return;
                            // `continue` targets an enclosing loop, whereas `break`
                            // targets this `switch`.
                            may_non_uniform_continue |= sub.may_non_uniform_continue;
                            if sub.may_discard
                                || sub.may_non_uniform_return
                                || sub.may_non_uniform_continue
                            {
                                switch_disrupted = true;
                            }
                            if case.fall_through {
                                case_entry_cf = if sub.always_exits {
                                    sel_u
                                } else {
                                    sel_u && sub.end_cf_uniform && !sub.may_non_uniform_break
                                };
                            } else {
                                if !sub.always_returns {
                                    all_chains_return = false;
                                }
                                case_entry_cf = sel_u;
                            }
                        }
                        if all_chains_return {
                            always_exits = true;
                            always_returns = true;
                            break;
                        }
                        if switch_disrupted {
                            live_cf = false;
                        }
                    }
                    Statement::Loop {
                        body, continuing, ..
                    } => {
                        let sub_body = check_block_flow(
                            shader_name,
                            fn_name,
                            module,
                            func,
                            arg_uniform,
                            local_uniform,
                            body,
                            false,
                        )?;
                        let sub_cont = check_block_flow(
                            shader_name,
                            fn_name,
                            module,
                            func,
                            arg_uniform,
                            local_uniform,
                            continuing,
                            false,
                        )?;
                        may_discard |= sub_body.may_discard || sub_cont.may_discard;
                        may_non_uniform_return |=
                            sub_body.may_non_uniform_return || sub_cont.may_non_uniform_return;
                        if sub_body.may_discard
                            || sub_cont.may_discard
                            || sub_body.may_non_uniform_return
                            || sub_cont.may_non_uniform_return
                        {
                            live_cf = false;
                        }
                    }
                    Statement::Call {
                        function,
                        arguments,
                        ..
                    } => {
                        let callee_args: Vec<bool> = arguments
                            .iter()
                            .map(|a| {
                                live_cf
                                    && expr_is_uniform(module, func, arg_uniform, local_uniform, *a)
                            })
                            .collect();
                        // Any `ptr<function, T>` argument passed to a helper may be
                        // written under a non-uniform branch inside the callee.
                        for arg in arguments {
                            if let Some((lv, _)) = root_local_var(func, *arg) {
                                local_uniform[lv.index()] = false;
                            }
                        }
                        let callee = &module.functions[*function];
                        let callee_name = callee.name.as_deref().unwrap_or("<callee>");
                        let sub = check_function(
                            shader_name,
                            callee_name,
                            module,
                            callee,
                            &callee_args,
                            live_cf,
                        )?;
                        if sub.may_discard {
                            may_discard = true;
                            live_cf = false;
                        }
                    }
                    _ => {}
                }
            }
            Ok(BlockFlow {
                end_cf_uniform: live_cf,
                always_exits,
                always_returns,
                may_discard,
                may_non_uniform_return,
                may_non_uniform_break,
                may_non_uniform_continue,
            })
        }

        fn check_function(
            shader_name: &str,
            fn_name: &str,
            module: &Module,
            func: &Function,
            arg_uniform: &[bool],
            cf_uniform: bool,
        ) -> Result<BlockFlow, String> {
            let mut local_uniform = vec![true; func.local_variables.len()];
            for (lv, var) in func.local_variables.iter() {
                if let Some(init) = var.init
                    && (!cf_uniform
                        || !expr_is_uniform(module, func, arg_uniform, &local_uniform, init))
                {
                    local_uniform[lv.index()] = false;
                }
            }
            check_block_flow(
                shader_name,
                fn_name,
                module,
                func,
                arg_uniform,
                &mut local_uniform,
                &func.body,
                cf_uniform,
            )
        }

        fn check_shader_text(name: &str, text: &str) -> Result<(), String> {
            let module = wgpu::naga::front::wgsl::parse_str(text).expect("valid WGSL");
            for ep in &module.entry_points {
                if ep.stage != ShaderStage::Fragment {
                    continue;
                }
                let args = vec![false; ep.function.arguments.len()];
                let _ = check_function(name, &ep.name, &module, &ep.function, &args, true)?;
            }
            Ok(())
        }

        let mut all_texts = compiled_texts();
        for (name, prefix) in [
            ("FRAGMENT_PROGRAM.sample", super::FRAGMENT_PROGRAM_PREFIX),
            (
                "FRAGMENT_PROGRAM_VERTICES.sample",
                super::FRAGMENT_PROGRAM_VERTICES_PREFIX,
            ),
        ] {
            all_texts.push((
                name.to_owned(),
                format!(
                    "{prefix}fn flui_fragment(fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {{ return vec4<f32>(dpdx(uv), dpdy(fc)); }}\n{}",
                    super::FRAGMENT_PROGRAM_SUFFIX,
                ),
            ));
        }
        for (name, text) in &all_texts {
            if let Err(violation) = check_shader_text(name, text) {
                panic!("{violation}");
            }
        }

        // Self-check: a derivative guarded by an `@interpolate(flat)` fragment
        // input or following a `discard` helper is refused here even where
        // native naga accepts the flat branch.
        let flat_branch_probe = "\
            struct In { @builtin(position) pos: vec4<f32>, @location(0) @interpolate(flat) flag: u32, @location(1) uv: vec2<f32> }\n\
            @fragment fn fs_main(in: In) -> @location(0) vec4<f32> {\n\
                if (in.flag != 0u) { return vec4<f32>(dpdx(in.uv), 0.0, 1.0); }\n\
                return vec4<f32>(1.0);\n\
            }\n";
        assert!(
            check_shader_text("flat_branch_probe", flat_branch_probe).is_err(),
            "flat fragment input branch around dpdx must fail Tint uniformity check"
        );
        let post_discard_probe = "\
            fn may_kill(x: f32) { if (x < 0.0) { discard; } }\n\
            @fragment fn fs_main(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {\n\
                may_kill(uv.x);\n\
                return vec4<f32>(dpdx(uv), 0.0, 1.0);\n\
            }\n";
        assert!(
            check_shader_text("post_discard_probe", post_discard_probe).is_err(),
            "dpdx after a helper that may discard must fail Tint uniformity check"
        );
        // (A) Uniform outer `if` wrapping a non-uniform early `return` disrupts
        // control-flow uniformity after the outer `if`.
        let nested_if_return_probe = "\
            @group(0) @binding(0) var<uniform> u_flag: u32;\n\
            struct In { @location(0) @interpolate(flat) flat_flag: u32, @location(1) uv: vec2<f32> }\n\
            @fragment fn fs_main(in: In) -> @location(0) vec4<f32> {\n\
                if (u_flag != 0u) {\n\
                    if (in.flat_flag != 0u) { return vec4<f32>(0.0); }\n\
                }\n\
                return vec4<f32>(dpdx(in.uv), 0.0, 1.0);\n\
            }\n";
        assert!(
            check_shader_text("nested_if_return_probe", nested_if_return_probe).is_err(),
            "uniform outer if wrapping a non-uniform early return must fail Tint uniformity check"
        );
        // (B) Uniform `switch` containing a non-uniform early `return` (or a
        // non-uniform `break` before `fallthrough`) disrupts uniformity.
        let switch_return_probe = "\
            @group(0) @binding(0) var<uniform> u_sel: u32;\n\
            struct In { @location(0) @interpolate(flat) flat_flag: u32, @location(1) uv: vec2<f32> }\n\
            @fragment fn fs_main(in: In) -> @location(0) vec4<f32> {\n\
                switch (u_sel) {\n\
                    case 0u: { if (in.flat_flag != 0u) { return vec4<f32>(0.0); } }\n\
                    default: {}\n\
                }\n\
                return vec4<f32>(dpdx(in.uv), 0.0, 1.0);\n\
            }\n";
        assert!(
            check_shader_text("switch_return_probe", switch_return_probe).is_err(),
            "uniform switch wrapping a non-uniform early return must fail Tint uniformity check"
        );
        let switch_case_break_probe = "\
            @group(0) @binding(0) var<uniform> u_sel: u32;\n\
            struct In { @location(0) @interpolate(flat) flat_flag: u32, @location(1) uv: vec2<f32> }\n\
            @fragment fn fs_main(in: In) -> @location(0) vec4<f32> {\n\
                switch (u_sel) {\n\
                    case 0u: {\n\
                        if (in.flat_flag != 0u) { break; }\n\
                        return vec4<f32>(dpdx(in.uv), 0.0, 1.0);\n\
                    }\n\
                    default: {}\n\
                }\n\
                return vec4<f32>(1.0);\n\
            }\n";
        assert!(
            check_shader_text("switch_case_break_probe", switch_case_break_probe).is_err(),
            "dpdx after a non-uniform break inside a switch case must fail Tint uniformity check"
        );
        // Naga IR `SwitchCase::fall_through == true` after a non-uniform `break`
        // propagates non-uniform entry into the next case.
        let mut fallthrough_module = wgpu::naga::front::wgsl::parse_str(
            "\
            @group(0) @binding(0) var<uniform> u_sel: u32;\n\
            struct In { @location(0) @interpolate(flat) flat_flag: u32, @location(1) uv: vec2<f32> }\n\
            @fragment fn fs_main(in: In) -> @location(0) vec4<f32> {\n\
                switch (u_sel) {\n\
                    case 0u: { if (in.flat_flag != 0u) { break; } }\n\
                    default: { return vec4<f32>(dpdx(in.uv), 0.0, 1.0); }\n\
                }\n\
                return vec4<f32>(1.0);\n\
            }\n",
        )
        .expect("valid WGSL");
        let mut marked_fallthrough = false;
        for stmt in fallthrough_module.entry_points[0].function.body.iter_mut() {
            if let Statement::Switch { cases, .. } = stmt {
                cases[0].fall_through = true;
                marked_fallthrough = true;
            }
        }
        assert!(marked_fallthrough, "switch statement found in probe");
        let ep = &fallthrough_module.entry_points[0];
        assert!(
            check_function(
                "switch_fallthrough_ir_probe",
                &ep.name,
                &fallthrough_module,
                &ep.function,
                &vec![false; ep.function.arguments.len()],
                true,
            )
            .is_err(),
            "switch fallthrough after a non-uniform break must fail Tint uniformity check"
        );
        // (C) Inner lexical block containing a non-uniform early `return`
        // propagates `end_cf_uniform == false` to the enclosing block.
        let inner_block_return_probe = "\
            struct In { @location(0) @interpolate(flat) flat_flag: u32, @location(1) uv: vec2<f32> }\n\
            @fragment fn fs_main(in: In) -> @location(0) vec4<f32> {\n\
                { if (in.flat_flag != 0u) { return vec4<f32>(0.0); } }\n\
                return vec4<f32>(dpdx(in.uv), 0.0, 1.0);\n\
            }\n";
        assert!(
            check_shader_text("inner_block_return_probe", inner_block_return_probe).is_err(),
            "inner block with a non-uniform early return must fail Tint uniformity check"
        );
        // (D) Passing `&local_var` (`ptr<function, T>`) to a helper taints
        // `local_var` as non-uniform.
        let ptr_out_param_probe = "\
            fn write_out(dst: ptr<function, u32>, v: u32) { *dst = v; }\n\
            struct In { @location(0) @interpolate(flat) flat_flag: u32, @location(1) uv: vec2<f32> }\n\
            @fragment fn fs_main(in: In) -> @location(0) vec4<f32> {\n\
                var local_flag: u32 = 0u;\n\
                write_out(&local_flag, in.flat_flag);\n\
                if (local_flag != 0u) { return vec4<f32>(dpdx(in.uv), 0.0, 1.0); }\n\
                return vec4<f32>(1.0);\n\
            }\n";
        assert!(
            check_shader_text("ptr_out_param_probe", ptr_out_param_probe).is_err(),
            "ptr<function, T> out-param write must taint caller local variable uniformity"
        );
    }

    /// The constants above are the only way to a shader file: a Rust source
    /// outside `shaders` that names one includes it with its comments, past
    /// both tests above.
    #[test]
    fn no_source_outside_shaders_names_a_shader_file() {
        fn rust_sources(directory: &Path, found: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(directory).expect("a source directory") {
                let path = entry.expect("a directory entry").path();
                if path.is_dir() {
                    rust_sources(&path, found);
                } else if path.extension().is_some_and(|extension| extension == "rs") {
                    found.push(path);
                }
            }
        }

        let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let shaders_dir = source_root.join("shaders");
        let shaders_root = source_root.join("shaders.rs");
        let mut sources = Vec::new();
        rust_sources(&source_root, &mut sources);
        assert!(
            sources.contains(&shaders_root),
            "the walk reaches this module"
        );
        for path in sources {
            if path == shaders_root || path.starts_with(&shaders_dir) {
                continue;
            }
            let source = std::fs::read_to_string(&path).expect("a UTF-8 source file");
            for (index, line) in source.lines().enumerate() {
                assert!(
                    !line.contains(".wgsl\""),
                    "{}:{} names a shader file; compile a constant of `shaders` instead",
                    path.display(),
                    index + 1
                );
            }
        }
    }

    /// `Plus` keeps an extended-range sum on every float target and clamps it
    /// to `1.0` on every unit-range one.
    #[test]
    fn plus_clamps_on_unit_range_targets_and_keeps_float_sums() {
        use wgpu::TextureFormat as F;
        let float = [
            F::R16Float,
            F::Rg16Float,
            F::Rgba16Float,
            F::R32Float,
            F::Rg32Float,
            F::Rgba32Float,
            F::Rg11b10Ufloat,
        ];
        let unit = [
            F::Rgba8Unorm,
            F::Rgba8UnormSrgb,
            F::Bgra8Unorm,
            F::Bgra8UnormSrgb,
            F::Rgb10a2Unorm,
            F::Rgba16Unorm,
        ];
        for format in float {
            assert_eq!(
                super::clamp_plus_constant(format),
                [("clamp_plus", 0.0)],
                "{format:?} keeps a Plus sum above 1.0"
            );
        }
        for format in unit {
            assert_eq!(
                super::clamp_plus_constant(format),
                [("clamp_plus", 1.0)],
                "{format:?} clamps a Plus sum to 1.0"
            );
        }
    }
}
