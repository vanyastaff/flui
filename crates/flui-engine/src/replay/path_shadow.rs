//! The drop shadows of paths as a chain of the frame's `RenderGraph` (ADR-0428,
//! ADR-0429).
//!
//! The silhouettes are drawn into an `R8Unorm` coverage mask, two passes of a
//! normalized Gaussian blur it (`BlurPass::pair`), the first along a device axis
//! and the second along the other or, where the blur leans, along a line across
//! both, into a premultiplied white tile, and a quad shows the tile tinted by the
//! shadow's colour at the shadow's offset, under the clip and scissor the shadow
//! was recorded with: one of the segment around it, or a composite of its own. The
//! tiles of the shadows one segment shows lie side by side in a sheet and take
//! the three passes together ([`shadow_sheet`](crate::record::shadow_sheet)). The mask, the first
//! blur and the white sheet are transients of the frame graph, which the lowering
//! declared before replay: they alias with every other offscreen stage of the
//! frame.
//!
//! A tile covers the shadow's visible part padded by the blur's reach, so
//! every tap of a visible pixel reads inside it and a texel past it is zero.
//! A blur wider than [`MAX_SIGMA_TEXELS`](crate::record::stage_geometry::MAX_SIGMA_TEXELS) texels runs at a coarser texel (a
//! whole number of device pixels per texel), which keeps the taps per pixel
//! bounded; the quad samples the tile bilinearly back to device pixels.

use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use flui_painting::paint::BlurStyle;

use super::{GpuReplay, ReplayContext, composite::GroupCompositeSpec};
use crate::{
    device::{
        RenderTarget,
        encoder::{CountedPass, FrameEncoder},
        pipeline_descriptor::{PipelineDescriptor, Stage},
        pipeline_device::PipelineDevice,
        pipeline_table::{GroupLayout, PipelineLayout},
        shader::Shader,
    },
    error::{Error, Result},
    graph::{
        FrameGraph, PassTarget,
        frame::{COVERAGE_FORMAT, ShadowSheet},
    },
    pixel_space::TexelRect,
    record::{
        command_ir::{DrawItem, PathShadowOp, Silhouette},
        path_cache::PathCache,
        path_tiles::TileVertex,
        shadow_sheet::SheetTile,
        stage_geometry::{BlurPass, ShadowTile},
        vertex::Vertex,
    },
    resources::GpuResources,
};

/// Where a silhouette lies in the mask of a sheet: the instance both mask shaders read.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct MaskPlace {
    /// `[xx, xy, yx, yy]`: the texels a unit of the silhouette's space takes along x and then
    /// along y.
    linear: [f32; 4],
    /// The texel that space starts at.
    origin: [f32; 2],
    /// 2 / the sheet's extent in texels.
    ndc_scale: [f32; 2],
}

impl MaskPlace {
    /// `silhouette` in `placed`, a tile of a sheet of `size`.
    fn new(silhouette: &Silhouette, placed: &SheetTile, size: (u32, u32)) -> Self {
        let (linear, start) = match silhouette {
            Silhouette::Tiles { place, .. } => (place.linear, place.origin),
            Silhouette::Triangles { .. } => ([1.0, 0.0, 0.0, 1.0], [0.0; 2]),
        };
        let [xx, xy, yx, yy] = linear;
        let ShadowTile { origin, texel, .. } = placed.tile;
        let [across, down] = texel;
        let first =
            |axis: usize| (start[axis] - origin[axis]) / texel[axis] + f64::from(placed.at[axis]);
        Self {
            linear: [xx / across, xy / down, yx / across, yy / down].map(|part| part as f32),
            origin: [first(0) as f32, first(1) as f32],
            ndc_scale: [2.0 / size.0 as f32, 2.0 / size.1 as f32],
        }
    }

    const ATTRIBUTES: [wgpu::VertexAttribute; 3] =
        wgpu::vertex_attr_array![5 => Float32x4, 6 => Float32x2, 7 => Float32x2];
}

/// One blur pass over a tile: the instance `vs_blur` of `path_shadow.wgsl` reads.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct BlurTile {
    /// The first texel of the tile and its extent.
    tile: [i32; 4],
    step: [f32; 2],
    radius: i32,
    blur_style: i32,
    inv_two_sigma_sq: f32,
}

