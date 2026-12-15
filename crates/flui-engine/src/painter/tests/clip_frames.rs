//! The frames a clip readback renders: one painter over its target, what a
//! frame cost, and the contour a clip to a shape is compared with.

use super::*;
use flui_painting::paint::{Path, PathCommand};

/// What one frame cost and what it left in its target.
pub(super) struct Rendered {
    pub(super) work: crate::frame::encoder::GpuWork,
    /// The clip membership work the frame admitted
    /// (`GpuResources::admit_clip_work`).
    pub(super) clip_work: usize,
    pub(super) pixels: Vec<u8>,
}

/// One painter and its target, for the frames of one test.
pub(super) struct Stage {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    painter: FramePainter,
    target: wgpu::Texture,
    view: wgpu::TextureView,
    size: (u32, u32),
}

impl Stage {
    pub(super) fn new(size: (u32, u32)) -> Self {
        let (device, queue) = test_device_and_queue();
        let (target, view) = crate::tests::support::create_target(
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
            view,
            size,
        }
    }

    /// One frame over a black target.
    pub(super) fn frame(
        &mut self,
        draw: impl FnOnce(&mut FramePainter),
    ) -> crate::error::Result<Rendered> {
        let mut encoder = crate::frame::encoder::FrameEncoder::new(&self.device, None);
        {
            let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
        }
        self.painter.begin_frame()?;
        draw(&mut self.painter);
        let rendered = self.painter.render_to_texture(&self.target, &mut encoder);
        let work = encoder.work();
        let clip_work = self.painter.resources.frame_clip_work();
        let submitted = rendered.and_then(|()| self.painter.submit_encoder(encoder).map(drop));
        self.painter.finish_frame();
        submitted?;
        Ok(Rendered {
            work,
            clip_work,
            pixels: crate::tests::support::readback_bytes(
                &self.device,
                &self.queue,
                &self.target,
                self.size.0,
                self.size.1,
            ),
        })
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

/// How far a pixel's coverage moves between a curve and its contour: a clip
/// flattens a contour to within 0.1 device pixels of the curve
/// (`record::clip_chain::flatten_path`), an edge that crosses a pixel along
/// its diagonal moves the pixel's coverage by that times the square root of
/// 2, which is 36 of 255, and each mask counts whole samples of its 64.
pub(super) const FLATTENED: u8 = 40;

/// How far a draw's clip slot stands from the area a pixel has inside the
/// clip: the slot feathers its edge by a smoothstep across one pixel
/// (`sdfToAlpha`), which leaves the area's straight ramp by at most 0.0962 of
/// a pixel's coverage, 0.211 of the way in from either end.
pub(super) const RAMP: u8 = 25;

/// How far the fill of a path stands from the area a pixel has inside it: a
/// path's fill is resolved from a tile of four samples a pixel
/// (`DrawItem::SsaaPath`), so its coverage moves in quarters.
pub(super) const TILE: u8 = 64;
