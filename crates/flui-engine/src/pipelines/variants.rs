//! The variants of the tessellated shape pipeline, one per [`PipelineKey`] and
//! pass sample count: blend enabled or not and the fixed-function blend mode,
//! at the [`Samples`] of the pass the pipeline is set on (ADR-0454 §1).
//!
//! [`PipelineVariants`] creates a variant the first time a key and count are
//! asked for and keeps it for the life of the device, so a draw never builds a
//! pipeline it has built before; it also owns the viewport and clip bind-group
//! layouts every variant is created against. [`PipelineKey::from_paint`]
//! decides which variant a [`Paint`] needs, and the free functions are the mode
//! tables for how a mode blends (`blend_state_for`, `coverage_blend_state_for`)
//! and whether its coverage folds into alpha (`coverage_must_not_fold`,
//! `needs_portable`). The name is `Variants`, not `Cache`, because
//! `wgpu::PipelineCache` is the driver's compiled-pipeline cache that
//! `pipelines/store.rs` keeps between runs.

use rustc_hash::FxHashMap;

use flui_painting::{paint::BlendMode, paint::CoverageClass, paint::Paint};
use wgpu::RenderPipeline;

use crate::pipelines::PipelineDevice;

/// Multisample count for a pipeline target (ADR-0454 §1).
///
/// A pass draws at `Four` when its runs hold tessellated geometry and at `One`
/// otherwise (ADR-0454 §3); a pipeline set on a pass has the pass's count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Samples {
    One,
    Four,
}

impl Samples {
    /// Sample count passed to `wgpu::MultisampleState::count`.
    #[inline]
    pub(crate) const fn count(self) -> u32 {
        match self {
            Self::One => 1,
            Self::Four => 4,
        }
    }

    /// The position of this count in a pair indexed `[One, Four]`.
    #[inline]
    pub(crate) const fn index(self) -> usize {
        match self {
            Self::One => 0,
            Self::Four => 1,
        }
    }
}

/// Whether a tessellated stroke requires per-sample single-coverage depth
/// testing (ADR-0481 §1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SingleCoverage {
    /// Applying the per-sample blend twice equals applying it once.
    NotNeeded,
    /// Overlapping triangles of this draw would double-blend a sample.
    Required,
}

impl SingleCoverage {
    /// Maximum single-coverage depth steps a single pass can encode in
    /// `Depth16Unorm` (`1..=65_535`, ADR-0481 §2).
    pub(crate) const MAX_STEPS_PER_PASS: usize = u16::MAX as usize;

    /// Depth value for a 1-based monotonic `step` (`1..=65_535`) passed to
    /// `RenderPass::set_viewport(..., z, z)` (ADR-0481 §2).
    #[inline]
    pub(crate) fn depth_for_step(step: u16) -> f32 {
        debug_assert!(step >= 1, "single-coverage depth steps are 1-based");
        f32::from(step) / f32::from(u16::MAX)
    }
}

/// Whether a render pass carries a transient `Depth16Unorm` attachment for
/// single-coverage strokes (ADR-0481 §2 & §3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum StrokeDepth {
    /// The pass has no stroke depth attachment.
    Absent,
    /// The pass carries a transient `Depth16Unorm` attachment cleared to `0.0`.
    Present,
}

impl StrokeDepth {
    /// `Present` when `present` holds.
    #[inline]
    pub(crate) const fn from_present(present: bool) -> Self {
        if present { Self::Present } else { Self::Absent }
    }

    /// The position of this state in a pair indexed `[Absent, Present]`.
    #[inline]
    pub(crate) const fn index(self) -> usize {
        match self {
            Self::Absent => 0,
            Self::Present => 1,
        }
    }
}

/// Depth-stencil state of a pipeline in a 2D pass (ADR-0481 §4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PassDepth {
    /// No depth attachment (`StrokeDepth::Absent`).
    None,
    /// `Depth16Unorm` attached, passthrough (`Always`, write off) for fills and
    /// non-stroke draws sharing a `StrokeDepth::Present` pass.
    Passthrough,
    /// `Depth16Unorm` attached, single-coverage (`Greater`, write on) for
    /// `SingleCoverage::Required` strokes.
    SingleCoverage,
}

impl PassDepth {
    /// Depth state a pipeline needs for a draw with `single_coverage` in a pass
    /// with `stroke_depth`.
    #[inline]
    pub(crate) const fn for_draw(
        stroke_depth: StrokeDepth,
        single_coverage: SingleCoverage,
    ) -> Self {
        match (stroke_depth, single_coverage) {
            (StrokeDepth::Absent, _) => Self::None,
            (StrokeDepth::Present, SingleCoverage::NotNeeded) => Self::Passthrough,
            (StrokeDepth::Present, SingleCoverage::Required) => Self::SingleCoverage,
        }
    }

    /// Passthrough depth state for non-stroke draws in a pass with
    /// `stroke_depth`.
    #[inline]
    pub(crate) const fn passthrough(stroke_depth: StrokeDepth) -> Self {
        match stroke_depth {
            StrokeDepth::Absent => Self::None,
            StrokeDepth::Present => Self::Passthrough,
        }
    }

    /// Single-coverage depth state for stroke-only passes (`isolation_pass`,
    /// `replay_shader_fill`) with `stroke_depth`.
    #[inline]
    pub(crate) const fn single_coverage(stroke_depth: StrokeDepth) -> Self {
        match stroke_depth {
            StrokeDepth::Absent => Self::None,
            StrokeDepth::Present => Self::SingleCoverage,
        }
    }

    /// The `wgpu::DepthStencilState` matching this depth mode.
    pub(crate) fn state(self) -> Option<wgpu::DepthStencilState> {
        match self {
            Self::None => None,
            Self::Passthrough => Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth16Unorm,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            Self::SingleCoverage => Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth16Unorm,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Greater),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
        }
    }
}

