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
//!
//! A frame is one ordered list of command buffers ([`FrameCommands`]), submitted
//! together. [`FrameEncoder::split`] finishes what has been recorded so far
//! into that list and continues in a fresh encoder; [`FrameEncoder::insert`]
//! places a buffer another thread recorded at the position a split returned
//! (ADR-0432). The GPU runs the buffers of one submission in list order, so
//! a buffer inserted at a split runs after everything recorded before it and
//! before everything recorded after it.

use std::ops::Range;

pub use flui_foundation::GpuWork;
use smallvec::SmallVec;

use super::debug_group::{DebugGroups, GroupDepth};
use super::samples::{DepthUse, PassDepth, Samples, SingleCoverage};
use super::timestamps::{PassStamp, PassStamps};
use crate::pixel_space::TexelRect;

fn bump(count: &mut u64) {
    *count = count.saturating_add(1);
}

/// Bytes covered by `extent` in `format`, using block dimensions and copy size.
fn texel_bytes(format: wgpu::TextureFormat, extent: wgpu::Extent3d) -> u64 {
    let (block_w, block_h) = format.block_dimensions();
    let Some(block_bytes) = format.block_copy_size(None) else {
        return 0;
    };
    u64::from(extent.width.div_ceil(block_w))
        .saturating_mul(u64::from(extent.height.div_ceil(block_h)))
        .saturating_mul(u64::from(extent.depth_or_array_layers))
        .saturating_mul(u64::from(block_bytes))
}

/// The label of the encoder a split continues in.
const CONTINUED_LABEL: &str = "FLUI Frame Encoder (continued)";

/// A frame's command buffers in submission order: what
/// [`FrameEncoder::finish`] returns, and what one `queue.submit` takes.
#[derive(Debug)]
pub struct FrameCommands(SmallVec<[wgpu::CommandBuffer; 4]>);

impl IntoIterator for FrameCommands {
    type Item = wgpu::CommandBuffer;
    type IntoIter = smallvec::IntoIter<[wgpu::CommandBuffer; 4]>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl From<FrameCommands> for crate::device::domain::SubmissionBuffers {
    fn from(commands: FrameCommands) -> Self {
        commands.0
    }
}

/// A `wgpu::CommandEncoder` that tallies the `GpuWork` recorded into it.
#[cfg_attr(
    not(feature = "testing"),
    expect(
        unreachable_pub,
        reason = "`flui_engine::testing` re-exports `FrameEncoder` only under `testing`, for the benches"
    )
)]
#[derive(Debug)]
pub struct FrameEncoder {
    device: wgpu::Device,
    encoder: wgpu::CommandEncoder,
    /// The buffers finished by splits, in submission order; the live
    /// `encoder` follows the last of them.
    finished: SmallVec<[wgpu::CommandBuffer; 4]>,
    /// An isolated post-composition untallied buffer (debug overlays,
    /// ADR-0459 §4) appended at the end of [`Self::finish`] once validated.
    trailing: Option<wgpu::CommandBuffer>,
    work: GpuWork,
    /// The debug groups open on the live encoder (`device::debug_group`).
    groups: DebugGroups,
    /// The stamps each pass takes a pair of while the frame is timed
    /// (ADR-0516).
    stamps: Option<PassStamps>,
    /// Every scissor a pass set, in order.
    #[cfg(test)]
    scissors: Vec<TexelRect>,
}

