//! The Command IR as text: the record of the `Raster` seam (ADR-0406 §1).
//!
//! An item is a line and what it draws lies under it, a run by its kind and count and its
//! instances a line each, so two recordings part at the first draw that differs.
//!
//! The text says what is drawn, never where the engine keeps it: a glyph prints without its place
//! in the atlas, an image and a path without their entry in a cache. So a renderer that kept
//! nothing prints one text for a scene, whatever other renderers of its device drew. One that
//! drew before may differ: a path it holds as a mesh is a run of another kind. An identity a
//! process mints is a number in the order of its first draw.
//!
//! What is in no line, besides: which glyph a quad shows, for a quad holds its texel alone; the
//! part of an image a quad shows, in texels of the atlas; the curves of a path, of whose mesh the
//! box and the place are printed; and what the replay reads from the scene as it stands there: the
//! texels of an image, the camera, lights and meshes of a 3D scene. Printed before the frame is
//! lowered, the text also lacks the quads by which a segment shows the glass drawn before it.

use std::fmt::{Debug, Write as _};
use std::hash::{Hash as _, Hasher as _};
use std::ops::Range;

use flui_painting::paint::{FragmentShader, ImageShader};
use rustc_hash::FxHasher;

use super::{
    AdvancedShapeOp, BackdropOp, DrawItem, DrawRun, DrawSegment, ExternalSource, FilterOp,
    ImageFilterPass, PathShadowOp, PendingOpacityLayer, RecordedRun, ScissorRect, ShaderFill,
    ShaderFillGeometry, ShaderFillPaint, Silhouette,
};
use crate::record::clip_chain::ClipForm;
use crate::record::glyph_quad::GlyphQuad;
use crate::record::spatial::{IsolatedSurface, SpatialOp, SpatialPayload};
use crate::resources::texture_cache::TextureKey;

/// The text of a frame's recordings, appended to as each is drawn.
#[derive(Default)]
pub(crate) struct PrintedIr {
    text: String,
    images: Vec<TextureKey>,
    /// The allocations of the application's textures.
    textures: Vec<usize>,
    groups: Vec<flui_layer::BackdropGroupKey>,
}

impl PrintedIr {
    /// What was printed.
    pub(crate) fn into_text(self) -> String {
        self.text
    }

    /// Prints `items`, the draw order of an attachment, and the segment after them.
    pub(crate) fn items(&mut self, depth: usize, items: &[DrawItem]) {
        for item in items {
            match item {
                DrawItem::Segment(segment) => self.segment(depth, segment),
                DrawItem::Backdrop(op) => self.backdrop(depth, op),
                DrawItem::OpacityLayer(layer) => self.layer(depth, layer),
                DrawItem::AdvancedShape(op) => self.advanced_shape(depth, op),
                DrawItem::PathShadow(op) => self.path_shadow(depth, op),
                DrawItem::Filter(op) => self.filter(depth, op),
                DrawItem::Spatial(op) => self.spatial(depth, op),
            }
        }
    }

    fn line(&mut self, depth: usize, line: std::fmt::Arguments<'_>) {
        let indent = 2 * depth;
        writeln!(self.text, "{:indent$}{line}", "").expect("BUG: a string takes every write");
    }

    fn each<T: Debug>(&mut self, depth: usize, instances: &[T]) {
        for instance in instances {
            self.line(depth, format_args!("{instance:?}"));
        }
    }

    fn segment(&mut self, depth: usize, segment: &DrawSegment) {
        if segment.runs.is_empty() {
            return;
        }
        self.line(depth, format_args!("Segment"));
        for id in 1..segment.clip_table.len() {
            let slot = u32::try_from(id)
                .ok()
                .and_then(|id| segment.clip_table.get(id));
            self.line(depth + 1, format_args!("clip {id}: {slot:?}"));
        }
        for run in &segment.runs {
            self.run(depth + 1, segment, run);
        }
        // Of its gradients: an instance names its own by their numbers.
        for (number, stop) in segment.current_gradient_stops.iter().enumerate() {
            self.line(depth + 1, format_args!("stop {number}: {stop:?}"));
        }
    }

