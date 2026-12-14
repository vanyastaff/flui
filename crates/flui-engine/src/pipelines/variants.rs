//! The variants of the tessellated shape pipeline, one per [`PipelineKey`]:
//! blend enabled or not, MSAA sample count, and the fixed-function blend mode.
//!
//! [`PipelineVariants`] creates a variant the first time a key is asked for and
//! keeps it for the life of the device, so a draw never builds a pipeline it
//! has built before; it also owns the viewport and clip bind-group layouts
//! every variant is created against. [`PipelineKey::from_paint`] decides which
//! variant a [`Paint`] needs, and the free functions are the mode tables for how
//! a mode blends (`blend_state_for`, `coverage_blend_state_for`) and whether it
//! can draw into a supersampled tile (`is_tile_safe_for_ssaa`,
//! `is_ssaa_eligible`). The name is `Variants`, not `Cache`, because
//! `wgpu::PipelineCache` is the driver's compiled-pipeline cache that
//! `pipelines/store.rs` keeps between runs.

use rustc_hash::FxHashMap;

use flui_painting::paint::CoverageClass;
use flui_painting::{paint::BlendMode, paint::Paint};
use wgpu::RenderPipeline;

use crate::pipelines::PipelineDevice;

/// Pipeline key identifying a specific pipeline variant
///
/// Uses bitflags for compact representation of MSAA / blend-enable state, plus a
/// [`BlendMode`] dimension so the tessellated path produces (and caches) one
/// pipeline per fixed-function Porter-Duff blend mode.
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
    const MSAA_4X: u32 = 1 << 2; // 4x MSAA enabled
    const MSAA_8X: u32 = 1 << 3; // 8x MSAA enabled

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

    /// Get MSAA sample count
    pub(crate) fn msaa_samples(self) -> u32 {
        if self.bits & Self::MSAA_8X != 0 {
            8
        } else if self.bits & Self::MSAA_4X != 0 {
            4
        } else {
            1
        }
    }
}

