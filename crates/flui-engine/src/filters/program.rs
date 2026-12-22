//! Shared fragment-program image-slot resolution and `ImageFilterPass::Program`
//! pass execution (ADR-0467 §1–§3).

use std::sync::Arc;

use bytemuck::cast_slice;
use flui_foundation::geometry::Rect;
use flui_painting::paint::{BlendMode, FilterQuality, FragmentShader, TileMode};

use crate::{
    device::pipeline_device::PipelineDevice,
    graph::PassTarget,
    pipelines::fragment_program::{
        FragmentProgramHostUniforms, FragmentProgramPipelines, FragmentProgramSlot,
        ProgramGeometry, ProgramUse,
    },
    record::command_ir::{FilterFrame, ProgramFilterPass},
    resources::GpuResources,
};

/// Resolved GPU texture views and uniform metadata for the four image slots of
/// a [`FragmentShader`].
pub(crate) struct ResolvedProgramSlots {
    pub(crate) uniforms: [FragmentProgramSlot; 4],
    pub(crate) views: [Option<wgpu::TextureView>; 4],
    pub(crate) nearest: [bool; 4],
}

fn encode_tile(mode: TileMode) -> u32 {
    match mode {
        TileMode::Clamp => 0,
        TileMode::Repeat => 1,
        TileMode::Mirror => 2,
        TileMode::Decal => 3,
    }
}

/// Resolves all four [`FragmentShader::images`] slots against `resources`'s
/// texture cache.
///
/// An unbound (`None`) slot binds the 1×1 transparent texture. A bound (`Some`)
/// slot whose image is missing or fails to load refuses the draw (returns
/// `None`), increments `RasterCounters::shader_images_missing`, and emits a
/// trace event (ADR-0467 §1, §3).
pub(crate) fn resolve_program_slots(
    shader: &FragmentShader,
    resources: &mut GpuResources,
) -> Option<ResolvedProgramSlots> {
    let mut uniforms = [FragmentProgramSlot::default(); 4];
    let mut views: [Option<wgpu::TextureView>; 4] = [None, None, None, None];
    let mut nearest = [true; 4];

    for (idx, slot) in shader.images().iter().enumerate() {
        let Some(img_shader) = slot else {
            continue;
        };
        let Some(image) = &img_shader.image else {
            resources.record_shader_image_missing();
            tracing::warn!(
                slot = idx,
                program = shader.program().label(),
                "fragment program slot image missing"
            );
            return None;
        };
        // `flui_image` (`sampleTiledTextureLevel`) always samples mip level 0,
        // so requesting mipmaps would allocate unused pyramids in the cache.
        let loaded = {
            let (cache, ledger) = resources.texture_cache_and_memory_mut();
            match cache.load_image_admitted(image, false, ledger) {
                Ok(entry) => {
                    let is_standalone = entry.uv_rect.is_none();
                    let mut flags = FragmentProgramSlot::FLAG_BOUND;
                    if is_standalone {
                        flags |= FragmentProgramSlot::FLAG_STANDALONE;
                    }
                    if img_shader.filter_quality == Some(FilterQuality::High) {
                        flags |= FragmentProgramSlot::FLAG_BICUBIC;
                    }
                    if img_shader.filter_quality == Some(FilterQuality::None) {
                        flags |= FragmentProgramSlot::FLAG_NEAREST;
                    }
                    let (inv_row0, inv_row1) =
                        crate::record::stage_geometry::invert_3x3_affine(img_shader.transform);
                    Ok((
                        FragmentProgramSlot {
                            atlas_uv: entry.uv_rect.unwrap_or([0.0, 0.0, 1.0, 1.0]),
                            inv_row0,
                            inv_row1,
                            meta: [
                                encode_tile(img_shader.tile_mode_x),
                                encode_tile(img_shader.tile_mode_y),
                                flags,
                                0,
                            ],
                        },
                        entry.view.clone(),
                    ))
                }
                Err(error) => Err(error),
            }
        };
        match loaded {
            Ok((slot_uniform, view)) => {
                uniforms[idx] = slot_uniform;
                views[idx] = Some(view);
                nearest[idx] = img_shader.filter_quality == Some(FilterQuality::None);
            }
            Err(error) => {
                resources.record_shader_image_missing();
                tracing::warn!(
                    slot = idx,
                    program = shader.program().label(),
                    ?error,
                    "fragment program slot image failed to load"
                );
                return None;
            }
        }
    }

    Some(ResolvedProgramSlots {
        uniforms,
        views,
        nearest,
    })
}

