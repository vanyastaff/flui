//! A path's drop shadow as a chain of the frame's `RenderGraph` (ADR-0428,
//! ADR-0429).
//!
//! The silhouette's triangles are drawn into an `R8Unorm` coverage mask, two
//! passes of a normalized Gaussian blur it (`BlurPass::pair`), the first along a
//! device axis and the second along the other or, where the blur leans, along a
//! line across both, into a premultiplied white tile, and the tile is composited
//! tinted by the shadow's colour at the shadow's offset, under the clip and scissor
//! the shadow was recorded with. The mask, the first blur and the tile are
//! transients of the frame graph, which the lowering declared before replay:
//! they alias with every other offscreen stage of the frame.
//!
//! The tile covers the shadow's visible part padded by the blur's reach, so
//! every tap of a visible pixel reads inside it and a texel past it is zero.
//! A blur wider than [`MAX_SIGMA_TEXELS`](crate::record::stage_geometry::MAX_SIGMA_TEXELS) texels runs at a coarser texel (a
//! whole number of device pixels per texel), which keeps the taps per pixel
//! bounded; the composite samples the tile bilinearly back to device pixels.

use std::ops::Range;

use bytemuck::{Pod, Zeroable};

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
    graph::frame::{COVERAGE_FORMAT, PassTarget},
    record::{
        command_ir::{PathShadowOp, Silhouette, TilePlacement},
        path_tiles::{TileVertex, pages::PlacedTiles},
        stage_geometry::{BlurPass, ShadowTile},
    },
    resources::{GpuResources, uniform_pool::UniformPool},
};

/// `MaskUniforms` of `path_shadow.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MaskUniforms {
    origin: [f32; 2],
    ndc_scale: [f32; 2],
}

impl MaskUniforms {
    /// Device pixels in the mask of `tile`.
    fn new(tile: &ShadowTile) -> Self {
        let (columns, rows) = tile.extent;
        let [across, down] = tile.texel;
        let span = [across * f64::from(columns), down * f64::from(rows)];
        Self {
            origin: tile.origin.map(|value| value as f32),
            ndc_scale: span.map(|value| (2.0 / value) as f32),
        }
    }
}

/// `TileMaskUniforms` of `path_shadow_tiles.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TileMaskUniforms {
    linear: [f32; 4],
    origin: [f32; 2],
    ndc_scale: [f32; 2],
}

impl TileMaskUniforms {
    /// The path placed by `place` on the device, in the texels of `tile`.
    fn new(place: &TilePlacement, tile: &ShadowTile) -> Self {
        let [xx, xy, yx, yy] = place.linear;
        let [across, down] = tile.texel;
        let origin =
            [0, 1].map(|axis| ((place.origin[axis] - tile.origin[axis]) / tile.texel[axis]) as f32);
        let (columns, rows) = tile.extent;
        Self {
            linear: [xx / across, xy / down, yx / across, yy / down].map(|part| part as f32),
            origin,
            ndc_scale: [2.0 / columns as f32, 2.0 / rows as f32],
        }
    }
}

/// `BlurUniforms` of `path_shadow.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BlurUniforms {
    step: [f32; 2],
    radius: i32,
    inv_two_sigma_sq: f32,
    blur_style: u32,
    _pad: [u32; 3],
}