/// Pipeline key identifying a specific pipeline variant
///
/// Uses bitflags for blend-enable state plus a [`BlendMode`] dimension. The
/// tessellated path caches its pipelines by the [`BlendKey`] the key resolves
/// to on the device (`BlendKey::of_key`): one per fixed-function mode, and
/// one for the modes a second blend source folds (ADR-0456 §2).
///
/// The `blend_mode` is only meaningful when blending is enabled (the
/// [`Self::ALPHA_BLEND`] bit). Opaque keys carry `BlendMode::SrcOver` purely as
/// a canonical value so equal opaque keys hash equal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct PipelineKey {
    bits: u32,
    /// Fixed-function blend mode for the color target. Only consulted when
    /// [`Self::is_alpha_blended`] is true.
    blend_mode: BlendMode,
}

impl PipelineKey {
    // Feature flags
    const ALPHA_BLEND: u32 = 1 << 0; // Requires alpha blending

    /// Create opaque pipeline key (no blending, fastest)
    pub(crate) fn opaque() -> Self {
        Self {
            bits: 0,
            blend_mode: BlendMode::SrcOver,
        }
    }

    /// Create an alpha-blending pipeline key for the default `SrcOver` mode.
    pub(crate) fn alpha_blend() -> Self {
        Self {
            bits: Self::ALPHA_BLEND,
            blend_mode: BlendMode::SrcOver,
        }
    }

    /// Create an alpha-blending pipeline key for a specific fixed-function
    /// [`BlendMode`].
    ///
    /// Intended for fixed-function Porter-Duff modes. Advanced (dst-read) modes
    /// may also be passed, but the tessellated record path intercepts them via
    /// [`BlendMode::is_advanced`] (see `DrawBatcher::add_tessellated_with_key`)
    /// before the key reaches [`PipelineVariants`], so an advanced key never selects
    /// a fixed-function pipeline.
    pub(crate) fn with_blend(mode: BlendMode) -> Self {
        Self {
            bits: Self::ALPHA_BLEND,
            blend_mode: mode,
        }
    }

    /// Check if pipeline requires alpha blending
    pub(crate) fn is_alpha_blended(self) -> bool {
        self.bits & Self::ALPHA_BLEND != 0
    }

    /// The fixed-function blend mode this key selects (only meaningful when
    /// [`Self::is_alpha_blended`] is true).
    pub(crate) fn blend_mode(self) -> BlendMode {
        self.blend_mode
    }
}

/// Every fixed-function mode [`blend_state_for`] maps: the modes a pipeline
/// is keyed by, which a warm-up builds each keyed cache for (ADR-0456 §6).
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
/// shape or a gradient draws all seven, its fragment stage choosing the two
/// sources by the draw's mode (ADR-0456 §2). `SrcOver` keeps a
/// fixed-function pipeline of its own, built with the set a first frame
/// draws with, and its fragment stage chooses nothing.
pub(crate) const FOLDED_MODES: [BlendMode; 7] = [
    BlendMode::Clear,
    BlendMode::Src,
    BlendMode::Dst,
    BlendMode::DstIn,
    BlendMode::DstOut,
    BlendMode::Plus,
    BlendMode::Modulate,
];

/// Whether `device` folds the modes of [`FOLDED_MODES`] into one pipeline:
/// it has a second blend source.
pub(crate) fn folds_porter_duff(device: &wgpu::Device) -> bool {
    device
        .features()
        .contains(wgpu::Features::DUAL_SOURCE_BLENDING)
}

/// The blend a coverage-correct pipeline (a shape's or a gradient's) is
/// built for, and so the key of its cache beside the pass sample count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum BlendKey {
    /// No blending: an opaque shape.
    Opaque,
    /// One mode's fixed-function state.
    Fixed(BlendMode),
    /// Every mode of [`FOLDED_MODES`], under [`folded_blend_state`]: the
    /// fragment stage reads the draw's mode and computes both sources.
    Folded,
}

impl BlendKey {
    /// The pipeline a blended draw under `mode` takes, on a device that
    /// folds ([`folds_porter_duff`]) or not.
    pub(crate) fn of_mode(mode: BlendMode, folds: bool) -> Self {
        if folds && FOLDED_MODES.contains(&mode) {
            Self::Folded
        } else {
            Self::Fixed(mode)
        }
    }

    /// The pipeline a shape drawn with `key` takes.
    pub(crate) fn of_key(key: PipelineKey, folds: bool) -> Self {
        if key.is_alpha_blended() {
            Self::of_mode(key.blend_mode(), folds)
        } else {
            Self::Opaque
        }
    }
}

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

/// The one blend state of a folded pipeline: the fragment stage hands the
/// blender `coverage * source` and the destination's weight as its two
/// sources, so the result is `src0 + dst * src1` (ADR-0456 §2).
pub(crate) fn folded_blend_state() -> wgpu::BlendState {
    let component = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::Src1,
        operation: wgpu::BlendOperation::Add,
    };
    wgpu::BlendState {
        color: component,
        alpha: component,
    }
}