/// Builds the `@group(1)` bind group for a fragment program draw (`Paint`,
/// `Filter`, or `Mask`), sharing the single host layout (ADR-0467 §1, §3).
pub(crate) fn build_program_bind_group(
    device: &wgpu::Device,
    frag_pipes: &FragmentProgramPipelines,
    uniform_resource: wgpu::BindingResource<'_>,
    slots: &ResolvedProgramSlots,
    input_view: Option<&wgpu::TextureView>,
) -> wgpu::BindGroup {
    let slot_view = |i: usize| -> &wgpu::TextureView {
        slots.views[i]
            .as_ref()
            .unwrap_or(&frag_pipes.transparent_1x1_view)
    };
    let slot_sampler = |i: usize| -> &wgpu::Sampler {
        if slots.nearest[i] {
            frag_pipes.nearest_sampler.bind()
        } else {
            frag_pipes.image_sampler.bind()
        }
    };
    let input_tex = input_view.unwrap_or(&frag_pipes.transparent_1x1_view);

    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("FLUI FragmentProgram BindGroup"),
        layout: &frag_pipes.host_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_resource,
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(slot_view(0)),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(slot_sampler(0)),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(slot_view(1)),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::Sampler(slot_sampler(1)),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(slot_view(2)),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::Sampler(slot_sampler(2)),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::TextureView(slot_view(3)),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: wgpu::BindingResource::Sampler(slot_sampler(3)),
            },
            wgpu::BindGroupEntry {
                binding: 9,
                resource: wgpu::BindingResource::TextureView(input_tex),
            },
            wgpu::BindGroupEntry {
                binding: 10,
                resource: wgpu::BindingResource::Sampler(frag_pipes.image_sampler.bind()),
            },
        ],
    })
}

/// Encodes one [`ImageFilterPass::Program`](crate::record::command_ir::ImageFilterPass::Program) pass into `target`.
///
/// Returns `true` when the pass encoded, or `false` when it failed closed
/// (missing slot image or pipeline compilation failure, ADR-0467 §3).
#[expect(
    clippy::too_many_arguments,
    reason = "matches the other filter pass encoders in `replay::filter_chain`"
)]
pub(crate) fn apply_program_filter(
    pass: &ProgramFilterPass,
    source: &wgpu::TextureView,
    support: Rect<f64>,
    content_bounds: Rect<f64>,
    input: FilterFrame,
    output: FilterFrame,
    target: &PassTarget,
    fragment_programs: Option<(PipelineDevice<'_>, &mut FragmentProgramPipelines)>,
    resources: &mut GpuResources,
    device: &Arc<wgpu::Device>,
    encoder: &mut crate::device::encoder::FrameEncoder,
    viewport_bind_group: &wgpu::BindGroup,
    clip_table_bind_group: &wgpu::BindGroup,
) -> bool {
    let Some(slots) = resolve_program_slots(&pass.shader, resources) else {
        return false;
    };
    let Some((gpu_dev, frag_pipes)) = fragment_programs else {
        tracing::warn!(
            program = pass.shader.program().label(),
            "fragment program filter pipelines unavailable for target format"
        );
        return false;
    };
    let d2n = pass.device_to_node.to_cols_array();
    let support_min_x = (support.left() - input.origin.x as f64) as f32;
    let support_min_y = (support.top() - input.origin.y as f64) as f32;
    let support_max_x = (support.right() - input.origin.x as f64) as f32;
    let support_max_y = (support.bottom() - input.origin.y as f64) as f32;
    let mut host = FragmentProgramHostUniforms {
        bounds: [
            content_bounds.left() as f32,
            content_bounds.top() as f32,
            content_bounds.width() as f32,
            content_bounds.height() as f32,
        ],
        corner_radii: [
            input.origin.x as f32,
            input.origin.y as f32,
            output.origin.x as f32,
            output.origin.y as f32,
        ],
        corner_radii_y: [support_min_x, support_min_y, support_max_x, support_max_y],
        transform: [d2n[0] as f32, d2n[1] as f32, d2n[2] as f32, d2n[3] as f32],
        transform_translate: [
            d2n[4] as f32,
            d2n[5] as f32,
            output.dim.0 as f32,
            output.dim.1 as f32,
        ],
        paint_meta: [pass.reach[0], pass.reach[1], 0.0, 0.0],
        flags: [
            0,
            (pass.shader.uniform_bytes().len() / 16) as u32,
            2, // use_mode = Filter
            0,
        ],
        slots: slots.uniforms,
        user_vec4s: [[0.0; 4]; 256],
    };
    let user_bytes = pass.shader.uniform_bytes();
    if !user_bytes.is_empty() {
        let dst_bytes: &mut [u8] = bytemuck::cast_slice_mut(&mut host.user_vec4s);
        let copy_len = user_bytes.len().min(dst_bytes.len());
        dst_bytes[..copy_len].copy_from_slice(&user_bytes[..copy_len]);
    }
    let u_slice = resources.uniform_pool_mut().alloc(cast_slice(&[host]));
    encoder.count_bind_group_creations(1);
    let bg1 = build_program_bind_group(
        device,
        frag_pipes,
        u_slice.as_binding_resource(),
        &slots,
        Some(source),
    );
    let render_pipe = match frag_pipes.ensure_fragment_program(
        gpu_dev,
        pass.shader.program(),
        BlendMode::Src,
        ProgramGeometry::Quad,
        ProgramUse::Filter,
    ) {
        Ok(pipe) => pipe,
        Err(error) => {
            tracing::warn!(
                program = pass.shader.program().label(),
                ?error,
                "fragment program filter pipeline failed to compile"
            );
            return false;
        }
    };

    let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("FLUI FragmentProgram Filter Pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &target.view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    rpass.set_pipeline(render_pipe);
    rpass.set_bind_group(0, viewport_bind_group, &[]);
    rpass.set_bind_group(1, &bg1, &[]);
    rpass.set_bind_group(2, clip_table_bind_group, &[0]);
    rpass.draw(0..6, 0..1);
    true
}
