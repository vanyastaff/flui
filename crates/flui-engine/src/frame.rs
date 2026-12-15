//! What a frame is rendered into and how much of it: the damage that bounds a
//! partial frame, the cost model that picks how it is redrawn, the retained
//! target that holds the last frame, the render target of one pass, the
//! protocol that turns a frame plan into GPU work, what a presented frame
//! tells the compositor it changed, and what a committed frame reports of the
//! painter's context-wide work.

pub(crate) mod damage;
pub(crate) mod debug_group;
pub(crate) mod encode_worker;
pub(crate) mod encoder;
pub(crate) mod painter_reports;
pub(crate) mod present_damage;
pub(crate) mod protocol;
mod region_cost;
pub(crate) mod retained_target;

/// The surface (or a pooled offscreen) the current pass writes to, plus an
/// optional back-reference to the underlying [`wgpu::Texture`] for passes that
/// need to sample it as a backdrop.
///
/// `RenderTarget<'a>` is a lightweight, frame-scoped parameter; it carries no
/// ownership and must not be stored inside any IR type.
#[derive(Clone, Copy)]
pub(crate) struct RenderTarget<'a> {
    /// The `TextureView` passed to `RenderPassColorAttachment::view`.
    pub(crate) view: &'a wgpu::TextureView,
    /// The backing `Texture`, present when a later pass is allowed to sample
    /// this target as a backdrop (dst-read blend modes).
    pub(crate) texture: Option<&'a wgpu::Texture>,
}

impl<'a> RenderTarget<'a> {
    /// Construct a target that may be sampled back by a later pass.
    #[inline]
    pub(crate) fn sampleable(view: &'a wgpu::TextureView, texture: &'a wgpu::Texture) -> Self {
        Self {
            view,
            texture: Some(texture),
        }
    }

    /// Construct a write-only target without backdrop sampling.
    #[inline]
    #[cfg(feature = "testing")]
    pub(crate) fn view_only(view: &'a wgpu::TextureView) -> Self {
        Self {
            view,
            texture: None,
        }
    }
}
