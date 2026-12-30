//! Shader variant keys and blend-mode tables shared by shaders, recording, and
//! pipelines (ADR-0527, ADR-0458 §3 M7).

use flui_painting::paint::{BlendMode, CoverageClass, Paint};

use crate::shaders::ShaderText;

/// Texels in a row of the gradient stop texture: `GRADIENT_STOP_ROW_TEXELS` in
/// `shaders/gradients/stops.wgsl`. Its 16 KiB rows are a multiple of the 256
/// bytes a texture copy's row needs.
pub(crate) const GRADIENT_STOP_TEXTURE_WIDTH: u32 = 1024;

/// Bytes per gradient stop row in the RGBA32F lookup texture.
pub(crate) const GRADIENT_STOP_ROW_BYTES: usize = GRADIENT_STOP_TEXTURE_WIDTH as usize * 16;

/// The constants of a pipeline whose draws nothing cuts but their scissor: `may_be_clipped` of
/// `include/clip.wgsl`, which leaves the clip out of the shader.
pub(crate) const UNCLIPPED: &[(&str, f64)] = &[("may_be_clipped", 0.0)];

/// Pipeline key identifying a specific pipeline variant.
///
/// Uses bitflags for blend-enable state plus a [`BlendMode`] dimension.
/// The `blend_mode` is only meaningful when blending is enabled (the
/// [`Self::ALPHA_BLEND`] bit). Opaque keys carry `BlendMode::SrcOver` purely as
/// a canonical value so equal opaque keys hash equal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct PipelineKey {
    bits: u32,
    blend_mode: BlendMode,
}

impl PipelineKey {
    const ALPHA_BLEND: u32 = 1 << 0;

    /// Create opaque pipeline key (no blending, fastest).
    pub(crate) const fn opaque() -> Self {
        Self {
            bits: 0,
            blend_mode: BlendMode::SrcOver,
        }
    }

    /// Create an alpha-blending pipeline key for the default `SrcOver` mode.
    pub(crate) const fn alpha_blend() -> Self {
        Self {
            bits: Self::ALPHA_BLEND,
            blend_mode: BlendMode::SrcOver,
        }
    }

    /// Create an alpha-blending pipeline key for a specific fixed-function
    /// [`BlendMode`].
    pub(crate) fn with_blend(mode: BlendMode) -> Self {
        Self {
            bits: Self::ALPHA_BLEND,
            blend_mode: mode,
        }
    }

    /// The key a fill's tiles draw with under `mode` on a device of `sources`: `None` unless
    /// their coverage, which is worked out in the fragment stage, reaches the blender exactly.
    /// With two sources it does under every mode drawn in place but `Plus`, whose sum is
    /// clamped; with one, under the `Absorbing` class of [`BlendMode::coverage_class`]. Under
    /// another mode a colour that is mixed with a copy of what is under it is tiles all the same,
    /// apart, by the key of `SrcOver`, and the rest is triangles (ADR-0512 §4, ADR-0527 §4).
    pub(crate) fn for_tiles(mode: BlendMode, sources: BlendSources) -> Option<Self> {
        let is_exact = match mode.coverage_class() {
            CoverageClass::Absorbing => true,
            CoverageClass::Replacing | CoverageClass::Masking | CoverageClass::Advanced => {
                sources == BlendSources::Two && sources.draws_in_place(mode)
            }
            CoverageClass::Saturating => false,
        };
        is_exact.then(|| Self::with_blend(mode))
    }

    /// Check if pipeline requires alpha blending.
    pub(crate) fn is_alpha_blended(self) -> bool {
        self.bits & Self::ALPHA_BLEND != 0
    }

    /// The fixed-function blend mode this key selects (only meaningful when
    /// [`Self::is_alpha_blended`] is true).
    pub(crate) fn blend_mode(self) -> BlendMode {
        self.blend_mode
    }

    /// Build a pipeline key from a [`Paint`].
    pub(crate) fn from_paint(paint: &Paint) -> Self {
        let mode = paint.blend_mode;
        if mode == BlendMode::SrcOver {
            return if paint.color.is_opaque() {
                Self::opaque()
            } else {
                Self::alpha_blend()
            };
        }
        Self::with_blend(mode)
    }
}