impl BlurTile {
    /// `pass` over `placed`, whose result is combined with the silhouette as `style`.
    fn new(placed: &SheetTile, pass: BlurPass, style: BlurStyle) -> Self {
        let blur_style = match style {
            BlurStyle::Normal => 0,
            BlurStyle::Solid => 1,
            BlurStyle::Outer => 2,
            BlurStyle::Inner => 3,
        };
        // A pass that has nothing left to blur keeps its centre tap alone.
        let sigma = pass.sigma.max(1.0e-3);
        let ([left, top], (width, height)) = (placed.at, placed.tile.extent);
        Self {
            tile: [left, top, width, height].map(u32::cast_signed),
            step: pass.step,
            radius: pass.radius,
            blur_style,
            inv_two_sigma_sq: 1.0 / (2.0 * sigma * sigma),
        }
    }

    const ATTRIBUTES: [wgpu::VertexAttribute; 4] =
        wgpu::vertex_attr_array![0 => Sint32x4, 1 => Float32x2, 2 => Sint32x2, 3 => Float32];
}

const _: () = assert!(size_of::<MaskPlace>() == 32);
const _: () = assert!(size_of::<BlurTile>() == 36);

/// The instances of the sheets being drawn. Empty between draws.
#[derive(Default)]
pub(super) struct ShadowInstances {
    masks: Vec<MaskPlace>,
    blurs: Vec<BlurTile>,
    /// The meshes of the silhouettes no tiles draw, in the order of the tiles.
    meshes: Vec<(wgpu::Buffer, wgpu::Buffer)>,
}

impl ShadowInstances {
    #[cfg(all(test, feature = "testing"))]
    pub(super) fn capacity(&self) -> usize {
        self.masks.capacity() + self.blurs.capacity() + self.meshes.capacity()
    }
}

/// The four pipelines of a path shadow for one tile format.
#[derive(Clone)]
pub(crate) struct PathShadowPipeline {
    /// The tiles of a silhouette into the `R8Unorm` mask.
    mask_tiles: wgpu::RenderPipeline,
    /// The triangles of a silhouette into the `R8Unorm` mask.
    mask: wgpu::RenderPipeline,
    /// One blur pass from coverage into coverage.
    blur_coverage: wgpu::RenderPipeline,
    /// One blur pass from coverage into the premultiplied tile.
    blur_tile: wgpu::RenderPipeline,
    blur_layout: GroupLayout,
}