/// Map a fixed-function Porter-Duff [`BlendMode`] to its premultiplied-alpha
/// [`wgpu::BlendState`].
///
/// These factors assume PREMULTIPLIED source and destination color (the
/// tessellated `shape.wgsl` fragment emits `rgb * a`), which is the only form in
/// which fixed-function Porter-Duff blending is correct. Color and alpha
/// components use identical factors unless a mode requires otherwise.
///
/// `SrcOver` is exactly [`wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING`].
///
/// Advanced (separable/non-separable, dst-reading) modes have no fixed-function
/// blend state, and answer `None`: shape records divert to
/// `DrawItem::AdvancedShape` before a pipeline key is built (see
/// `DrawBatcher::add_tessellated_with_key`), and a shader fill draws `SrcOver`
/// into an isolated target, so a caller names the routing that kept the mode
/// away rather than drawing it as `SrcOver`.
pub(crate) fn blend_state_for(mode: BlendMode) -> Option<wgpu::BlendState> {
    use wgpu::{BlendComponent, BlendFactor, BlendOperation, BlendState};

    // Helper: build a BlendState whose color and alpha components share the
    // same (src, dst) factors with the Add operation.
    let same = |src: BlendFactor, dst: BlendFactor| BlendState {
        color: BlendComponent {
            src_factor: src,
            dst_factor: dst,
            operation: BlendOperation::Add,
        },
        alpha: BlendComponent {
            src_factor: src,
            dst_factor: dst,
            operation: BlendOperation::Add,
        },
    };

    Some(match mode {
        BlendMode::Clear => same(BlendFactor::Zero, BlendFactor::Zero),
        BlendMode::Src => same(BlendFactor::One, BlendFactor::Zero),
        BlendMode::Dst => same(BlendFactor::Zero, BlendFactor::One),
        BlendMode::SrcOver => same(BlendFactor::One, BlendFactor::OneMinusSrcAlpha),
        BlendMode::DstOver => same(BlendFactor::OneMinusDstAlpha, BlendFactor::One),
        BlendMode::SrcIn => same(BlendFactor::DstAlpha, BlendFactor::Zero),
        BlendMode::DstIn => same(BlendFactor::Zero, BlendFactor::SrcAlpha),
        BlendMode::SrcOut => same(BlendFactor::OneMinusDstAlpha, BlendFactor::Zero),
        BlendMode::DstOut => same(BlendFactor::Zero, BlendFactor::OneMinusSrcAlpha),
        BlendMode::SrcAtop => same(BlendFactor::DstAlpha, BlendFactor::OneMinusSrcAlpha),
        BlendMode::DstAtop => same(BlendFactor::OneMinusDstAlpha, BlendFactor::SrcAlpha),
        BlendMode::Xor => same(BlendFactor::OneMinusDstAlpha, BlendFactor::OneMinusSrcAlpha),
        // Plus / Lighter: additive.
        BlendMode::Plus => same(BlendFactor::One, BlendFactor::One),
        // Modulate: src * dst. The color channels multiply by the destination
        // color; alpha multiplies by destination alpha.
        BlendMode::Modulate => BlendState {
            color: BlendComponent {
                src_factor: BlendFactor::Dst,
                dst_factor: BlendFactor::Zero,
                operation: BlendOperation::Add,
            },
            alpha: BlendComponent {
                src_factor: BlendFactor::DstAlpha,
                dst_factor: BlendFactor::Zero,
                operation: BlendOperation::Add,
            },
        },
        BlendMode::Screen
        | BlendMode::Overlay
        | BlendMode::Darken
        | BlendMode::Lighten
        | BlendMode::ColorDodge
        | BlendMode::ColorBurn
        | BlendMode::HardLight
        | BlendMode::SoftLight
        | BlendMode::Difference
        | BlendMode::Exclusion
        | BlendMode::Multiply
        | BlendMode::Hue
        | BlendMode::Saturation
        | BlendMode::Color
        | BlendMode::Luminosity => return None,
    })
}

/// The `k` in a blend mode's destination factor `D = k * srcAlpha`, for the
/// modes where folding clip coverage into the source alpha is WRONG; `None`
/// for the modes where it is exact.
///
/// ## Why folding is not always exact
///
/// The shape shader reports partial clip coverage by scaling its premultiplied
/// output, so the blender computes
///
/// ```text
/// S * (src * coverage) + D(alpha * coverage) * dst
/// ```
///
/// where the coverage-correct answer is
///
/// ```text
/// mix(dst, S * src + D(alpha) * dst, coverage)
/// ```
///
/// The SOURCE halves always agree: no mode's source factor `S` reads source
/// alpha (they read `0`, `1`, `dstAlpha`, `1 - dstAlpha`, or `dst`), so the
/// `coverage` scale factors straight out. The DESTINATION halves agree iff
/// `D(alpha * coverage) == 1 - coverage * (1 - D(alpha))` for all inputs,
/// which holds exactly when `D` has the absorbing form `1 - k*srcAlpha` (or is
/// `One`). Those modes return `None` here and need no correction.
///
/// The rest have `D = k * srcAlpha`, and `k` is what this returns. They are
/// the `Replacing` and `Masking` classes of [`BlendMode::coverage_class`]:
///
/// | `k`   | destination factor | class       | modes                                     |
/// |-------|--------------------|-------------|-------------------------------------------|
/// | `0.0` | `Zero`             | `Replacing` | `Clear`, `Src`, `SrcIn`, `SrcOut`, `Modulate` |
/// | `1.0` | `SrcAlpha`         | `Masking`   | `DstIn`, `DstAtop`                        |
///
/// Note `DstOut` is in neither list: it is the erase-by-alpha mode one would
/// expect to break alongside `Clear`, and its `(Zero, OneMinusSrcAlpha)` pair
/// has exactly the absorbing shape, so it is already correct.
///
/// The value is handed to `include/fragment_second_source.wgsl` as the
/// `destination_alpha_scale` overridable constant, which turns it into the
/// second blend source `coverage * (1 - k*alpha)`;
/// [`coverage_blend_state_for`] pairs that with `dst_factor = OneMinusSrc1`.
///
/// Advanced (dst-reading) modes never reach a fixed-function blend state and
/// return `None`, as does `Plus`, whose saturation no blend factor corrects.
pub(crate) fn destination_alpha_scale_for(mode: BlendMode) -> Option<f32> {
    match mode.coverage_class() {
        CoverageClass::Replacing => Some(0.0),
        CoverageClass::Masking => Some(1.0),
        CoverageClass::Absorbing | CoverageClass::Saturating | CoverageClass::Advanced => None,
    }
}

/// Whether folding partial coverage into the source alpha gives a wrong
/// result for `mode`, so an anti-aliased edge must composite
/// `mix(destination, blend(source, destination), coverage)` with the coverage
/// kept apart from the source: the `Saturating`, `Replacing` and `Masking`
/// classes of [`BlendMode::coverage_class`].
///
/// `Absorbing` modes fold exactly. `Advanced` modes fold exactly too, and
/// composite through a destination read of their own.
pub(crate) fn coverage_must_not_fold(mode: BlendMode) -> bool {
    match mode.coverage_class() {
        CoverageClass::Saturating | CoverageClass::Replacing | CoverageClass::Masking => true,
        CoverageClass::Absorbing | CoverageClass::Advanced => false,
    }
}