const _: () = assert!(std::mem::size_of::<MaskUniforms>() == 16);
const _: () = assert!(std::mem::size_of::<TileMaskUniforms>() == 32);
const _: () = assert!(std::mem::size_of::<BlurUniforms>() == 32);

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
    tile_mask_layout: GroupLayout,
    mask_layout: GroupLayout,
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
        let uniform = |binding: u32, visibility: wgpu::ShaderStages, size: usize| {
            wgpu::BindGroupLayoutEntry {
                binding,
                visibility,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(size as u64),
                },
                count: None,
            }
        };
        let tile_mask_layout = gpu.bind_group_layout(
            "Path Shadow Tile Mask Bind Group Layout",
            &[uniform(
                0,
                wgpu::ShaderStages::VERTEX,
                std::mem::size_of::<TileMaskUniforms>(),
            )],
        );
        let mask_layout = gpu.bind_group_layout(
            "Path Shadow Mask Bind Group Layout",
            &[uniform(
                2,
                wgpu::ShaderStages::VERTEX,
                std::mem::size_of::<MaskUniforms>(),
            )],
        );
        let blur_layout = gpu.bind_group_layout(
            "Path Shadow Blur Bind Group Layout",
            &[
                uniform(
                    0,
                    wgpu::ShaderStages::FRAGMENT,
                    std::mem::size_of::<BlurUniforms>(),
                ),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        );
        let shader = gpu.shader("Path Shadow Shader", crate::shaders::PATH_SHADOW);
        let tile_shader = gpu.shader(
            "Path Shadow Tiles Shader",
            crate::shaders::PATH_SHADOW_TILES,
        );
        let layout_of = |layout: &GroupLayout| {
            gpu.pipeline_layout("Path Shadow Pipeline Layout", &[Some(layout)])
        };
        let tile_mask_pipeline_layout = gpu.pipeline_layout(
            "Path Shadow Tile Mask Pipeline Layout",
            &[Some(&tile_mask_layout), Some(sheet)],
        );
        let mask_pipeline_layout = layout_of(&mask_layout);
        let blur_pipeline_layout = layout_of(&blur_layout);
        let vertex_buffers = [Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<crate::record::vertex::Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: std::mem::offset_of!(crate::record::vertex::Vertex, position) as u64,
                shader_location: 0,
            }],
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
                ("vs_mask_tiles", &[Some(TileVertex::layout())]),
                "fs_mask_tiles",
                COVERAGE_FORMAT,
            ),
            mask: build(
                "Path Shadow Mask Pipeline",
                &mask_pipeline_layout,
                &shader,
                ("vs_mask", &vertex_buffers),
                "fs_mask",
                COVERAGE_FORMAT,
            ),
            blur_coverage: build(
                "Path Shadow Blur Coverage Pipeline",
                &blur_pipeline_layout,
                &shader,
                ("vs_fullscreen", &[]),
                "fs_blur",
                COVERAGE_FORMAT,
            ),
            blur_tile: build(
                "Path Shadow Blur Tile Pipeline",
                &blur_pipeline_layout,
                &shader,
                ("vs_fullscreen", &[]),
                "fs_blur",
                tile_format,
            ),
            tile_mask_layout,
            mask_layout,
            blur_layout,
        }
    }
}

/// The uniforms of `pass`, whose result is combined with the silhouette as `style`.
fn shadow_blur_uniforms(pass: BlurPass, style: flui_painting::paint::BlurStyle) -> BlurUniforms {
    let blur_style = match style {
        flui_painting::paint::BlurStyle::Normal => 0,
        flui_painting::paint::BlurStyle::Solid => 1,
        flui_painting::paint::BlurStyle::Outer => 2,
        flui_painting::paint::BlurStyle::Inner => 3,
    };
    // A pass that has nothing left to blur keeps its centre tap alone.
    let sigma = pass.sigma.max(1.0e-3);
    BlurUniforms {
        step: pass.step,
        radius: pass.radius,
        inv_two_sigma_sq: 1.0 / (2.0 * sigma * sigma),
        blur_style,
        _pad: [0; 3],
    }
}

/// What the mask pass of a path shadow binds and draws.
enum MaskDraw<'a> {
    Tiles(PlacedTiles<'a>, TileMaskUniforms),
    Triangles {
        vertices: wgpu::Buffer,
        indices: wgpu::Buffer,
        drawn: Range<u32>,
        uniforms: MaskUniforms,
    },
}

/// Admits a shadow over `tile`: its three targets, the coverage pair and the
/// tile, and the taps of its passes.
fn admit_shadow(tile: &ShadowTile, resources: &mut GpuResources) -> Result<()> {
    let (columns, rows) = tile.extent;
    resources.admit_foreground_target((columns, rows), 3)?;
    let taps = tile.passes.map(BlurPass::taps).iter().sum::<usize>() + 1;
    let work = (columns as usize)
        .checked_mul(rows as usize)
        .and_then(|texels| texels.checked_mul(taps))
        .ok_or(Error::PreparedResourceOverflow)?;
    resources.admit_effect_work(work)
}

/// The passes of a path shadow, encoded one after another.
struct ShadowPasses<'a> {
    device: &'a wgpu::Device,
    encoder: &'a mut FrameEncoder,
    uniforms: &'a mut UniformPool,
    pipeline: &'a PathShadowPipeline,
}