    fn run(&mut self, depth: usize, segment: &DrawSegment, run: &RecordedRun) {
        let range = run.kind.range();
        let (kind, count) = (run_name(&run.kind), range.len());
        let clip = run.form;
        self.line(depth, format_args!("{kind} x{count} clip={clip:?}"));
        let depth = depth + 1;
        if clip == ClipForm::Mask {
            self.line(depth, format_args!("mask {:?}", run.clip));
        }
        let mut spans = Vec::new();
        segment.visit_scissors(&run.kind, &mut |instances, scissor| {
            spans.push((instances, scissor));
        });
        let mut last = None;
        for (instances, scissor) in spans {
            if last != Some(scissor) {
                self.line(depth, format_args!("scissor {}", Scissor(scissor)));
                last = Some(scissor);
            }
            self.instances(depth, segment, &run.kind, instances);
        }
    }

    /// The instances of `run` in `range`, a line each.
    fn instances(
        &mut self,
        depth: usize,
        segment: &DrawSegment,
        run: &DrawRun,
        range: Range<usize>,
    ) {
        match run {
            DrawRun::Rect(_) => self.each(depth, &segment.rect_batch.instances[range]),
            DrawRun::EllipticalRect(_) => {
                self.each(depth, &segment.elliptical_rect_batch.instances[range]);
            }
            DrawRun::Arc(_) => self.each(depth, &segment.arc_batch.instances[range]),
            DrawRun::Shadow(_) => self.each(depth, &segment.shadow_batch.instances[range]),
            DrawRun::LinearGradient(_) => {
                let drawn = DrawRun::LinearGradient(range.clone());
                self.blends(depth, segment, &drawn);
                for instance in &segment.linear_gradient_batch.instances[range] {
                    self.line(depth, format_args!("{instance:?}"));
                }
            }
            DrawRun::RadialGradient(_) => {
                let drawn = DrawRun::RadialGradient(range.clone());
                self.blends(depth, segment, &drawn);
                for instance in &segment.radial_gradient_batch.instances[range] {
                    self.line(depth, format_args!("{instance:?}"));
                }
            }
            DrawRun::SweepGradient(_) => {
                let drawn = DrawRun::SweepGradient(range.clone());
                self.blends(depth, segment, &drawn);
                for instance in &segment.sweep_gradient_batch.instances[range] {
                    self.line(depth, format_args!("{instance:?}"));
                }
            }
            DrawRun::Tess(_) => {
                for batch in &segment.tess_batches[range] {
                    let start = batch.index_start as usize;
                    let indices = &segment.indices[start..start + batch.index_count as usize];
                    let drawn = vertices_drawn(&segment.vertices, indices);
                    self.line(
                        depth,
                        format_args!(
                            "triangles {:?} {:?} {:?} clip={:?} indices={} {drawn}",
                            batch.pipeline_key,
                            batch.edges,
                            batch.single_coverage,
                            batch.clip,
                            batch.index_count
                        ),
                    );
                }
            }
            DrawRun::ResidentMesh(_) | DrawRun::PathTiles(_) => {
                for batch in &segment.resident_mesh_batches[range] {
                    self.line(
                        depth,
                        format_args!(
                            "path {:?} {:?} bounds={:?} {:?} {:?} clip={:?}",
                            batch.geometry,
                            batch.fill,
                            batch.mesh_bounds,
                            batch.pipeline_key,
                            batch.single_coverage,
                            batch.clip
                        ),
                    );
                    self.each(depth + 1, segment.mesh_instances(batch));
                }
            }
            DrawRun::CachedImage(_) => {
                for draw in &segment.cached_images[range] {
                    let image = number_of(&mut self.images, &draw.key);
                    self.line(
                        depth,
                        format_args!(
                            "image#{image} {:?} {:?} {:?} at={:?} {:?} tint={:?} clip={} read={:#x}",
                            draw.route,
                            draw.mode,
                            draw.filter,
                            draw.instance.origin_and_x,
                            draw.instance.axis_y,
                            draw.instance.tint,
                            draw.instance.clip_id(),
                            draw.instance.clip_and_read[1]
                        ),
                    );
                }
            }
            DrawRun::ExternalImage(_) | DrawRun::ReadingImage(_) => {
                for image in &segment.external_images[range] {
                    let (blend, filter) = (image.blend, &image.filter);
                    let instance = &image.instance;
                    match &image.texture {
                        ExternalSource::Application(texture, sampling) => {
                            let number = number_of(&mut self.textures, &texture.allocation_key());
                            self.line(
                                depth,
                                format_args!(
                                    "application#{number} {sampling:?} {blend:?} {filter:?} {instance:?}"
                                ),
                            );
                        }
                        made @ (ExternalSource::Backdrop(_) | ExternalSource::Content(..)) => {
                            self.line(
                                depth,
                                format_args!("{made:?} {blend:?} {filter:?} {instance:?}"),
                            );
                        }
                    }
                }
            }
            DrawRun::ShaderFill(_) => {
                for fill in &segment.shader_fills[range] {
                    self.shader_fill(depth, segment, fill);
                }
            }
            DrawRun::Glyph(_) => {
                self.glyphs(depth, &segment.glyph_batch.instances[range], |glyph| {
                    (glyph.color(), glyph.clip_id(), [0.0; 2])
                });
            }
            DrawRun::PlacedGlyph(_) | DrawRun::GradientGlyph(_) => {
                self.glyphs(
                    depth,
                    &segment.placed_glyph_batch.instances[range],
                    |glyph| {
                        (
                            glyph.color,
                            glyph.clip_id,
                            [glyph.origin[2], glyph.atlas[3]],
                        )
                    },
                );
            }
        }
    }