impl PathShadowPipeline {
    /// Builds the masks and both blur pipelines, the last writing `tile_format`; `sheet` is the
    /// layout of the pieces the tiles of a path read.
    pub(crate) fn new(
        gpu: PipelineDevice<'_>,
        tile_format: wgpu::TextureFormat,
        sheet: &GroupLayout,
    ) -> Self {
        let coverage = |binding: u32, visibility: wgpu::ShaderStages| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let blur_layout = gpu.bind_group_layout(
            "Path Shadow Blur Bind Group Layout",
            &[
                // The vertex stage asks its size, which the target shares.
                coverage(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
                coverage(1, wgpu::ShaderStages::FRAGMENT),
            ],
        );
        let shader = gpu.shader("Path Shadow Shader", crate::shaders::PATH_SHADOW);
        let tile_shader = gpu.shader(
            "Path Shadow Tiles Shader",
            crate::shaders::PATH_SHADOW_TILES,
        );
        let tile_mask_pipeline_layout =
            gpu.pipeline_layout("Path Shadow Tile Mask Pipeline Layout", &[Some(sheet)]);
        let mask_pipeline_layout = gpu.pipeline_layout("Path Shadow Mask Pipeline Layout", &[]);
        let blur_pipeline_layout =
            gpu.pipeline_layout("Path Shadow Blur Pipeline Layout", &[Some(&blur_layout)]);
        let places = wgpu::VertexBufferLayout {
            array_stride: size_of::<MaskPlace>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &MaskPlace::ATTRIBUTES,
        };
        let triangles = wgpu::VertexBufferLayout {
            array_stride: size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: std::mem::offset_of!(Vertex, position) as u64,
                shader_location: 0,
            }],
        };
        let blurs = [Some(wgpu::VertexBufferLayout {
            array_stride: size_of::<BlurTile>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &BlurTile::ATTRIBUTES,
        })];
        let build = |label: &'static str,
                     layout: &PipelineLayout,
                     shader: &Shader,
                     vertex: (&'static str, &[Option<wgpu::VertexBufferLayout<'_>>]),
                     fragment: &'static str,
                     format: wgpu::TextureFormat| {
            gpu.render_pipeline(
                layout,
                &PipelineDescriptor {
                    label,
                    vertex: Stage::new(shader, vertex.0),
                    buffers: vertex.1,
                    fragment: Some((
                        Stage::new(shader, fragment),
                        &[Some(wgpu::ColorTargetState {
                            format,
                            blend: Some(wgpu::BlendState::REPLACE),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    )),
                    primitive: wgpu::PrimitiveState::default(),
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                },
            )
        };
        Self {
            mask_tiles: build(
                "Path Shadow Tile Mask Pipeline",
                &tile_mask_pipeline_layout,
                &tile_shader,
                (
                    "vs_mask_tiles",
                    &[Some(TileVertex::layout()), Some(places.clone())],
                ),
                "fs_mask_tiles",
                COVERAGE_FORMAT,
            ),
            mask: build(
                "Path Shadow Mask Pipeline",
                &mask_pipeline_layout,
                &shader,
                ("vs_mask", &[Some(triangles), Some(places)]),
                "fs_mask",
                COVERAGE_FORMAT,
            ),
            blur_coverage: build(
                "Path Shadow Blur Coverage Pipeline",
                &blur_pipeline_layout,
                &shader,
                ("vs_blur", &blurs),
                "fs_blur",
                COVERAGE_FORMAT,
            ),
            blur_tile: build(
                "Path Shadow Blur Tile Pipeline",
                &blur_pipeline_layout,
                &shader,
                ("vs_blur", &blurs),
                "fs_blur",
                tile_format,
            ),
            blur_layout,
        }
    }
}

/// Admits the passes of `sheet` over `tiles`, those that lie in it: its three targets, the coverage
/// pair and the white one, and the taps of its passes.
fn admit_sheet<'a>(
    sheet: &ShadowSheet,
    tiles: impl Iterator<Item = &'a SheetTile>,
    resources: &mut GpuResources,
) -> Result<()> {
    resources.admit_foreground_target(sheet.size, 3)?;
    for SheetTile { tile, .. } in tiles {
        let (columns, rows) = tile.extent;
        let taps = tile.passes.map(BlurPass::taps).iter().sum::<usize>() + 1;
        let work = (columns as usize)
            .checked_mul(rows as usize)
            .and_then(|texels| texels.checked_mul(taps))
            .ok_or(Error::PreparedResourceOverflow)?;
        resources.admit_effect_work(work)?;
    }
    Ok(())
}

/// What the passes of path shadows are encoded with.
struct ShadowPasses<'a> {
    device: &'a wgpu::Device,
    encoder: &'a mut FrameEncoder,
    resources: &'a mut GpuResources,
    graph: &'a FrameGraph,
    /// Holds the tiles of the silhouettes.
    path_cache: Option<&'a PathCache>,
    pipeline: &'a PathShadowPipeline,
}