impl ShadowPasses<'_> {
    /// Draws the silhouette's coverage into `target`.
    fn mask(&mut self, target: &PassTarget, draw: &MaskDraw<'_>) {
        let (layout, binding, uniform, pipeline) = match draw {
            MaskDraw::Tiles(_, uniforms) => (
                &self.pipeline.tile_mask_layout,
                0,
                self.uniforms.alloc(bytemuck::bytes_of(uniforms)),
                &self.pipeline.mask_tiles,
            ),
            MaskDraw::Triangles { uniforms, .. } => (
                &self.pipeline.mask_layout,
                2,
                self.uniforms.alloc(bytemuck::bytes_of(uniforms)),
                &self.pipeline.mask,
            ),
        };
        self.encoder.count_bind_group_creations(1);
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Path Shadow Mask Bind Group"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding,
                resource: uniform.as_binding_resource(),
            }],
        });
        let mut pass = self.begin("Path Shadow Mask Pass", target, pipeline, &bind_group);
        let (vertices, indices, drawn) = match draw {
            MaskDraw::Tiles(tiles, _) => {
                pass.set_bind_group(1, tiles.sheet, &[]);
                (tiles.vertices, tiles.indices, &tiles.drawn)
            }
            MaskDraw::Triangles {
                vertices,
                indices,
                drawn,
                ..
            } => (vertices, indices, drawn),
        };
        pass.set_vertex_buffer(0, vertices.slice(..));
        pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(drawn.clone(), 0, 0..1);
    }

    /// Blurs `source` into `target` as `blur` says, with `pipeline`, which writes that
    /// target's format. `mask` is the silhouette a style combines the blur with.
    fn blur(
        &mut self,
        (label, target): (&'static str, &PassTarget),
        pipeline: &wgpu::RenderPipeline,
        (source, mask): (&PassTarget, &PassTarget),
        blur: BlurUniforms,
    ) {
        let uniform = self.uniforms.alloc(bytemuck::bytes_of(&blur));
        self.encoder.count_bind_group_creations(1);
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Path Shadow Blur Bind Group"),
            layout: &self.pipeline.blur_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_binding_resource(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&source.view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&mask.view),
                },
            ],
        });
        self.begin(label, target, pipeline, &bind_group)
            .draw(0..3, 0..1);
    }

    /// A pass into `target` that draws with `pipeline` and `bind_group`.
    fn begin(
        &mut self,
        label: &'static str,
        target: &PassTarget,
        pipeline: &wgpu::RenderPipeline,
        bind_group: &wgpu::BindGroup,
    ) -> CountedPass<'_> {
        let mut pass = self.encoder.begin_named_pass(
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
        );
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, bind_group, &[]);
        pass
    }
}

