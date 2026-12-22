//! A path's drop shadow as a chain of the frame's `RenderGraph` (ADR-0428,
//! ADR-0429).
//!
//! The silhouette's triangles are drawn into an `R8Unorm` coverage mask, a
//! horizontal and a vertical pass of a normalized Gaussian blur it, the second
//! into a premultiplied white tile, and the tile is composited tinted by the
//! shadow's colour at the shadow's offset, under the clip and scissor the
//! shadow was recorded with. The mask, the first blur and the tile are
//! transients of the frame graph, which the lowering declared before replay:
//! they alias with every other offscreen stage of the frame.
//!
//! The tile covers the shadow's visible part padded by the blur's reach, so
//! every tap of a visible pixel reads inside it and a texel past it is zero.
//! A blur wider than [`MAX_SIGMA_TEXELS`](crate::record::stage_geometry::MAX_SIGMA_TEXELS) texels runs at a coarser texel (a
//! whole number of device pixels per texel), which keeps the taps per pixel
//! bounded; the composite samples the tile bilinearly back to device pixels.

use bytemuck::{Pod, Zeroable};

use super::{GpuReplay, ReplayContext, composite::GroupCompositeSpec};
use crate::{
    device::RenderTarget,
    error::{Error, Result},
    graph::frame::COVERAGE_FORMAT,
    record::command_ir::PathShadowOp,
};

pub(crate) use crate::record::stage_geometry::ShadowTile;

/// `MaskUniforms` of `path_shadow.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MaskUniforms {
    origin: [f32; 2],
    ndc_scale: [f32; 2],
}

/// `BlurUniforms` of `path_shadow.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BlurUniforms {
    step: [i32; 2],
    radius: i32,
    inv_two_sigma_sq: f32,
    blur_style: u32,
    _pad: [u32; 3],
}

const _: () = assert!(std::mem::size_of::<MaskUniforms>() == 16);
const _: () = assert!(std::mem::size_of::<BlurUniforms>() == 32);

/// The three pipelines of a path shadow for one tile format.
#[derive(Clone)]
pub(crate) struct PathShadowPipeline {
    /// The silhouette's triangles into the `R8Unorm` mask.
    mask: wgpu::RenderPipeline,
    /// One blur pass from coverage into coverage.
    blur_coverage: wgpu::RenderPipeline,
    /// One blur pass from coverage into the premultiplied tile.
    blur_tile: wgpu::RenderPipeline,
    mask_layout: wgpu::BindGroupLayout,
    blur_layout: wgpu::BindGroupLayout,
}

impl PathShadowPipeline {
    /// Builds the mask and both blur pipelines, the last writing `tile_format`.
    pub(crate) fn new(
        gpu: crate::device::pipeline_device::PipelineDevice<'_>,
        tile_format: wgpu::TextureFormat,
    ) -> Self {
        let device = gpu.device();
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
        let mask_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Path Shadow Mask Bind Group Layout"),
            entries: &[uniform(
                2,
                wgpu::ShaderStages::VERTEX,
                std::mem::size_of::<MaskUniforms>(),
            )],
        });
        let blur_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Path Shadow Blur Bind Group Layout"),
            entries: &[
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
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Path Shadow Shader"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(
                crate::shaders::PATH_SHADOW,
            )),
        });
        let layout_of = |layout: &wgpu::BindGroupLayout| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Path Shadow Pipeline Layout"),
                bind_group_layouts: &[Some(layout)],
                immediate_size: 0,
            })
        };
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
                     layout: &wgpu::PipelineLayout,
                     vertex: (&'static str, &[Option<wgpu::VertexBufferLayout<'_>>]),
                     fragment: &'static str,
                     format: wgpu::TextureFormat| {
            gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vertex.0),
                    buffers: vertex.1,
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        Self {
            mask: build(
                "Path Shadow Mask Pipeline",
                &mask_pipeline_layout,
                ("vs_mask", &vertex_buffers),
                "fs_mask",
                COVERAGE_FORMAT,
            ),
            blur_coverage: build(
                "Path Shadow Blur Coverage Pipeline",
                &blur_pipeline_layout,
                ("vs_fullscreen", &[]),
                "fs_blur",
                COVERAGE_FORMAT,
            ),
            blur_tile: build(
                "Path Shadow Blur Tile Pipeline",
                &blur_pipeline_layout,
                ("vs_fullscreen", &[]),
                "fs_blur",
                tile_format,
            ),
            mask_layout,
            blur_layout,
        }
    }
}