impl ShadowPasses<'_> {
    /// Blurs `source` into `target` as the `tiles` of `instances`, [`BlurTile`]s, say, with `pipeline`, which writes that
    /// target's format. `mask` holds the silhouettes a style combines the blur with.
    fn blur(
        &mut self,
        (label, target): (&'static str, &PassTarget),
        pipeline: &wgpu::RenderPipeline,
        (source, mask): (&PassTarget, &PassTarget),
        (instances, tiles): (&wgpu::Buffer, Range<u32>),
    ) {
        self.encoder.count_bind_group_creations(1);
        let entry = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Path Shadow Blur Bind Group"),
            layout: &self.pipeline.blur_layout,
            entries: &[entry(0, &source.view), entry(1, &mask.view)],
        });
        let mut pass = begin(self.encoder, label, target);
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.set_vertex_buffer(0, instances.slice(..));
        pass.draw(0..6, tiles);
    }
    /// Draws the tiles `of_sheet` answers, which lie in `sheet`.
    fn draw_sheet<'t, Tiles: Iterator<Item = &'t SheetTile>>(
        &mut self,
        sheet: &ShadowSheet,
        items: &[DrawItem],
        of_sheet: impl Fn() -> Tiles,
        instances: &mut ShadowInstances,
    ) {
        let ShadowInstances {
            masks,
            blurs,
            meshes,
        } = instances;
        masks.clear();
        blurs.clear();
        meshes.clear();
        for placed in of_sheet() {
            let op = cast_by(items, placed);
            masks.push(MaskPlace::new(&op.silhouette, placed, sheet.size));
            blurs.push(BlurTile::new(
                placed,
                placed.tile.passes[0],
                BlurStyle::Normal,
            ));
            if let Silhouette::Triangles { vertices, indices } = &op.silhouette {
                let (vertices, indices) = self
                    .resources
                    .buffer_pool_mut()
                    .acquire_vertex_and_index_buffers_with_belt(
                        self.device,
                        self.encoder.untallied(),
                        "Path Shadow Vertex Buffer",
                        bytemuck::cast_slice(vertices),
                        "Path Shadow Index Buffer",
                        bytemuck::cast_slice(indices),
                    );
                meshes.push((vertices.clone(), indices.clone()));
            }
        }
        blurs.extend(of_sheet().map(|placed| {
            let style = cast_by(items, placed).blur_style;
            BlurTile::new(placed, placed.tile.passes[1], style)
        }));
        let mut upload = |label, bytes: &[u8]| {
            let pool = self.resources.buffer_pool_mut();
            let encoder = self.encoder.untallied();
            pool.acquire_vertex_buffer_with_belt(self.device, encoder, label, bytes)
                .clone()
        };
        let places = upload("Path Shadow Mask Places", bytemuck::cast_slice(masks));
        let passes = upload("Path Shadow Blur Tiles", bytemuck::cast_slice(blurs));

        let [mask, blurred, shadow] = sheet.steps.map(|step| self.graph.target(step));
        {
            let mut pass = begin(self.encoder, "Path Shadow Mask Pass", &mask);
            pass.set_vertex_buffer(1, places.slice(..));
            let mut meshes = meshes.drain(..);
            // The pages of path tiles bound, `None` while a mesh is.
            let mut bound = None;
            for (place, placed) in (0_u32..).zip(of_sheet()) {
                let ([left, top], (width, height)) = (placed.at, placed.tile.extent);
                if let Some(rect) = TexelRect::try_new(left, top, width, height) {
                    pass.set_scissor(rect);
                }
                match &cast_by(items, placed).silhouette {
                    Silhouette::Tiles {
                        slot, generation, ..
                    } => {
                        // The path cache keeps what the frame draws, as for the fills drawn from it.
                        let Some(tiles) = (self.path_cache)
                            .and_then(|cache| cache.placed_tiles(*slot, *generation))
                        else {
                            continue;
                        };
                        if bound.is_none() {
                            pass.set_pipeline(&self.pipeline.mask_tiles);
                        }
                        if bound != Some(tiles.pages) {
                            pass.set_bind_group(0, tiles.sheet, &[]);
                            pass.set_vertex_buffer(0, tiles.vertices.slice(..));
                            pass.set_index_buffer(
                                tiles.indices.slice(..),
                                wgpu::IndexFormat::Uint32,
                            );
                            bound = Some(tiles.pages);
                        }
                        pass.draw_indexed(tiles.drawn, 0, place..place + 1);
                    }
                    Silhouette::Triangles { indices, .. } => {
                        let Some((vertex_buffer, index_buffer)) = meshes.next() else {
                            continue;
                        };
                        pass.set_pipeline(&self.pipeline.mask);
                        pass.set_vertex_buffer(0, vertex_buffer.slice(..));
                        pass.set_index_buffer(index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(0..indices.len() as u32, 0, place..place + 1);
                        bound = None;
                    }
                }
            }
        }
        let count = masks.len() as u32;
        self.blur(
            ("Path Shadow First Blur Pass", &blurred),
            &self.pipeline.blur_coverage,
            (&mask, &mask),
            (&passes, 0..count),
        );
        self.blur(
            ("Path Shadow Second Blur Pass", &shadow),
            &self.pipeline.blur_tile,
            (&blurred, &mask),
            (&passes, count..2 * count),
        );
    }
}