/// Every fixed-function mode [`blend_state_for`] maps: the modes a pipeline
/// is keyed by, which a warm-up builds each keyed cache for (ADR-0420 §2).
#[cfg(any(test, not(target_arch = "wasm32")))]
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
/// blend state: shape records divert to `DrawItem::AdvancedShape` before a
/// pipeline key is built (see `DrawBatcher::add_tessellated_with_key`), and
/// [`PipelineVariants::get_or_create`] debug-asserts that no advanced key reaches the
/// cache. Their arm below names them and maps a stray one to `SrcOver` in
/// release rather than panicking, but that path is a routing logic error.
pub(crate) fn blend_state_for(mode: BlendMode) -> wgpu::BlendState {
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

    match mode {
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
        // Advanced modes never reach here (mapped to SrcOver upstream). Fall
        // back defensively rather than panicking.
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
        | BlendMode::Luminosity => BlendState::PREMULTIPLIED_ALPHA_BLENDING,
    }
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
/// The value is handed to `shape_fragment_second_source.wgsl` as the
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
/// `shape_fragment_second_source.wgsl` emits as its second blend source.
///
/// Only valid on a device with [`wgpu::Features::DUAL_SOURCE_BLENDING`], and
/// only paired with that shader. `PipelineVariants` owns both halves of that
/// pairing.
pub(crate) fn coverage_blend_state_for(mode: BlendMode) -> wgpu::BlendState {
    let folded = blend_state_for(mode);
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

/// Classify a blend mode as "tile-safe" for SSAA compositing.
///
/// A mode is tile-safe iff compositing a **transparent-source** tile (src alpha=0,
/// src color=0) onto any destination leaves the destination unchanged:
///
///   `blend(transparent_src, dst, mode) == dst`   for ALL dst values.
///
/// Derivation from `blend_state_for` with src=(0,0,0,0):
///
/// | Mode      | src-factor × 0 + dst-factor × dst | tile-safe? |
/// |-----------|-----------------------------------|-----------|
/// | SrcOver   | 0 + (1-0)·dst = dst               | ✓         |
/// | Dst       | 0 + 1·dst = dst                   | ✓         |
/// | DstOver   | 0 + 1·dst = dst                   | ✓         |
/// | DstOut    | 0 + (1-0)·dst = dst               | ✓         |
/// | SrcAtop   | 0 + (1-0)·dst = dst               | ✓         |
/// | Xor       | 0 + (1-0)·dst = dst               | ✓         |
/// | Plus      | 0 + 1·dst = dst                   | ✓         |
/// | Clear     | 0 + 0·dst = 0                     | ✗ (kills dst) |
/// | Src       | 0 + 0·dst = 0                     | ✗         |
/// | SrcIn     | dst_a·0 + 0·dst = 0               | ✗         |
/// | DstIn     | 0 + src_a(=0)·dst = 0             | ✗         |
/// | SrcOut    | (1-dst_a)·0 + 0·dst = 0           | ✗         |
/// | DstAtop   | (1-dst_a)·0 + src_a(=0)·dst = 0   | ✗         |
/// | Modulate  | dst·0 + 0·dst = 0                 | ✗         |
///
/// (The `DstIn` and `DstAtop` rows vanish only *because* `src_a = 0` here:
/// their destination factor is `SrcAlpha`, not the constant `Zero`.) The
/// tile-safe rows are the `Absorbing` and `Saturating` classes of
/// [`BlendMode::coverage_class`]; the rest are `Replacing` and `Masking`.
/// `coverage_class_names_the_destination_factor_blend_state_for_uses` (in this
/// module) and `every_blend_mode_is_classified_by_its_cpu_blend` (in
/// `flui-painting`) tie the classes to these factors and to `Color::blend`.
///
/// Plus preserves transparent padding, but clamping its full blend before
/// coverage interpolation requires an independent coverage plane and backdrop
/// read at SSAA replay; tile-safe does not imply a fixed-function composite.
///
/// Advanced modes keep the destination under a transparent source as well,
/// but no fixed-function blend state composites them, so they answer `false`
/// here and composite through `flush_advanced_layer`. Use
/// `blend.is_advanced()` to detect them before calling this function.
///
/// ## Coverage-destructive exception set
///
/// The `Replacing` and `Masking` modes are neither tile-safe nor advanced:
/// they destroy the destination where the SSAA tile is transparent.
///
///   Clear, Src, SrcIn, DstIn, SrcOut, DstAtop, Modulate
///
/// These modes KEEP the existing tessellated (aliased) render path for fills.
/// This is an explicit, justified exception: routing them through the SSAA tile
/// would apply the blend to the transparent padding, incorrectly writing zeros
/// to destination pixels outside the shape's geometric boundary.
/// The aliased result is COMPLETE and CORRECT in coverage region: only the
/// 1px edge band is aliased, as on the tessellated path every other mode
/// leaves below the SSAA area threshold.
pub(crate) fn is_tile_safe_for_ssaa(mode: BlendMode) -> bool {
    match mode.coverage_class() {
        CoverageClass::Absorbing | CoverageClass::Saturating => true,
        CoverageClass::Replacing | CoverageClass::Masking | CoverageClass::Advanced => false,
    }
}

/// Minimum device-pixel² area a shape must have before SSAA is eligible.
///
/// A 16×16 px² shape (256 px²) is the crossover below which SSAA overhead
/// (2× texture allocation + downsample pass) is not worth the quality gain.
/// Shapes smaller than this fall back to the tessellated (SDF-AA) path.
///
/// Previously declared in `batches/paths.rs` (private to that module);
/// centralised here so all batch modules share one constant.
pub(crate) const SSAA_AREA_THRESHOLD_PX_SQ: f32 = 256.0;

/// Returns `true` when SSAA tiling is both blend-safe and large enough to
/// justify the 2× oversample overhead.
///
/// A shape is SSAA-eligible when:
/// 1. `is_tile_safe_for_ssaa(mode)` — transparent padding in the tile cannot
///    destroy destination pixels (no coverage-destructive Porter-Duff mode).
/// 2. OR `mode.is_advanced()` — advanced (dst-read) modes are handled via
///    the GPU compositor path which is inherently tile-aware.
/// 3. AND `device_area >= SSAA_AREA_THRESHOLD_PX_SQ` — shape is large enough
///    to amortise the tile's allocation and downsample cost.
///
/// ## Shape-specific prefix rules
///
/// Most shapes call this directly. Two shapes have additional prefix guards
/// that must be evaluated BY THE CALLER:
///
/// - **arc** (`batches/shapes.rs`): must KEEP an outer `mode != BlendMode::SrcOver &&`
///   guard — SrcOver arcs reach the non-SrcOver reflection-fallback branch and
///   must stay on the tessellated path.
/// - **drrect** (`batches/shapes.rs`): the `mode == BlendMode::SrcOver ||`
///   prefix was dropped (it is subsumed by `is_tile_safe_for_ssaa(SrcOver)` == `true`).
pub(crate) fn is_ssaa_eligible(mode: BlendMode, device_area: f32) -> bool {
    (is_tile_safe_for_ssaa(mode) || mode.is_advanced()) && device_area >= SSAA_AREA_THRESHOLD_PX_SQ
}

/// The name of the overridable constant `shape_fragment_second_source.wgsl`
/// declares, through which [`PipelineVariants`] hands each pipeline the
/// `destination_alpha_scale` for its blend mode.
///
/// Shared with the WGSL by spelling, not by type, so
/// `override_constant_names_match_their_shaders` pins the two together.
const DESTINATION_ALPHA_SCALE_OVERRIDE: &str = "destination_alpha_scale";

/// The three assemblies of one coverage-correct shader, from which a pipeline
/// cache builds pipelines.
///
/// They differ only in the fragment entry point: one folds clip coverage into
/// the source alpha, the other emits it as a second blend source. Passed as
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
            blend_state: blend_state_for(mode),
            constants: &[],
        },
    }
}