    /// How `run` blends, and the triangles it fills where its quads are not drawn whole.
    fn blends(&mut self, depth: usize, segment: &DrawSegment, run: &DrawRun) {
        for (_, span) in segment.gradient_spans(run) {
            let (blend, coverage) = (span.blend, span.single_coverage);
            self.line(depth, format_args!("blend {blend:?} {coverage:?}"));
            if let Some(indices) = span.mesh() {
                let indices = &segment.gradient_mesh_indices[in_memory(indices)];
                let drawn = vertices_drawn(&segment.gradient_mesh_vertices, indices);
                self.line(
                    depth,
                    format_args!("over triangles indices={} {drawn}", indices.len()),
                );
            }
        }
    }

    /// The glyphs of a run, without the texels they read: an atlas places a glyph where it had room.
    fn glyphs<G: GlyphQuad>(
        &mut self,
        depth: usize,
        glyphs: &[G],
        rest: impl Fn(&G) -> ([f32; 4], u32, [f32; 2]),
    ) {
        for glyph in glyphs {
            let (color, clip, [depth_z, edge_bias]) = rest(glyph);
            self.line(
                depth,
                format_args!(
                    "{:?} {:?} color={color:?} clip={clip} z={depth_z} edge_bias={edge_bias}",
                    glyph.quad(),
                    glyph.page()
                ),
            );
        }
    }

    fn shader_fill(&mut self, depth: usize, segment: &DrawSegment, fill: &ShaderFill) {
        self.line(
            depth,
            format_args!(
                "fill bounds={:?} radii={:?} {:?} transform={:?} {:?} opacity={} {:?} clip={:?} \
                 whole_pixels={} {:?}",
                fill.bounds,
                fill.corner_radii,
                fill.corner_radii_y,
                fill.transform,
                fill.translate,
                fill.opacity,
                fill.blend,
                fill.clip,
                fill.whole_pixels,
                fill.single_coverage
            ),
        );
        let depth = depth + 1;
        match &fill.paint {
            ShaderFillPaint::Image(image) => {
                self.line(depth, format_args!("paint {}", ImageText(image)));
            }
            ShaderFillPaint::Program { shader, uv_box } => {
                self.line(
                    depth,
                    format_args!("paint {} uv_box={uv_box:?}", ProgramText(shader)),
                );
            }
            ShaderFillPaint::Mask(shader) => {
                self.line(depth, format_args!("mask {}", ProgramText(shader)));
            }
            ShaderFillPaint::Gradient(gradient) => {
                self.line(depth, format_args!("{gradient:?}"));
            }
            ShaderFillPaint::Patches(patches) => {
                self.line(depth, format_args!("{patches:?}"));
            }
            ShaderFillPaint::Pen(pen) => self.line(depth, format_args!("{pen:?}")),
        }
        match &fill.geometry {
            geometry @ (ShaderFillGeometry::Box | ShaderFillGeometry::Patches) => {
                self.line(depth, format_args!("over {geometry:?}"));
            }
            ShaderFillGeometry::Mesh(indices) => {
                let indices = &segment.gradient_mesh_indices[in_memory(indices)];
                let drawn = vertices_drawn(&segment.gradient_mesh_vertices, indices);
                self.line(
                    depth,
                    format_args!("over triangles indices={} {drawn}", indices.len()),
                );
            }
            ShaderFillGeometry::TexturedMesh { indices, blend } => {
                let indices = &segment.textured_mesh_indices[in_memory(indices)];
                let drawn = vertices_drawn(&segment.textured_mesh_vertices, indices);
                self.line(
                    depth,
                    format_args!("over a mesh {blend:?} indices={} {drawn}", indices.len()),
                );
            }
            // The place is the cache's own and tells two recordings of one scene apart.
            ShaderFillGeometry::Lines(_) => self.line(depth, format_args!("over a line mesh")),
            ShaderFillGeometry::Area(_) => self.line(depth, format_args!("over an area mesh")),
            ShaderFillGeometry::Tiles(place) => {
                self.line(
                    depth,
                    format_args!("over a path unit={} origin={:?}", place.unit, place.origin),
                );
            }
        }
    }

