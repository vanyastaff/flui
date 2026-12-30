//! Content render target parameter passed to encoding passes (ADR-0454 §2, ADR-0458 §3 M1).

/// A content target: the single-sample image drawn content lands in, and its
/// texture when a later pass may read it (a backdrop copy, a dst-read blend,
/// the seeding of a four-sample pass). A multisample attachment exists only
/// inside a pass that `begin_pass` opens (ADR-0454 §2).
///
/// `RenderTarget<'a>` is a lightweight, frame-scoped parameter; it carries no
/// ownership and must not be stored inside any IR type.
#[derive(Clone, Copy)]
pub(crate) struct RenderTarget<'a> {
    /// The image's view, the attachment of a one-sample pass and the resolve
    /// target of a four-sample one.
    pub(crate) view: &'a wgpu::TextureView,
    /// The image's texture, present when a later pass is allowed to read
    /// this target.
    pub(crate) texture: Option<&'a wgpu::Texture>,
}

impl<'a> RenderTarget<'a> {
    /// Construct a target that may be read back by a later pass.
    #[inline]
    pub(crate) fn sampleable(view: &'a wgpu::TextureView, texture: &'a wgpu::Texture) -> Self {
        Self {
            view,
            texture: Some(texture),
        }
    }

    /// Construct a write-only target: no pass reads it, and a four-sample
    /// pass that would load it draws at one sample instead.
    #[inline]
    #[cfg(feature = "testing")]
    pub(crate) fn view_only(view: &'a wgpu::TextureView) -> Self {
        Self {
            view,
            texture: None,
        }
    }

    /// Opens a one-sample pass on this target: the image is its attachment,
    /// loaded with `load` and stored.
    pub(crate) fn begin_single_sample_pass<'e>(
        &self,
        encoder: &'e mut crate::device::encoder::FrameEncoder,
        label: &'static str,
        load: wgpu::LoadOp<wgpu::Color>,
    ) -> crate::device::encoder::CountedPass<'e> {
        encoder.begin_render_pass(
            label,
            &wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: self.view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            },
        )
    }
}
