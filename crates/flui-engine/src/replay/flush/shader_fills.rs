//! The fills of image shaders and of fragment programs: what each binds, and its draw in the
//! pass a segment's runs share or in passes of its own ([`FillPass`]).
//!
//! A fill binds the textures it reads at group 1, which are kept between frames, and a block of
//! the uniform ring at group 2, which holds what is the one draw's: its box, its transform, its
//! clip slot, and what its program is given.
//!
//! [`FillPass`]: crate::record::command_ir::FillPass

use std::ops::Range;

use flui_painting::paint::{FragmentShader, ImageShader};
use smallvec::SmallVec;

use super::{
    GpuReplay, ImageRangeBinding, MeshBuffers, OpenPass,
    coverage::{CoverageCrop, crop, isolation_pass},
    ordered::PreparedSegment,
    path_meshes::SHEET_GROUP,
    scissor_texels,
};
use crate::{
    device::{
        RenderTarget,
        domain::PreparedCost,
        encoder::CountedPass,
        samples::{DepthUse, PassDepth, SingleCoverage},
    },
    error::{Error, Result},
    filters::program::{program_textures, resolve_program_slots},
    pipelines::{
        fragment_program::{
            FillOutput, FragmentProgramHostUniforms, GradientPatchesUniforms, ImageShaderFlags,
            ImageShaderUniforms, LINE_POINT_BYTES, LineMeshUniforms, MeshGradientUniforms,
            ProgramGeometry, ProgramUse, TiledRead, VertexBlendFactors, tile_code,
        },
        samplers::Tiling,
        textures::texture_bind_group,
    },
    record::{
        command_ir::{
            DrawRun, DrawSegment, GradientPatches, Hides, LinePen, MeshGradient, RecordedRun,
            ShaderFill, ShaderFillGeometry, ShaderFillPaint,
        },
        ink::{PixelBox, Reach},
        line_cache::LinePlace,
        path_tiles::pages::PlacedTiles,
        stage_geometry::invert_3x3_affine,
    },
    replay::{
        ReplayContext,
        clip::MaskFootprint,
        pipeline_set::PipelineSet,
        portable_coverage::PreparedCoverage,
        sample_pass::{RenderTargetPass as _, TessellatedEdges},
    },
    resources::{
        generation::Generation,
        texture_cache::{TextureKey, TextureLoadError, WholeImageReader},
        uniform_pool::{DynamicUniformBinding, RingBlock},
    },
    shaders::keys::ShaderGeometryKind,
};

/// The texels of the stop texture a stop takes (`gradients/stops.wgsl`).
const TEXELS_PER_STOP: u32 = 2;

/// What a [`ShaderFill`] binds for its draw.
pub(crate) enum PreparedFill {
    /// It draws nothing: an image it reads is missing, or it is a mask whose program does not
    /// compile.
    Refused,
    Drawn {
        /// Group 1: an image, or the images of a program.
        textures: wgpu::BindGroup,
        /// Group 2: what is this draw's own.
        block: DynamicUniformBinding,
    },
    /// The segments of a line mesh, which read nothing at group 1.
    Lines {
        points: PreparedLines,
        /// How far along its line each of the points is, where a pattern is drawn.
        lengths: Option<PreparedLines>,
        /// Group 2: what is this draw's own.
        block: DynamicUniformBinding,
    },
    /// The triangles of an area mesh, which read nothing at group 1.
    Area {
        points: PreparedLines,
        page: wgpu::Buffer,
        /// Which indices of the page they are.
        indices: Range<u32>,
        /// Group 2: what is this draw's own.
        block: DynamicUniformBinding,
    },
}

/// A mask that draws nothing: its program does not compile, or an image it reads is missing.
pub(crate) struct RefusedMask {
    /// The root pixels it lies over.
    pub(crate) pixels: PixelBox,
    /// The layers whose segments are still to leave those out.
    pub(crate) hides: Hides,
}

/// The points of a line mesh, which a page of the line cache holds.
pub(crate) struct PreparedLines {
    page: wgpu::Buffer,
    /// Which bytes of the page they are.
    bytes: Range<u64>,
    /// The segments they make, those a break hides among them.
    segments: u32,
}

impl PreparedLines {
    /// Those at `place` of the cache; `None` where it holds others by now.
    fn of(place: LinePlace, ctx: &ReplayContext<'_>) -> Option<Self> {
        Self::on(ctx.line_cache?.placed(place)?)
    }

    /// The lengths along the lines of those at `place`.
    fn lengths_of(place: LinePlace, ctx: &ReplayContext<'_>) -> Option<Self> {
        Self::on(ctx.line_cache?.placed_lengths(place)?)
    }

