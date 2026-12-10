//! A path's drop shadow as one `RenderGraph` chain (ADR-0428).
//!
//! The silhouette's triangles are drawn into an `R8Unorm` coverage mask, a
//! horizontal and a vertical pass of a normalized Gaussian blur it, the second
//! into a premultiplied white tile, and the tile is composited tinted by the
//! shadow's colour at the shadow's offset, under the clip and scissor the
//! shadow was recorded with. The mask and the first blur are transients of
//! the graph, so their textures come from the layer pool and alias; the tile
//! is the graph's export, which the composite reads and returns.
//!
//! The tile covers the shadow's visible part padded by the blur's reach, so
//! every tap of a visible pixel reads inside it and a texel past it is zero.
//! A blur wider than [`MAX_SIGMA_TEXELS`] texels runs at a coarser texel (a
//! whole number of device pixels per texel), which keeps the taps per pixel
//! bounded; the composite samples the tile bilinearly back to device pixels.

use bytemuck::{Pod, Zeroable};
use flui_foundation::geometry::Rect;

use super::{GpuReplay, ReplayContext, composite::GroupCompositeSpec};
use crate::{
    error::{Error, Result},
    frame::RenderTarget,
    graph::{PassKind, TransientTextureDesc},
    record::command_ir::PathShadowOp,
};

/// The widest Gaussian a blur pass runs at one device pixel per texel, in
/// texels: 49 taps per pass.
pub(crate) const MAX_SIGMA_TEXELS: f32 = 8.0;

/// The coverage mask and the first blur pass's format.
const COVERAGE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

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
}

const _: () = assert!(std::mem::size_of::<MaskUniforms>() == 16);
const _: () = assert!(std::mem::size_of::<BlurUniforms>() == 16);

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
        gpu: crate::pipelines::PipelineDevice<'_>,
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

/// Where a path shadow's passes run and where its tile lands, in device pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ShadowTile {
    /// The tile's top-left corner.
    pub(crate) origin: [f64; 2],
    /// Device pixels per texel, a whole number of at least one.
    pub(crate) texel: f64,
    /// The tile's size in texels.
    pub(crate) extent: (u32, u32),
    /// The part of the target the composite writes.
    pub(crate) output: Rect<f64>,
    /// The part of the tile shown at `output`, `[u0, v0, u1, v1]`.
    pub(crate) uv: [f32; 4],
    /// The Gaussian's standard deviation in texels.
    pub(crate) sigma_texels: f32,
    /// Taps on each side of a blur pass's centre texel.
    pub(crate) radius: i32,
}

impl ShadowTile {
    /// The tile of a silhouette bounded by `silhouette`, blurred by `sigma`
    /// and moved by `offset`, of which `visible` shows; `None` when no pixel
    /// of it is visible or an input is not finite. No side of the tile
    /// exceeds `max_extent` texels.
    pub(crate) fn plan(
        silhouette: Rect<f64>,
        sigma: f32,
        offset: [f32; 2],
        visible: Rect<f64>,
        max_extent: u32,
    ) -> Option<Self> {
        let sigma = f64::from(sigma);
        let [dx, dy] = offset.map(f64::from);
        if !(sigma.is_finite()
            && sigma > 0.0
            && dx.is_finite()
            && dy.is_finite()
            && silhouette.is_finite()
            && visible.is_finite())
        {
            return None;
        }
        // Three sigma and the pixel a tap's centre may straddle.
        let reach = (3.0 * sigma).ceil() + 1.0;
        let moved = |rect: Rect<f64>, x: f64, y: f64| {
            Rect::from_ltrb(
                rect.left() + x,
                rect.top() + y,
                rect.right() + x,
                rect.bottom() + y,
            )
        };
        let output = moved(silhouette, dx, dy)
            .expand(reach)
            .intersect(&visible)
            .filter(|rect| rect.width() > 0.0 && rect.height() > 0.0)?;
        let source = moved(output, -dx, -dy);
        let padded = source.expand(reach);
        let left = padded.left().floor();
        let top = padded.top().floor();
        let width = padded.right().ceil() - left;
        let height = padded.bottom().ceil() - top;
        let limit = f64::from(max_extent.max(1));
        let texel = (sigma / f64::from(MAX_SIGMA_TEXELS))
            .ceil()
            .max((width / limit).ceil())
            .max((height / limit).ceil())
            .max(1.0);
        let columns = (width / texel).ceil().clamp(1.0, limit);
        let rows = (height / texel).ceil().clamp(1.0, limit);
        let (span_x, span_y) = (columns * texel, rows * texel);
        let sigma_texels = sigma / texel;
        Some(Self {
            origin: [left, top],
            texel,
            extent: (columns as u32, rows as u32),
            output,
            uv: [
                ((source.left() - left) / span_x) as f32,
                ((source.top() - top) / span_y) as f32,
                ((source.right() - left) / span_x) as f32,
                ((source.bottom() - top) / span_y) as f32,
            ],
            sigma_texels: sigma_texels as f32,
            radius: ((3.0 * sigma_texels).ceil() as i32).max(1),
        })
    }