/// Whether a tessellated draw or a gradient with `mode` under anti-aliased
/// coverage needs the portable compositor: `Plus` always, since no blend
/// factor undoes its clamp, and the `Replacing` and `Masking` modes when the
/// device has no second blend source to carry the coverage.
///
/// A gradient's edge is always anti-aliased, so a gradient under such a mode
/// is never drawn by a pipeline keyed by that mode.
pub(crate) fn needs_portable(device: &wgpu::Device, mode: BlendMode) -> bool {
    match mode.coverage_class() {
        CoverageClass::Saturating => true,
        CoverageClass::Replacing | CoverageClass::Masking => !device
            .features()
            .contains(wgpu::Features::DUAL_SOURCE_BLENDING),
        CoverageClass::Absorbing | CoverageClass::Advanced => false,
    }
}

/// [`blend_state_for`], corrected so partial coverage feathers the blend
/// instead of applying it at full strength.
///
/// Identical to [`blend_state_for`] except for the modes
/// [`destination_alpha_scale_for`] names: their destination factor becomes
/// `OneMinusSrc1`, which reads the coverage term
/// `include/fragment_second_source.wgsl` emits as its second blend source.
///
/// Only valid on a device with [`wgpu::Features::DUAL_SOURCE_BLENDING`], and
/// only paired with that shader. `PipelineVariants` owns both halves of that
/// pairing.
pub(crate) fn coverage_blend_state_for(mode: BlendMode) -> wgpu::BlendState {
    let folded = blend_state_for(mode)
        .expect("BUG: a mode with a coverage blend state has a fixed-function one");
    if destination_alpha_scale_for(mode).is_none() {
        return folded;
    }

    let feathered = |component: wgpu::BlendComponent| wgpu::BlendComponent {
        dst_factor: wgpu::BlendFactor::OneMinusSrc1,
        ..component
    };
    wgpu::BlendState {
        color: feathered(folded.color),
        alpha: feathered(folded.alpha),
    }
}

/// The name of the overridable constant `include/fragment_second_source.wgsl`
/// declares, through which [`PipelineVariants`] hands each pipeline the
/// `destination_alpha_scale` for its blend mode.
///
/// Shared with the WGSL by spelling, not by type, so
/// `override_constant_names_match_their_shaders` pins the two together.
const DESTINATION_ALPHA_SCALE_OVERRIDE: &str = "destination_alpha_scale";

/// The four assemblies of one coverage-correct shader, from which a pipeline
/// cache builds pipelines.
///
/// They differ only in the fragment entry point: one folds clip coverage into
/// the source alpha, one emits it as a second blend source, one isolates it,
/// and one blends every mode of [`FOLDED_MODES`] by the draw's. Passed as
/// one value rather than separate `&str` parameters because swapping them compiles
/// and then fails at pipeline creation with a message about `@blend_src`
/// rather than about the mix-up.
///
/// Not shape-specific: `shaders::coverage_correct_shader!` builds one of these
/// for the tessellated shape and for each of the three instanced gradients.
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
    /// The assembly of the two blend sources of every mode of
    /// [`FOLDED_MODES`], chosen by the draw's mode, for
    /// [`folded_blend_state`]. Requires
    /// [`wgpu::Features::DUAL_SOURCE_BLENDING`] on the device that compiles
    /// it.
    ///
    /// It is the second-source assembly with its entry point replaced, put
    /// together when a folded pipeline is first built, so the binary carries
    /// the text the two share once (ADR-0456 §2).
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

/// The shader assembly a blend mode must be drawn with, and the blend state and
/// override constants that must accompany it.
///
/// Generic over how the caller holds a shader — a [`wgpu::ShaderModule`] the
/// cache compiled up front, or the `&'static str` source a lazily-built
/// pipeline still has to compile — because the DECISION is the same for both
/// and only the representation differs.
const DESTINATION_ALPHA_SCALE_ZERO: &[(&str, f64)] = &[(DESTINATION_ALPHA_SCALE_OVERRIDE, 0.0)];
const DESTINATION_ALPHA_SCALE_ONE: &[(&str, f64)] = &[(DESTINATION_ALPHA_SCALE_OVERRIDE, 1.0)];

pub(crate) struct CoverageBlendSelection<S> {
    /// The assembly to build the pipeline from.
    pub(crate) shader: S,
    /// The blend state that assembly's output is valid for.
    pub(crate) blend_state: wgpu::BlendState,
    /// Pipeline-override constants the assembly reads, empty for the folded one.
    pub(crate) constants: &'static [(&'static str, f64)],
}

/// Pick the assembly, blend state, and constants for `mode`.
pub(crate) fn select_coverage_blend<S>(
    mode: BlendMode,
    folded: S,
    second_source: Option<S>,
) -> CoverageBlendSelection<S> {
    match destination_alpha_scale_for(mode).zip(second_source) {
        Some((destination_alpha_scale, shader)) => CoverageBlendSelection {
            shader,
            blend_state: coverage_blend_state_for(mode),
            constants: if destination_alpha_scale == 0.0 {
                DESTINATION_ALPHA_SCALE_ZERO
            } else {
                DESTINATION_ALPHA_SCALE_ONE
            },
        },
        None => CoverageBlendSelection {
            shader: folded,
            blend_state: blend_state_for(mode).expect(
                "BUG: an advanced mode diverts to an isolated composite before a pipeline is selected",
            ),
            constants: &[],
        },
    }
}

/// Whether a [`PipelineVariants`] cache draws CPU-baked `Vertex` buffers
/// (slot 0) or GPU-resident path meshes with per-instance transforms and
/// colours (slot 0 positions, slot 1 `ResidentMeshDraw`, ADR-0466 §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShapeGeometry {
    Baked,
    Instanced,
}

