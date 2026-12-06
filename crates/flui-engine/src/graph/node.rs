//! Node, resource, and pass descriptors for the declarative `RenderGraph`.

use smallvec::SmallVec;

/// Virtual texture handle inside a [`super::RenderGraph`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct GraphTextureId(pub(crate) u32);

/// Virtual pass handle inside a [`super::RenderGraph`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct GraphPassId(pub(crate) u32);

/// High-level category of a render graph pass, shared across 2D and 3D stages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PassKind {
    /// Standalone background clear candidate for folding into the next draw pass.
    ClearOnly,
    /// 2D vector, instanced quad, glyph, or cached-image pass.
    Render2d,
    /// 3D perspective mesh or 2D-in-3D depth-tested pass.
    Render3d,
    /// Fullscreen or region image/color filter pass (blur, morphology, matrix).
    Filter,
    /// Layer, coverage, or presentation composite pass.
    Composite,
    /// Texture-to-texture copy or snapshot pass.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "exercised by RenderGraph backdrop-copy schedule compiler contracts"
        )
    )]
    Copy,
}

/// Descriptor for a transient virtual attachment allocated by the graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TransientTextureDesc {
    /// Width in physical pixels.
    pub(crate) width: u32,
    /// Height in physical pixels.
    pub(crate) height: u32,
    /// GPU format of the attachment.
    pub(crate) format: wgpu::TextureFormat,
    /// MSAA sample count (`1` or `4`).
    pub(crate) sample_count: u32,
}

/// Origin and lifetime backing of a virtual texture node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GraphTextureKind {
    /// External/persistent target (swapchain view, retained target, slot texture).
    Imported {
        /// Whether final contents must be preserved after the graph completes.
        exported: bool,
    },
    /// Frame-transient offscreen attachment eligible for aliasing and `Discard`.
    Transient(TransientTextureDesc),
}

/// Virtual texture metadata stored in the graph.
#[derive(Clone, Copy, Debug)]
pub(crate) struct GraphTextureNode {
    #[expect(
        dead_code,
        reason = "diagnostic label retained on GraphTextureNode for schedule inspection"
    )]
    pub(crate) label: &'static str,
    pub(crate) kind: GraphTextureKind,
}

/// Color attachment write declaration on a graph pass.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ColorWriteDecl {
    /// Virtual target texture written by this attachment slot.
    pub(crate) target: GraphTextureId,
    /// Optional explicit clear color requested by the pass author.
    pub(crate) clear_color: Option<wgpu::Color>,
    /// Optional MSAA resolve destination.
    pub(crate) resolve_target: Option<GraphTextureId>,
}

/// Depth attachment write declaration on a graph pass.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DepthWriteDecl {
    /// Virtual depth texture (`Depth32Float`).
    pub(crate) target: GraphTextureId,
    /// Initial depth clear value (`1.0` for standard Z, `0.0` for reverse-Z).
    pub(crate) clear_depth: Option<f32>,
}

/// Declarative pass node recorded before graph compilation.
#[derive(Clone, Debug)]
pub(crate) struct GraphPassNode {
    pub(crate) label: &'static str,
    pub(crate) kind: PassKind,
    pub(crate) reads: SmallVec<[GraphTextureId; 4]>,
    pub(crate) color_writes: SmallVec<[ColorWriteDecl; 2]>,
    pub(crate) depth_write: Option<DepthWriteDecl>,
    /// Force execution even if no exported target transitively depends on it.
    pub(crate) has_side_effects: bool,
}