/// Every mode with a blend state of one source (`blend_state_for`), which a pipeline cache of a
/// device with one is keyed by (ADR-0456 §6).
pub(crate) const COEFFICIENT_MODES: [BlendMode; 15] = [
    BlendMode::Clear,
    BlendMode::Src,
    BlendMode::Dst,
    BlendMode::SrcOver,
    BlendMode::DstOver,
    BlendMode::SrcIn,
    BlendMode::DstIn,
    BlendMode::SrcOut,
    BlendMode::DstOut,
    BlendMode::SrcAtop,
    BlendMode::DstAtop,
    BlendMode::Xor,
    BlendMode::Plus,
    BlendMode::Modulate,
    BlendMode::Screen,
];

/// How many colours a device's blender takes from the fragment stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum BlendSources {
    /// The source alone.
    One,
    /// The source and the weight of what is under it
    /// ([`wgpu::Features::DUAL_SOURCE_BLENDING`]).
    Two,
}

impl BlendSources {
    /// What `device` takes.
    pub(crate) fn of(device: &wgpu::Device) -> Self {
        if device
            .features()
            .contains(wgpu::Features::DUAL_SOURCE_BLENDING)
        {
            Self::Two
        } else {
            Self::One
        }
    }

    /// Whether a shape, a path, a gradient or an image under `mode` is drawn in the pass of its
    /// neighbours. One under another mode is drawn apart and mixed with a copy of what is under
    /// it (`DrawItem::AdvancedShape`).
    pub(crate) const fn draws_in_place(self, mode: BlendMode) -> bool {
        match self {
            Self::One => !mode.is_advanced(),
            Self::Two => !mode.is_advanced() || SourceFactor::of(mode).is_some(),
        }
    }

    /// Whether what a draw under `mode` leaves of a pixel it covers in part cannot reach the blender:
    /// `Plus` on every device, since no factor undoes its clamp, and the `Replacing` and `Masking` modes
    /// where no second source carries the coverage. The portable compositor mixes such a draw.
    pub(crate) fn needs_portable(self, mode: BlendMode) -> bool {
        match mode.coverage_class() {
            CoverageClass::Saturating => true,
            CoverageClass::Replacing | CoverageClass::Masking => self == Self::One,
            CoverageClass::Absorbing | CoverageClass::Advanced => false,
        }
    }
}

/// Whether `mode` lays a mask over a content: `Modulate`, which `ShaderMask` takes unless told, `DstIn` and
/// `SrcIn`. A gradient without an edge is drawn under them by a pipeline of its own on a device with one blend
/// source too (ADR-0527 §4). The other modes whose coverage does not fold stay with the portable
/// compositor there: no widget draws a gradient under them, and each would cost twelve pipelines more.
pub(crate) const fn lays_a_mask(mode: BlendMode) -> bool {
    matches!(
        mode,
        BlendMode::Modulate | BlendMode::DstIn | BlendMode::SrcIn
    )
}

// `Plus` holds alpha to 1 on a float target only in the portable compositor.
const _: () = assert!(!lays_a_mask(BlendMode::Plus));

/// Whether folding partial coverage into the source alpha gives a wrong
/// result for `mode`: the `Saturating`, `Replacing` and `Masking`
/// classes of [`BlendMode::coverage_class`].
///
/// An anti-aliased edge is `mix(dst, blend(src, dst), coverage)`. A shader that folds the
/// coverage into its premultiplied output has the blender compute
/// `S * (src * coverage) + D(src * coverage) * dst` instead. No source factor `S` reads the
/// source, so the source terms agree; the destination terms agree for every coverage exactly
/// where `D` is one, or one less the source or its alpha, which are the `Absorbing` modes. The
/// others need their coverage apart from their colour: by the weight a device with two blend
/// sources takes (`BlendKey::Weighted`), or in the portable compositor.
///
/// `Advanced` modes fold exactly too, and mix through a copy of what is under them.
pub(crate) fn coverage_must_not_fold(mode: BlendMode) -> bool {
    match mode.coverage_class() {
        CoverageClass::Saturating | CoverageClass::Replacing | CoverageClass::Masking => true,
        CoverageClass::Absorbing | CoverageClass::Advanced => false,
    }
}