    fn on((page, points): (&wgpu::Buffer, Range<u32>)) -> Option<Self> {
        Some(Self {
            page: page.clone(),
            bytes: u64::from(points.start) * LINE_POINT_BYTES
                ..u64::from(points.end) * LINE_POINT_BYTES,
            segments: (points.end - points.start).checked_sub(3)?,
        })
    }

    /// Binds the points once for each of `slots`, the first to the point `skipped` further on than the
    /// first of all, and each after it a point further on.
    fn bind(&self, slots: Range<u32>, skipped: u64, pass: &mut CountedPass<'_>) {
        let first = self.bytes.start + skipped * LINE_POINT_BYTES;
        for (slot, start) in slots.zip((first..).step_by(LINE_POINT_BYTES as usize)) {
            pass.set_vertex_buffer(slot, self.page.slice(start..self.bytes.end));
        }
    }
}

/// What a fill by `pen` binds.
fn prepare_mesh(fill: &ShaderFill, pen: LinePen, ctx: &mut ReplayContext<'_>) -> PreparedFill {
    let place = fill.geometry.lines();
    let Some(points) = place.and_then(|place| PreparedLines::of(place, ctx)) else {
        return PreparedFill::Refused;
    };
    let ShaderFillGeometry::Area(place) = fill.geometry else {
        let lengths = if pen.has_pattern() {
            let lengths = place.and_then(|place| PreparedLines::lengths_of(place, ctx));
            if lengths.is_none() {
                return PreparedFill::Refused;
            }
            lengths
        } else {
            None
        };
        let block = prepare_line_mesh(fill, pen, ctx);
        return PreparedFill::Lines {
            points,
            lengths,
            block,
        };
    };
    let triangles = ctx
        .line_cache
        .and_then(|cache| cache.placed_triangles(place));
    let Some((page, indices)) = triangles.map(|(page, indices)| (page.clone(), indices)) else {
        return PreparedFill::Refused;
    };
    PreparedFill::Area {
        points,
        page,
        indices,
        block: prepare_line_mesh(fill, pen, ctx),
    }
}

/// The vertices a fill is drawn from.
enum FillVertices<'a> {
    /// None: its vertex stage gives the corners of its box.
    None,
    /// Those of the segment's meshes of its kind.
    Mesh(Option<&'a MeshBuffers>),
    /// None: the vertex stage places this many patches of a gradient.
    Patches(u32),
    /// The tiles of a path.
    Tiles(PlacedTiles<'a>),
    /// The points of a line mesh, a segment an instance, and the lengths along its lines where a pattern
    /// is drawn.
    Lines(&'a PreparedLines, Option<&'a PreparedLines>),
    /// The points of an area mesh, and the page of the indices.
    Area(&'a PreparedLines, &'a wgpu::Buffer),
}

/// Whose vertices and indices are bound, and with tiles the sheet of their pieces.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BoundVertices {
    Mesh(ShaderGeometryKind),
    Tiles([u16; 3]),
}

/// An image placed on the device for an image shader.
struct ShaderImage {
    view: wgpu::TextureView,
    range: Option<ImageRangeBinding>,
    read: TiledRead,
    /// The sides of its level zero, shorter than the image's where that is past the texture side.
    sides: [u32; 2],
    generation: Generation,
}

/// What `fill` leaves of a pixel.
fn output_of(fill: &ShaderFill) -> FillOutput {
    if fill.is_unclipped {
        // A gradient of a mesh and lines have such a pipeline too, with no program that compiles more
        // for them.
        let geometry = match fill.paint {
            ShaderFillPaint::Gradient(_)
            | ShaderFillPaint::Patches(_)
            | ShaderFillPaint::Pen(_) => Some(ShaderGeometryKind::Quad),
            _ => fill.geometry.kind(),
        };
        let unclipped = geometry.and_then(|geometry| FillOutput::unclipped(fill.blend, geometry));
        if let Some(output) = unclipped {
            return output;
        }
    }
    if fill.whole_pixels {
        FillOutput::of_whole_pixels(fill.blend)
    } else {
        FillOutput::of(fill.blend)
    }
}

/// Whether `fill` leaves its coverage beside its colour, for [`PreparedCoverage`] to blend: it is drawn
/// over a region of its target in targets of its own then, under a clip bound for them.
pub(super) fn keeps_coverage_apart(fill: &ShaderFill) -> bool {
    output_of(fill) == FillOutput::Isolated
}

