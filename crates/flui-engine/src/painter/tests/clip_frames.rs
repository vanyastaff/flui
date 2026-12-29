//! The frames a clip readback renders: one painter over its target, what a
//! frame cost, and the contour a clip to a shape is compared with.

use super::*;
use crate::resources::memory::{DrawTick, MemoryClass, MemoryHolder as _};
use flui_foundation::geometry::Point;
use flui_painting::paint::{Path, PathCommand};

/// What one frame cost and what it left in its target.
pub(super) struct Rendered {
    pub(super) work: crate::device::encoder::GpuWork,
    /// The work the frame's clip masks took
    /// (`GpuResources::charge_clip_work`).
    pub(super) clip_work: usize,
    /// The segments of the frame drawn by the pass that tests depth.
    pub(super) early_z_passes: usize,
    pub(super) pixels: Vec<u8>,
}

/// One painter and its target, for the frames of one test.
pub(super) struct Stage {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    painter: FramePainter,
    target: wgpu::Texture,
    size: (u32, u32),
}

impl Stage {
    pub(super) fn new(size: (u32, u32)) -> Self {
        let (device, queue) = test_device_and_queue();
        Self::on(device, queue, size)
    }

    /// A stage on a device that blends from two sources, or from one; `None` where the adapter
    /// has none of the first kind.
    pub(super) fn with_two_blend_sources(two: bool, size: (u32, u32)) -> Option<Self> {
        let features = if two {
            wgpu::Features::DUAL_SOURCE_BLENDING
        } else {
            wgpu::Features::empty()
        };
        let (device, queue) =
            crate::tests::support::try_device_with_features("Blend Stage", features)?;
        Some(Self::on(device, queue, size))
    }