/// The shape pipeline's variants, one per [`PipelineKey`], each created by
/// the warm-up or by the frame that first draws with it.
///
/// A key maps to one pipeline for the life of the device; a key whose blend
/// mode reads the destination never reaches [`Self::get_or_create`] (the
/// painter records it as an advanced shape instead).
#[derive(Clone)]
pub(crate) struct PipelineVariants {
    /// Pipelines created so far, indexed by key
    cache: FxHashMap<PipelineKey, RenderPipeline>,
    // Isolation has no blend state; only sample count specializes its pipeline.
    isolation_cache: FxHashMap<u32, RenderPipeline>,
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
    /// * `shader_sources` - the three assemblies of the shape shader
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
                        has_dynamic_offset: false,
                        min_binding_size: None,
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
            cache: FxHashMap::with_capacity_and_hasher(16, rustc_hash::FxBuildHasher),
            isolation_cache: FxHashMap::with_capacity_and_hasher(2, rustc_hash::FxBuildHasher),
            isolation_shader,
            isolation_source: shader_sources.isolation,
            isolation_bind_group_layout: create_isolation_bind_group_layout(device),
            shader,
            second_source_shader,
            format,
            viewport_bind_group_layout,
            clip_bind_group_layout,
        };

        // Pre-warm opaque and SrcOver 1x tessellated shape variants from the
        // pre-compiled ShaderModules. The context's worker builds the other
        // Porter-Duff modes (ADR-0420 §2); a painter that no worker served
        // builds one on the frame that first draws with it.
        let opaque_key = PipelineKey::opaque();
        let opaque_pipeline = variants.create_pipeline(gpu, opaque_key);
        variants.cache.insert(opaque_key, opaque_pipeline);
        let src_over_key = PipelineKey::with_blend(BlendMode::SrcOver);
        let src_over_pipeline = variants.create_pipeline(gpu, src_over_key);
        variants.cache.insert(src_over_key, src_over_pipeline);

        variants
    }

    /// Get or create a pipeline for the given key
    ///
    /// Returns cached pipeline if available, otherwise creates and caches new
    /// one.
    pub(crate) fn get_or_create(
        &mut self,
        gpu: PipelineDevice<'_>,
        key: PipelineKey,
    ) -> &RenderPipeline {
        // Invariant: advanced (dst-read) modes are NOT fixed-function and must never
        // build a `PipelineVariants` entry — shape records divert to
        // `DrawItem::AdvancedShape` in `add_tessellated_with_key` before a key is
        // created. A stray advanced key here is a routing logic error; catch it
        // loudly in debug/tests (release degrades to the defensive SrcOver arm in
        // `blend_state_for`). This guards future producers (e.g. gradient/image
        // advanced blend) from silently rendering SrcOver.
        debug_assert!(
            !key.blend_mode().is_advanced(),
            "advanced blend key {:?} reached PipelineVariants; advanced shapes must \
             divert to DrawItem::AdvancedShape via add_tessellated_with_key",
            key.blend_mode()
        );
        // `entry` needs `&mut self.cache`; `create_pipeline` needs `&self.shader` /
        // `self.format` / `self.viewport_bind_group_layout` — disjoint fields.
        // We pre-create on miss, then insert, to keep one logical lookup on hit.
        if !self.cache.contains_key(&key) {
            let pipeline = self.create_pipeline(gpu, key);
            self.cache.insert(key, pipeline);
        }
        // Safety: just inserted above on miss path.
        &self.cache[&key]
    }

    pub(crate) fn isolation_bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.isolation_bind_group_layout
    }

    pub(crate) fn ensure_isolation(&mut self, gpu: PipelineDevice<'_>, key: PipelineKey) {
        if self.isolation_shader.is_none() {
            self.isolation_shader = Some(gpu.device().create_shader_module(
                wgpu::ShaderModuleDescriptor {
                    label: Some("Shape isolation shader"),
                    source: wgpu::ShaderSource::Wgsl(self.isolation_source.into()),
                },
            ));
        }
        if !self.isolation_cache.contains_key(&key.msaa_samples()) {
            let pipeline = self.create_pipeline_inner(gpu, key, true);
            self.isolation_cache.insert(key.msaa_samples(), pipeline);
        }
    }

    pub(crate) fn isolation(&self, key: PipelineKey) -> &RenderPipeline {
        self.isolation_cache
            .get(&key.msaa_samples())
            .expect("BUG: isolation pipeline ensured before replay")
    }

    /// Takes the pipelines `other` built that this cache has not, `other`
    /// being a clone of this cache a warm-up built further (ADR-0420 §2).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn absorb(&mut self, other: Self) {
        let Self {
            cache,
            isolation_cache,
            isolation_shader,
            // What `new` built, the same objects in both.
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
        for (samples, pipeline) in isolation_cache {
            self.isolation_cache.entry(samples).or_insert(pipeline);
        }
        if self.isolation_shader.is_none() {
            self.isolation_shader = isolation_shader;
        }
    }

    /// Create a new specialized pipeline
    fn create_pipeline(&self, gpu: PipelineDevice<'_>, key: PipelineKey) -> RenderPipeline {
        self.create_pipeline_inner(gpu, key, false)
    }

    fn create_pipeline_inner(
        &self,
        gpu: PipelineDevice<'_>,
        key: PipelineKey,
        isolation: bool,
    ) -> RenderPipeline {
        #[cfg(debug_assertions)]
        tracing::trace!("PipelineVariants::create_pipeline: key={:?}", key);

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
        } else if key.is_alpha_blended() {
            let selection = select_coverage_blend(
                key.blend_mode(),
                &self.shader,
                self.second_source_shader.as_ref(),
            );
            (
                selection.shader,
                Some(selection.blend_state),
                selection.constants,
            )
        } else {
            // Opaque - no blending (faster!)
            (&self.shader, None, &[])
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

        // Configure MSAA
        let msaa_samples = key.msaa_samples();

        // Create specialized pipeline
        gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Specialized Shape Pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some(if isolation { "vs_isolation" } else { "vs_main" }),
                buffers: &[Some(crate::record::vertex::Vertex::layout())],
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
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: msaa_samples,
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
            match expected {
                None => {
                    assert_eq!(
                        state,
                        wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
                        "{mode:?} has no fixed-function state and falls back to SrcOver"
                    );
                    // The fallback is not the mode: a mode classified
                    // Advanced by mistake would pass the arm above, so the
                    // CPU blend must tell them apart.
                    let (source, destination) = pairs[0];
                    let fallback = fixed_function(mode, source, destination);
                    let exact = premultiplied(source.blend(destination, mode), 1.0);
                    assert!(
                        !close(fallback, exact, 2.0 / 255.0),
                        "{mode:?}: SrcOver {fallback:?} should differ from the mode's {exact:?}"
                    );
                }
                Some((factors, scale)) => {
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
                is_tile_safe_for_ssaa(mode),
                matches!(class, CoverageClass::Absorbing | CoverageClass::Saturating),
                "{mode:?}"
            );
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
