//! The passes that several filters draw together: each writes textures that hold a tile for every filter
//! with a part in it (ADR-0429 §4).

use smallvec::SmallVec;

use super::{blur, pass::single_source_bind_group, pass_set::Filters, resample};
use crate::{
    device::{encoder::FrameEncoder, pipeline_table::GroupLayout},
    graph::{
        FrameGraph,
        frame::{SheetStage, StageId},
    },
    pixel_space::TexelRect,
    record::{filter_sheet::TilePlan, sheet_layout::Tile},
    resources::uniform_pool::{UniformPool, UniformSlice},
};

/// Where a pass reads and writes in textures that other tiles share.
#[derive(Clone, Copy)]
pub(super) struct Between {
    /// Where its source begins, and the size of the texture around it.
    pub(super) source_at: [u32; 2],
    pub(super) source_size: (u32, u32),
    /// Where its target begins.
    pub(super) target_at: [u32; 2],
}

/// One tile of a pass.
pub(super) struct TileDraw<'a> {
    pub(super) label: &'static str,
    pub(super) pipeline: &'a wgpu::RenderPipeline,
    pub(super) layout: &'a GroupLayout,
    pub(super) sampler: &'a wgpu::Sampler,
    pub(super) uniforms: UniformSlice,
}

/// The GPU borrows the passes of a sheet encode through.
pub(crate) struct SheetEncoder<'a> {
    pub(crate) filters: Filters<'a>,
    pub(crate) uniform_pool: &'a mut UniformPool,
    pub(crate) device: &'a wgpu::Device,
    pub(crate) encoder: &'a mut FrameEncoder,
}

/// Encodes the passes of the filters `graph` lowered as `stage`, each into its texture with a tile for
/// every filter that has a part in it.
pub(crate) fn apply_sheet(graph: &FrameGraph, stage: Option<StageId>, gpu: SheetEncoder<'_>) {
    let SheetEncoder {
        filters,
        uniform_pool,
        device,
        encoder,
    } = gpu;
    let SheetStage {
        inputs,
        tiles,
        sheets,
    } = graph.sheet(stage);
    uniform_pool.begin_batch();
    let first_of = |pass: u32| sheets.partition_point(|sheet| sheet.pass < pass);
    for (at, sheet) in sheets.iter().enumerate() {
        let index = sheet.pass as usize;
        let number = (at - first_of(sheet.pass)) as u32;
        let mut draws = SmallVec::<[_; 4]>::new();
        for tile in tiles {
            let Some(place) = tile.places.get(index).filter(|place| place.sheet == number) else {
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
            let draw = match &tile.plan {
                TilePlan::Blur(plan) => {
                    blur::tile(plan, index, between, filters.blur(), uniform_pool)
                }
                TilePlan::Resample(plan) => {
                    resample::tile(plan, between, filters.resample(), uniform_pool)
                }
            };
            let bind_group = single_source_bind_group(
                device,
                draw.label,
                draw.layout,
                &draw.uniforms,
                &source.view,
                draw.sampler,
            );
            let [left, top] = place.at;
            let (width, height) = place.extent();
            let written = TexelRect::try_new(left, top, width, height)
                .expect("BUG: a pass of a filter writes a texel at least");
            draws.push((draw.label, draw.pipeline, bind_group, written));
        }
        let Some(&(label, ..)) = draws.first() else {
            continue;
        };
        encoder.count_bind_group_creations(draws.len() as u64);
        let target = graph.target(sheet.step());
        let mut pass = encoder.begin_render_pass(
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
        );
        // The triangle over all of clip space covers its tile and no more.
        for (_, pipeline, bind_group, written) in &draws {
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bind_group, &[]);
            pass.set_viewport_rect(*written);
            pass.set_scissor(*written);
            pass.draw(0..3, 0..1);
        }
    }
    uniform_pool.end_batch();
}