/// The uniforms of the pass along `axis` (0 across, 1 down).
fn shadow_blur_uniforms(
    tile: &ShadowTile,
    axis: usize,
    style: flui_painting::paint::BlurStyle,
) -> BlurUniforms {
    let blur_style = match style {
        flui_painting::paint::BlurStyle::Normal => 0,
        flui_painting::paint::BlurStyle::Solid => 1,
        flui_painting::paint::BlurStyle::Outer => 2,
        flui_painting::paint::BlurStyle::Inner => 3,
    };
    let sigma = tile.sigma_texels[axis];
    BlurUniforms {
        step: if axis == 0 { [1, 0] } else { [0, 1] },
        radius: tile.radius[axis],
        inv_two_sigma_sq: 1.0 / (2.0 * sigma * sigma),
        blur_style,
        _pad: [0; 3],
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
        let Some((tile, [mask, across, down])) = ctx
            .replay_resources
            .frame_graph()
            .path_shadow(op.stage, (self.attachment_origin, ctx.viewport_size))
        else {
            return Ok(());
        };
        let (columns, rows) = tile.extent;
        if self.filter_attachment_depth != 0 {
            // The coverage pair and the tile.
            ctx.resources.admit_foreground_target((columns, rows), 3)?;
            let taps = tile
                .radius
                .iter()
                .map(|radius| 2 * radius.unsigned_abs() as usize + 1)
                .sum::<usize>()
                + 1;
            let work = (columns as usize)
                .checked_mul(rows as usize)
                .and_then(|texels| texels.checked_mul(taps))
                .ok_or(Error::PreparedResourceOverflow)?;
            ctx.resources.admit_effect_work(work)?;
            ctx.resources
                .reserve_prepared(crate::device::domain::PreparedCost::objects(5))?;
        }

        let ReplayContext {
            device,
            pipelines,
            resources,
            replay_resources,
            encoder,
            ..
        } = &mut *ctx;
        let device = *device;
        let pipeline = pipelines.path_shadow(device).clone();
        let (vertex_buffer, index_buffer) = {
            let (vertices, indices) = resources
                .buffer_pool_mut()
                .acquire_vertex_and_index_buffers_with_belt(
                    device,
                    encoder.untallied(),
                    "Path Shadow Vertex Buffer",
                    bytemuck::cast_slice(&op.vertices),
                    "Path Shadow Index Buffer",
                    bytemuck::cast_slice(&op.indices),
                );
            (vertices.clone(), indices.clone())
        };
        let frame = replay_resources.frame_graph();
        let (uniform_pool, profiler) = resources.pools_mut();
        let mask = (frame.target(mask), "Path Shadow Mask Pass");
        let across = (frame.target(across), "Path Shadow Blur Across Pass");
        let down = (frame.target(down), "Path Shadow Blur Down Pass");

        let index_count = op.indices.len() as u32;
        let span = [
            tile.texel[0] * f64::from(columns),
            tile.texel[1] * f64::from(rows),
        ];
        for (index, (pass_target, label)) in [&mask, &across, &down].into_iter().enumerate() {
            let (bind_group, render_pipeline) = if index == 0 {
                let uniform = uniform_pool.alloc(bytemuck::bytes_of(&MaskUniforms {
                    origin: tile.origin.map(|value| value as f32),
                    ndc_scale: span.map(|value| (2.0 / value) as f32),
                }));
                encoder.count_bind_group_creations(1);
                let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Path Shadow Mask Bind Group"),
                    layout: &pipeline.mask_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 2,
                        resource: uniform.as_binding_resource(),
                    }],
                });
                (bind_group, &pipeline.mask)
            } else {
                let (source, axis, style, render_pipeline) = if index == 1 {
                    (
                        &mask.0.view,
                        0,
                        flui_painting::paint::BlurStyle::Normal,
                        &pipeline.blur_coverage,
                    )
                } else {
                    (&across.0.view, 1, op.blur_style, &pipeline.blur_tile)
                };
                let uniform = uniform_pool.alloc(bytemuck::bytes_of(&shadow_blur_uniforms(
                    &tile, axis, style,
                )));
                encoder.count_bind_group_creations(1);
                let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Path Shadow Blur Bind Group"),
                    layout: &pipeline.blur_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: uniform.as_binding_resource(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(source),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::TextureView(&mask.0.view),
                        },
                    ],
                });
                (bind_group, render_pipeline)
            };
            let timestamp_writes = profiler.pass_writes(label);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &pass_target.view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: pass_target.ops,
                })],
                depth_stencil_attachment: None,
                timestamp_writes,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(render_pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            if index == 0 {
                pass.set_vertex_buffer(0, vertex_buffer.slice(..));
                pass.set_index_buffer(index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..index_count, 0, 0..1);
            } else {
                pass.draw(0..3, 0..1);
            }
        }

        let [red, green, blue, alpha] = op.color;
        self.composite_group_texture_mapped(
            &down.0.view,
            GroupCompositeSpec {
                bounds: tile.output,
                uv: tile.uv,
                foreground_sampling: wgpu::FilterMode::Linear,
                opacity: alpha,
                tint: [red, green, blue],
                mode: op.blend_mode,
                clip: op.clip.as_ref(),
                attachment_to_root: op.attachment_to_root,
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
    use super::ShadowTile;
    use crate::record::stage_geometry::MAX_SIGMA_TEXELS;
    use flui_foundation::geometry::Rect;

    const VISIBLE: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 200.0, 200.0);

    /// The tile pads the visible shadow by the blur's reach on every side,
    /// shows the silhouette's side of it at the offset, and runs at one
    /// device pixel per texel while sigma fits [`MAX_SIGMA_TEXELS`].
    #[test]
    fn a_tile_pads_the_visible_shadow_by_the_blur_reach() {
        let silhouette = Rect::from_ltrb(50.0, 60.0, 90.0, 100.0);
        let tile = ShadowTile::plan(silhouette, [4.0, 4.0], [0.0, 2.0], VISIBLE, 8192)
            .expect("a visible shadow has a tile");
        // reach = ceil(3 * 4) + 1 = 13
        assert_eq!(tile.output, Rect::from_ltrb(37.0, 49.0, 103.0, 115.0));
        assert_eq!(tile.origin, [24.0, 34.0]);
        assert_eq!(tile.texel, [1.0, 1.0]);
        assert_eq!(tile.extent, (92, 92));
        assert_eq!(tile.radius, [12, 12]);
        assert_eq!(tile.sigma_texels, [4.0, 4.0]);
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
        let tile = ShadowTile::plan(silhouette, [2.0, 2.0], [0.0, 0.0], VISIBLE, 8192)
            .expect("the right part shows");
        assert_eq!(tile.output.left(), 0.0);
        assert_eq!(tile.origin[0], -7.0);

        let outside = Rect::from_ltrb(300.0, 300.0, 340.0, 340.0);
        assert_eq!(
            ShadowTile::plan(outside, [2.0, 2.0], [0.0, 1.0], VISIBLE, 8192),
            None
        );
        for sigma in [[f32::NAN, 2.0], [2.0, f32::NAN], [0.0, 2.0], [2.0, 0.0]] {
            assert_eq!(
                ShadowTile::plan(silhouette, sigma, [0.0, 0.0], VISIBLE, 8192),
                None,
                "{sigma:?}"
            );
        }
        assert_eq!(
            ShadowTile::plan(silhouette, [2.0, 2.0], [f32::INFINITY, 0.0], VISIBLE, 8192),
            None
        );
    }

    /// Each axis pads by its own reach and blurs at its own sigma and texel:
    /// a blur wide across and narrow down coarsens only the texel across.
    #[test]
    fn each_axis_takes_its_own_sigma() {
        let silhouette = Rect::from_ltrb(50.0, 60.0, 90.0, 100.0);
        let tile = ShadowTile::plan(silhouette, [40.0, 2.0], [0.0, 0.0], VISIBLE, 8192)
            .expect("a visible shadow has a tile");
        // reach across = ceil(3 * 40) + 1 = 121, down = ceil(3 * 2) + 1 = 7
        assert_eq!(tile.output, Rect::from_ltrb(0.0, 53.0, 200.0, 107.0));
        assert_eq!(tile.texel, [5.0, 1.0]);
        assert_eq!(tile.sigma_texels, [MAX_SIGMA_TEXELS, 2.0]);
        assert_eq!(tile.radius, [24, 6]);
        // The padded source is 442 x 68 device pixels: 89 texels of 5 across.
        assert_eq!(tile.origin, [-121.0, 46.0]);
        assert_eq!(tile.extent, (89, 68));
    }

    /// A wide blur runs at a coarser texel so a pass takes at most
    /// `6 * MAX_SIGMA_TEXELS + 1` taps, and a tile larger than the device's
    /// texture limit coarsens until it fits.
    #[test]
    fn a_wide_blur_or_a_large_tile_coarsens_the_texel() {
        let silhouette = Rect::from_ltrb(50.0, 50.0, 150.0, 150.0);
        let tile = ShadowTile::plan(silhouette, [40.0, 40.0], [0.0, 20.0], VISIBLE, 8192)
            .expect("a visible shadow has a tile");
        assert_eq!(tile.texel, [5.0, 5.0]);
        assert_eq!(tile.sigma_texels, [MAX_SIGMA_TEXELS; 2]);
        assert_eq!(tile.radius, [24, 24]);

        let tile = ShadowTile::plan(silhouette, [1.0, 1.0], [0.0, 0.0], VISIBLE, 64)
            .expect("a visible shadow has a tile");
        assert!(tile.extent.0 <= 64 && tile.extent.1 <= 64, "{tile:?}");
        assert!(tile.texel[0] > 1.0 && tile.texel[1] > 1.0, "{tile:?}");
    }
}
