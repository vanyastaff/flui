//! Shared fragment-program image-slot resolution and `ImageFilterPass::Program`
//! pass execution (ADR-0467 §1–§3).

use std::sync::Arc;

use flui_foundation::geometry::Rect;
use flui_painting::paint::{BlendMode, FilterQuality, FragmentShader};

use crate::{
    device::pipeline_device::PipelineDevice,
    graph::PassTarget,
    pipelines::fragment_program::{
        FillOutput, FragmentProgramHostUniforms, FragmentProgramPipelines, FragmentProgramSlot,
        ProgramGeometry, ProgramUse, tile_code,
    },
    record::command_ir::{FilterFrame, ProgramFilterPass},
    resources::{
        GpuResources, generation::Generation, texture_cache::TextureKey, uniform_pool::RingBlock,
    },
};

/// The image one slot of a [`FragmentShader`] reads, placed on the device.
pub(crate) struct ProgramImage {
    uniforms: FragmentProgramSlot,
    view: wgpu::TextureView,
    /// Whether the nearest sampler reads it.
    nearest: bool,
    key: TextureKey,
    generation: Generation,
}

/// The images of the four slots of a [`FragmentShader`]; `None` for a slot that
/// has none.
#[derive(Default)]
pub(crate) struct ProgramImages([Option<ProgramImage>; 4]);

/// What tells the textures of one draw of a program from another's: for each slot
/// its image, the placement of its texels, and whether it is read by the nearest one.
pub(crate) type ProgramTexturesKey = [Option<(TextureKey, Generation, bool)>; 4];

impl ProgramImages {
    /// The slots as the host's uniform block holds them.
    pub(crate) fn uniforms(&self) -> [FragmentProgramSlot; 4] {
        self.0.each_ref().map(|slot| {
            slot.as_ref()
                .map_or_else(Default::default, |image| image.uniforms)
        })
    }

    pub(crate) fn key(&self) -> ProgramTexturesKey {
        self.0.each_ref().map(|slot| {
            let image = slot.as_ref()?;
            Some((image.key.clone(), image.generation, image.nearest))
        })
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
) -> Option<ProgramImages> {
    let mut resolved = ProgramImages::default();
    for (slot, (image_shader, held)) in shader.images().iter().zip(&mut resolved.0).enumerate() {
        let Some(image_shader) = image_shader else {
            continue;
        };
        let Some(image) = &image_shader.image else {
            resources.record_shader_image_missing();
            tracing::warn!(
                slot,
                program = shader.program().label(),
                "fragment program slot image missing"
            );
            return None;
        };
        // `flui_image` (`sampleTiledTextureLevel`) always samples mip level 0,
        // so requesting mipmaps would allocate unused pyramids in the cache.
        let key = TextureKey::as_given(image, false);
        let (cache, ledger) = resources.texture_cache_and_memory_mut();
        let entry = match cache.load_admitted(key.clone(), ledger) {
            Ok(entry) => entry,
            Err(error) => {
                resources.record_shader_image_missing();
                tracing::warn!(
                    slot,
                    program = shader.program().label(),
                    ?error,
                    "fragment program slot image failed to load"
                );
                return None;
            }
        };
        let nearest = image_shader.filter_quality == Some(FilterQuality::None);
        let mut flags = FragmentProgramSlot::FLAG_BOUND;
        if image_shader.filter_quality == Some(FilterQuality::High) {
            flags |= FragmentProgramSlot::FLAG_BICUBIC;
        }
        if nearest {
            flags |= FragmentProgramSlot::FLAG_NEAREST;
        }
        let (inv_row0, inv_row1) =
            crate::record::stage_geometry::invert_3x3_affine(image_shader.transform);
        *held = Some(ProgramImage {
            uniforms: FragmentProgramSlot {
                atlas_uv: entry.uv_rect.unwrap_or([0.0, 0.0, 1.0, 1.0]),
                inv_row0,
                inv_row1,
                meta: [
                    tile_code(image_shader.tile_mode_x),
                    tile_code(image_shader.tile_mode_y),
                    flags,
                    0,
                ],
            },
            view: entry.view.clone(),
            nearest,
            key,
            generation: entry.generation,
        });
    }
    Some(resolved)
}

/// The textures of a program's draw at group 1 (ADR-0467 §1, §3): `images`, and the
/// `input` of a filter.
pub(crate) fn program_textures(
    device: &wgpu::Device,
    pipelines: &FragmentProgramPipelines,
    images: &ProgramImages,
    input: Option<&wgpu::TextureView>,
) -> wgpu::BindGroup {
    let input = input.unwrap_or(&pipelines.transparent_1x1_view);
    let [first, second, third, fourth] = images.0.each_ref().map(|slot| match slot {
        Some(image) if image.nearest => (&image.view, &pipelines.nearest_sampler),
        Some(image) => (&image.view, &pipelines.linear_sampler),
        None => (&pipelines.transparent_1x1_view, &pipelines.nearest_sampler),
    });
    let input = (input, &pipelines.linear_sampler);
    let bound = [first, second, third, fourth, input];
    let entries: [wgpu::BindGroupEntry<'_>; 10] = std::array::from_fn(|place| {
        let (view, sampler) = bound[place / 2];
        wgpu::BindGroupEntry {
            binding: place as u32 + 1,
            resource: if place.is_multiple_of(2) {
                wgpu::BindingResource::TextureView(view)
            } else {
                wgpu::BindingResource::Sampler(sampler)
            },
        }
    });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("FLUI FragmentProgram Textures"),
        layout: &pipelines.program_textures,
        entries: &entries,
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
    let mut host =
        FragmentProgramHostUniforms::of(&pass.shader, FragmentProgramHostUniforms::FOR_FILTER);
    host.bounds = [
        content_bounds.left() as f32,
        content_bounds.top() as f32,
        content_bounds.width() as f32,
        content_bounds.height() as f32,
    ];
    host.corner_radii = [
        input.origin.x as f32,
        input.origin.y as f32,
        output.origin.x as f32,
        output.origin.y as f32,
    ];
    host.corner_radii_y = [support_min_x, support_min_y, support_max_x, support_max_y];
    host.transform = [d2n[0] as f32, d2n[1] as f32, d2n[2] as f32, d2n[3] as f32];
    host.transform_translate = [
        d2n[4] as f32,
        d2n[5] as f32,
        output.dim.0 as f32,
        output.dim.1 as f32,
    ];
    host.paint_meta = [pass.reach[0], pass.reach[1], 0.0, 0.0];
    host.slots = slots.uniforms();
    let block = resources.uniform_pool_mut().alloc_block(
        RingBlock::ProgramHost,
        host.written(),
        &frag_pipes.program_block,
    );
    encoder.count_bind_group_creations(1);
    let textures = program_textures(device, frag_pipes, &slots, Some(source));
    let render_pipe = match frag_pipes.fragment_program(
        gpu_dev,
        pass.shader.program(),
        FillOutput::Folded(BlendMode::Src),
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
    rpass.set_bind_group(1, &textures, &[]);
    block.bind(2, &mut rpass);
    rpass.draw(0..6, 0..1);
    true
}