/// The pipeline that draws `fill` in a pass of `depth_use`.
///
/// # Errors
/// [`Error::InvalidFragmentShader`] where the device refuses the program of the fill.
fn pipeline_of<'p>(
    pipelines: &'p mut PipelineSet,
    device: &'p wgpu::Device,
    fill: &ShaderFill,
    depth_use: DepthUse,
) -> Result<&'p wgpu::RenderPipeline> {
    let (gpu, pipelines) = pipelines.fragment_programs_on(device);
    let output = output_of(fill);
    let geometry = match &fill.paint {
        ShaderFillPaint::Gradient(_) => return Ok(pipelines.mesh_gradient(gpu, output)),
        ShaderFillPaint::Patches(_) => return Ok(pipelines.gradient_patches(gpu, output)),
        ShaderFillPaint::Pen(pen) => {
            return Ok(match fill.geometry {
                ShaderFillGeometry::Area(_) => pipelines.area_mesh(gpu, output),
                _ => pipelines.line_mesh(gpu, output, pen.has_pattern()),
            });
        }
        _ => (fill.geometry.kind())
            .expect("BUG: a gradient alone fills patches, and a pen alone draws lines and areas"),
    };
    let (program, program_use) = match &fill.paint {
        ShaderFillPaint::Image(_)
        | ShaderFillPaint::Gradient(_)
        | ShaderFillPaint::Patches(_)
        | ShaderFillPaint::Pen(_) => {
            return Ok(pipelines.image_shader(gpu, output, geometry, depth_use));
        }
        ShaderFillPaint::Program { shader, .. } => (shader.program(), ProgramUse::Paint),
        ShaderFillPaint::Mask { shader, .. } => (shader.program(), ProgramUse::Mask),
    };
    let geometry = ProgramGeometry::from_kind(geometry, depth_use);
    pipelines.fragment_program(gpu, program, output, geometry, program_use)
}

impl GpuReplay {
    /// Places the images the fills of `segment` read and writes what each binds, one answer a
    /// fill, into the room of the last segment's ([`Self::finish_shader_fills`]).
    ///
    /// # Errors
    /// The refusal of a hard limit, or of the pipeline of a fill that is no mask: the frame is
    /// not drawn.
    pub(super) fn prepare_shader_fills(
        &mut self,
        segment: &DrawSegment,
        (stops, base_stop): (Option<&wgpu::BindGroup>, u32),
        ctx: &mut ReplayContext<'_>,
    ) -> Result<Vec<PreparedFill>> {
        let mut prepared = std::mem::take(&mut self.shader_fills);
        for fill in &segment.shader_fills {
            // A pass opens whatever its draws answer, so a fill the device has no pipeline for is
            // told here, before the segment draws any of itself.
            let depth_use =
                DepthUse::from_present(fill.single_coverage == SingleCoverage::Required);
            if let Err(error) = pipeline_of(ctx.pipelines, ctx.device, fill, depth_use) {
                tracing::warn!(?error, "a shader fill has no pipeline");
                if !fill.is_mask() {
                    return Err(error);
                }
                prepared.push(PreparedFill::Refused);
                continue;
            }
            let bound = match &fill.paint {
                ShaderFillPaint::Image(shader) => self.prepare_image_fill(fill, shader, ctx)?,
                ShaderFillPaint::Gradient(gradient) => {
                    let stops = stops.expect("BUG: the segment of a gradient has stops");
                    let block = prepare_mesh_gradient(fill, gradient, base_stop, ctx);
                    Some((stops.clone(), block))
                }
                ShaderFillPaint::Patches(patches) => {
                    let stops = stops.expect("BUG: the segment of a gradient has stops");
                    let block = prepare_gradient_patches(fill, patches, base_stop, ctx);
                    Some((stops.clone(), block))
                }
                ShaderFillPaint::Program { shader, .. } | ShaderFillPaint::Mask { shader, .. } => {
                    self.prepare_program_fill(fill, shader, ctx)?
                }
                ShaderFillPaint::Pen(pen) => {
                    prepared.push(prepare_mesh(fill, *pen, ctx));
                    continue;
                }
            };
            prepared.push(bound.map_or(PreparedFill::Refused, |(textures, block)| {
                PreparedFill::Drawn { textures, block }
            }));
        }
        for (at, (fill, prepared)) in segment.shader_fills.iter().zip(&prepared).enumerate() {
            if let (ShaderFillPaint::Mask { hides, .. }, PreparedFill::Refused) =
                (&fill.paint, prepared)
            {
                self.refused_masks.push(RefusedMask {
                    pixels: segment.ink_of(&DrawRun::ShaderFill(at..at + 1)),
                    hides: *hides,
                });
            }
        }
        if !segment.shader_fills.is_empty() {
            ctx.resources
                .texture_cache_mut()
                .encode_pending_mipmaps(ctx.encoder);
        }
        Ok(prepared)
    }

    /// Lets go of what `prepared` binds and keeps its room for the next segment.
    pub(super) fn finish_shader_fills(&mut self, mut prepared: Vec<PreparedFill>) {
        prepared.clear();
        self.shader_fills = prepared;
    }

