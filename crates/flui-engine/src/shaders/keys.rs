//! Shader variant keys and blend-mode tables shared by shaders, recording, and
//! pipelines (ADR-0456 §2, ADR-0458 §3 M7).

use flui_painting::paint::{BlendMode, Paint};

/// Texels in a row of the gradient stop texture: `GRADIENT_STOP_ROW_TEXELS` in
/// `shaders/gradients/stops.wgsl`. Its 16 KiB rows are a multiple of the 256
/// bytes a texture copy's row needs.
pub(crate) const GRADIENT_STOP_TEXTURE_WIDTH: u32 = 1024;

/// Bytes per gradient stop row in the RGBA32F lookup texture.
pub(crate) const GRADIENT_STOP_ROW_BYTES: usize = GRADIENT_STOP_TEXTURE_WIDTH as usize * 16;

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

    /// The key a fill's tiles draw with under `mode`: `None` unless partial
    /// coverage folds exactly into the source a fixed-function blend takes,
    /// which is the `Absorbing` class of [`BlendMode::coverage_class`]. The
    /// coverage of tiles is in their colour on every device, so a fill under
    /// another mode is drawn from triangles (ADR-0512 §4).
    pub(crate) fn for_tiles(mode: BlendMode) -> Option<Self> {
        use flui_painting::paint::CoverageClass;
        matches!(mode.coverage_class(), CoverageClass::Absorbing).then(|| Self::with_blend(mode))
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

/// Every fixed-function Porter-Duff mode a pipeline cache is keyed by
/// (ADR-0456 §6).
pub(crate) const PORTER_DUFF_MODES: [BlendMode; 14] = [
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
];

/// The Porter-Duff modes whose blend reads no destination alpha, other than
/// `SrcOver`: on a device with a second blend source one pipeline of a
/// shape or a gradient draws all seven (ADR-0456 §2).
pub(crate) const FOLDED_MODES: [BlendMode; 7] = [
    BlendMode::Clear,
    BlendMode::Src,
    BlendMode::Dst,
    BlendMode::DstIn,
    BlendMode::DstOut,
    BlendMode::Plus,
    BlendMode::Modulate,
];

/// The number a folded pipeline's fragment stage reads for a draw under
/// `mode`: its `BLEND_*` constant where `mode` folds, and `0` for any other
/// mode, whose pipeline reads none.
pub(crate) fn folded_mode_number(mode: BlendMode) -> u32 {
    if FOLDED_MODES.contains(&mode) {
        crate::shaders::blend_mode_number(mode)
    } else {
        0
    }
}

/// All three WGSL assemblies of a coverage-correct shader: folded (works on
/// every device), second-source (needs `DUAL_SOURCE_BLENDING`) and isolation
/// (two unblended attachments for destination-reading Porter-Duff modes).
#[derive(Debug, Clone, Copy)]
pub(crate) struct CoverageShaderSources {
    /// Coverage folded into the source alpha. Compiles on every device.
    pub folded: &'static str,
    /// Coverage emitted as `@blend_src(1)`. Requires
    /// [`wgpu::Features::DUAL_SOURCE_BLENDING`] on the device that compiles it.
    pub second_source: &'static str,
    /// Source and coverage on independent unblended attachments.
    pub isolation: &'static str,
    /// The `foldedBlendMode` function the folded-modes assembly reads the
    /// draw's mode with ([`CoverageShaderSources::folded_modes`]).
    pub folded_mode_reader: &'static str,
}

impl CoverageShaderSources {
    /// The assembly of the two blend sources of every mode of [`FOLDED_MODES`],
    /// chosen by the draw's mode (ADR-0456 §2).
    pub(crate) fn folded_modes(&self) -> String {
        let shared = self
            .second_source
            .strip_suffix(crate::shaders::FRAGMENT_SECOND_SOURCE)
            .expect("BUG: a second-source assembly ends with its entry point");
        [
            shared,
            self.folded_mode_reader,
            crate::shaders::FRAGMENT_FOLDED_MODES,
        ]
        .concat()
    }
}

/// Geometry input layout for a shader fill: a quad over bounds, a tessellated
/// mesh of positions, or a textured mesh, whose vertex entry and buffer
/// layout differ.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ShaderGeometryKind {
    /// Six vertices of the bounds, no buffer (`vs_main`).
    Quad,
    /// Positions in the bounds (`vs_mesh`).
    Mesh,
    /// Positions, sample points and colours (`vs_textured_mesh`); only the
    /// image shader has the entry.
    TexturedMesh,
}
