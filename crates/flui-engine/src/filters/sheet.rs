//! The passes of the steps of filter chains: those of one step into textures of its own, and those that
//! several filters draw together, each into textures that hold a tile for every filter with a part in it
//! (ADR-0429 §4).

use smallvec::SmallVec;

use super::{
    blur, color_matrix,
    lut::{self, LutCache},
    morphology,
    pass_set::Filters,
    resample,
};
use crate::{
    device::{encoder::FrameEncoder, pipeline_table::GroupLayout},
    graph::{
        FrameGraph, PassTarget,
        frame::{SheetStage, StageId},
    },
    pixel_space::TexelRect,
    record::{
        sheet_layout::Tile,
        step_plan::{StepPasses, StepPlan},
    },
    resources::uniform_pool::{UniformPool, UniformSlice},
};

/// Where a pass reads and writes in textures that other tiles share.
#[derive(Clone, Copy)]
pub(crate) struct Between {
    /// Where its source begins, and the size of the texture around it.
    pub(super) source_at: [u32; 2],
    pub(super) source_size: (u32, u32),
    /// Where its target begins.
    pub(super) target_at: [u32; 2],
}

impl Between {
    /// From a texel written to the one of the source under it.
    pub(super) fn shift(self) -> [i32; 2] {
        [0, 1].map(|axis: usize| {
            self.source_at[axis].cast_signed() - self.target_at[axis].cast_signed()
        })
    }
}

/// What one pass of a step draws with.
pub(crate) struct StepDraw<'a> {
    pub(super) label: &'static str,
    pub(super) pipeline: &'a wgpu::RenderPipeline,
    /// Its one group: the uniforms, the texture it reads, and where they are given the sampler and the
    /// texture it looks colours up in.
    pub(super) layout: &'a GroupLayout,
    pub(super) uniforms: UniformSlice,
    pub(super) sampler: Option<&'a wgpu::Sampler>,
    pub(super) lookup: Option<wgpu::TextureView>,
}