impl GpuReplay {
    /// Replay a [`crate::record::command_ir::DrawItem::PathShadow`] onto
    /// `target`: mask, two blur passes and the tinted composite, into the
    /// textures the frame graph bound to the op's stage.
    pub(crate) fn render_path_shadow(
        &mut self,
        op: &PathShadowOp,
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        if let Some(error) = op.record_error.clone() {
            return Err(error.into_error());
        }
        let Some((tile, steps)) = ctx
            .replay_resources
            .frame_graph()
            .path_shadow(op.stage, (self.attachment_origin, ctx.viewport_size))
        else {
            return Ok(());
        };
        if self.filter_attachment_depth != 0 {
            admit_shadow(&tile, ctx.resources)?;
        }
        // Three buffers of uniforms and three groups, which bind seven resources.
        ctx.resources
            .reserve_prepared(crate::device::domain::PreparedCost::objects(5))?;

        let device = ctx.device;
        let pipeline = ctx.pipelines.path_shadow(device).clone();
        let mask_draw = match &op.silhouette {
            Silhouette::Tiles {
                slot,
                generation,
                place,
            } => {
                // The path cache keeps what the frame draws, as for the fills drawn from it.
                let placed =
                    (ctx.path_cache).and_then(|cache| cache.placed_tiles(*slot, *generation));
                let Some(tiles) = placed else {
                    return Ok(());
                };
                MaskDraw::Tiles(tiles, TileMaskUniforms::new(place, &tile))
            }
            Silhouette::Triangles { vertices, indices } => {
                let (vertex_buffer, index_buffer) = ctx
                    .resources
                    .buffer_pool_mut()
                    .acquire_vertex_and_index_buffers_with_belt(
                        device,
                        ctx.encoder.untallied(),
                        "Path Shadow Vertex Buffer",
                        bytemuck::cast_slice(vertices),
                        "Path Shadow Index Buffer",
                        bytemuck::cast_slice(indices),
                    );
                MaskDraw::Triangles {
                    vertices: vertex_buffer.clone(),
                    indices: index_buffer.clone(),
                    drawn: 0..indices.len() as u32,
                    uniforms: MaskUniforms::new(&tile),
                }
            }
        };
        let frame = ctx.replay_resources.frame_graph();
        let [mask, blurred, shadow] = steps.map(|step| frame.target(step));
        let [first, second] = tile.passes;
        let mut passes = ShadowPasses {
            device,
            encoder: &mut *ctx.encoder,
            uniforms: ctx.resources.uniform_pool_mut(),
            pipeline: &pipeline,
        };
        passes.mask(&mask, &mask_draw);
        passes.blur(
            ("Path Shadow First Blur Pass", &blurred),
            &pipeline.blur_coverage,
            (&mask, &mask),
            shadow_blur_uniforms(first, flui_painting::paint::BlurStyle::Normal),
        );
        passes.blur(
            ("Path Shadow Second Blur Pass", &shadow),
            &pipeline.blur_tile,
            (&blurred, &mask),
            shadow_blur_uniforms(second, op.blur_style),
        );

        let [red, green, blue, alpha] = op.color;
        self.composite_group_texture(
            &shadow.view,
            GroupCompositeSpec {
                bounds: tile.output,
                uv: tile.uv,
                foreground_sampling: wgpu::FilterMode::Linear,
                opacity: alpha,
                tint: [red, green, blue],
                mode: op.blend_mode,
                clip: op.clip.as_ref(),
                scissor: op.scissor,
                foreground_is_coverage: true,
            },
            ctx,
            target,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::BlurPass;
    use crate::record::stage_geometry::{MAX_LINE_SIGMA_TEXELS, MAX_SIGMA_TEXELS, ShadowTile};
    use flui_foundation::geometry::{Matrix4, Rect};
    use flui_painting::paint::{DeviceKernel, FilterLength, ImageFilter};

    const VISIBLE: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 200.0, 200.0);

    /// A Gaussian of `sigma` device pixels along x and y.
    fn on_device(sigma: [f64; 2]) -> DeviceKernel {
        carried(sigma, &Matrix4::IDENTITY)
    }

    /// What `map` makes of a Gaussian of `sigma` along x and y.
    fn carried(sigma: [f64; 2], map: &Matrix4) -> DeviceKernel {
        ImageFilter::device_sigma(sigma.map(FilterLength::new), map)
    }

    /// The tile pads the visible shadow by the blur's reach on every side,
    /// shows the silhouette's side of it at the offset, and runs at one
    /// device pixel per texel while sigma fits [`MAX_SIGMA_TEXELS`].
    #[test]
    fn a_tile_pads_the_visible_shadow_by_the_blur_reach() {
        let silhouette = Rect::from_ltrb(50.0, 60.0, 90.0, 100.0);
        let tile = ShadowTile::plan(silhouette, on_device([4.0, 4.0]), [0.0, 2.0], VISIBLE, 8192)
            .expect("a visible shadow has a tile");
        // reach = ceil(3 * 4) + 1 = 13
        assert_eq!(tile.output, Rect::from_ltrb(37.0, 49.0, 103.0, 115.0));
        assert_eq!(tile.origin, [24.0, 34.0]);
        assert_eq!(tile.texel, [1.0, 1.0]);
        assert_eq!(tile.extent, (92, 92));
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
        let source_left = (37.0 - 24.0) / 92.0;
        let source_top = (47.0 - 34.0) / 92.0;
        assert_eq!(
            tile.uv,
            [
                source_left as f32,
                source_top as f32,
                ((103.0 - 24.0) / 92.0) as f32,
                ((113.0 - 34.0) / 92.0) as f32
            ]
        );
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
        // The padded source is 442 x 68 device pixels: 89 texels of 5 across.
        assert_eq!(tile.origin, [-121.0, 46.0]);
        assert_eq!(tile.extent, (89, 68));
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
            let first = output - f64::from(tile.uv[axis]) * extent[axis];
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
}
