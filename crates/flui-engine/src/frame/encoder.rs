//! The command encoder a frame records its GPU work into, and the tally of
//! that work.
//!
//! Every render pass the engine begins goes through [`FrameEncoder::begin_render_pass`],
//! every pipeline, bind group and draw set on it goes through [`CountedPass`], and
//! every texture copy goes through [`FrameEncoder::copy_texture_to_texture`], so a
//! frame's [`GpuWork`] is complete by construction: `wgpu::CommandEncoder`'s
//! `begin_render_pass` and `copy_texture_to_texture` are disallowed methods
//! (`clippy.toml`), and this module holds the one call of each.
//! The counts are what a frame asks of the GPU's front end, the numbers other
//! renderers publish as "draw calls a frame"; they depend on the scene and the
//! adapter's capabilities, not on the GPU's speed, so a software adapter gives
//! the same counts a desktop GPU does when both take the same pipeline routes.

use std::ops::Range;

/// What one frame's encoding asked of the GPU. Fixed fields, so counting
/// allocates nothing; each count adds saturating.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct GpuWork {
    /// Render passes begun: a clear, a content pass, an effect's pass, a
    /// blit drawn as a pass.
    pub(crate) render_passes: u64,
    /// `set_pipeline` calls: each is a pipeline state change the driver sees,
    /// a repeated set of the same pipeline included.
    pub(crate) pipeline_binds: u64,
    /// `set_bind_group` calls.
    pub(crate) bind_group_binds: u64,
    /// `draw` and `draw_indexed` calls.
    pub(crate) draws: u64,
    /// Texture-to-texture copies: a retained frame's blit to the surface, a
    /// backdrop snapshot, a destination read.
    pub(crate) texture_copies: u64,
    /// Clip coverage masks resolved: each is a render pass of its own, counted
    /// in [`Self::render_passes`] too, and a texture the draws under the clip
    /// sample.
    pub(crate) clip_masks: u64,
}

fn bump(count: &mut u64) {
    *count = count.saturating_add(1);
}

/// A `wgpu::CommandEncoder` that tallies the `GpuWork` recorded into it.
#[cfg_attr(
    not(feature = "testing"),
    expect(
        unreachable_pub,
        reason = "the crate root re-exports `FrameEncoder` only under `testing`, for the benches"
    )
)]
#[derive(Debug)]
pub struct FrameEncoder {
    encoder: wgpu::CommandEncoder,
    work: GpuWork,
}