/// The shape pipeline's variants, one per [`PipelineKey`], each created by
/// the warm-up or by the frame that first draws with it.
///
/// A key maps to one pipeline for the life of the device; a key whose blend
/// mode reads the destination never reaches [`Self::get_or_create`] (the
/// painter records it as an advanced shape instead).
#[derive(Clone)]
pub(crate) struct PipelineVariants {
    geometry: ShapeGeometry,
    /// Pipelines created so far, by the blend, sample count, and depth mode
    /// they were built for.
    cache: FxHashMap<(BlendKey, Samples, PassDepth), RenderPipeline>,
    /// The assembly of [`BlendKey::Folded`], compiled with the first
    /// folded pipeline; `None` on a device that does not fold.
    folded_modes_shader: Option<wgpu::ShaderModule>,
    shader_sources: CoverageShaderSources,
    // Isolation has no blend state and draws into single-sample scratch,
    // indexed by `StrokeDepth::index()` (`Absent` depth-free, `Present`
    // single-coverage `Depth16Unorm`).
    isolation: [Option<RenderPipeline>; 2],
    isolation_shader: Option<wgpu::ShaderModule>,
    isolation_source: &'static str,
    isolation_bind_group_layout: wgpu::BindGroupLayout,

    /// Shader module folding clip coverage into the source alpha. Used by every
    /// pipeline whose blend mode absorbs `1 - coverage` anyway, and by every
    /// pipeline at all when [`Self::second_source_shader`] is `None`.
    shader: wgpu::ShaderModule,

    /// Shader module emitting clip coverage as a second blend source.
    ///
    /// `None` when the device lacks [`wgpu::Features::DUAL_SOURCE_BLENDING`],
    /// in which case destination-sensitive partial coverage uses the portable
    /// isolation pipeline rather than this direct fixed-function cache.
    second_source_shader: Option<wgpu::ShaderModule>,

    /// Surface format
    format: wgpu::TextureFormat,

    /// Viewport bind group layout (for coordinate transformation)
    viewport_bind_group_layout: wgpu::BindGroupLayout,

    /// Per-batch SDF clip bind group layout (group 1).
    ///
    /// Owned here rather than passed in, because every pipeline this cache
    /// builds uses it and there is exactly one shader module behind them all.
    clip_bind_group_layout: wgpu::BindGroupLayout,
}