fn begin<'e>(
    encoder: &'e mut FrameEncoder,
    label: &'static str,
    target: &PassTarget,
) -> CountedPass<'e> {
    encoder.begin_named_pass(
        label,
        &wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.view,
                resolve_target: None,
                depth_slice: None,
                ops: target.ops,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        },
    )
}

/// The path shadow `placed` is of, among the `items` from the first of its plan on.
fn cast_by<'a>(items: &'a [DrawItem], placed: &SheetTile) -> &'a PathShadowOp {
    match &items[placed.item as usize] {
        DrawItem::PathShadow(op) => op,
        _ => panic!("BUG: a tile is of a path shadow"),
    }
}

impl GpuReplay {
    /// Replays the shadow `op`, the first of `items`, and those of `items` that share its passes: the
    /// masks and blurs of their tiles, into the textures the frame graph bound to the op's stage, and
    /// the tinted composite onto `target`, unless a segment shows it. One whose passes an earlier shadow
    /// drew has its failure to report alone.
    pub(super) fn replay_path_shadows(
        &mut self,
        op: &PathShadowOp,
        items: &[DrawItem],
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        if let Some(error) = op.record_error.clone() {
            return Err(error.into_error());
        }
        if op
            .shown_as
            .is_some_and(|shown| shown.content != shown.sheet)
        {
            return Ok(());
        }
        let mut instances = std::mem::take(&mut self.shadow_instances);
        let drawn = self.draw_shadow_sheets(op, items, &mut instances, ctx);
        instances.masks.clear();
        instances.blurs.clear();
        self.shadow_instances = instances;
        drawn?;

        if op.shown_as.is_some() {
            return Ok(());
        }
        let graph = ctx.replay_resources.frame_graph();
        let attachment = (self.attachment_origin, ctx.viewport_size);
        let (&[placed], &[sheet]) = graph.path_shadows(op.stage, attachment) else {
            return Ok(());
        };
        let shadow = graph.target(sheet.steps[2]);
        let holds = placed.shown_as(&placed.tile, sheet.size);
        let [red, green, blue, alpha] = op.color;
        self.composite_group_texture(
            &shadow.view,
            GroupCompositeSpec {
                bounds: placed.tile.output,
                uv: holds.uv(placed.tile.output),
                foreground_sampling: if holds.is_reduced() {
                    wgpu::FilterMode::Linear
                } else {
                    wgpu::FilterMode::Nearest
                },
                opacity: alpha,
                tint: [red, green, blue],
                mode: op.blend_mode,
                clip: op.clip.as_ref(),
                scissor: op.scissor,
                foreground_is_coverage: true,
                never_clamps: false,
            },
            ctx,
            target,
        )
    }