#[cfg_attr(
    not(feature = "testing"),
    expect(
        unreachable_pub,
        reason = "the crate root re-exports `FrameEncoder` only under `testing`, for the benches"
    )
)]
impl FrameEncoder {
    /// A new encoder on `device`, with nothing tallied.
    #[must_use]
    pub fn new(device: &wgpu::Device, label: Option<&str>) -> Self {
        Self {
            encoder: device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label }),
            work: GpuWork::default(),
        }
    }

    /// What has been recorded so far.
    pub(crate) fn work(&self) -> GpuWork {
        self.work
    }

    /// Begins the render pass that resolves a clip coverage mask, tallied as a
    /// render pass and as a clip mask.
    pub(crate) fn begin_clip_mask_pass<'e>(
        &'e mut self,
        desc: &wgpu::RenderPassDescriptor<'_>,
    ) -> CountedPass<'e> {
        bump(&mut self.work.clip_masks);
        self.begin_render_pass(desc)
    }

    /// Begins a render pass whose pipelines, bind groups and draws are tallied.
    pub(crate) fn begin_render_pass<'e>(
        &'e mut self,
        desc: &wgpu::RenderPassDescriptor<'_>,
    ) -> CountedPass<'e> {
        bump(&mut self.work.render_passes);
        #[expect(
            clippy::disallowed_methods,
            reason = "the one place a render pass begins, so its work is tallied"
        )]
        let pass = self.encoder.begin_render_pass(desc);
        CountedPass {
            pass,
            work: &mut self.work,
        }
    }

    /// `wgpu::CommandEncoder::copy_texture_to_texture`, tallied.
    pub fn copy_texture_to_texture(
        &mut self,
        source: wgpu::TexelCopyTextureInfo<'_>,
        destination: wgpu::TexelCopyTextureInfo<'_>,
        copy_size: wgpu::Extent3d,
    ) {
        bump(&mut self.work.texture_copies);
        #[expect(
            clippy::disallowed_methods,
            reason = "the one place a texture copy is encoded, so it is tallied"
        )]
        self.encoder
            .copy_texture_to_texture(source, destination, copy_size);
    }

    /// `wgpu::CommandEncoder::copy_texture_to_buffer`: a readback, which a
    /// frame's drawing never asks for, so it is not tallied.
    pub(crate) fn copy_texture_to_buffer(
        &mut self,
        source: wgpu::TexelCopyTextureInfo<'_>,
        destination: wgpu::TexelCopyBufferInfo<'_>,
        copy_size: wgpu::Extent3d,
    ) {
        self.encoder
            .copy_texture_to_buffer(source, destination, copy_size);
    }

    /// The encoder itself, for work that is not the frame's drawing: the GPU
    /// timer's timestamp passes and their readback (ADR-0388), which are not
    /// tallied. A render pass cannot begin here: that method is disallowed.
    pub(crate) fn untallied(&mut self) -> &mut wgpu::CommandEncoder {
        &mut self.encoder
    }

    /// Finishes the encoder.
    #[must_use]
    pub fn finish(self) -> wgpu::CommandBuffer {
        self.encoder.finish()
    }
}

/// A render pass begun by [`FrameEncoder::begin_render_pass`]: the state and
/// draw calls the engine uses, each tallied where it counts.
#[derive(Debug)]
pub(crate) struct CountedPass<'e> {
    pass: wgpu::RenderPass<'e>,
    work: &'e mut GpuWork,
}

impl CountedPass<'_> {
    pub(crate) fn set_pipeline(&mut self, pipeline: &wgpu::RenderPipeline) {
        bump(&mut self.work.pipeline_binds);
        self.pass.set_pipeline(pipeline);
    }

    pub(crate) fn set_bind_group<'a, BG>(&mut self, index: u32, bind_group: BG, offsets: &[u32])
    where
        Option<&'a wgpu::BindGroup>: From<BG>,
    {
        bump(&mut self.work.bind_group_binds);
        self.pass.set_bind_group(index, bind_group, offsets);
    }

    pub(crate) fn set_vertex_buffer(&mut self, slot: u32, buffer_slice: wgpu::BufferSlice<'_>) {
        self.pass.set_vertex_buffer(slot, buffer_slice);
    }

    pub(crate) fn set_index_buffer(
        &mut self,
        buffer_slice: wgpu::BufferSlice<'_>,
        index_format: wgpu::IndexFormat,
    ) {
        self.pass.set_index_buffer(buffer_slice, index_format);
    }

    pub(crate) fn set_scissor_rect(&mut self, x: u32, y: u32, width: u32, height: u32) {
        self.pass.set_scissor_rect(x, y, width, height);
    }

    pub(crate) fn set_viewport(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        min_depth: f32,
        max_depth: f32,
    ) {
        self.pass.set_viewport(x, y, w, h, min_depth, max_depth);
    }

    pub(crate) fn draw(&mut self, vertices: Range<u32>, instances: Range<u32>) {
        bump(&mut self.work.draws);
        self.pass.draw(vertices, instances);
    }

    pub(crate) fn draw_indexed(
        &mut self,
        indices: Range<u32>,
        base_vertex: i32,
        instances: Range<u32>,
    ) {
        bump(&mut self.work.draws);
        self.pass.draw_indexed(indices, base_vertex, instances);
    }
}