    /// What a fill of the image `shader` binds; `None` where the image is missing, which the
    /// frame counts.
    fn prepare_image_fill(
        &mut self,
        fill: &ShaderFill,
        shader: &ImageShader,
        ctx: &mut ReplayContext<'_>,
    ) -> Result<Option<(wgpu::BindGroup, DynamicUniformBinding)>> {
        let Some(image) = &shader.image else {
            ctx.resources.record_shader_image_missing();
            tracing::warn!("image shader draw refused: image missing");
            return Ok(None);
        };
        let key = TextureKey::standalone(image, TiledRead::reads_levels(shader));
        let Some(loaded) = load_shader_image(shader, &key, ctx)? else {
            ctx.resources.record_shader_image_missing();
            return Ok(None);
        };
        let (_, pipelines) = ctx.pipelines.fragment_programs_on(ctx.device);

        // The shader counts in the texels it reads: of an image past the texture side, those of
        // the first level that fits.
        let [width, height] = loaded.sides;
        let (inv_row0, inv_row1) = invert_3x3_affine(shader.transform);
        let inv_row0 = inv_row0.map(|texels| texels * (width as f32 / image.width() as f32));
        let inv_row1 = inv_row1.map(|texels| texels * (height as f32 / image.height() as f32));
        let (corner_radii, product) = corners_or_placement(fill);
        let [x, y] = fill.translate;
        let uniforms = ImageShaderUniforms {
            bounds: fill.bounds,
            corner_radii,
            corner_radii_y: fill.corner_radii_y,
            transform: fill.transform,
            transform_translate: [x, y, 0.0, 0.0],
            inv_row0,
            inv_row1,
            image_meta: [width as f32, height as f32, fill.opacity, product],
            flags: [
                tile_code(shader.tile_mode_x),
                tile_code(shader.tile_mode_y),
                0,
                ImageShaderFlags {
                    read: loaded.read,
                    ranged: loaded.range.is_some(),
                    vertex_colors: fill.geometry.vertex_blend().is_some(),
                }
                .bits(),
            ],
            clip: fill.clip,
        };
        let block = ctx.resources.uniform_pool_mut().alloc_block(
            RingBlock::ImageFill,
            bytemuck::bytes_of(&uniforms),
            &pipelines.image_block,
        );

        let read = (key, Tiling::of(shader));
        if let Some(textures) = self.image_bindings.tiled(&read, loaded.generation) {
            return Ok(Some((textures, block)));
        }
        ctx.resources.reserve_prepared(PreparedCost::objects(1))?;
        ctx.encoder.count_bind_group_creations(1);
        let sampler = pipelines.tiling_sampler(ctx.device, read.1).clone();
        let textures = texture_bind_group(
            ctx.device,
            &pipelines.image_textures,
            "FLUI ImageShader Texture",
            (&sampler, &loaded.view),
            loaded
                .range
                .as_ref()
                .unwrap_or_else(|| ctx.resources.texture_cache().sdr_range()),
        );
        self.image_bindings
            .keep_tiled(read, loaded.generation, textures.clone());
        Ok(Some((textures, block)))
    }

    /// What a fill of the program `shader` binds; `None` where an image it names is missing,
    /// which the frame counts.
    fn prepare_program_fill(
        &mut self,
        fill: &ShaderFill,
        shader: &FragmentShader,
        ctx: &mut ReplayContext<'_>,
    ) -> Result<Option<(wgpu::BindGroup, DynamicUniformBinding)>> {
        let Some(images) = resolve_program_slots(shader, ctx.resources) else {
            return Ok(None);
        };
        let (_, pipelines) = ctx.pipelines.fragment_programs_on(ctx.device);

        let used = match (fill.is_mask(), &fill.geometry) {
            (true, _) => FragmentProgramHostUniforms::FOR_MASK,
            (false, ShaderFillGeometry::Box) => FragmentProgramHostUniforms::FOR_BOX,
            (false, _) => FragmentProgramHostUniforms::FOR_MESH,
        };
        let [x, y] = fill.translate;
        let mut host = FragmentProgramHostUniforms::of(shader, used);
        host.bounds = fill.bounds;
        (host.corner_radii, host.paint_meta[1]) = corners_or_placement(fill);
        host.corner_radii_y = fill.corner_radii_y;
        host.transform = fill.transform;
        host.transform_translate = [x, y, 0.0, 0.0];
        host.uv_box = match fill.paint {
            ShaderFillPaint::Program { uv_box, .. } => uv_box,
            ShaderFillPaint::Mask { .. }
            | ShaderFillPaint::Image(_)
            | ShaderFillPaint::Gradient(_)
            | ShaderFillPaint::Patches(_)
            | ShaderFillPaint::Pen(_) => [0.0, 0.0, fill.bounds[2], fill.bounds[3]],
        };
        host.paint_meta[0] = fill.opacity;
        host.clip = fill.clip;
        host.slots = images.uniforms();
        let block = ctx.resources.uniform_pool_mut().alloc_block(
            RingBlock::ProgramHost,
            host.written(),
            &pipelines.program_block,
        );

        let read = images.key();
        if let Some(textures) = self.image_bindings.of_program(&read) {
            return Ok(Some((textures, block)));
        }
        // Five views, the widest group a draw binds.
        ctx.resources.reserve_prepared(PreparedCost::objects(2))?;
        ctx.encoder.count_bind_group_creations(1);
        let textures = program_textures(ctx.device, pipelines, &images, None);
        self.image_bindings.keep_of_program(read, textures.clone());
        Ok(Some((textures, block)))
    }

