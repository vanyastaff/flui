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
pub(crate) mod phases;
pub(crate) mod present_damage;
pub(crate) mod protocol;
mod region_cost;
pub(crate) mod retained_target;
mod sample_pass;

pub(crate) use crate::pipelines::variants::StrokeDepth;
#[cfg(all(test, feature = "testing"))]
pub(crate) use sample_pass::serves_four_samples;
pub(crate) use sample_pass::{PassGpu, TessellatedEdges};

/// A content target: the single-sample image drawn content lands in, and its
/// texture when a later pass may read it (a backdrop copy, a dst-read blend,
/// the seeding of a four-sample pass). A multisample attachment exists only
/// inside a pass that [`Self::begin_pass`] opens (ADR-0454 §2).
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
}