#[cfg_attr(
    not(feature = "testing"),
    expect(
        unreachable_pub,
        reason = "`flui_engine::testing` re-exports `FrameEncoder` only under `testing`, for the benches"
    )
)]
impl FrameEncoder {
    /// A new encoder on `device`, with nothing tallied.
    #[must_use]
    pub fn new(device: &wgpu::Device, label: Option<&str>) -> Self {
        Self {
            device: device.clone(),
            encoder: device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label }),
            finished: SmallVec::new(),
            trailing: None,
            work: GpuWork::default(),
            groups: DebugGroups::default(),
            stamps: None,
            #[cfg(test)]
            scissors: Vec::new(),
        }
    }

    /// Runs `encode` inside a debug group named `name`, closed on every exit
    /// of `encode` that returns. A capture tool shows the passes `encode`
    /// begins under it; a build without debug groups names nothing
    /// (`device::debug_group::ENABLED`).
    pub(crate) fn with_debug_group<R>(
        &mut self,
        name: impl std::fmt::Display,
        encode: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let depth = self.open_group(name);
        let result = encode(self);
        self.close_group(depth);
        result
    }

    /// Opens a debug group named `name` inside the open ones, for a caller
    /// that cannot lend the encoder to [`Self::with_debug_group`]; the same
    /// caller closes it with [`Self::close_group`] on every exit.
    pub(crate) fn open_group(&mut self, name: impl std::fmt::Display) -> GroupDepth {
        self.groups.open(&mut self.encoder, name)
    }

    /// Closes the group [`Self::open_group`] answered `depth` for and every
    /// group still open inside it.
    pub(crate) fn close_group(&mut self, depth: GroupDepth) {
        self.groups.close(&mut self.encoder, depth);
    }

    /// Every debug group push and pop encoded so far, in order.
    #[cfg(all(
        test,
        feature = "testing",
        any(debug_assertions, feature = "debug-groups")
    ))]
    pub(crate) fn debug_group_trace(&self) -> &[super::debug_group::GroupEvent] {
        self.groups.trace()
    }

    /// What has been recorded so far, the work of inserted buffers included.
    #[must_use]
    pub fn work(&self) -> GpuWork {
        self.work
    }

    /// How many command buffers [`Self::finish`] would return now: one per
    /// split or insert, the live encoder, and any trailing untallied buffer.
    #[cfg_attr(
        not(feature = "testing"),
        expect(dead_code, reason = "read by the integration suite under `testing`")
    )]
    #[must_use]
    pub fn command_buffers(&self) -> usize {
        self.finished.len() + 1 + usize::from(self.trailing.is_some())
    }

    /// Finishes what has been recorded into the list and continues in a
    /// fresh encoder. Answers the position a buffer inserted now would take:
    /// after everything recorded so far, before everything recorded next.
    /// A debug group cannot span two buffers, so the open ones close in the
    /// buffer this finishes and open again in the next.
    pub(crate) fn split(&mut self) -> usize {
        let open = self.groups.close_all(&mut self.encoder);
        let continued = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some(CONTINUED_LABEL),
            });
        let done = std::mem::replace(&mut self.encoder, continued);
        self.finished.push(done.finish());
        self.groups.reopen(&mut self.encoder, open);
        self.finished.len()
    }

    /// Places `commands`, whose recording tallied `work`, at `position`, a
    /// value [`Self::split`] returned, and answers the position after them.
    /// Inserting each next recording at the position the previous insert
    /// answered keeps them in the order they were inserted.
    pub(crate) fn insert(
        &mut self,
        position: usize,
        commands: FrameCommands,
        work: GpuWork,
    ) -> usize {
        let mut at = position.min(self.finished.len());
        for buffer in commands {
            self.finished.insert(at, buffer);
            at += 1;
        }
        self.work += work;
        at
    }

    /// Begins the render pass that resolves a clip coverage mask, tallied as a
    /// render pass and as a clip mask.
    pub(crate) fn begin_clip_mask_pass<'e>(
        &'e mut self,
        label: &'static str,
        desc: &wgpu::RenderPassDescriptor<'_>,
    ) -> CountedPass<'e> {
        bump(&mut self.work.clip_masks);
        self.begin_render_pass(label, desc)
    }

    /// Stamps every pass begun from here on with a pair of `stamps`.
    pub(crate) fn stamp_passes(&mut self, stamps: PassStamps) {
        self.stamps = Some(stamps);
    }

    /// The stamps given back: a pass begun after this has none.
    pub(crate) fn take_stamps(&mut self) -> Option<PassStamps> {
        self.stamps.take()
    }

    /// Takes the stamp of a pass that a [`Self::begin_reserved_pass`] begins
    /// later, on this encoder or on another thread's; `None` when the frame is
    /// not timed. The pass must be begun: a pair nobody writes leaves the frame
    /// without a time.
    pub(crate) fn reserve_pass(&mut self, label: &'static str) -> Option<PassStamp> {
        self.stamps.as_mut()?.next(label)
    }

    /// Begins a render pass named `label`, whose pipelines, bind groups and draws are tallied. The
    /// encoder names and stamps the pass: a caller leaves the `label` and the `timestamp_writes` of
    /// `desc` `None`.
    pub(crate) fn begin_render_pass<'e>(
        &'e mut self,
        label: &'static str,
        desc: &wgpu::RenderPassDescriptor<'_>,
    ) -> CountedPass<'e> {
        debug_assert!(desc.label.is_none(), "BUG: the encoder names a pass");
        let stamp = self.reserve_pass(label);
        let desc = wgpu::RenderPassDescriptor {
            label: Some(label),
            ..desc.clone()
        };
        self.begin_reserved_pass(stamp, &desc)
    }

    /// [`Self::begin_render_pass`] with the stamp [`Self::reserve_pass`] took
    /// for it.
    pub(crate) fn begin_reserved_pass<'e>(
        &'e mut self,
        stamp: Option<PassStamp>,
        desc: &wgpu::RenderPassDescriptor<'_>,
    ) -> CountedPass<'e> {
        debug_assert!(
            desc.timestamp_writes.is_none(),
            "BUG: the encoder stamps a pass, not its caller"
        );
        let desc = &wgpu::RenderPassDescriptor {
            timestamp_writes: stamp.as_ref().map(PassStamp::writes),
            ..desc.clone()
        };
        bump(&mut self.work.render_passes);
        #[expect(
            clippy::disallowed_methods,
            reason = "the one place a render pass begins, so its work is tallied"
        )]
        let pass = self.encoder.begin_render_pass(desc);
        for attachment in desc.color_attachments.iter().flatten() {
            if let Some(resolve) = attachment.resolve_target {
                let texture = resolve.texture();
                let bytes = texel_bytes(
                    texture.format(),
                    wgpu::Extent3d {
                        width: texture.width(),
                        height: texture.height(),
                        depth_or_array_layers: 1,
                    },
                );
                self.work.resolved_bytes = self.work.resolved_bytes.saturating_add(bytes);
            }
        }
        let resolved = desc
            .color_attachments
            .iter()
            .flatten()
            .find(|attachment| attachment.resolve_target.is_some())
            .and_then(|attachment| {
                let texture = attachment.view.texture();
                TexelRect::whole((texture.width(), texture.height()))
            });
        CountedPass {
            pass,
            work: &mut self.work,
            samples: Samples::One,
            depth_use: DepthUse::Absent,
            coverage_steps: 0,
            empty_draw: None,
            resolved,
            narrowed: false,
            stamp,
            drew: false,
            #[cfg(test)]
            scissors: &mut self.scissors,
        }
    }

    /// Begins a single-sample render pass that carries a transient
    /// `Depth16Unorm` attachment for single-coverage strokes (ADR-0481 §3).
    pub(crate) fn begin_stroke_depth_pass<'e>(
        &'e mut self,
        label: &'static str,
        desc: &wgpu::RenderPassDescriptor<'_>,
    ) -> CountedPass<'e> {
        debug_assert!(
            desc.depth_stencil_attachment.is_some(),
            "BUG: a stroke-depth pass must attach a Depth16Unorm depth_stencil_attachment"
        );
        let mut pass = self.begin_render_pass(label, desc);
        pass.depth_use = DepthUse::Strokes;
        pass
    }

    /// Begins a single-sample render pass with a depth its draws test against (ADR-0427 §3).
    pub(crate) fn begin_occluder_pass<'e>(
        &'e mut self,
        label: &'static str,
        desc: &wgpu::RenderPassDescriptor<'_>,
    ) -> CountedPass<'e> {
        debug_assert!(
            desc.depth_stencil_attachment.is_some(),
            "BUG: a pass with occluders must attach their depth"
        );
        let mut pass = self.begin_render_pass(label, desc);
        pass.depth_use = DepthUse::Occluders;
        pass
    }

    /// Begins a render pass at four samples, which `RenderTarget::begin_pass`
    /// and the isolation of a shape open (ADR-0454 §3, §4): tallied as a render pass and as a
    /// multisample pass. `empty_draw` is the pipeline of a draw that writes
    /// no fragment, which the pass issues at its end when it drew nothing
    /// else, so that it never resolves without a draw (gfx-rs/wgpu#11415);
    /// `None` is for a caller that always draws.
    pub(crate) fn begin_multisample_pass<'e>(
        &'e mut self,
        label: &'static str,
        desc: &wgpu::RenderPassDescriptor<'_>,
        empty_draw: Option<wgpu::RenderPipeline>,
        depth_use: DepthUse,
    ) -> CountedPass<'e> {
        debug_assert!(
            depth_use == DepthUse::Absent || desc.depth_stencil_attachment.is_some(),
            "BUG: a stroke-depth multisample pass must attach a Depth16Unorm depth_stencil_attachment"
        );
        debug_assert_ne!(
            depth_use,
            DepthUse::Occluders,
            "BUG: a pass with occluders draws at one sample"
        );
        bump(&mut self.work.multisample_passes);
        let mut pass = self.begin_render_pass(label, desc);
        pass.samples = Samples::Four;
        pass.depth_use = depth_use;
        pass.empty_draw = empty_draw;
        pass
    }

    /// Counts a pass whose tessellated geometry draws at one sample because
    /// four could not be served (ADR-0454 §3).
    pub(crate) fn count_sample_downgrade(&mut self) {
        bump(&mut self.work.sample_downgrades);
    }

    /// Counts `count` textures created for the frame.
    pub(crate) fn count_texture_creations(&mut self, count: u64) {
        self.work.texture_creations = self.work.texture_creations.saturating_add(count);
    }

    /// Counts `count` bind groups created for the frame.
    pub(crate) fn count_bind_group_creations(&mut self, count: u64) {
        self.work.bind_group_creations = self.work.bind_group_creations.saturating_add(count);
    }

    /// Counts `bytes` written to GPU buffers for the frame (ADR-0466 §3).
    pub(crate) fn count_uploaded_bytes(&mut self, bytes: u64) {
        self.work.uploaded_bytes = self.work.uploaded_bytes.saturating_add(bytes);
    }

    /// Counts the work of a submission made for this frame ahead of it.
    pub(crate) fn count_work(&mut self, work: GpuWork) {
        self.work += work;
    }

    /// `wgpu::CommandEncoder::copy_texture_to_texture`, tallied in
    /// `texture_copies` and `copied_bytes` (ADR-0464 §3).
    pub fn copy_texture_to_texture(
        &mut self,
        source: wgpu::TexelCopyTextureInfo<'_>,
        destination: wgpu::TexelCopyTextureInfo<'_>,
        copy_size: wgpu::Extent3d,
    ) {
        bump(&mut self.work.texture_copies);
        let bytes = texel_bytes(source.texture.format(), copy_size);
        self.work.copied_bytes = self.work.copied_bytes.saturating_add(bytes);
        #[expect(
            clippy::disallowed_methods,
            reason = "the one place a texture copy is encoded, so it is tallied"
        )]
        self.encoder
            .copy_texture_to_texture(source, destination, copy_size);
    }

    /// Presentation copy of the retained image onto the swapchain surface:
    /// counted in `texture_copies` and excluded from `copied_bytes`
    /// (ADR-0464 §3).
    pub(crate) fn copy_presentation_texture(
        &mut self,
        source: wgpu::TexelCopyTextureInfo<'_>,
        destination: wgpu::TexelCopyTextureInfo<'_>,
        copy_size: wgpu::Extent3d,
    ) {
        bump(&mut self.work.texture_copies);
        #[expect(
            clippy::disallowed_methods,
            reason = "presentation blit copy is tallied apart from content copied_bytes (ADR-0464 §3)"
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

    /// The encoder itself, for work that is not the frame's drawing: uploads
    /// and the readback of the GPU's timestamps, which are not tallied. A render pass cannot begin here: that method is disallowed.
    pub(crate) fn untallied(&mut self) -> &mut wgpu::CommandEncoder {
        &mut self.encoder
    }

    /// Encodes an untallied post-composition render pass into an isolated
    /// `wgpu::CommandBuffer` (ADR-0459 §4: debug overlays) so any GPU validation
    /// or resource error inside the pass can be caught and discarded without
    /// tainting the frame's own command buffer or [`GpuWork`].
    pub(crate) fn encode_isolated_untallied_pass(
        &self,
        label: &'static str,
        desc: &wgpu::RenderPassDescriptor<'_>,
        draw: impl FnOnce(&mut wgpu::RenderPass<'_>),
    ) -> wgpu::CommandBuffer {
        let mut isolated = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) });
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0459 §4: debug overlays draw after composition in an untallied pass"
        )]
        {
            let mut pass = isolated.begin_render_pass(desc);
            draw(&mut pass);
        }
        isolated.finish()
    }

    /// Appends a validated untallied command buffer to execute at the end of
    /// this frame's submission without modifying [`GpuWork`].
    pub(crate) fn push_trailing_untallied(&mut self, buffer: wgpu::CommandBuffer) {
        debug_assert!(
            self.trailing.is_none(),
            "BUG: at most one trailing untallied overlay buffer is appended per frame"
        );
        self.trailing = Some(buffer);
    }

    /// Finishes the live encoder after the buffers splits and inserts
    /// placed, and answers the frame's buffers in submission order. A debug
    /// group still open (a panic its caller caught left it) closes first.
    #[must_use]
    pub fn finish(mut self) -> FrameCommands {
        let _open = self.groups.close_all(&mut self.encoder);
        let mut buffers = self.finished;
        buffers.push(self.encoder.finish());
        if let Some(trailing) = self.trailing {
            buffers.push(trailing);
        }
        FrameCommands(buffers)
    }
}