impl StepDraw<'_> {
    fn bind_group(&self, device: &wgpu::Device, source: &wgpu::TextureView) -> wgpu::BindGroup {
        let mut entries = SmallVec::<[_; 4]>::new();
        entries.extend([
            wgpu::BindGroupEntry {
                binding: 0,
                resource: self.uniforms.as_binding_resource(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(source),
            },
        ]);
        entries.extend(self.sampler.map(|sampler| wgpu::BindGroupEntry {
            binding: 2,
            resource: wgpu::BindingResource::Sampler(sampler),
        }));
        entries.extend(self.lookup.as_ref().map(|lookup| wgpu::BindGroupEntry {
            binding: 3,
            resource: wgpu::BindingResource::TextureView(lookup),
        }));
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(self.label),
            layout: self.layout,
            entries: &entries,
        })
    }

    /// Encodes the pass, reading `source`, over all of `target`.
    pub(crate) fn encode(
        &self,
        source: &wgpu::TextureView,
        target: &PassTarget,
        device: &wgpu::Device,
        encoder: &mut FrameEncoder,
    ) {
        encoder.count_bind_group_creations(1);
        let bind_group = self.bind_group(device, source);
        let mut pass = begin(self.label, target, encoder);
        pass.set_pipeline(self.pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn begin<'e>(
    label: &'static str,
    target: &PassTarget,
    encoder: &'e mut FrameEncoder,
) -> crate::device::encoder::CountedPass<'e> {
    encoder.begin_render_pass(
        label,
        &wgpu::RenderPassDescriptor {
            label: None,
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

/// The GPU borrows the passes of filters encode through.
pub(crate) struct StepEncoder<'a> {
    pub(crate) filters: Filters<'a>,
    pub(crate) luts: &'a mut LutCache,
    pub(crate) uniform_pool: &'a mut UniformPool,
    pub(crate) device: &'a wgpu::Device,
    pub(crate) queue: &'a wgpu::Queue,
    pub(crate) encoder: &'a mut FrameEncoder,
}

impl<'a> StepEncoder<'a> {
    /// What pass `index` of `plan` draws with, where its textures are shared `between` tiles. The match has no
    /// `_` arm: a new kind of step says here how its passes are drawn.
    fn draw(&mut self, plan: &StepPlan, index: usize, between: Option<Between>) -> StepDraw<'a> {
        let Self {
            filters,
            uniform_pool: pool,
            ..
        } = self;
        match &plan.passes {
            StepPasses::Blur(plan) => blur::draw(plan, index, between, filters.blur(), pool),
            StepPasses::Morph(morph) => {
                morphology::draw(morph, index, between, filters.morphology(), pool)
            }
            StepPasses::Resample(plan) => resample::draw(plan, between, filters.resample(), pool),
            StepPasses::ColorMatrix { matrix, .. } => {
                color_matrix::draw(matrix, between, filters.color_matrix(), pool)
            }
            StepPasses::Lut { lut, .. } => {
                let table = self.luts.get_or_upload(self.device, self.queue, lut);
                lut::draw(table, between, filters.lut(), pool)
            }
        }
    }

    /// Encodes the passes of `plan` over `source`, each into its texture of `targets`, the last of which holds
    /// the result.
    pub(crate) fn apply(
        &mut self,
        plan: &StepPlan,
        source: &wgpu::TextureView,
        targets: &[PassTarget],
    ) {
        assert_eq!(
            targets.len(),
            plan.len(),
            "BUG: the caller of a step binds one target per pass of its plan"
        );
        self.uniform_pool.begin_batch();
        let mut read = source;
        for (index, target) in targets.iter().enumerate() {
            let draw = self.draw(plan, index, None);
            draw.encode(read, target, self.device, self.encoder);
            read = &target.view;
        }
        self.uniform_pool.end_batch();
    }

    /// Encodes the passes of the filters `graph` lowered as `stage`, each into its texture with a tile for
    /// every filter that has a part in it.
    pub(crate) fn apply_sheet(&mut self, graph: &FrameGraph, stage: Option<StageId>) {
        let SheetStage {
            inputs,
            tiles,
            sheets,
        } = graph.sheet(stage);
        self.uniform_pool.begin_batch();
        let first_of = |pass: u32| sheets.partition_point(|sheet| sheet.pass < pass);
        for (at, sheet) in sheets.iter().enumerate() {
            let index = sheet.pass as usize;
            let number = (at - first_of(sheet.pass)) as u32;
            let mut draws = SmallVec::<[_; 4]>::new();
            for tile in tiles {
                let Some(place) = tile.places.get(index).filter(|place| place.sheet == number)
                else {
                    continue;
                };
                let (source, source_at) = match sheet.pass.checked_sub(1) {
                    None => (inputs[tile.input as usize], tile.input_at),
                    Some(before) => {
                        let place = tile.places[index - 1];
                        let sheet = &sheets[first_of(before) + place.sheet as usize];
                        (sheet.step(), place.at)
                    }
                };
                let source = graph.target(source);
                let size = source.texture.size();
                let between = Between {
                    source_at,
                    source_size: (size.width, size.height),
                    target_at: place.at,
                };
                let (plan, index) = tile.pass(index);
                let draw = self.draw(plan, index, Some(between));
                let bind_group = draw.bind_group(self.device, &source.view);
                let [left, top] = place.at;
                let (width, height) = place.extent();
                let written = TexelRect::try_new(left, top, width, height)
                    .expect("BUG: a pass of a filter writes a texel at least");
                draws.push((draw.label, draw.pipeline, bind_group, written));
            }
            let Some(&(label, ..)) = draws.first() else {
                continue;
            };
            self.encoder.count_bind_group_creations(draws.len() as u64);
            let mut pass = begin(label, &graph.target(sheet.step()), self.encoder);
            // The triangle over all of clip space covers its tile and no more.
            for (_, pipeline, bind_group, written) in &draws {
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, bind_group, &[]);
                pass.set_viewport_rect(*written);
                pass.set_scissor(*written);
                pass.draw(0..3, 0..1);
            }
        }
        self.uniform_pool.end_batch();
    }
}
