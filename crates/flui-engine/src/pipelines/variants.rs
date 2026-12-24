//! The variants of the tessellated shape pipeline, one per [`PipelineKey`] and
//! pass sample count: blend enabled or not and the fixed-function blend mode,
//! at the [`Samples`] of the pass the pipeline is set on (ADR-0454 §1).
//!
//! [`PipelineVariants`] creates a variant the first time a key and count are
//! asked for and keeps it for the life of the device, so a draw never builds a
//! pipeline it has built before; it also owns the viewport and clip bind-group
//! layouts every variant is created against. [`PipelineKey::from_paint`]
//! decides which variant a [`Paint`](flui_painting::paint::Paint) needs, and the free functions are the mode
//! tables for how a mode blends (`blend_state_for`, `coverage_blend_state_for`)
//! and whether its coverage folds into alpha (`coverage_must_not_fold`,
//! `needs_portable`). The name is `Variants`, not `Cache`, because
//! `wgpu::PipelineCache` is the driver's compiled-pipeline cache that
//! `pipelines/store.rs` keeps between runs.

use rustc_hash::FxHashMap;

use flui_painting::paint::{BlendMode, CoverageClass};
use wgpu::RenderPipeline;

use crate::device::pipeline_descriptor::{PipelineDescriptor, Stage};
use crate::device::pipeline_device::PipelineDevice;
use crate::device::pipeline_table::GroupLayout;
use crate::device::samples::{PassDepth, Samples, StrokeDepth};
use crate::shaders::{
    ShaderText,
    keys::{CoverageShaderSources, FOLDED_MODES, PipelineKey},
};

/// Validates that `device` supports the two-attachment coverage isolation
/// pass for `format` (ADR-0458 §3 M8).
pub(crate) fn validate_portable_coverage_limits(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
) -> crate::error::Result<()> {
    if !matches!(
        format,
        wgpu::TextureFormat::Rgba8Unorm
            | wgpu::TextureFormat::Bgra8Unorm
            | wgpu::TextureFormat::Rgba16Float
    ) {
        return Err(crate::error::Error::CompositeBackdropUnavailable);
    }
    let attachment_cost = format
        .target_pixel_byte_cost()
        .and_then(|paint| {
            wgpu::TextureFormat::R8Unorm
                .target_pixel_byte_cost()
                .and_then(|coverage| paint.checked_add(coverage))
        })
        .ok_or(crate::error::Error::InvalidRenderTarget {
            reason: "unsupported coverage attachment cost",
        })?;
    let limits = device.limits();
    let limit = |resource: &'static str, requested: usize, cap: usize| {
        crate::error::Error::PreparedResourceLimit {
            resource,
            requested,
            limit: cap,
        }
    };
    for (name, requested, cap) in [
        (
            "coverage color attachments",
            2,
            u64::from(limits.max_color_attachments),
        ),
        (
            "coverage attachment bytes per sample",
            u64::from(attachment_cost),
            u64::from(limits.max_color_attachment_bytes_per_sample),
        ),
        (
            "coverage sampled textures",
            3,
            u64::from(limits.max_sampled_textures_per_shader_stage),
        ),
        ("coverage bind groups", 3, u64::from(limits.max_bind_groups)),
        (
            "coverage uniform buffers",
            4,
            u64::from(limits.max_uniform_buffers_per_shader_stage),
        ),
        (
            "coverage uniform binding bytes",
            80,
            limits.max_uniform_buffer_binding_size,
        ),
    ] {
        if cap < requested {
            return Err(limit(name, requested as usize, cap as usize));
        }
    }
    if limits.max_buffer_size < 80 {
        return Err(limit(
            "coverage uniform buffer bytes",
            80,
            limits.max_buffer_size as usize,
        ));
    }
    Ok(())
}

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

const DESTINATION_ALPHA_SCALE_ZERO: &[(&str, f64)] = &[(DESTINATION_ALPHA_SCALE_OVERRIDE, 0.0)];
const DESTINATION_ALPHA_SCALE_ONE: &[(&str, f64)] = &[(DESTINATION_ALPHA_SCALE_OVERRIDE, 1.0)];