/// What the blender multiplies the source by in a pipeline of two blend sources, which draws
/// each mode whose result is `source * factor + destination * weight` by one factor: the
/// weight, which the source alone gives, is the second source, and the fragment stage works it
/// out by the draw's mode (`include/fragment_weighted.wgsl`, ADR-0527 §2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SourceFactor {
    /// The source as it is.
    One,
    /// The source as far as there is a destination.
    DestinationAlpha,
    /// The source as far as there is no destination.
    OneMinusDestinationAlpha,
}

impl SourceFactor {
    /// The factor of `mode`, where it is drawn by a pipeline of two sources.
    ///
    /// `Multiply` has no state of one source, and the `Replacing` and `Masking` modes have none
    /// that keeps their coverage apart. `Dst`, `DstOver`, `DstOut` and `Xor` have an exact one,
    /// and share these pipelines because an interface hardly draws them: the second source costs a
    /// pixel up to three times what one does, and a mode's own pipelines cost every window some
    /// 2 MiB.
    ///
    /// `None` for `SrcOver`, `SrcAtop` and `Screen`, whose coverage folds into the source, and
    /// for `Plus`, whose clamp no second source undoes.
    /// `None` too for a mode that takes a minimum, a branch or a quotient of the destination,
    /// and for `Exclusion`, whose factor is the destination's own colour and would take a
    /// pipeline for itself.
    pub(crate) const fn of(mode: BlendMode) -> Option<Self> {
        Some(match mode {
            BlendMode::Clear
            | BlendMode::Src
            | BlendMode::Dst
            | BlendMode::DstIn
            | BlendMode::DstOut
            | BlendMode::Modulate => Self::One,
            BlendMode::SrcIn => Self::DestinationAlpha,
            BlendMode::DstOver
            | BlendMode::SrcOut
            | BlendMode::DstAtop
            | BlendMode::Xor
            | BlendMode::Multiply => Self::OneMinusDestinationAlpha,
            BlendMode::SrcOver
            | BlendMode::SrcAtop
            | BlendMode::Plus
            | BlendMode::Screen
            | BlendMode::Overlay
            | BlendMode::Darken
            | BlendMode::Lighten
            | BlendMode::ColorDodge
            | BlendMode::ColorBurn
            | BlendMode::HardLight
            | BlendMode::SoftLight
            | BlendMode::Difference
            | BlendMode::Exclusion
            | BlendMode::Hue
            | BlendMode::Saturation
            | BlendMode::Color
            | BlendMode::Luminosity => return None,
        })
    }
}

/// The number a weighted pipeline's fragment stage reads for a draw under
/// `mode`: its `BLEND_*` constant where such a pipeline draws it, and `0` for any other
/// mode, whose pipeline reads none.
pub(crate) fn weighted_mode_number(mode: BlendMode) -> u32 {
    if SourceFactor::of(mode).is_some() {
        crate::shaders::blend_mode_number(mode)
    } else {
        0
    }
}
/// The three WGSL assemblies of a coverage-correct shader: folded (works on
/// every device), weighted (needs `DUAL_SOURCE_BLENDING`)
/// and isolation (two unblended attachments for the modes a device cannot draw in place under a
/// partial coverage).
#[derive(Debug, Clone, Copy)]
pub(crate) struct CoverageShaderSources {
    /// Coverage folded into the source alpha. Compiles on every device.
    pub folded: ShaderText,
    /// The source and the weight of the destination, both by the draw's mode (ADR-0527 §2).
    /// Requires [`wgpu::Features::DUAL_SOURCE_BLENDING`] on the device that compiles it.
    pub weighted: ShaderText,
    /// Source and coverage on independent unblended attachments; `None` for a
    /// shader whose draws are never isolated.
    pub isolation: Option<ShaderText>,
}

/// Geometry input layout for a shader fill: a quad over bounds, a tessellated
/// mesh of positions, the tiles of a path, or a textured mesh, whose vertex entry and buffer
/// layout differ.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ShaderGeometryKind {
    /// Six vertices of the bounds, no buffer (`vs_main`).
    Quad,
    /// Positions in the bounds (`vs_mesh`).
    Mesh,
    /// The tiles of a path, whose pieces are its coverage (`vs_tiles`, ADR-0555).
    Tiles,
    /// Positions, points the shader is read at and colours (`vs_textured_mesh`).
    TexturedMesh,
}