    fn blur(&self, step: [i32; 2]) -> BlurUniforms {
        BlurUniforms {
            step,
            radius: self.radius,
            inv_two_sigma_sq: 1.0 / (2.0 * self.sigma_texels * self.sigma_texels),
        }
    }
}

impl GpuReplay {
    /// Replay a [`crate::record::command_ir::DrawItem::PathShadow`] onto
    /// `target`: mask, two blur passes and the tinted composite.
    pub(crate) fn render_path_shadow(
        &mut self,
        op: &PathShadowOp,
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        if let Some(error) = op.record_error.clone() {
            return Err(error.into_error());
        }
        let (width, height) = ctx.viewport_size;
        let origin = self.attachment_origin;
        let attachment = Rect::from_xywh(
            origin.x as f64,
            origin.y as f64,
            f64::from(width),
            f64::from(height),
        );
        let visible = match op.scissor {
            Some(scissor) => match attachment.intersect(&scissor.bounds()) {
                Some(visible) => visible,
                None => return Ok(()),
            },
            None => attachment,
        };
        let max_extent = ctx.device.limits().max_texture_dimension_2d;
        let Some(tile) =
            ShadowTile::plan(op.device_bounds, op.sigma, op.offset, visible, max_extent)
        else {
            return Ok(());
        };
        let (columns, rows) = tile.extent;
        let tile_format = ctx.surface_format;
        if self.filter_attachment_depth != 0 {
            ctx.resources
                .admit_foreground_target((columns, rows), COVERAGE_FORMAT, 2)?;
            ctx.resources
                .admit_foreground_target((columns, rows), tile_format, 1)?;
            let taps = (2 * tile.radius.unsigned_abs() as usize + 1) * 2 + 1;
            let work = (columns as usize)
                .checked_mul(rows as usize)
                .and_then(|texels| texels.checked_mul(taps))
                .ok_or(Error::PreparedResourceOverflow)?;
            ctx.resources.admit_effect_work(work)?;
            ctx.resources
                .reserve_prepared(crate::device::domain::PreparedCost {
                    gpu_bytes: 3 * std::mem::size_of::<BlurUniforms>(),
                    cpu_bytes: 3 * std::mem::size_of::<wgpu::BindGroup>(),
                    objects: 5,
                })?;
        }

        let ReplayContext {
            device,
            pipelines,
            resources,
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
        let tile_texture = resources
            .layer_texture_pool_mut()
            .acquire(columns, rows, tile_format);

        let (graph, transients, pool, uniform_pool, profiler) =
            resources.filter_execution_parts_mut();
        graph.reset();
        let coverage = TransientTextureDesc {
            width: columns,
            height: rows,
            format: COVERAGE_FORMAT,
            sample_count: 1,
        };
        let mask = graph.create_transient("Path Shadow Mask", coverage);
        let across = graph.create_transient("Path Shadow Blur Across", coverage);
        let tile_handle = graph.import_texture("Path Shadow Tile", true);
        let mask_pass = graph.add_pass("Path Shadow Mask Pass", PassKind::Render2d, |pass| {
            pass.write_color(mask, Some(wgpu::Color::TRANSPARENT));
        });
        let across_pass =
            graph.add_pass("Path Shadow Blur Across Pass", PassKind::Filter, |pass| {
                pass.read(mask)
                    .write_color(across, Some(wgpu::Color::TRANSPARENT));
            });
        graph.add_pass("Path Shadow Blur Down Pass", PassKind::Filter, |pass| {
            pass.read(across)
                .write_color(tile_handle, Some(wgpu::Color::TRANSPARENT));
        });
        let _ = graph
            .compile()
            .expect("BUG: the path shadow's three-pass RenderGraph is acyclic");
        let (nodes, schedule) = graph.textures_and_schedule();
        transients.materialize(nodes, schedule, pool);
        let transient = |handle| {
            transients
                .get(handle)
                .expect("BUG: a materialized path shadow transient resolves")
                .view()
        };

        let index_count = op.indices.len() as u32;
        let span = [
            tile.texel * f64::from(columns),
            tile.texel * f64::from(rows),
        ];
        for compiled in &schedule.passes {
            let attachment = &compiled.color_attachments[0];
            let ops = wgpu::Operations {
                load: attachment.load,
                store: attachment.store,
            };
            let (destination, bind_group, render_pipeline) = if compiled.id == mask_pass {
                let uniform = uniform_pool.alloc(bytemuck::bytes_of(&MaskUniforms {
                    origin: tile.origin.map(|value| value as f32),
                    ndc_scale: span.map(|value| (2.0 / value) as f32),
                }));
                let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Path Shadow Mask Bind Group"),
                    layout: &pipeline.mask_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 2,
                        resource: uniform.as_binding_resource(),
                    }],
                });
                (transient(mask), bind_group, &pipeline.mask)
            } else {
                let (source, destination, step, render_pipeline) = if compiled.id == across_pass {
                    (mask, transient(across), [1, 0], &pipeline.blur_coverage)
                } else {
                    (across, tile_texture.view(), [0, 1], &pipeline.blur_tile)
                };
                let uniform = uniform_pool.alloc(bytemuck::bytes_of(&tile.blur(step)));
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
                            resource: wgpu::BindingResource::TextureView(transient(source)),
                        },
                    ],
                });
                (destination, bind_group, render_pipeline)
            };
            let timestamp_writes = profiler.pass_writes(compiled.label);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(compiled.label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: destination,
                    resolve_target: None,
                    depth_slice: None,
                    ops,
                })],
                depth_stencil_attachment: None,
                timestamp_writes,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(render_pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            if compiled.id == mask_pass {
                pass.set_vertex_buffer(0, vertex_buffer.slice(..));
                pass.set_index_buffer(index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..index_count, 0, 0..1);
            } else {
                pass.draw(0..3, 0..1);
            }
        }
        transients.release(pool);

        let [red, green, blue, alpha] = op.color;
        self.composite_group_texture_mapped(
            tile_texture,
            GroupCompositeSpec {
                bounds: tile.output,
                uv: tile.uv,
                foreground_sampling: wgpu::FilterMode::Linear,
                opacity: alpha,
                tint: [red, green, blue],
                mode: flui_painting::paint::BlendMode::SrcOver,
                clip: op.clip.as_ref(),
                attachment_to_root: op.attachment_to_root,
                scissor: op.scissor,
            },
            ctx,
            target,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_SIGMA_TEXELS, ShadowTile};
    use flui_foundation::geometry::Rect;

    const VISIBLE: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 200.0, 200.0);

    /// The tile pads the visible shadow by the blur's reach on every side,
    /// shows the silhouette's side of it at the offset, and runs at one
    /// device pixel per texel while sigma fits [`MAX_SIGMA_TEXELS`].
    #[test]
    fn a_tile_pads_the_visible_shadow_by_the_blur_reach() {
        let silhouette = Rect::from_ltrb(50.0, 60.0, 90.0, 100.0);
        let tile = ShadowTile::plan(silhouette, 4.0, [0.0, 2.0], VISIBLE, 8192)
            .expect("a visible shadow has a tile");
        // reach = ceil(3 * 4) + 1 = 13
        assert_eq!(tile.output, Rect::from_ltrb(37.0, 49.0, 103.0, 115.0));
        assert_eq!(tile.origin, [24.0, 34.0]);
        assert_eq!(tile.texel, 1.0);
        assert_eq!(tile.extent, (92, 92));
        assert_eq!(tile.radius, 12);
        assert_eq!(tile.sigma_texels, 4.0);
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
        let tile = ShadowTile::plan(silhouette, 2.0, [0.0, 0.0], VISIBLE, 8192)
            .expect("the right part shows");
        assert_eq!(tile.output.left(), 0.0);
        assert_eq!(tile.origin[0], -7.0);

        let outside = Rect::from_ltrb(300.0, 300.0, 340.0, 340.0);
        assert_eq!(
            ShadowTile::plan(outside, 2.0, [0.0, 1.0], VISIBLE, 8192),
            None
        );
        assert_eq!(
            ShadowTile::plan(silhouette, f32::NAN, [0.0, 0.0], VISIBLE, 8192),
            None
        );
        assert_eq!(
            ShadowTile::plan(silhouette, 0.0, [0.0, 0.0], VISIBLE, 8192),
            None
        );
        assert_eq!(
            ShadowTile::plan(silhouette, 2.0, [f32::INFINITY, 0.0], VISIBLE, 8192),
            None
        );
    }

    /// A wide blur runs at a coarser texel so a pass takes at most
    /// `6 * MAX_SIGMA_TEXELS + 1` taps, and a tile larger than the device's
    /// texture limit coarsens until it fits.
    #[test]
    fn a_wide_blur_or_a_large_tile_coarsens_the_texel() {
        let silhouette = Rect::from_ltrb(50.0, 50.0, 150.0, 150.0);
        let tile = ShadowTile::plan(silhouette, 40.0, [0.0, 20.0], VISIBLE, 8192)
            .expect("a visible shadow has a tile");
        assert_eq!(tile.texel, 5.0);
        assert_eq!(tile.sigma_texels, MAX_SIGMA_TEXELS);
        assert_eq!(tile.radius, 24);

        let tile = ShadowTile::plan(silhouette, 1.0, [0.0, 0.0], VISIBLE, 64)
            .expect("a visible shadow has a tile");
        assert!(tile.extent.0 <= 64 && tile.extent.1 <= 64, "{tile:?}");
        assert!(tile.texel > 1.0, "{tile:?}");
    }
}
