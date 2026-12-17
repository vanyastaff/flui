//! What a frame is rendered into and how much of it: the damage that bounds a
//! partial frame, the cost model that picks how it is redrawn, the retained
//! target that holds the last frame, the render target of one pass, the
//! protocol that turns a frame plan into GPU work, what a presented frame
//! tells the compositor it changed, and what a committed frame reports of the
//! painter's context-wide work.

pub(crate) mod clear;
pub(crate) mod damage;
pub(crate) mod debug_group;
pub(crate) mod encode_worker;
pub(crate) mod encoder;
pub(crate) mod painter_reports;
pub(crate) mod present_damage;
pub(crate) mod protocol;
mod region_cost;
pub(crate) mod retained_target;

/// Single-sample destination image passed into [`crate::painter::FramePainter`]
/// before the painter acquires the 4x MSAA content attachment that resolves
/// into it (ADR-0454 §2).
#[derive(Clone, Copy)]
pub(crate) struct FrameDestination<'a> {
    /// Single-sample resolved image view.
    pub(crate) view: &'a wgpu::TextureView,
    /// Optional single-sample backing texture for backdrop copies and `LoadOp::Load`
    /// seeding.
    pub(crate) texture: Option<&'a wgpu::Texture>,
}

impl<'a> FrameDestination<'a> {
    #[inline]
    pub(crate) fn sampleable(view: &'a wgpu::TextureView, texture: &'a wgpu::Texture) -> Self {
        Self {
            view,
            texture: Some(texture),
        }
    }

    #[inline]
    #[cfg(feature = "testing")]
    pub(crate) fn view_only(view: &'a wgpu::TextureView) -> Self {
        Self {
            view,
            texture: None,
        }
    }
}

/// The 4x MSAA content attachment and its single-sample resolved image
/// (ADR-0454 §2), plus an optional back-reference to the single-sample
/// [`wgpu::Texture`] for passes that sample it as a backdrop.
///
/// `RenderTarget<'a>` is a lightweight, frame-scoped parameter; it carries no
/// ownership and must not be stored inside any IR type.
#[derive(Clone, Copy)]
pub(crate) struct RenderTarget<'a> {
    /// The 4-sample multisample attachment view passed to
    /// `RenderPassColorAttachment::view`.
    pub(crate) msaa_view: &'a wgpu::TextureView,
    /// The single-sample resolved image view (`resolve_target`).
    pub(crate) view: &'a wgpu::TextureView,
    /// The single-sample backing `Texture`, present when a later pass is
    /// allowed to sample this target as a backdrop (dst-read blend modes).
    pub(crate) texture: Option<&'a wgpu::Texture>,
    /// Whether the multisample samples must be stored after the current pass.
    pub(crate) store: wgpu::StoreOp,
    /// Whether the current pass resolves `msaa_view` into `view`.
    pub(crate) resolve: bool,
}

impl<'a> RenderTarget<'a> {
    /// Construct a content target that may be sampled back by a later pass.
    #[inline]
    pub(crate) fn sampleable(
        msaa_view: &'a wgpu::TextureView,
        view: &'a wgpu::TextureView,
        texture: &'a wgpu::Texture,
    ) -> Self {
        Self {
            msaa_view,
            view,
            texture: Some(texture),
            store: wgpu::StoreOp::Store,
            resolve: true,
        }
    }

    /// Construct a write-only content target without backdrop sampling.
    #[inline]
    pub(crate) fn view_only(msaa_view: &'a wgpu::TextureView, view: &'a wgpu::TextureView) -> Self {
        Self {
            msaa_view,
            view,
            texture: None,
            store: wgpu::StoreOp::Store,
            resolve: true,
        }
    }

    /// Return a copy for an intermediate pass inside a multi-pass target:
    /// stores the 4x samples and defers the resolve to a later pass.
    #[inline]
    pub(crate) const fn intermediate(mut self) -> Self {
        self.store = wgpu::StoreOp::Store;
        self.resolve = false;
        self
    }

    /// Return a copy with explicit `store` and `resolve` actions.
    #[inline]
    pub(crate) const fn with_ops(mut self, store: wgpu::StoreOp, resolve: bool) -> Self {
        self.store = store;
        self.resolve = resolve;
        self
    }

    /// Build the `RenderPassColorAttachment` for a pass drawing into this
    /// content target with `load`.
    #[inline]
    pub(crate) fn color_attachment(
        &self,
        load: wgpu::LoadOp<wgpu::Color>,
    ) -> wgpu::RenderPassColorAttachment<'a> {
        wgpu::RenderPassColorAttachment {
            view: self.msaa_view,
            resolve_target: self.resolve.then_some(self.view),
            depth_slice: None,
            ops: wgpu::Operations {
                load,
                store: self.store,
            },
        }
    }
}