/// The shader assembly a pipeline of one [`BlendKey`] is built from, with the
/// blend state and the override constants its output is valid for: three
/// parts of one decision, since a pipeline that mixes them draws wrong and
/// still validates.
///
/// The assemblies emit premultiplied alpha, so a blended pipeline takes the
/// premultiplied Porter-Duff factors of its mode. A mode whose destination
/// factor cannot absorb `1 - coverage` takes the second-source assembly and
/// the `OneMinusSrc1` factors instead, so a partially covered fragment
/// feathers the blend. Where the device has no second source, ordered replay
/// isolates fractional coverage before such a pipeline is selected, and the
/// folded factors remain exact for binary coverage. Fractional `Plus` is
/// isolated on either device.
pub(crate) struct BlendAssembly {
    pub(crate) shader: ShaderText,
    /// `None` draws without blending.
    pub(crate) blend_state: Option<wgpu::BlendState>,
    pub(crate) constants: &'static [(&'static str, f64)],
}

impl BlendAssembly {
    /// The assembly of `sources` for `blend`, on a device that has a second
    /// blend source ([`folds_porter_duff`]) or not.
    pub(crate) fn of(blend: BlendKey, sources: &CoverageShaderSources, folds: bool) -> Self {
        match blend {
            BlendKey::Opaque => Self {
                shader: sources.folded,
                blend_state: None,
                constants: &[],
            },
            BlendKey::Folded => Self {
                shader: sources.folded_modes,
                blend_state: Some(folded_blend_state()),
                constants: &[],
            },
            BlendKey::Fixed(mode) => match destination_alpha_scale_for(mode) {
                Some(destination_alpha_scale) if folds => Self {
                    shader: sources.second_source,
                    blend_state: Some(coverage_blend_state_for(mode)),
                    constants: if destination_alpha_scale == 0.0 {
                        DESTINATION_ALPHA_SCALE_ZERO
                    } else {
                        DESTINATION_ALPHA_SCALE_ONE
                    },
                },
                _ => Self {
                    shader: sources.folded,
                    blend_state: Some(blend_state_for(mode).expect(
                        "BUG: an advanced mode diverts to an isolated composite before a pipeline is selected",
                    )),
                    constants: &[],
                },
            },
        }
    }
}

/// What a path is drawn from, each with vertices and a shader of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ShapeGeometry {
    /// Triangles placed on the CPU, uploaded with the frame.
    Baked,
    /// A mesh that stays on the GPU, an instance a draw (ADR-0466 §2).
    Resident,
    /// The tiles of a fill, an instance a draw (ADR-0512). Its coverage is in its colour, so it
    /// is drawn under the modes that fold and is never isolated.
    Tiles,
    /// [`Self::Resident`] in a gradient, of a path that [`Self::GradientTiles`] draws in a frame of
    /// tiles: it is never isolated either.
    GradientResident,
    /// [`Self::Tiles`] in a gradient.
    GradientTiles,
}

impl ShapeGeometry {
    pub(crate) const ALL: [Self; 5] = [
        Self::Baked,
        Self::Resident,
        Self::Tiles,
        Self::GradientResident,
        Self::GradientTiles,
    ];

    /// Whether it draws tiles, whose pieces a sheet holds.
    const fn has_sheet(self) -> bool {
        matches!(self, Self::Tiles | Self::GradientTiles)
    }

    /// Whether it draws a gradient, whose stops a table holds.
    const fn has_stops(self) -> bool {
        matches!(self, Self::GradientResident | Self::GradientTiles)
    }

    const fn sources(self) -> CoverageShaderSources {
        match self {
            Self::Baked => crate::shaders::SHAPE,
            Self::Resident => crate::shaders::SHAPE_INSTANCED,
            Self::Tiles => crate::shaders::PATH_TILES,
            Self::GradientResident => crate::shaders::SHAPE_INSTANCED_GRADIENT,
            Self::GradientTiles => crate::shaders::PATH_TILES_GRADIENT,
        }
    }

    const fn shader_label(self) -> &'static str {
        match self {
            Self::Baked => "Shape Shader",
            Self::Resident => "Instanced Shape Shader",
            Self::Tiles => "Path Tile Shader",
            Self::GradientResident => "Instanced Gradient Shape Shader",
            Self::GradientTiles => "Gradient Path Tile Shader",
        }
    }

    const fn pipeline_label(self) -> &'static str {
        match self {
            Self::Baked => "Specialized Shape Pipeline",
            Self::Resident => "Instanced Resident Shape Pipeline",
            Self::Tiles => "Path Tile Pipeline",
            Self::GradientResident => "Instanced Gradient Shape Pipeline",
            Self::GradientTiles => "Gradient Path Tile Pipeline",
        }
    }
}

