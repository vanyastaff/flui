//! The cards of a `CardScene3d` on their way to its passes: an instance for each, and a run for
//! each picture that cards one after another show.

use std::ops::Range;

use bytemuck::cast_slice;

use crate::device::encoder::CountedPass;

use super::{
    frame_data::{FrameData, Region},
    pipelines::SidedPipelines,
    uniforms::{CARD_INSTANCE_SIZE, CardInstance},
};

/// How many cards one region of the frame buffer holds; those past them are not drawn. Every
/// device holds hundreds of thousands.
pub(super) fn most_cards(device: &wgpu::Device) -> usize {
    usize::try_from(FrameData::max_region(device) / CARD_INSTANCE_SIZE).unwrap_or(usize::MAX)
}

/// Cards that draw in one call: neighbours in the order of the scene that show one picture and
/// have as many sides.
struct CardRun {
    /// The group of the picture.
    group: wgpu::BindGroup,
    double_sided: bool,
    instances: Range<u32>,
}

/// The cards of one pass in the order they are drawn.
#[derive(Default)]
pub(super) struct CardPass {
    instances: Vec<CardInstance>,
    runs: Vec<CardRun>,
}

impl CardPass {
    pub(super) fn push(&mut self, card: CardInstance, group: wgpu::BindGroup, double_sided: bool) {
        let index = u32::try_from(self.instances.len())
            .expect("BUG: a region is at most u32::MAX bytes, so its cards are fewer");
        self.instances.push(card);
        match self.runs.last_mut() {
            Some(run) if run.group == group && run.double_sided == double_sided => {
                run.instances.end = index + 1;
            }
            _ => self.runs.push(CardRun {
                group,
                double_sided,
                instances: index..index + 1,
            }),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }

    /// Writes the instances into a region of `frame_data` for [`Self::draw`] to read, `None` where
    /// there are none.
    pub(super) fn upload(
        &self,
        frame_data: &mut FrameData,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Option<Region> {
        let instances = cast_slice(&self.instances);
        (!self.is_empty()).then(|| frame_data.write(device, queue, instances))
    }

    /// Draws every run from `region`, each with the pipeline of its sides.
    pub(super) fn draw(
        &self,
        pass: &mut CountedPass<'_>,
        region: Option<&Region>,
        pipelines: &SidedPipelines,
    ) {
        let Some(region) = region else {
            return;
        };
        let mut bound = None;
        for run in &self.runs {
            if bound != Some(run.double_sided) {
                pass.set_pipeline(pipelines.of(run.double_sided));
                bound = Some(run.double_sided);
            }
            pass.set_bind_group(0, &run.group, &[]);
            // WebGL2 draws from no first instance, so the buffer starts at the run's.
            let [start, end] = [run.instances.start, run.instances.end]
                .map(|at| region.offset + u64::from(at) * CARD_INSTANCE_SIZE);
            pass.set_vertex_buffer(0, region.buffer.slice(start..end));
            pass.draw(0..6, 0..run.instances.end - run.instances.start);
        }
    }

    /// Drops the cards and keeps the capacity.
    pub(super) fn clear(&mut self) {
        self.instances.clear();
        self.runs.clear();
    }
}

/// The cards of the scene being drawn. `Scene3dResources` keeps one from scene to scene for the
/// capacity of its vectors.
#[derive(Default)]
pub(super) struct SceneCards {
    pub(super) opaque: CardPass,
    pub(super) translucent: CardPass,
}

impl SceneCards {
    pub(super) fn clear(&mut self) {
        self.opaque.clear();
        self.translucent.clear();
    }
}