    /// Draws the tiles of the shadows lowered with `op`, the first of `items`.
    fn draw_shadow_sheets(
        &self,
        op: &PathShadowOp,
        items: &[DrawItem],
        instances: &mut ShadowInstances,
        ctx: &mut ReplayContext<'_>,
    ) -> Result<()> {
        let attachment = (self.attachment_origin, ctx.viewport_size);
        if (ctx
            .replay_resources
            .frame_graph()
            .path_shadows(op.stage, attachment)
            .1)
            .is_empty()
        {
            // None of them shows: no pipeline is built for it.
            return Ok(());
        }
        let pipeline = ctx.pipelines.path_shadow(ctx.device).clone();
        let ReplayContext {
            device,
            encoder,
            resources,
            replay_resources,
            path_cache,
            ..
        } = ctx.reborrow();
        let graph = replay_resources.frame_graph();
        let (tiles, sheets) = graph.path_shadows(op.stage, attachment);
        let mut passes = ShadowPasses {
            device,
            encoder,
            resources,
            graph,
            path_cache,
            pipeline: &pipeline,
        };
        for (number, sheet) in (0_u32..).zip(sheets) {
            let of_sheet = || tiles.iter().filter(move |tile| tile.sheet == number);
            if self.filter_attachment_depth != 0 {
                admit_sheet(sheet, of_sheet(), passes.resources)?;
            }
            // Two buffers of instances and two groups.
            (passes.resources).reserve_prepared(crate::device::domain::PreparedCost::objects(4))?;
            passes.draw_sheet(sheet, items, of_sheet, instances);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{BlurPass, SheetTile};
    use crate::record::stage_geometry::{MAX_LINE_SIGMA_TEXELS, MAX_SIGMA_TEXELS, ShadowTile};
    use flui_foundation::geometry::{Matrix4, Rect};
    use flui_painting::paint::{DeviceKernel, FilterLength, ImageFilter};

    const VISIBLE: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 200.0, 200.0);

    /// The part of a sheet of its own `tile` shows.
    fn uv_of(tile: &ShadowTile) -> [f32; 4] {
        SheetTile::new(*tile, 0)
            .shown_as(tile, tile.extent)
            .uv(tile.output)
    }

    /// A Gaussian of `sigma` device pixels along x and y.
    fn on_device(sigma: [f64; 2]) -> DeviceKernel {
        carried(sigma, &Matrix4::IDENTITY)
    }

    /// What `map` makes of a Gaussian of `sigma` along x and y.
    fn carried(sigma: [f64; 2], map: &Matrix4) -> DeviceKernel {
        ImageFilter::device_sigma(sigma.map(FilterLength::new), map)
    }

    /// The tile of a shadow that shows whole holds what the blur reaches and no more, shows the
    /// silhouette's side of it at the offset, and runs at one device pixel per texel while sigma fits
    /// [`MAX_SIGMA_TEXELS`].
    #[test]
    fn a_tile_holds_what_the_blur_reaches() {
        let silhouette = Rect::from_ltrb(50.0, 60.0, 90.0, 100.0);
        let tile = ShadowTile::plan(silhouette, on_device([4.0, 4.0]), [0.0, 2.0], VISIBLE, 8192)
            .expect("a visible shadow has a tile");
        // reach = ceil(3 * 4) + 1 = 13
        assert_eq!(tile.output, Rect::from_ltrb(37.0, 49.0, 103.0, 115.0));
        assert_eq!(tile.origin, [37.0, 47.0]);
        assert_eq!(tile.texel, [1.0, 1.0]);
        assert_eq!(tile.extent, (66, 66));
        assert_eq!(
            tile.passes,
            [
                BlurPass {
                    step: [1.0, 0.0],
                    sigma: 4.0,
                    radius: 12,
                },
                BlurPass {
                    step: [0.0, 1.0],
                    sigma: 4.0,
                    radius: 12,
                },
            ]
        );
        assert_eq!(uv_of(&tile), [0.0, 0.0, 1.0, 1.0]);
    }

    /// A shadow cut by the visible rectangle composites only what shows, and
    /// one that falls wholly outside it, or has a non-finite input, has no
    /// tile.
    #[test]
    fn a_tile_covers_only_what_shows() {
        let silhouette = Rect::from_ltrb(-50.0, 10.0, 20.0, 40.0);
        let tile = ShadowTile::plan(silhouette, on_device([2.0, 2.0]), [0.0, 0.0], VISIBLE, 8192)
            .expect("the right part shows");
        assert_eq!(tile.output.left(), 0.0);
        assert_eq!(tile.origin[0], -7.0);

        let outside = Rect::from_ltrb(300.0, 300.0, 340.0, 340.0);
        assert_eq!(
            ShadowTile::plan(outside, on_device([2.0, 2.0]), [0.0, 1.0], VISIBLE, 8192),
            None
        );
        for blur in [
            carried([2.0; 2], &Matrix4::scaling(f64::MAX, 1.0, 1.0)),
            carried([2.0; 2], &Matrix4::scaling(1.0, f64::MAX, 1.0)),
            on_device([0.0, 2.0]),
            on_device([2.0, 0.0]),
        ] {
            assert_eq!(
                ShadowTile::plan(silhouette, blur, [0.0, 0.0], VISIBLE, 8192),
                None,
                "{blur:?}"
            );
        }
        assert_eq!(
            ShadowTile::plan(
                silhouette,
                on_device([2.0, 2.0]),
                [f32::INFINITY, 0.0],
                VISIBLE,
                8192
            ),
            None
        );
    }

    /// Each axis pads by its own reach and blurs at its own sigma and texel:
    /// a blur wide across and narrow down coarsens only the texel across.
    #[test]
    fn each_axis_takes_its_own_sigma() {
        let silhouette = Rect::from_ltrb(50.0, 60.0, 90.0, 100.0);
        let tile = ShadowTile::plan(
            silhouette,
            on_device([40.0, 2.0]),
            [0.0, 0.0],
            VISIBLE,
            8192,
        )
        .expect("a visible shadow has a tile");
        // reach across = ceil(3 * 40) + 1 = 121, down = ceil(3 * 2) + 1 = 7
        assert_eq!(tile.output, Rect::from_ltrb(0.0, 53.0, 200.0, 107.0));
        assert_eq!(tile.texel, [5.0, 1.0]);
        assert_eq!(tile.passes.map(|pass| pass.sigma), [MAX_SIGMA_TEXELS, 2.0]);
        assert_eq!(tile.passes.map(|pass| pass.radius), [24, 6]);
        // What the blur reaches, and a texel of 5 more across: 292 x 54 device pixels.
        assert_eq!(tile.origin, [-76.0, 53.0]);
        assert_eq!(tile.extent, (59, 54));
    }

    /// Two passes hold the covariance of a blur the map turned or sheared: the squares of what
    /// each blurs along x and along y, and their product, add up to the stated ones. The line
    /// takes the axis of the larger deviation, so its taps lie at most a texel apart along both.
    #[test]
    fn two_passes_hold_the_covariance_of_a_leaning_blur() {
        let silhouette = Rect::from_ltrb(50.0, 60.0, 90.0, 100.0);
        let sheared = Matrix4::skew_2d(0.6, 0.0);
        let turned = Matrix4::rotation_z(0.6) * Matrix4::scaling(2.0, 0.5, 1.0);
        let across = Matrix4::rotation_z(-0.6) * Matrix4::scaling(0.5, 2.0, 1.0);
        let wide = Matrix4::skew_2d(1.4, 0.0) * Matrix4::scaling(6.0, 3.0, 1.0);
        for (map, line_along, pixels) in [
            (sheared, 0, true),
            (turned, 0, true),
            (across, 1, true),
            (wide, 0, false),
        ] {
            let blur = carried([3.0; 2], &map);
            let [x, y] = blur.lengths();
            let tile = ShadowTile::plan(silhouette, blur, [0.0, 0.0], VISIBLE, 8192)
                .expect("a visible shadow has a tile");
            assert_eq!(
                tile.texel == [1.0; 2],
                pixels,
                "precondition: {:?}",
                tile.texel
            );
            assert!(
                pixels || tile.texel[0] != tile.texel[1],
                "precondition: {:?}",
                tile.texel
            );
            let sum = |a: usize, b: usize| {
                tile.passes
                    .iter()
                    .map(|pass| {
                        f64::from(pass.sigma).powi(2)
                            * (f64::from(pass.step[a]) * tile.texel[a])
                            * (f64::from(pass.step[b]) * tile.texel[b])
                    })
                    .sum::<f64>()
            };
            let stated = [x * x, y * y, blur.correlation() * x * y];
            let held = [sum(0, 0), sum(1, 1), sum(0, 1)];
            for (held, stated) in held.into_iter().zip(stated) {
                assert!(
                    (held - stated).abs() < 1.0e-4 * stated.abs().max(1.0),
                    "{held} for {stated} of {blur:?}"
                );
            }
            let line = tile.passes[1];
            assert_eq!(line.step[line_along], 1.0, "{line:?}");
            assert!(line.step[1 - line_along].abs() <= 1.0, "{line:?}");
            assert!(
                stated[2].abs() > 1.0,
                "precondition: the blur leans, {stated:?}"
            );
        }
    }

    /// A leaning blur's texel is fine enough for its shorter way across the line: a blur of 34
    /// pixels along both axes that is five across its line takes texels of two pixels, where the
    /// same deviations upright take five.
    #[test]
    fn a_leaning_blur_takes_the_texel_of_its_shorter_way() {
        let silhouette = Rect::from_ltrb(50.0, 60.0, 90.0, 100.0);
        let turned =
            Matrix4::rotation_z(std::f64::consts::FRAC_PI_4) * Matrix4::scaling(2.0, 0.2, 1.0);
        let leaning = carried([24.0; 2], &turned);
        for (blur, texel) in [(leaning, 2.0), (on_device(leaning.lengths()), 5.0)] {
            let tile = ShadowTile::plan(silhouette, blur, [0.0, 0.0], VISIBLE, 8192)
                .expect("a visible shadow has a tile");
            assert_eq!(tile.texel, [texel; 2], "{blur:?}");
            for pass in tile.passes {
                assert!(f64::from(pass.sigma) <= MAX_LINE_SIGMA_TEXELS, "{pass:?}");
            }
        }
    }

    /// The tile lies on the pixels it is composited to, whatever part of a pixel the shadow is
    /// moved by: a pixel's centre reads a texel's, so the composite blurs nothing, and nothing
    /// is drawn past the reach of the blur.
    #[test]
    fn a_tile_lies_on_the_pixels_of_its_target() {
        let silhouette = Rect::from_ltrb(50.25, 60.4, 90.1, 100.51);
        let offset = [0.3_f32, 0.05];
        let tile = ShadowTile::plan(silhouette, on_device([0.1, 0.1]), offset, VISIBLE, 8192)
            .expect("a visible shadow has a tile");
        let extent = [f64::from(tile.extent.0), f64::from(tile.extent.1)];
        for (axis, output) in [tile.output.left(), tile.output.top()]
            .into_iter()
            .enumerate()
        {
            let first = output - f64::from(uv_of(&tile)[axis]) * extent[axis];
            assert!(
                (first - first.round()).abs() < 1.0e-4,
                "{first} of {tile:?}"
            );
            let moved = tile.origin[axis] + f64::from(offset[axis]);
            assert!(
                (moved - first).abs() < 1.0e-4,
                "{moved} for {first} of {tile:?}"
            );
        }
    }

    /// A wide blur runs at a coarser texel so a pass takes at most
    /// `6 * MAX_SIGMA_TEXELS + 1` taps, and a tile larger than the device's
    /// texture limit coarsens until it fits.
    #[test]
    fn a_wide_blur_or_a_large_tile_coarsens_the_texel() {
        let silhouette = Rect::from_ltrb(50.0, 50.0, 150.0, 150.0);
        let tile = ShadowTile::plan(
            silhouette,
            on_device([40.0, 40.0]),
            [0.0, 20.0],
            VISIBLE,
            8192,
        )
        .expect("a visible shadow has a tile");
        assert_eq!(tile.texel, [5.0, 5.0]);
        assert_eq!(tile.passes.map(|pass| pass.sigma), [MAX_SIGMA_TEXELS; 2]);
        assert_eq!(tile.passes.map(|pass| pass.radius), [24, 24]);

        let tile = ShadowTile::plan(silhouette, on_device([1.0, 1.0]), [0.0, 0.0], VISIBLE, 64)
            .expect("a visible shadow has a tile");
        assert!(tile.extent.0 <= 64 && tile.extent.1 <= 64, "{tile:?}");
        assert!(tile.texel[0] > 1.0 && tile.texel[1] > 1.0, "{tile:?}");
    }

    /// A tile only the device's limit makes coarse ends a texel past what the blur reaches too, so its
    /// last pixel is read from no other tile of the sheet.
    #[test]
    fn a_tile_the_device_makes_coarse_ends_a_texel_later() {
        let silhouette = Rect::from_ltrb(50.0, -200.0, 90.0, 2016.0);
        let visible = Rect::from_ltrb(0.0, 0.0, 200.0, 3000.0);
        let tile = ShadowTile::plan(silhouette, on_device([8.0, 8.0]), [0.0, 0.0], visible, 2048)
            .expect("a visible shadow has a tile");
        assert_eq!((tile.texel, tile.output.bottom()), ([1.0, 2.0], 2041.0));
        let end = tile.corner[1] + f64::from(tile.extent.1) * tile.texel[1];
        assert!(end >= tile.output.bottom() + tile.texel[1], "{tile:?}");
    }
}
