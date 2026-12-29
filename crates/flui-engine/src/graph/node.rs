//! Node, resource, and pass descriptors for the declarative `RenderGraph`.

use std::ops::Range;

use smallvec::SmallVec;

/// Virtual texture handle inside a [`super::RenderGraph`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct TextureHandle(pub(crate) u32);

/// Virtual pass handle inside a [`super::RenderGraph`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct PassId(pub(crate) u32);

/// High-level category of a render graph pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PassKind {
    /// 2D vector, instanced quad, glyph, cached-image or coverage-mask pass.
    Render2d,
    /// Fullscreen or region image/color filter pass (blur, morphology, matrix).
    Filter,
    /// A texture-to-texture copy: the rect that the backdrop reads of a run
    /// sample; a render pass clears its target first only where the
    /// copy leaves texels unwritten.
    Copy,
    /// Layer, coverage, or presentation composite pass.
    Composite,
}

/// Descriptor for a transient virtual attachment allocated by the graph, of one
/// sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TransientTextureDesc {
    /// Width in physical pixels.
    pub(crate) width: u32,
    /// Height in physical pixels.
    pub(crate) height: u32,
    /// GPU format of the attachment.
    pub(crate) format: wgpu::TextureFormat,
}

/// Origin and lifetime backing of a virtual texture node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TextureBacking {
    /// External/persistent target (swapchain view, retained target, slot texture).
    Imported {
        /// Whether final contents must be preserved after the graph completes.
        exported: bool,
    },
    /// Frame-transient offscreen attachment eligible for aliasing and `Discard`.
    Transient(TransientTextureDesc),
}

/// Virtual texture metadata stored in the graph.
#[derive(Clone, Copy)]
pub(crate) struct TextureNode {
    pub(crate) label: &'static str,
    pub(crate) kind: TextureBacking,
}

impl std::fmt::Debug for TextureNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextureNode")
            .field("label", &self.label)
            .field("kind", &self.kind)
            .finish()
    }
}

/// Color attachment write declaration on a graph pass.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ColorWriteDecl {
    /// Virtual target texture written by this attachment slot.
    pub(crate) target: TextureHandle,
    /// Optional explicit clear color requested by the pass author.
    pub(crate) clear_color: Option<wgpu::Color>,
}

/// Declarative pass node recorded before graph compilation.
#[derive(Clone, Debug)]
pub(crate) struct PassNode {
    pub(crate) label: &'static str,
    pub(crate) kind: PassKind,
    /// Its part of what the passes of the graph read.
    pub(crate) reads: Range<usize>,
    pub(crate) color_writes: SmallVec<[ColorWriteDecl; 2]>,
}