/// The pipelines that draw the shapes of one geometry, one per [`PipelineKey`], each created by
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
    /// Whether the device has a second blend source ([`folds_porter_duff`]):
    /// [`FOLDED_MODES`] then share one pipeline, and a mode that cannot
    /// absorb `1 - coverage` takes the second-source assembly. Without it,
    /// partial coverage under such a mode uses the portable isolation
    /// pipeline rather than this cache.
    folds: bool,
    // Isolation has no blend state and draws into single-sample scratch,
    // indexed by `StrokeDepth::index()` (`Absent` depth-free, `Present`
    // single-coverage `Depth16Unorm`).
    isolation: [Option<RenderPipeline>; 2],
    isolation_bind_group_layout: GroupLayout,

    /// Surface format
    format: wgpu::TextureFormat,

    /// Viewport bind group layout (for coordinate transformation)
    viewport_bind_group_layout: GroupLayout,

    /// Per-batch SDF clip bind group layout (group 1).
    clip_bind_group_layout: GroupLayout,

    /// The layout of the sheet a fill's tiles read their pieces from (group 3).
    sheet_bind_group_layout: GroupLayout,

    /// The layout of the stops of the gradient a path is drawn in (group 2).
    stops_bind_group_layout: GroupLayout,
}

impl PipelineVariants {
    /// The cache of `geometry`, holding no pipeline yet.
    ///
    /// A mode that needs the second-source assembly takes a device with
    /// `DUAL_SOURCE_BLENDING`. Portable replay instead isolates source and coverage and composites
    /// against a destination snapshot, so a device without that feature retains coverage fidelity.
    pub(crate) fn new(
        gpu: PipelineDevice<'_>,
        geometry: ShapeGeometry,
        format: wgpu::TextureFormat,
        viewport_bind_group_layout: GroupLayout,
    ) -> Self {
        let clip_bind_group_layout = gpu.bind_group_layout(
            "Tessellated Clip Bind Group Layout",
            &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: std::num::NonZeroU64::new(std::mem::size_of::<
                        crate::record::clip_slot::ClipSlot,
                    >() as u64),
                },
                count: None,
            }],
        );
        Self {
            geometry,
            cache: FxHashMap::default(),
            folds: folds_porter_duff(gpu.device()),
            isolation: [None, None],
            isolation_bind_group_layout: isolation_bind_group_layout(gpu),
            format,
            viewport_bind_group_layout,
            clip_bind_group_layout,
            sheet_bind_group_layout: gpu.bind_group_layout(
                "Path Tile Sheet Layout",
                &[crate::record::path_tiles::pages::SHEET_ENTRY],
            ),
            stops_bind_group_layout: super::effects::gradient_bind_group_layout(gpu),
        }
    }

    /// The layout of the group that binds a sheet of tile pieces.
    pub(crate) fn sheet_bind_group_layout(&self) -> &GroupLayout {
        &self.sheet_bind_group_layout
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
        let blend = BlendKey::of_key(key, self.folds);
        if !self.cache.contains_key(&(blend, samples, depth)) {
            let pipeline = self.create_pipeline_inner(gpu, blend, samples, depth, false);
            self.cache.insert((blend, samples, depth), pipeline);
        }
        &self.cache[&(blend, samples, depth)]
    }

    pub(crate) fn isolation_bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.isolation_bind_group_layout
    }

    /// The pipeline that draws a tessellated shape into the single-sample
    /// isolation pair, with or without single-coverage `Depth16Unorm`
    /// (ADR-0481 §3 & §4).
    pub(crate) fn isolation(
        &mut self,
        gpu: PipelineDevice<'_>,
        stroke_depth: StrokeDepth,
    ) -> &RenderPipeline {
        let slot = stroke_depth.index();
        if self.isolation[slot].is_none() {
            let depth = PassDepth::single_coverage(stroke_depth);
            let built =
                self.create_pipeline_inner(gpu, BlendKey::Opaque, Samples::One, depth, true);
            self.isolation[slot] = Some(built);
        }
        self.isolation[slot]
            .as_ref()
            .expect("BUG: the isolation pipeline was put in place above")
    }

    fn create_pipeline_inner(
        &self,
        gpu: PipelineDevice<'_>,
        blend: BlendKey,
        samples: Samples,
        depth: PassDepth,
        isolation: bool,
    ) -> RenderPipeline {
        #[cfg(debug_assertions)]
        tracing::trace!("PipelineVariants::create_pipeline: blend={:?}", blend);
        // Group 2 is the isolation mapping, or the stops of a gradient, which
        // is never isolated; a sheet of tile pieces is group 3, after a hole
        // where group 2 is neither.
        let second = if isolation {
            Some(&self.isolation_bind_group_layout)
        } else {
            self.geometry
                .has_stops()
                .then_some(&self.stops_bind_group_layout)
        };
        let groups = [
            Some(&self.viewport_bind_group_layout),
            Some(&self.clip_bind_group_layout),
            second,
            self.geometry
                .has_sheet()
                .then_some(&self.sheet_bind_group_layout),
        ];
        let bound = groups
            .iter()
            .rposition(Option::is_some)
            .map_or(0, |last| last + 1);
        let layout = gpu.pipeline_layout("Shape Pipeline Layout", &groups[..bound]);

        // The isolation pass writes source and coverage to attachments of
        // their own, unblended; every other draw takes its key's assembly.
        let (shader, targets, constants) = if isolation {
            (
                self.geometry
                    .sources()
                    .isolation
                    .expect("BUG: only a mesh in one colour is isolated"),
                isolation_targets(self.format).to_vec(),
                [].as_slice(),
            )
        } else {
            let assembly = BlendAssembly::of(blend, &self.geometry.sources(), self.folds);
            let target = wgpu::ColorTargetState {
                format: self.format,
                blend: assembly.blend_state,
                write_mask: wgpu::ColorWrites::ALL,
            };
            (assembly.shader, vec![Some(target)], assembly.constants)
        };
        let shader = gpu.shader(self.geometry.shader_label(), shader);

        let instances = || Some(crate::record::command_ir::ResidentMeshDraw::instance_layout());
        let buffers = match self.geometry {
            ShapeGeometry::Baked => vec![Some(crate::record::vertex::Vertex::layout())],
            ShapeGeometry::Resident | ShapeGeometry::GradientResident => vec![
                Some(crate::record::command_ir::ResidentMeshDraw::position_layout()),
                instances(),
            ],
            ShapeGeometry::Tiles | ShapeGeometry::GradientTiles => vec![
                Some(crate::record::path_tiles::TileVertex::layout()),
                instances(),
            ],
        };

        // Create specialized pipeline
        gpu.render_pipeline(
            &layout,
            &PipelineDescriptor {
                label: self.geometry.pipeline_label(),
                vertex: Stage::new(&shader, if isolation { "vs_isolation" } else { "vs_main" }),
                buffers: &buffers,
                fragment: Some((
                    Stage::new(&shader, "fs_main").with_constants(constants),
                    &targets,
                )),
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
            },
        )
    }

    /// Get a reference to the viewport bind group layout
    ///
    /// This is needed to create bind groups that are compatible with pipelines
    /// created by this cache: a bind group binds under a pipeline whose layout
    /// at that index has the same entries (WebGPU group equivalence).
    pub(crate) fn viewport_bind_group_layout(&self) -> &GroupLayout {
        &self.viewport_bind_group_layout
    }

    /// The per-batch SDF clip bind-group layout (group 1) every tessellated
    /// draw binds against.
    pub(crate) fn clip_bind_group_layout(&self) -> &GroupLayout {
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
///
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
pub(crate) fn isolation_bind_group_layout(gpu: PipelineDevice<'_>) -> GroupLayout {
    gpu.bind_group_layout(
        "Isolation mapping layout",
        &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: std::num::NonZeroU64::new(32),
            },
            count: None,
        }],
    )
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
            crate::shaders::SHAPE
                .second_source
                .wgsl()
                .contains(&declaration),
            "no `{declaration}` in the second-source shape shader"
        );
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
        assert_eq!(
            crate::shaders::keys::PORTER_DUFF_MODES.as_slice(),
            fixed_function.as_slice()
        );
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