    /// Draws the fills `range` of the segment in `open`, each with a pipeline, a scissor and a
    /// block of its own; what it leaves bound is no other family's.
    pub(super) fn replay_shader_fills(
        &self,
        inputs: &PreparedSegment<'_>,
        range: Range<usize>,
        open: &mut OpenPass<'_, '_>,
    ) {
        let OpenPass {
            pass,
            size,
            device,
            pipelines,
        } = open;
        let depth_use = pass.depth_use();
        let mut bound_pipeline = None;
        let mut bound_textures = None;
        let mut bound_vertices = None;
        let mut bound_sheet = None;
        let mut active_scissor = None;
        let fills = inputs.segment.shader_fills[range.clone()].iter();
        for (fill, prepared) in fills.zip(&inputs.shader_fills[range]) {
            let (textures, block) = match prepared {
                PreparedFill::Refused => continue,
                PreparedFill::Drawn { textures, block } => (Some(textures), block),
                PreparedFill::Lines { block, .. } | PreparedFill::Area { block, .. } => {
                    (None, block)
                }
            };
            let Some(scissor) = scissor_texels(fill.scissor, *size, self.attachment_origin) else {
                continue;
            };
            // The mesh of a fill is uploaded with it; one the budget refused was not recorded. The
            // tiles of a path are the path cache's, which keeps what the frame draws.
            let (drawn, geometry) = match &fill.geometry {
                ShaderFillGeometry::Box => (0..6, FillVertices::None),
                ShaderFillGeometry::Patches => {
                    let ShaderFillPaint::Patches(patches) = &fill.paint else {
                        continue;
                    };
                    (
                        0..patches.vertices(),
                        FillVertices::Patches(patches.count()),
                    )
                }
                ShaderFillGeometry::Lines(_) => {
                    let PreparedFill::Lines {
                        points, lengths, ..
                    } = prepared
                    else {
                        continue;
                    };
                    (0..4, FillVertices::Lines(points, lengths.as_ref()))
                }
                ShaderFillGeometry::Area(_) => {
                    let PreparedFill::Area {
                        points,
                        page,
                        indices,
                        ..
                    } = prepared
                    else {
                        continue;
                    };
                    (indices.clone(), FillVertices::Area(points, page))
                }
                ShaderFillGeometry::Mesh(indices) => {
                    (indices.clone(), FillVertices::Mesh(inputs.gradient_mesh))
                }
                ShaderFillGeometry::TexturedMesh { indices, .. } => {
                    (indices.clone(), FillVertices::Mesh(inputs.textured_mesh))
                }
                ShaderFillGeometry::Tiles(placed) => {
                    let cache = inputs.path_cache;
                    let Some(tiles) =
                        cache.and_then(|cache| cache.placed_tiles(placed.slot, placed.generation))
                    else {
                        continue;
                    };
                    (tiles.drawn.clone(), FillVertices::Tiles(tiles))
                }
            };
            let pipeline = match pipeline_of(pipelines, device, fill, depth_use) {
                Ok(pipeline) => pipeline,
                Err(error) => {
                    tracing::warn!(?error, "a shader fill has no pipeline in this pass");
                    continue;
                }
            };
            if bound_pipeline.as_ref() != Some(pipeline) {
                pass.set_pipeline(pipeline);
                bound_pipeline = Some(pipeline.clone());
            }
            match textures {
                Some(textures) => {
                    if bound_textures != Some(textures) {
                        pass.set_bind_group(1, textures, &[]);
                        bound_textures = Some(textures);
                    }
                }
                None => {
                    // A pipeline without group 1 is a layout barrier for its reuse.
                    bound_textures = None;
                }
            }
            block.bind(2, pass);
            if active_scissor != Some(scissor) {
                pass.set_scissor(scissor);
                active_scissor = Some(scissor);
            }
            if fill.single_coverage == SingleCoverage::Required {
                pass.step_single_coverage(PassDepth::single_coverage(depth_use), *size);
            }
            match geometry {
                FillVertices::None => {
                    bound_sheet = None;
                    pass.draw(drawn, 0..1);
                }
                FillVertices::Patches(count) => {
                    bound_sheet = None;
                    pass.draw(drawn, 0..count);
                }
                FillVertices::Lines(points, lengths) => {
                    points.bind(0..4, 0, pass);
                    if let Some(lengths) = lengths {
                        // Of the two ends of the segment alone.
                        lengths.bind(4..6, 1, pass);
                    }
                    bound_vertices = None;
                    bound_sheet = None;
                    pass.draw(drawn, 0..points.segments);
                }
                FillVertices::Area(points, page) => {
                    // Bound from the first of its points, since WebGL2 has no other first vertex.
                    pass.set_vertex_buffer(0, points.page.slice(points.bytes.clone()));
                    pass.set_index_buffer(page.slice(..), wgpu::IndexFormat::Uint32);
                    bound_vertices = None;
                    bound_sheet = None;
                    pass.draw_indexed(drawn, 0, 0..1);
                }
                FillVertices::Mesh(buffers) => {
                    let buffers =
                        buffers.expect("BUG: a segment with the mesh of a fill uploads it");
                    let bound = fill.geometry.kind().map(BoundVertices::Mesh);
                    if bound_vertices != bound {
                        buffers.bind(pass);
                        bound_vertices = bound;
                    }
                    bound_sheet = None;
                    pass.draw_indexed(drawn, 0, 0..1);
                }
                FillVertices::Tiles(tiles) => {
                    let bound = Some(BoundVertices::Tiles(tiles.pages));
                    if bound_vertices != bound {
                        pass.set_vertex_buffer(0, tiles.vertices.slice(..));
                        pass.set_index_buffer(tiles.indices.slice(..), wgpu::IndexFormat::Uint32);
                        bound_vertices = bound;
                    }
                    let sheet = Some((tile_sheet_family(&fill.paint), tiles.pages));
                    if bound_sheet != sheet {
                        pass.set_bind_group(SHEET_GROUP, tiles.sheet, &[]);
                        bound_sheet = sheet;
                    }
                    pass.draw_indexed(drawn, 0, 0..1);
                }
            }
        }
    }