impl PipelineVariants {
    /// Create a new pipeline cache.
    ///
    /// # Arguments
    /// * `gpu` - the device, and the driver cache every pipeline is created through
    /// * `shader_sources` - the four assemblies of the shape shader
    /// * `format` - Surface texture format
    /// * `viewport_bind_group_layout` - Bind group layout for viewport uniform
    ///
    /// # Optional dual-source fast path
    /// The second-source assembly requires `DUAL_SOURCE_BLENDING`. Portable
    /// replay instead isolates source and coverage and composites against a
    /// destination snapshot; devices without that feature retain coverage fidelity.
    pub(crate) fn new(
        gpu: PipelineDevice<'_>,
        shader_sources: CoverageShaderSources,
        format: wgpu::TextureFormat,
        viewport_bind_group_layout: wgpu::BindGroupLayout,
    ) -> Self {
        let device = gpu.device();
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Shape Shader"),
            source: wgpu::ShaderSource::Wgsl(shader_sources.folded.into()),
        });

        let second_source_shader = device
            .features()
            .contains(wgpu::Features::DUAL_SOURCE_BLENDING)
            .then(|| {
                device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("Shape Shader (coverage as second blend source)"),
                    source: wgpu::ShaderSource::Wgsl(shader_sources.second_source.into()),
                })
            });

        let clip_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Tessellated Clip Bind Group Layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: std::num::NonZeroU64::new(std::mem::size_of::<
                            crate::record::command_ir::ClipUniform,
                        >()
                            as u64),
                    },
                    count: None,
                }],
            });

        let can_isolate =
            crate::replay::portable_coverage::PortableCoveragePipeline::validate_device_limits(
                device, format,
            )
            .is_ok();
        let isolation_shader = can_isolate.then(|| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Shape isolation shader"),
                source: wgpu::ShaderSource::Wgsl(shader_sources.isolation.into()),
            })
        });

        let mut variants = Self {
            geometry: ShapeGeometry::Baked,
            cache: FxHashMap::with_capacity_and_hasher(16, rustc_hash::FxBuildHasher),
            folded_modes_shader: None,
            shader_sources,
            isolation: [None, None],
            isolation_shader,
            isolation_source: shader_sources.isolation,
            isolation_bind_group_layout: create_isolation_bind_group_layout(device),
            shader,
            second_source_shader,
            format,
            viewport_bind_group_layout,
            clip_bind_group_layout,
        };

        // Pre-warm the opaque and SrcOver one-sample variants from the
        // pre-compiled ShaderModules. The context's worker builds the other
        // Porter-Duff modes and the four-sample twins (ADR-0456 §6, ADR-0454
        // §1); a painter that no worker served builds one on the frame that
        // first draws with it.
        for key in [
            PipelineKey::opaque(),
            PipelineKey::with_blend(BlendMode::SrcOver),
        ] {
            let _ = variants.get_or_create(gpu, key, Samples::One, PassDepth::None);
        }

        variants
    }

    /// Create the instanced variant cache for GPU-resident cached path meshes
    /// (ADR-0466 §2), sharing the baked cache's viewport and clip layouts.
    ///
    /// Builds no pipelines eagerly so the first-frame set stays at 24
    /// pipelines (ADR-0456 §3); the deferred warm-up builds the four-sample
    /// opaque and `SrcOver` twins at its head (`DeferredPipeline::FourSample`)
    /// and the remaining modes alongside `DeferredPipeline::Shape`.
    pub(crate) fn new_instanced(
        gpu: PipelineDevice<'_>,
        shader_sources: CoverageShaderSources,
        format: wgpu::TextureFormat,
        viewport_bind_group_layout: wgpu::BindGroupLayout,
        clip_bind_group_layout: wgpu::BindGroupLayout,
    ) -> Self {
        let device = gpu.device();
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Instanced Shape Shader"),
            source: wgpu::ShaderSource::Wgsl(shader_sources.folded.into()),
        });

        let second_source_shader = device
            .features()
            .contains(wgpu::Features::DUAL_SOURCE_BLENDING)
            .then(|| {
                device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("Instanced Shape Shader (coverage as second blend source)"),
                    source: wgpu::ShaderSource::Wgsl(shader_sources.second_source.into()),
                })
            });

        let can_isolate =
            crate::replay::portable_coverage::PortableCoveragePipeline::validate_device_limits(
                device, format,
            )
            .is_ok();
        let isolation_shader = can_isolate.then(|| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Instanced Shape isolation shader"),
                source: wgpu::ShaderSource::Wgsl(shader_sources.isolation.into()),
            })
        });

        Self {
            geometry: ShapeGeometry::Instanced,
            cache: FxHashMap::with_capacity_and_hasher(16, rustc_hash::FxBuildHasher),
            folded_modes_shader: None,
            shader_sources,
            isolation: [None, None],
            isolation_shader,
            isolation_source: shader_sources.isolation,
            isolation_bind_group_layout: create_isolation_bind_group_layout(device),
            shader,
            second_source_shader,
            format,
            viewport_bind_group_layout,
            clip_bind_group_layout,
        }
    }

    /// Whether this cache's device folds [`FOLDED_MODES`] into one pipeline.
    fn folds(&self) -> bool {
        self.second_source_shader.is_some()
    }

    /// How many pipelines this cache holds, the isolation pipeline apart.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn built(&self) -> usize {
        self.cache.len()
    }

    /// The pipeline of `key` for a pass at `samples` and `depth`, created on a miss.
    pub(crate) fn get_or_create(
        &mut self,
        gpu: PipelineDevice<'_>,
        key: PipelineKey,
        samples: Samples,
        depth: PassDepth,
    ) -> &RenderPipeline {
        // Invariant: advanced (dst-read) modes are NOT fixed-function and must never
        // build a `PipelineVariants` entry: shape records divert to
        // `DrawItem::AdvancedShape` in `add_tessellated_with_key` before a key is
        // created. A stray advanced key here is a routing logic error; catch it
        // loudly in debug/tests (release degrades to the defensive SrcOver arm in
        // `blend_state_for`).
        debug_assert!(
            !key.blend_mode().is_advanced(),
            "advanced blend key {:?} reached PipelineVariants; advanced shapes must \
             divert to DrawItem::AdvancedShape via add_tessellated_with_key",
            key.blend_mode()
        );
        let blend = BlendKey::of_key(key, self.folds());
        if !self.cache.contains_key(&(blend, samples, depth)) {
            let pipeline = self.create_pipeline_inner(gpu, blend, samples, depth, false);
            self.cache.insert((blend, samples, depth), pipeline);
        }
        &self.cache[&(blend, samples, depth)]
    }

    pub(crate) fn isolation_bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.isolation_bind_group_layout
    }

    /// Builds the pipeline that draws a tessellated shape into the
    /// single-sample isolation pair, with or without single-coverage
    /// `Depth16Unorm` (ADR-0481 §3 & §4).
    pub(crate) fn ensure_isolation(&mut self, gpu: PipelineDevice<'_>, stroke_depth: StrokeDepth) {
        if self.isolation_shader.is_none() {
            self.isolation_shader = Some(gpu.device().create_shader_module(
                wgpu::ShaderModuleDescriptor {
                    label: Some("Shape isolation shader"),
                    source: wgpu::ShaderSource::Wgsl(self.isolation_source.into()),
                },
            ));
        }
        let slot = stroke_depth.index();
        if self.isolation[slot].is_none() {
            self.isolation[slot] = Some(self.create_pipeline_inner(
                gpu,
                BlendKey::Opaque,
                Samples::One,
                PassDepth::single_coverage(stroke_depth),
                true,
            ));
        }
    }

    pub(crate) fn isolation(&self, stroke_depth: StrokeDepth) -> &RenderPipeline {
        self.isolation[stroke_depth.index()]
            .as_ref()
            .expect("BUG: isolation pipeline ensured before replay")
    }

    /// Takes the pipelines `other` built that this cache has not, `other`
    /// being a clone of this cache a warm-up built further (ADR-0456 §6).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn absorb(&mut self, other: Self) {
        let Self {
            geometry: _,
            cache,
            isolation,
            isolation_shader,
            folded_modes_shader,
            // What `new` built, the same objects in both.
            shader_sources: _,
            isolation_source: _,
            isolation_bind_group_layout: _,
            shader: _,
            second_source_shader: _,
            format: _,
            viewport_bind_group_layout: _,
            clip_bind_group_layout: _,
        } = other;
        for (key, pipeline) in cache {
            self.cache.entry(key).or_insert(pipeline);
        }
        for (mine, theirs) in self.isolation.iter_mut().zip(isolation) {
            if mine.is_none() {
                *mine = theirs;
            }
        }
        if self.isolation_shader.is_none() {
            self.isolation_shader = isolation_shader;
        }
        if self.folded_modes_shader.is_none() {
            self.folded_modes_shader = folded_modes_shader;
        }
    }

    fn create_pipeline_inner(
        &mut self,
        gpu: PipelineDevice<'_>,
        blend: BlendKey,
        samples: Samples,
        depth: PassDepth,
        isolation: bool,
    ) -> RenderPipeline {
        #[cfg(debug_assertions)]
        tracing::trace!("PipelineVariants::create_pipeline: blend={:?}", blend);
        if blend == BlendKey::Folded && self.folded_modes_shader.is_none() {
            self.folded_modes_shader = Some(gpu.device().create_shader_module(
                wgpu::ShaderModuleDescriptor {
                    label: Some("Shape Shader (folded Porter-Duff modes)"),
                    source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Owned(
                        self.shader_sources.folded_modes(),
                    )),
                },
            ));
        }

        let mut bind_group_layouts = vec![
            Some(&self.viewport_bind_group_layout),
            Some(&self.clip_bind_group_layout),
        ];
        if isolation {
            bind_group_layouts.push(Some(&self.isolation_bind_group_layout));
        }
        // Create layout with viewport bind group
        let layout = gpu
            .device()
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Shape Pipeline Layout"),
                bind_group_layouts: &bind_group_layouts,
                immediate_size: 0,
            });

        // Configure the shader module, blend state, and coverage constant
        // together — they are three parts of one decision, and a pipeline that
        // mixes them is silently wrong rather than invalid.
        //
        // The tessellated fragment shader emits PREMULTIPLIED alpha, so blended
        // pipelines use the premultiplied Porter-Duff factors for
        // `key.blend_mode()`. SrcOver maps to PREMULTIPLIED_ALPHA_BLENDING —
        // visually identical to the previous straight-alpha output now that the
        // shader premultiplies.
        //
        // A mode whose destination factor cannot absorb `1 - coverage` takes
        // the second-source shader and the `OneMinusSrc1` factors instead, so a
        // partially covered fragment feathers the blend. Where that shader does
        // not exist, ordered replay isolates fractional coverage before this
        // native pipeline is selected; folded factors remain exact for binary
        // coverage. Fractional Plus is isolated on either device.
        let (shader, blend_state, constants): (
            &wgpu::ShaderModule,
            Option<wgpu::BlendState>,
            &[(&'static str, f64)],
        ) = if isolation {
            (
                self.isolation_shader
                    .as_ref()
                    .expect("BUG: isolation shader ensured before pipeline"),
                None,
                &[],
            )
        } else {
            match blend {
                BlendKey::Fixed(mode) => {
                    let selection = select_coverage_blend(
                        mode,
                        &self.shader,
                        self.second_source_shader.as_ref(),
                    );
                    (
                        selection.shader,
                        Some(selection.blend_state),
                        selection.constants,
                    )
                }
                BlendKey::Folded => (
                    self.folded_modes_shader
                        .as_ref()
                        .expect("BUG: the folded shader is compiled above"),
                    Some(folded_blend_state()),
                    &[],
                ),
                // Opaque - no blending (faster!)
                BlendKey::Opaque => (&self.shader, None, &[]),
            }
        };

        let targets = if isolation {
            isolation_targets(self.format).to_vec()
        } else {
            vec![Some(wgpu::ColorTargetState {
                format: self.format,
                blend: blend_state,
                write_mask: wgpu::ColorWrites::ALL,
            })]
        };

        let baked_buffers = [Some(crate::record::vertex::Vertex::layout())];
        let instanced_buffers = [
            Some(crate::record::command_ir::ResidentMeshDraw::position_layout()),
            Some(crate::record::command_ir::ResidentMeshDraw::instance_layout()),
        ];
        let vertex_buffers: &[Option<wgpu::VertexBufferLayout<'_>>] = match self.geometry {
            ShapeGeometry::Baked => &baked_buffers,
            ShapeGeometry::Instanced => &instanced_buffers,
        };

        // Create specialized pipeline
        gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(match self.geometry {
                ShapeGeometry::Baked => "Specialized Shape Pipeline",
                ShapeGeometry::Instanced => "Instanced Resident Shape Pipeline",
            }),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some(if isolation { "vs_isolation" } else { "vs_main" }),
                buffers: vertex_buffers,
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some("fs_main"),
                targets: &targets,
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants,
                    ..Default::default()
                },
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                polygon_mode: wgpu::PolygonMode::Fill,
                unclipped_depth: false,
                conservative: false,
            },
            depth_stencil: depth.state(),
            multisample: wgpu::MultisampleState {
                count: samples.count(),
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview_mask: None,
            cache: None,
        })
    }

    /// Get a reference to the viewport bind group layout
    ///
    /// This is needed to create bind groups that are compatible with pipelines
    /// created by this cache: a bind group binds under a pipeline whose layout
    /// at that index has the same entries (WebGPU group equivalence).
    pub(crate) fn viewport_bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.viewport_bind_group_layout
    }

    /// The per-batch SDF clip bind-group layout (group 1) every tessellated
    /// draw binds against.
    pub(crate) fn clip_bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.clip_bind_group_layout
    }
}

