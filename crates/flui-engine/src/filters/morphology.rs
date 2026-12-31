//! The passes that dilate or erode a picture, planned by [`MorphPlan`](crate::record::morph_plan::MorphPlan).

use bytemuck::cast_slice;

use crate::{
    device::{pipeline_device::PipelineDevice, pipeline_table::GroupLayout},
    filters::{
        pass::{FullscreenPipelineSpec, create_fullscreen_replace_pipeline},
        sheet::{Between, StepDraw},
    },
    record::{command_ir::MorphOp, step_plan::MorphStep},
    resources::uniform_pool::UniformPool,
};

mod generated;

use generated::morphology::{self, MorphUniforms};

/// The uniform bytes go to the GPU as the Rust struct lays them out, so each field stands where
/// `morphology.wgsl` reads it.
const _: () = {
    assert!(size_of::<MorphUniforms>() == 64);
    assert!(std::mem::offset_of!(MorphUniforms, shift) == 0);
    assert!(std::mem::offset_of!(MorphUniforms, down) == 8);
    assert!(std::mem::offset_of!(MorphUniforms, op) == 12);
    assert!(std::mem::offset_of!(MorphUniforms, content) == 16);
    assert!(std::mem::offset_of!(MorphUniforms, frame) == 32);
    assert!(std::mem::offset_of!(MorphUniforms, samples) == 48);
};

/// The pipeline of a morphology's passes.
#[derive(Clone)]
pub(crate) struct MorphologyPipeline {
    pipeline: wgpu::RenderPipeline,
    layout: GroupLayout,
}

impl MorphologyPipeline {
    /// Builds the pipeline for `surface_format`.
    pub(crate) fn new(gpu: PipelineDevice<'_>, surface_format: wgpu::TextureFormat) -> Self {
        let layout = gpu.bind_group_layout(
            "morphology layout",
            morphology::WgpuBindGroup0::LAYOUT_DESCRIPTOR.entries,
        );
        let pipeline = create_fullscreen_replace_pipeline(
            gpu,
            FullscreenPipelineSpec {
                label: "Morphology Pipeline",
                bind_group_layouts: &[Some(&layout)],
                shader: crate::shaders::MORPHOLOGY,
                surface_format,
                constants: &[],
            },
        );
        Self { pipeline, layout }
    }
}

/// Pass `index` of `morph`, where its textures are shared `between` tiles.
pub(super) fn draw<'a>(
    morph: &MorphStep,
    index: usize,
    between: Option<Between>,
    pipeline: &'a MorphologyPipeline,
    uniform_pool: &mut UniformPool,
) -> StepDraw<'a> {
    let pass = &morph.plan.passes()[index];
    let at = between.map_or([0; 2], |between| between.source_at.map(u32::cast_signed));
    let (width, height) = morph.size;
    let frame = [
        at[0],
        at[1],
        at[0] + width.cast_signed() - 1,
        at[1] + height.cast_signed() - 1,
    ];
    let content = if index == 0 {
        // The first pass reads the content alone.
        let [first, last] = (morph.content)
            .map(|place| [0, 1].map(|axis: usize| place[axis].saturating_add(at[axis])));
        [first[0], first[1], last[0], last[1]]
    } else {
        // The passes after it read what the pass before wrote, whose texel holds the extreme of a
        // window. A window around a place past the frame's edge still reaches into the frame: a dilation
        // takes the frame's nearest texel for it, whose window holds all of that part and nothing outside
        // the whole kernel. An erosion of a window that leaves the frame is transparent.
        match morph.op {
            MorphOp::Dilate => [i32::MIN, i32::MIN, i32::MAX, i32::MAX],
            MorphOp::Erode => frame,
        }
    };
    let uniforms = MorphUniforms::new(
        between.map_or([0; 2], Between::shift),
        i32::from(pass.down),
        match morph.op {
            MorphOp::Dilate => 0,
            MorphOp::Erode => 1,
        },
        content,
        frame,
        [
            pass.first,
            pass.apart,
            pass.last,
            pass.samples.cast_signed(),
        ],
    );
    StepDraw {
        label: if pass.down {
            "Morphology Down"
        } else {
            "Morphology Across"
        },
        pipeline: &pipeline.pipeline,
        layout: &pipeline.layout,
        uniforms: uniform_pool.alloc(cast_slice(&[uniforms])),
        sampler: None,
        lookup: None,
    }
}