    /// Draws the fills `range` of `recorded` in passes of their own
    /// ([`FillPass::Own`](crate::record::command_ir::FillPass::Own)), whose clip is bound for
    /// passes over `target`.
    pub(super) fn flush_fills_apart(
        &mut self,
        inputs: &PreparedSegment<'_>,
        range: Range<usize>,
        recorded: &RecordedRun,
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        for index in range {
            let fill = &inputs.segment.shader_fills[index];
            if matches!(inputs.shader_fills[index], PreparedFill::Refused) {
                continue;
            }
            if !keeps_coverage_apart(fill) {
                self.draw_fill_onto(inputs, index, ctx, target, wgpu::LoadOp::Load);
                continue;
            }
            let drawn = DrawRun::ShaderFill(index..index + 1);
            let Some(cropped) = self.crop_of(inputs.segment, &drawn, fill, ctx) else {
                continue;
            };
            self.blend_isolated_fill(inputs, index, recorded, &cropped, ctx, target)?;
        }
        Ok(())
    }

    /// The texels of the attachment `drawn`, the run of `fill` alone, may write; `None` where
    /// there are none.
    fn crop_of(
        &self,
        segment: &DrawSegment,
        drawn: &DrawRun,
        fill: &ShaderFill,
        ctx: &ReplayContext<'_>,
    ) -> Option<CoverageCrop> {
        let mut corners = SmallVec::<[[f32; 2]; 2]>::new();
        let bounded =
            segment.visit_boxes(drawn, Reach::Ink, &mut |[left, top, right, bottom], _| {
                corners.extend([[left, top], [right, bottom]]);
            });
        if bounded.is_none() {
            let (width, height) = ctx.viewport_size;
            let (left, top) = (
                self.attachment_origin.x as f32,
                self.attachment_origin.y as f32,
            );
            corners.clear();
            corners.extend([[left, top], [left + width as f32, top + height as f32]]);
        }
        crop(
            corners.into_iter(),
            ctx.viewport_size,
            ctx.viewport_size,
            fill.scissor,
            self.attachment_origin,
        )
    }

    /// Draws fill `index` over the current attachment in a pass of its own.
    fn draw_fill_onto(
        &self,
        inputs: &PreparedSegment<'_>,
        index: usize,
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
        load: wgpu::LoadOp<wgpu::Color>,
    ) {
        let single_coverage = inputs.segment.shader_fills[index].single_coverage;
        let pass = target.begin_single_sample_pass_with_depth(
            ctx.encoder,
            ctx.resources,
            "Shader Fill",
            load,
            DepthUse::from_present(single_coverage == SingleCoverage::Required),
        );
        self.draw_fill_in(
            inputs,
            index,
            pass,
            ctx.viewport_size,
            ctx.device,
            ctx.pipelines,
        );
    }