/// Helper to determine pipeline key from paint properties.
///
/// Blend-mode routing (fixed-function Porter-Duff now; advanced blends later):
/// - A non-`SrcOver` Porter-Duff mode always selects a blended pipeline keyed by
///   that mode (the blend stage is required even for fully opaque source, e.g.
///   `Clear`/`DstOut` punch-outs and `Plus` additive).
/// - An advanced (dst-reading) mode — `Screen`, `Multiply`, `Overlay`, the HSL
///   modes, etc. — is carried through in the key so that
///   `DrawBatcher::add_tessellated_with_key` can detect `is_advanced()` and divert
///   the shape into `DrawItem::AdvancedShape` before the key is used for a
///   pipeline-cache lookup. The advanced key must never reach the cache:
///   [`PipelineVariants::get_or_create`] debug-asserts against it.
/// - `SrcOver` keeps the legacy fast heuristic: opaque source (`alpha == 1`) skips
///   the blend stage entirely; translucent source uses the SrcOver blend.
impl PipelineKey {
    /// Select the pipeline variant key for `paint`.
    ///
    /// - `SrcOver` skips blending when `paint.color` is opaque (`alpha == 1`)
    ///   and uses `SrcOver` alpha blending otherwise.
    /// - Fixed-function Porter-Duff modes select their dedicated blended
    ///   pipeline (`Self::with_blend(mode)`).
    /// - Advanced / dst-read modes also carry `mode` in `Self::with_blend(mode)`
    ///   so `DrawBatcher::add_tessellated_with_key`, `dispatch_shader`, and the
    ///   image draw entry points detect `mode.is_advanced()` and divert into
    ///   `DrawItem::AdvancedShape` before the key reaches [`PipelineVariants`].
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

/// The two targets an isolation pass writes: the paint in `paint_format`, and
/// its geometric coverage in `R8Unorm`.
///
/// Each replaces what it covers, and says so as a blend state rather than as
/// no blend: wgpu's GL backend disables blending for a target without one but
/// leaves the blend function, and Mesa refuses a draw into two buffers while
/// that function still names a dual-source factor (`EXT_blend_func_extended`)
/// left by an earlier coverage-correct draw. `REPLACE` writes the function.
pub(crate) fn isolation_targets(
    paint_format: wgpu::TextureFormat,
) -> [Option<wgpu::ColorTargetState>; 2] {
    [paint_format, wgpu::TextureFormat::R8Unorm].map(|format| {
        Some(wgpu::ColorTargetState {
            format,
            blend: Some(wgpu::BlendState::REPLACE),
            write_mask: wgpu::ColorWrites::ALL,
        })
    })
}

/// Shared structural layout for cropped source/coverage isolation.
pub(crate) fn create_isolation_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Isolation mapping layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: std::num::NonZeroU64::new(32),
            },
            count: None,
        }],
    })
}