/// A render pass begun by [`FrameEncoder::begin_render_pass`]: the state and
/// draw calls the engine uses, each tallied where it counts.
///
/// A pass that resolves a multisample attachment ends with its scissor over
/// the whole attachment. wgpu 31's OpenGL backend resolves with
/// `glBlitFramebuffer` at the end of the pass with the pass's last scissor
/// still enabled, and a blit is scissored, so a pass whose last draw was
/// clipped would resolve only the clip and leave the rest of the image as it
/// was before the pass. Vulkan, Metal and Direct3D 12 resolve the whole render
/// area whatever the scissor.
#[derive(Debug)]
pub(crate) struct CountedPass<'e> {
    pass: wgpu::RenderPass<'e>,
    work: &'e mut GpuWork,
    /// The count the pass draws at; pipelines set on it have this count.
    samples: Samples,
    /// What the depth attachment of this pass is for, if it has one.
    depth_use: DepthUse,
    /// The single-coverage draws the pass issued ([`Self::step_single_coverage`]).
    coverage_steps: u16,
    /// The draw a four-sample pass issues when it ends without one; taken
    /// by the pass's first draw.
    empty_draw: Option<wgpu::RenderPipeline>,
    /// Every texel of the multisample attachment the pass resolves; `None`
    /// for a pass that resolves nothing.
    resolved: Option<TexelRect>,
    /// Whether the scissor last set covers less than `resolved`.
    narrowed: bool,
    /// The pass's stamp when its frame is timed.
    stamp: Option<PassStamp>,
    /// Whether the pass issued a draw.
    drew: bool,
    #[cfg(test)]
    scissors: &'e mut Vec<TexelRect>,
}