    /// Draws fill `index` in `pass`, which has just opened over the current attachment, of
    /// `size` texels.
    fn draw_fill_in(
        &self,
        inputs: &PreparedSegment<'_>,
        index: usize,
        mut pass: crate::device::encoder::CountedPass<'_>,
        size: (u32, u32),
        device: &wgpu::Device,
        pipelines: &mut PipelineSet,
    ) {
        pass.set_viewport(size);
        pass.set_bind_group(0, &self.viewport_bind_group, &[]);
        let mut open = OpenPass {
            pass,
            size,
            device,
            pipelines,
        };
        self.replay_shader_fills(inputs, index..index + 1, &mut open);
    }

    /// Runs `draw` over an attachment that holds `region` of the current one alone, with the
    /// clip of `recorded` bound for the scissor of fill `index`.
    fn over_region<R>(
        &mut self,
        segment: &DrawSegment,
        index: usize,
        recorded: &RecordedRun,
        cropped: &CoverageCrop,
        ctx: &mut ReplayContext<'_>,
        draw: impl FnOnce(&mut Self, &mut ReplayContext<'_>) -> R,
    ) -> Result<R> {
        let region = cropped.region;
        let size = (region.width(), region.height());
        let origin = self
            .attachment_origin
            .offset(i64::from(region.x()), i64::from(region.y()));
        self.over_attachment(origin, size, ctx, |replay, ctx| {
            let run = DrawRun::ShaderFill(index..index + 1);
            let footprint = MaskFootprint::from_run(segment, &run, size, origin);
            replay.viewport_bind_group =
                replay.prepare_run_binding(segment, recorded, footprint, ctx)?;
            Ok(draw(replay, ctx))
        })
    }

    /// Draws fill `index` as its colour and its coverage apart, and blends the two onto
    /// `target`.
    fn blend_isolated_fill(
        &mut self,
        inputs: &PreparedSegment<'_>,
        index: usize,
        recorded: &RecordedRun,
        cropped: &CoverageCrop,
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        let fill = &inputs.segment.shader_fills[index];
        let scratch = PreparedCoverage::prepare(
            ctx.device,
            ctx.resources,
            target,
            cropped.region,
            ctx.encoder,
        )?;
        let drawn = self.over_region(
            inputs.segment,
            index,
            recorded,
            cropped,
            ctx,
            |replay, ctx| {
                let pass = isolation_pass(
                    ctx.encoder,
                    (ctx.device, ctx.resources),
                    &scratch,
                    cropped,
                    TessellatedEdges::Absent,
                    fill.single_coverage,
                );
                let size = ctx.viewport_size;
                replay.draw_fill_in(inputs, index, pass, size, ctx.device, ctx.pipelines);
            },
        );
        drawn?;
        scratch.composite(
            ctx.pipelines.portable_coverage(ctx.device),
            ctx.device,
            ctx.resources,
            ctx.encoder,
            fill.blend,
            cropped.scissor,
        )
    }
}

/// Pipeline-layout family for group 3 (`SHEET_GROUP`) compatibility across tile fills.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TileSheetFamily {
    Image,
    Program,
    Gradient,
}

fn tile_sheet_family(paint: &ShaderFillPaint) -> TileSheetFamily {
    match paint {
        ShaderFillPaint::Image(_) => TileSheetFamily::Image,
        ShaderFillPaint::Program { .. } | ShaderFillPaint::Mask { .. } => TileSheetFamily::Program,
        ShaderFillPaint::Gradient(_) | ShaderFillPaint::Patches(_) | ShaderFillPaint::Pen(_) => {
            TileSheetFamily::Gradient
        }
    }
}

/// The corners of the box `fill` covers and nothing, or, of a shape that has none, where tile space
/// lies in its bounds, and of a vertex mesh how its
/// vertex colours are combined.
fn corners_or_placement(fill: &ShaderFill) -> ([f32; 4], f32) {
    match &fill.geometry {
        ShaderFillGeometry::TexturedMesh { blend, .. } => {
            let combined = VertexBlendFactors::of(*blend);
            (combined.factors, combined.product)
        }
        ShaderFillGeometry::Box
        | ShaderFillGeometry::Mesh(_)
        | ShaderFillGeometry::Patches
        | ShaderFillGeometry::Lines(_)
        | ShaderFillGeometry::Area(_) => (fill.corner_radii, 0.0),
        ShaderFillGeometry::Tiles(placed) => {
            let [x, y] = placed.origin;
            ([placed.unit, x, y, placed.lean.number()], 0.0)
        }
    }
}