/// Pure-logic tests for the blend-mode routing and Porter-Duff factor table.
/// Not gated behind `testing` because they need no GPU device, so they
/// run in the default `cargo test --lib` gate.
#[cfg(test)]
mod blend_logic {

    use super::*;

    /// The overridable constant is shared with the WGSL by spelling. A rename on
    /// one side alone is caught here rather than on a device: naga answers a
    /// name it cannot find with `PipelineConstantError::NotFound` and pipeline
    /// creation fails. What no error catches is the other direction — a
    /// pipeline that needs the constant passing none, leaving the shader on its
    /// `0.0` default and every `DstIn`/`DstAtop` fringe subtly wrong.
    ///
    /// One declaration serves every assembly — they all end in the same
    /// `include/fragment_second_source.wgsl`, so checking the shape's checks
    /// the gradients' too.
    #[test]
    fn override_constant_names_match_their_shaders() {
        let declaration = format!("override {DESTINATION_ALPHA_SCALE_OVERRIDE}:");
        assert!(
            crate::shaders::SHAPE.second_source.contains(&declaration),
            "no `{declaration}` in the second-source shape shader"
        );
        crate::pipelines::textures::premultiplied_source_override_matches_the_shader();
    }

    /// The modes a warm-up builds each keyed cache for are the modes
    /// `blend_state_for` has a state of its own for: every mode but the
    /// advanced ones, in declaration order. A Porter-Duff mode added to
    /// `BlendMode` and left out of the list would be built on a frame.
    #[test]
    fn the_keyed_modes_are_every_mode_with_a_fixed_function_state() {
        let fixed_function: Vec<BlendMode> = flui_painting::testing::EVERY_BLEND_MODE
            .iter()
            .copied()
            .filter(BlendMode::is_porter_duff)
            .collect();
        assert_eq!(PORTER_DUFF_MODES.as_slice(), fixed_function.as_slice());
    }

    /// Every mode's class names the destination factor `blend_state_for`
    /// gives it, and that blend state computes what `Color::blend` does: the
    /// classification, the fixed-function table and the CPU blend cannot
    /// drift apart. Needs no GPU device.
    #[test]
    fn coverage_class_names_the_destination_factor_blend_state_for_uses() {
        use crate::tests::blend_oracle::{blend, premultiplied};
        use flui_painting::styling::Color;
        use wgpu::BlendFactor;

        // Non-saturating pairs, so `Plus`'s clamp agrees with the factors.
        let pairs = [
            (
                Color::rgba(200, 60, 40, 160),
                Color::rgba(40, 180, 120, 200),
            ),
            (Color::rgba(30, 90, 150, 100), Color::rgba(120, 60, 30, 255)),
        ];
        let close = |a: [f32; 4], b: [f32; 4], tolerance: f32| {
            a.iter().zip(b).all(|(a, b)| (a - b).abs() <= tolerance)
        };
        // The fixed-function blend into a unorm target, which saturates.
        let fixed_function = |mode: BlendMode, source: Color, destination: Color| {
            blend(
                mode,
                premultiplied(source, 1.0),
                premultiplied(destination, 1.0),
            )
            .map(|channel| channel.clamp(0.0, 1.0))
        };
        let destination = premultiplied(pairs[0].1, 1.0);

        for &mode in flui_painting::testing::EVERY_BLEND_MODE {
            let class = mode.coverage_class();
            let state = blend_state_for(mode);
            // The destination factors the class allows, and the
            // `destination_alpha_scale_for` it implies.
            let expected = match class {
                CoverageClass::Absorbing => Some((
                    [BlendFactor::One, BlendFactor::OneMinusSrcAlpha].as_slice(),
                    None,
                )),
                CoverageClass::Saturating => Some(([BlendFactor::One].as_slice(), None)),
                CoverageClass::Replacing => Some(([BlendFactor::Zero].as_slice(), Some(0.0))),
                CoverageClass::Masking => Some(([BlendFactor::SrcAlpha].as_slice(), Some(1.0))),
                CoverageClass::Advanced => None,
            };
            match (expected, state) {
                (None, state) => {
                    assert_eq!(state, None, "{mode:?} has no fixed-function state");
                }
                (Some(_), None) => panic!("{mode:?} is {class:?} and has a fixed-function state"),
                (Some((factors, scale)), Some(state)) => {
                    assert!(
                        factors.contains(&state.color.dst_factor)
                            && factors.contains(&state.alpha.dst_factor),
                        "{mode:?} is {class:?}, but blend_state_for gives destination \
                         factors {:?} / {:?}",
                        state.color.dst_factor,
                        state.alpha.dst_factor
                    );
                    assert_eq!(destination_alpha_scale_for(mode), scale, "{mode:?}");
                    for (source, destination) in pairs {
                        let fixed = fixed_function(mode, source, destination);
                        let exact = premultiplied(source.blend(destination, mode), 1.0);
                        assert!(
                            close(fixed, exact, 1e-4),
                            "{mode:?}: blend_state_for gives {fixed:?}, Color::blend {exact:?}"
                        );
                    }
                }
            }

            assert_eq!(
                coverage_must_not_fold(mode),
                matches!(
                    class,
                    CoverageClass::Saturating | CoverageClass::Replacing | CoverageClass::Masking
                ),
                "{mode:?}"
            );
            if !mode.is_advanced() {
                assert_eq!(
                    blend(mode, [0.0; 4], destination) == destination,
                    mode.keeps_destination_under_transparent_source(),
                    "{mode:?}: a transparent source and the class disagree"
                );
            }
        }
    }
}