    fn on(device: Arc<wgpu::Device>, queue: Arc<wgpu::Queue>, size: (u32, u32)) -> Self {
        let (target, _view) = crate::tests::support::create_target(
            &device,
            "clip readback",
            size.0,
            size.1,
            READBACK_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let painter = FramePainter::with_shared_device(
            Arc::clone(&device),
            Arc::clone(&queue),
            READBACK_FORMAT,
            size,
        );
        Self {
            device,
            queue,
            painter,
            target,
            size,
        }
    }

    /// How many pipelines were built since it was last asked.
    pub(super) fn take_pipeline_builds(&self) -> u32 {
        self.painter.take_pipeline_builds()
    }

    /// The paths whose triangles stay on the GPU.
    pub(super) fn resident_paths(&self) -> usize {
        self.painter.batcher.path_cache.resident_count()
    }

    /// The elements the scratch of the replay has room for.
    pub(super) fn replay_scratch(&self) -> usize {
        self.painter.replay.retained_scratch_capacity()
    }

    /// One frame over a black target, which cuts the clip masks it reads.
    pub(super) fn frame(
        &mut self,
        draw: impl FnOnce(&mut FramePainter),
    ) -> crate::error::Result<Rendered> {
        let every = DrawTick::from_count(u64::MAX);
        let kept = &mut self.painter.replay.clips.kept;
        let _ = kept.evict_oldest(MemoryClass::Cache, every, u64::MAX);
        self.next_frame(draw)
    }

    /// One frame, its boxes drawn whole or in their two parts (`replay/quad.rs`).
    pub(super) fn boxes(
        &mut self,
        are_whole: bool,
        draw: impl FnOnce(&mut FramePainter),
    ) -> Rendered {
        self.painter.replay.quads.draws_boxes_whole = are_whole;
        self.frame(draw).expect("the frame renders")
    }

    /// Registers two texels, one of them translucent, as the texture `id` of an application.
    pub(super) fn lend(&mut self, id: flui_painting::paint::TextureId) {
        use super::external_texture::{external_descriptor, external_pixels};
        use crate::resources::external_textures::{ExternalAlpha, ExternalSampling};
        let texels = [255, 0, 0, 255, 0, 0, 255, 120];
        let texture = external_pixels(&self.device, &self.queue, 2, &texels);
        let described = external_descriptor(ExternalAlpha::Straight, ExternalSampling::Linear);
        let registry = self.painter.external_texture_registry_mut();
        registry
            .register(id, texture, described)
            .expect("two texels are a texture");
    }

    /// One frame whose every segment is left to the ordered pass, none to one with occluders.
    pub(super) fn in_order(&mut self, draw: impl FnOnce(&mut FramePainter)) -> Rendered {
        self.painter.replay.early_z.draws_in_order = true;
        let frame = self.frame(draw).expect("the frame renders");
        self.painter.replay.early_z.draws_in_order = false;
        frame
    }

    /// One frame over a black target, which may read the clip masks of the
    /// frames before it.
    pub(super) fn next_frame(
        &mut self,
        draw: impl FnOnce(&mut FramePainter),
    ) -> crate::error::Result<Rendered> {
        let passes_before = self.painter.replay.early_z_passes();
        let (encoder, clip_work) = self.encode(draw)?;
        let early_z_passes = self.painter.replay.early_z_passes() - passes_before;
        let work = encoder.work();
        let submitted = self.painter.submit_encoder(encoder).map(drop);
        if submitted.is_ok() {
            self.painter.commit_frame();
        }
        self.painter.finish_frame();
        submitted?;
        Ok(Rendered {
            work,
            clip_work,
            early_z_passes,
            pixels: crate::tests::support::readback_bytes(
                &self.device,
                &self.queue,
                &self.target,
                self.size.0,
                self.size.1,
            ),
        })
    }

    /// A frame that is encoded and then lost before its submission, and the
    /// memory the painter held in between.
    pub(super) fn lost_frame(
        &mut self,
        draw: impl FnOnce(&mut FramePainter),
    ) -> crate::error::Result<flui_foundation::EngineMemory> {
        let (encoder, _) = self.encode(draw)?;
        let open = self.painter.memory_snapshot();
        drop(encoder);
        self.painter.finish_frame();
        Ok(open)
    }

    /// Records and encodes a frame, and says what its clip masks took. A frame
    /// that is refused is finished.
    fn encode(
        &mut self,
        draw: impl FnOnce(&mut FramePainter),
    ) -> crate::error::Result<(crate::device::encoder::FrameEncoder, usize)> {
        let mut encoder = crate::device::encoder::FrameEncoder::new(&self.device, None);
        self.painter.begin_frame()?;
        draw(&mut self.painter);
        let encoded = self.painter.render_to_texture_with_load(
            &self.target,
            wgpu::LoadOp::Clear(wgpu::Color::BLACK),
            &mut encoder,
        );
        let clip_work = self.painter.resources.frame_clip_work();
        if encoded.is_err() {
            self.painter.finish_frame();
        }
        encoded.map(|()| (encoder, clip_work))
    }

    /// The clip masks kept for the frames to come.
    pub(super) fn kept_masks(&self) -> usize {
        self.painter.replay.clips.kept.len()
    }

    pub(super) fn painter(&mut self) -> &mut FramePainter {
        &mut self.painter
    }
}

/// The curves of `path` in a path rebuilt command by command: no shape, so a
/// clip to it resolves edge by edge whatever shape made the curves.
pub(super) fn contour_of(path: &Path) -> Path {
    let mut contour = Path::new();
    for command in path.commands() {
        match command {
            PathCommand::MoveTo(point) => contour.move_to(point),
            PathCommand::LineTo(point) => contour.line_to(point),
            PathCommand::QuadraticTo(control, end) => contour.quadratic_bezier_to(control, end),
            PathCommand::CubicTo(first, second, end) => contour.cubic_to(first, second, end),
            PathCommand::Close => contour.close(),
        }
    }
    assert_eq!(
        crate::record::path_shape::PathShape::of(&contour),
        None,
        "a contour is no shape"
    );
    contour
}

/// How far a pixel's coverage in a mask may stand from what the shape's own
/// cut leaves of it: a mask counts 64 samples, up to 30 of 255 off the area,
/// and a slot is the nearer of the two (ADR-0489).
pub(super) const SAMPLED: u8 = 30;

/// How far the fill of a shape's own draw stands from the area a pixel has
/// inside it: the fill feathers its edge by a smoothstep across one pixel
/// (`sdfToAlpha`), which leaves the area's straight ramp by at most 0.0962 of
/// a pixel's coverage, 0.211 of the way in from either end.
pub(super) const RAMP: u8 = 25;

/// How far the fill of a tessellated path stands from the area a pixel has
/// inside it: a tessellated pass resolves four samples a pixel
/// (`Samples::Four`, ADR-0454), so its coverage moves in quarters.
pub(super) const FOUR_SAMPLES: u8 = 64;

/// A clip no frame takes: its contours are past the work a frame's masks may
/// take (ADR-0499 §4). Each curve crosses a target of 96 pixels twice, some
/// 200 pieces of it.
pub(super) fn past_the_work_of_a_frame() -> Path {
    let mut scribble = Path::new();
    scribble.move_to(Point::new(0.0, 0.0));
    for _ in 0..20_000 {
        scribble.cubic_to(
            Point::new(300.0, 90.0),
            Point::new(-200.0, 90.0),
            Point::new(90.0, 0.0),
        );
        scribble.line_to(Point::new(0.0, 0.0));
    }
    scribble
}