/// The block of a fill of `gradient`, whose segment's stops stand after `base_stop` others.
fn prepare_mesh_gradient(
    fill: &ShaderFill,
    gradient: &MeshGradient,
    base_stop: u32,
    ctx: &mut ReplayContext<'_>,
) -> DynamicUniformBinding {
    let [x, y] = fill.translate;
    let [_, _, width, height] = fill.bounds;
    let [box_width, box_height] = gradient.box_size;
    let combined = VertexBlendFactors::of(fill.geometry.vertex_blend());
    let uniforms = MeshGradientUniforms {
        transform: fill.transform,
        placed: [x, y, width, height],
        ramp: [
            gradient.flags,
            gradient.stop_count,
            base_stop + gradient.first_stop,
            0,
        ],
        box_and_opacity: [box_width, box_height, fill.opacity, combined.product],
        geometry: gradient.geometry,
        focal: gradient.focal,
        vertex_factors: combined.factors,
        clip: fill.clip,
    };
    let (_, pipelines) = ctx.pipelines.fragment_programs_on(ctx.device);
    ctx.resources.uniform_pool_mut().alloc_block(
        RingBlock::MeshGradient,
        bytemuck::bytes_of(&uniforms),
        &pipelines.mesh_gradient_block,
    )
}

/// The block of a fill of `patches`, whose segment's stops stand after `base_stop` others.
fn prepare_gradient_patches(
    fill: &ShaderFill,
    patches: &GradientPatches,
    base_stop: u32,
    ctx: &mut ReplayContext<'_>,
) -> DynamicUniformBinding {
    let [x, y] = fill.translate;
    let wide = |[red, green, blue]: [f32; 3]| [red, green, blue, 0.0];
    let uniforms = GradientPatchesUniforms {
        transform: fill.transform,
        placed: [x, y, fill.opacity, patches.facing],
        grid: [
            (base_stop + patches.first_stop) * TEXELS_PER_STOP,
            u32::from(patches.columns),
            patches.steps,
            patches.encoding | (u32::from(patches.rows) << 16),
        ],
        low: wide(patches.low),
        high: wide(patches.high),
        clip: fill.clip,
    };
    let (_, pipelines) = ctx.pipelines.fragment_programs_on(ctx.device);
    ctx.resources.uniform_pool_mut().alloc_block(
        RingBlock::GradientPatches,
        bytemuck::bytes_of(&uniforms),
        &pipelines.gradient_patches_block,
    )
}

/// The block of a fill of lines or of an area by `pen`.
fn prepare_line_mesh(
    fill: &ShaderFill,
    pen: LinePen,
    ctx: &mut ReplayContext<'_>,
) -> DynamicUniformBinding {
    let [x, y] = fill.translate;
    let [left, top, _, _] = fill.bounds;
    let alpha = fill.opacity * pen.share();
    let [red, green, blue] = pen.color().map(|channel| channel * alpha);
    let uniforms = LineMeshUniforms {
        transform: fill.transform,
        placed: [x, y, left, top],
        color: [red, green, blue, alpha],
        half_width: pen.half_width(),
        pattern: pen.pattern(),
        clip: fill.clip,
    };
    let (_, pipelines) = ctx.pipelines.fragment_programs_on(ctx.device);
    ctx.resources.uniform_pool_mut().alloc_block(
        RingBlock::LineMesh,
        bytemuck::bytes_of(&uniforms),
        &pipelines.line_mesh_block,
    )
}

/// The image of `shader` on the device, under `key`; `None` where it cannot be one texture there,
/// which the frame's end reports.
///
/// # Errors
/// [`Error::PreparedResourceLimit`] where the memory ledger's hard limit refuses it.
fn load_shader_image(
    shader: &ImageShader,
    key: &TextureKey,
    ctx: &mut ReplayContext<'_>,
) -> Result<Option<ShaderImage>> {
    let (cache, ledger) = ctx.resources.texture_cache_and_memory_mut();
    match cache.load_admitted(key.clone(), ledger) {
        Ok(entry) => Ok(Some(ShaderImage {
            view: entry.view.clone(),
            range: entry.range.clone(),
            read: TiledRead::of(shader, entry),
            sides: [entry.view.texture().width(), entry.view.texture().height()],
            generation: entry.generation,
        })),
        // The cache warned once when it stored the refusal.
        Err(TextureLoadError::Refused(_)) => {
            tracing::warn!("image shader draw refused: image could not be loaded");
            Ok(None)
        }
        Err(TextureLoadError::HardLimit {
            resource,
            requested,
            limit,
        }) => Err(Error::PreparedResourceLimit {
            resource,
            requested,
            limit,
        }),
        // The image has no texels to sample. Reported when the frame is finished.
        Err(error) => {
            tracing::warn!(?error, "image shader draw refused: image unavailable");
            cache.note_unsampled(WholeImageReader::ImageShader, error);
            Ok(None)
        }
    }
}