impl Drop for CountedPass<'_> {
    fn drop(&mut self) {
        if let Some(pipeline) = self.empty_draw.take() {
            self.set_pipeline(&pipeline);
            self.draw(0..3, 0..1);
        }
        if let Some(whole) = self.resolved
            && self.narrowed
        {
            self.set_scissor(whole);
        }
        if self.drew
            && let Some(stamp) = &self.stamp
        {
            stamp.mark_drawn();
        }
    }
}

impl CountedPass<'_> {
    /// The count `RenderTarget::begin_pass` gave this pass (ADR-0454 §1).
    pub(crate) const fn samples(&self) -> Samples {
        self.samples
    }

    /// What the depth attachment of this pass is for, if it has one.
    pub(crate) const fn depth_use(&self) -> DepthUse {
        self.depth_use
    }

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

    /// A pass takes its scissor in texels of its own attachment, never a
    /// recorded rect.
    #[expect(
        clippy::disallowed_methods,
        reason = "the one call of wgpu's scissor setter: every other takes a `TexelRect` here"
    )]
    pub(crate) fn set_scissor(&mut self, rect: TexelRect) {
        self.narrowed = self.resolved.is_some_and(|whole| rect != whole);
        #[cfg(test)]
        self.scissors.push(rect);
        self.pass
            .set_scissor_rect(rect.x(), rect.y(), rect.width(), rect.height());
    }

    /// Maps clip space onto the first `size` texels of the attachment, over the
    /// whole depth range. wgpu's own default is the whole attachment, which a
    /// pooled texture makes larger than what the pass draws.
    pub(crate) fn set_viewport(&mut self, (width, height): (u32, u32)) {
        self.pass
            .set_viewport(0.0, 0.0, width as f32, height as f32, 0.0, 1.0);
    }

    /// Maps clip space onto the square of `side` texels at `origin`, over the
    /// whole depth range: one tile of an atlas.
    pub(crate) fn set_viewport_tile(&mut self, origin: (u32, u32), side: u32) {
        let (left, top, side) = (origin.0 as f32, origin.1 as f32, side as f32);
        self.pass.set_viewport(left, top, side, side, 0.0, 1.0);
    }

    /// Maps clip space onto `rect`, over the whole depth range: one tile of a sheet.
    pub(crate) fn set_viewport_rect(&mut self, rect: TexelRect) {
        let [left, top, width, height] =
            [rect.x(), rect.y(), rect.width(), rect.height()].map(|side| side as f32);
        self.pass.set_viewport(left, top, width, height, 0.0, 1.0);
    }

    /// [`Self::set_viewport`] with every draw at `depth`, whatever its shader says: how a draw
    /// whose instances hold no depth takes its place among the occluders of the pass.
    pub(crate) fn set_viewport_at(&mut self, (width, height): (u32, u32), depth: f32) {
        self.pass
            .set_viewport(0.0, 0.0, width as f32, height as f32, depth, depth);
    }

    /// Lifts the next draw, one over `size` texels in depth state `depth`, a
    /// step above every single-coverage draw of the pass before it, so its
    /// triangles cover a sample once and still cover what those drew
    /// (ADR-0481 §2). A draw in another state neither tests nor writes depth,
    /// so it draws at whatever step the viewport is left at.
    pub(crate) fn step_single_coverage(&mut self, depth: PassDepth, (width, height): (u32, u32)) {
        if depth != PassDepth::SingleCoverage {
            return;
        }
        self.coverage_steps = self
            .coverage_steps
            .checked_add(1)
            .expect("BUG: pass_end caps single-coverage steps at u16::MAX");
        let z = SingleCoverage::depth_for_step(self.coverage_steps);
        self.pass
            .set_viewport(0.0, 0.0, width as f32, height as f32, z, z);
    }

    pub(crate) fn draw(&mut self, vertices: Range<u32>, instances: Range<u32>) {
        self.empty_draw = None;
        self.drew = true;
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
        self.empty_draw = None;
        self.drew = true;
        self.pass.draw_indexed(indices, base_vertex, instances);
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::{FrameEncoder, TexelRect};

    fn attachment(device: &wgpu::Device, sample_count: u32) -> wgpu::TextureView {
        device
            .create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: 16,
                    height: 8,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&wgpu::TextureViewDescriptor::default())
    }

    /// A pass that resolves its four samples and whose last scissor was
    /// narrower than the attachment sets the scissor over the whole
    /// attachment before it ends: wgpu's GLES backend resolves with a blit
    /// under the last scissor. A pass that resolves nothing, or whose
    /// scissor already covers the attachment, sets none.
    #[test]
    fn a_resolving_pass_ends_with_its_scissor_over_the_attachment() {
        let (device, _queue) = crate::tests::support::noop_device_and_queue();
        let samples = attachment(&device, 4);
        let resolve = attachment(&device, 1);
        let whole = TexelRect::whole((16, 8)).expect("a 16 by 8 attachment");
        let clip = TexelRect::try_new(2, 1, 4, 3).expect("a clip inside the attachment");
        // (case, resolves, the scissors the pass sets, the scissors it ends with)
        let cases: [(&str, bool, &[TexelRect], &[TexelRect]); 5] = [
            ("clipped last draw", true, &[clip], &[clip, whole]),
            ("clip then the whole", true, &[clip, whole], &[clip, whole]),
            (
                "whole then clip",
                true,
                &[whole, clip],
                &[whole, clip, whole],
            ),
            ("no scissor", true, &[], &[]),
            ("no resolve", false, &[clip], &[clip]),
        ];
        for (case, resolves, set, ends_with) in cases {
            let mut encoder = FrameEncoder::new(&device, None);
            {
                let mut pass = encoder.begin_render_pass(
                    "Test Pass",
                    &wgpu::RenderPassDescriptor {
                        label: None,
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &samples,
                            resolve_target: resolves.then_some(&resolve),
                            depth_slice: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        ..Default::default()
                    },
                );
                for rect in set {
                    pass.set_scissor(*rect);
                }
            }
            assert_eq!(encoder.scissors, ends_with, "{case}");
        }
    }
}