    fn backdrop(&mut self, depth: usize, op: &BackdropOp) {
        let group = op
            .group
            .as_ref()
            .map(|group| number_of(&mut self.groups, group));
        self.line(
            depth,
            format_args!(
                "Backdrop {:?} output={:?} within={:?} scissor={} group={group:?} lens={:?} \
                 coloring={:?} \
                 clip={:?}",
                op.blend,
                op.output_bounds,
                op.layer_clip_bounds,
                Scissor(op.scissor),
                op.lens,
                op.coloring,
                op.clip
            ),
        );
        self.passes(depth + 1, &op.chain);
    }

    fn layer(&mut self, depth: usize, layer: &PendingOpacityLayer) {
        self.line(
            depth,
            format_args!(
                "Layer opacity={} {:?} bounds={:?} content={:?} coloring={:?} filters={:?} \
                 clip={:?} half={:?} shown_as={:?} shared={:?}",
                layer.opacity,
                layer.blend,
                layer.bounds,
                layer.content,
                layer.coloring,
                layer.filters,
                layer.composite_clip,
                layer.half,
                layer.shown_as,
                layer.shared
            ),
        );
        self.items(depth + 1, &layer.items);
        self.segment(depth + 1, &layer.final_segment);
    }

    fn advanced_shape(&mut self, depth: usize, op: &AdvancedShapeOp) {
        self.line(
            depth,
            format_args!("Blended {:?} bounds={:?}", op.mode, op.device_bounds),
        );
        self.segment(depth + 1, &op.segment);
    }

    fn path_shadow(&mut self, depth: usize, op: &PathShadowOp) {
        self.line(
            depth,
            format_args!(
                "PathShadow bounds={:?} blur={:?} offset={:?} color={:?} {:?} {:?} shown_as={:?} \
                 scissor={} clip={:?}",
                op.device_bounds,
                op.blur,
                op.offset,
                op.color,
                op.blur_style,
                op.blend_mode,
                op.shown_as,
                Scissor(op.scissor),
                op.clip
            ),
        );
        match &op.silhouette {
            Silhouette::Tiles { place, .. } => {
                self.line(depth + 1, format_args!("of a path {place:?}"));
            }
            Silhouette::Triangles { vertices, indices } => {
                let drawn = vertices_drawn(vertices, indices);
                self.line(
                    depth + 1,
                    format_args!("of triangles indices={} {drawn}", indices.len()),
                );
            }
        }
    }

    fn filter(&mut self, depth: usize, op: &FilterOp) {
        self.line(
            depth,
            format_args!(
                "Filter needs={:?} source={:?} content={:?} input={:?} output={:?} origin={:?} \
                 size={:?} shown_as={:?} shared={:?} clip={:?}",
                op.required_input_bounds,
                op.source_support,
                op.content_bounds,
                op.input_support,
                op.output_support,
                op.fb_origin,
                op.fb_dim,
                op.shown_as,
                op.shared,
                op.composite_clip
            ),
        );
        self.passes(depth + 1, &op.passes);
        self.items(depth + 1, &op.items);
        self.segment(depth + 1, &op.input);
    }

    fn passes(&mut self, depth: usize, passes: &[ImageFilterPass]) {
        for pass in passes {
            match pass {
                ImageFilterPass::Program(pass) => self.line(
                    depth,
                    format_args!(
                        "pass {} reach={:?} {:?}",
                        ProgramText(&pass.shader),
                        pass.reach,
                        pass.device_to_node
                    ),
                ),
                pass => self.line(depth, format_args!("pass {pass:?}")),
            }
        }
    }

    fn spatial(&mut self, depth: usize, op: &SpatialOp) {
        let kind = match &op.payload {
            SpatialPayload::Scene3d { .. } => "Scene3d",
            SpatialPayload::CardScene3d { .. } => "Cards3d",
        };
        self.line(
            depth,
            format_args!(
                "{kind} at={:?} {:?} viewport={:?} logical={:?} pixel_exact={} clamped={} \
                 scissor={} clip={:?} shown_as={:?}",
                op.origin_and_x,
                op.axis_y,
                op.viewport_px,
                op.logical_size,
                op.pixel_exact,
                op.clamped,
                Scissor(op.scissor),
                op.clip,
                op.shown_as
            ),
        );
        match &op.payload {
            SpatialPayload::Scene3d {
                live_surfaces,
                instance_surfaces,
                ..
            } => {
                self.line(
                    depth + 1,
                    format_args!("surfaces of instances {instance_surfaces:?}"),
                );
                self.surfaces(depth + 1, live_surfaces);
            }
            SpatialPayload::CardScene3d {
                card_surfaces,
                cards,
                ..
            } => {
                for card in cards {
                    let (number, surface, uv) = (card.card, card.surface, card.uv);
                    self.line(
                        depth + 1,
                        format_args!("card {number} surface={surface:?} uv={uv:?}"),
                    );
                }
                self.surfaces(depth + 1, card_surfaces);
            }
        }
    }

    fn surfaces(&mut self, depth: usize, surfaces: &[IsolatedSurface]) {
        for (number, surface) in surfaces.iter().enumerate() {
            let (width, height) = (surface.width, surface.height);
            self.line(depth, format_args!("surface {number} {width} by {height}"));
            self.items(depth + 1, &surface.items);
            self.segment(depth + 1, &surface.final_segment);
        }
    }
}

const fn run_name(run: &DrawRun) -> &'static str {
    match run {
        DrawRun::Rect(_) => "Rect",
        DrawRun::EllipticalRect(_) => "EllipticalRect",
        DrawRun::Arc(_) => "Arc",
        DrawRun::Shadow(_) => "Shadow",
        DrawRun::LinearGradient(_) => "LinearGradient",
        DrawRun::RadialGradient(_) => "RadialGradient",
        DrawRun::SweepGradient(_) => "SweepGradient",
        DrawRun::Tess(_) => "Tess",
        DrawRun::ResidentMesh(_) => "ResidentMesh",
        DrawRun::PathTiles(_) => "PathTiles",
        DrawRun::CachedImage(_) => "CachedImage",
        DrawRun::ExternalImage(_) => "ExternalImage",
        DrawRun::ReadingImage(_) => "ReadingImage",
        DrawRun::ShaderFill(_) => "ShaderFill",
        DrawRun::Glyph(_) => "Glyph",
        DrawRun::PlacedGlyph(_) => "PlacedGlyph",
        DrawRun::GradientGlyph(_) => "GradientGlyph",
    }
}

/// The place of `key` among those met, counted from 1, met now if it was not.
fn number_of<K: PartialEq + Clone>(met: &mut Vec<K>, key: &K) -> usize {
    let place = met.iter().position(|held| held == key).unwrap_or_else(|| {
        met.push(key.clone());
        met.len() - 1
    });
    place + 1
}

fn in_memory(range: &Range<u32>) -> Range<usize> {
    range.start as usize..range.end as usize
}

/// A fingerprint of the vertices `indices` name, in their order: neither where they lie in the
/// buffer nor how many share one is in it.
fn vertices_drawn<V: bytemuck::Pod>(vertices: &[V], indices: &[u32]) -> String {
    let mut hasher = FxHasher::default();
    for &index in indices {
        match vertices.get(index as usize) {
            Some(vertex) => bytemuck::bytes_of(vertex).hash(&mut hasher),
            None => u32::MAX.hash(&mut hasher),
        }
    }
    format!("vertices={:016x}", hasher.finish())
}

struct Scissor(ScissorRect);

impl std::fmt::Display for Scissor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(rect) => write!(f, "{rect:?}"),
            None => f.write_str("none"),
        }
    }
}

/// An image shader without its texels.
struct ImageText<'a>(&'a ImageShader);

impl std::fmt::Display for ImageText<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let shader = self.0;
        let size = shader
            .image
            .as_ref()
            .map(|image| (image.width(), image.height()));
        write!(
            f,
            "image {size:?} {:?} {:?} {:?} {:?}",
            shader.tile_mode_x, shader.tile_mode_y, shader.transform, shader.filter_quality
        )
    }
}

/// A program and what it is bound to.
struct ProgramText<'a>(&'a FragmentShader);

impl std::fmt::Display for ProgramText<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let shader = self.0;
        write!(
            f,
            "{:?} uniforms={:?}",
            shader.program(),
            shader.uniform_bytes()
        )?;
        for (slot, image) in shader.images().iter().enumerate() {
            if let Some(image) = image {
                write!(f, " [{slot}: {}]", ImageText(image))?;
            }
        }
        Ok(())
    }
}
