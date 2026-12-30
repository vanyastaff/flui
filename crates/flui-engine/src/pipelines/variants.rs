//! The variants of the tessellated shape pipeline, one per [`PipelineKey`] and
//! pass sample count: blend enabled or not and the fixed-function blend mode,
//! at the [`Samples`] of the pass the pipeline is set on (ADR-0454 §1).
//!
//! [`PipelineVariants`] creates a variant the first time a key and count are
//! asked for and keeps it for the life of the device, so a draw never builds a
//! pipeline it has built before; it also owns the viewport and clip bind-group
//! layouts every variant is created against. [`PipelineKey::from_paint`]
//! decides which variant a [`Paint`](flui_painting::paint::Paint) needs, and the free functions are the mode
//! tables for how a mode blends (`blend_state_for`, `weighted_blend_state`)
//! and whether its coverage reaches the blender (`needs_portable`). The name is `Variants`, not `Cache`, because
//! `wgpu::PipelineCache` is the driver's compiled-pipeline cache that
//! `pipelines/store.rs` keeps between runs.

use rustc_hash::FxHashMap;

use flui_painting::paint::BlendMode;
use wgpu::RenderPipeline;

use crate::device::pipeline_descriptor::{PipelineDescriptor, Stage};
use crate::device::pipeline_device::PipelineDevice;
use crate::device::pipeline_table::GroupLayout;
use crate::device::samples::{DepthUse, PassDepth, Samples};
use crate::record::clip_chain::ClipForm;
use crate::shaders::{
    ShaderText,
    keys::{BlendSources, CoverageShaderSources, PipelineKey, SourceFactor, UNCLIPPED},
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

/// The blend a coverage-correct pipeline (a shape's or a gradient's) is
/// built for, and so the key of its cache beside the pass sample count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum BlendKey {
    /// No blending: an opaque shape.
    Opaque,
    /// One mode's state of one blend source ([`blend_state_for`]).
    Fixed(BlendMode),
    /// Every mode of this source factor ([`SourceFactor::of`]), on a device with two blend
    /// sources ([`weighted_blend_state`]): the fragment stage reads the draw's mode and gives the
    /// source and the weight of the destination.
    Weighted(SourceFactor),
    /// `SrcOver` of draws nothing cuts but their scissor, whose shader has no clip
    /// ([`UNCLIPPED`]).
    UnclippedOver,
}

impl BlendKey {
    /// The pipeline a blended draw under `mode` takes on a device of `sources`: one of two
    /// sources where the mode has a [`SourceFactor`], and its own state of one elsewhere.
    pub(crate) fn of_mode(mode: BlendMode, sources: BlendSources) -> Self {
        match (sources, SourceFactor::of(mode)) {
            (BlendSources::Two, Some(factor)) => Self::Weighted(factor),
            (BlendSources::One, _) | (_, None) => Self::Fixed(mode),
        }
    }

    /// [`Self::of_mode`] of a draw under a clip of this form.
    pub(crate) fn of_draw(mode: BlendMode, form: ClipForm, sources: BlendSources) -> Self {
        if mode == BlendMode::SrcOver && matches!(form, ClipForm::Unclipped | ClipForm::Scissor) {
            Self::UnclippedOver
        } else {
            Self::of_mode(mode, sources)
        }
    }

    /// The pipeline a shape drawn with `key` takes.
    pub(crate) fn of_key(key: PipelineKey, sources: BlendSources) -> Self {
        if key.is_alpha_blended() {
            Self::of_mode(key.blend_mode(), sources)
        } else {
            Self::Opaque
        }
    }
}

/// The blend state of the pipeline that draws every mode of `factor`: the fragment stage hands
/// the blender `coverage * source` and the destination's weight as its two
/// sources, so the result is `src0 * factor + dst * src1` (ADR-0527 §2).
pub(crate) fn weighted_blend_state(factor: SourceFactor) -> wgpu::BlendState {
    let component = wgpu::BlendComponent {
        src_factor: match factor {
            SourceFactor::One => wgpu::BlendFactor::One,
            SourceFactor::DestinationAlpha => wgpu::BlendFactor::DstAlpha,
            SourceFactor::OneMinusDestinationAlpha => wgpu::BlendFactor::OneMinusDstAlpha,
        },
        dst_factor: wgpu::BlendFactor::Src1,
        operation: wgpu::BlendOperation::Add,
    };
    wgpu::BlendState {
        color: component,
        alpha: component,
    }
}

/// The state of one blend source that `mode` is drawn by, for premultiplied colours.
///
/// These factors assume PREMULTIPLIED source and destination color (the
/// tessellated `shape.wgsl` fragment emits `rgb * a`), which is the only form in
/// which fixed-function Porter-Duff blending is correct. Color and alpha
/// components use identical factors unless a mode requires otherwise.
///
/// `SrcOver` is exactly [`wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING`].
///
/// The modes of [`CoverageClass::Advanced`](flui_painting::paint::CoverageClass::Advanced) have no such state and answer `None`: a shape or a
/// gradient under one is recorded apart (`BlendSources::draws_in_place`, `DrawItem::AdvancedShape`)
/// before a pipeline key is built, and a shader fill draws `SrcOver`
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
        // Screen: src + dst - src * dst, a channel at a time.
        BlendMode::Screen => BlendState {
            color: BlendComponent {
                src_factor: BlendFactor::One,
                dst_factor: BlendFactor::OneMinusSrc,
                operation: BlendOperation::Add,
            },
            alpha: BlendComponent::OVER,
        },
        BlendMode::Overlay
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

/// Whether a tessellated draw, a gradient or an image with `mode` under anti-aliased
/// coverage needs the portable compositor ([`BlendSources::needs_portable`]).
///
/// A gradient with an edge under such a mode is never drawn by a pipeline keyed by that mode: one without
/// is, where nothing else leaves a part of a pixel (`GradientForm::WholePixels`).
pub(crate) fn needs_portable(device: &wgpu::Device, mode: BlendMode) -> bool {
    BlendSources::of(device).needs_portable(mode)
}

/// The entry point that folds coverage into the source, for `mode` over a target of `format`.
///
/// `Screen` weighs what is under a draw by one less the source. A target of 0 to 1 holds the
/// source to 1.0 before it blends. One that holds more takes a brighter source as it is, whose
/// weight is below nothing: two highlights would leave a dark spot. The shader holds it there.
pub(crate) fn folded_entry_point(mode: BlendMode, format: wgpu::TextureFormat) -> &'static str {
    if mode == BlendMode::Screen && crate::shaders::is_extended_range(format) {
        "fs_screen"
    } else {
        "fs_main"
    }
}

/// The shader assembly a pipeline of one [`BlendKey`] is built from, with the
/// blend state its output is valid for: two
/// parts of one decision, since a pipeline that mixes them draws wrong and
/// still validates.
///
/// The folded assembly emits premultiplied alpha with the coverage in it, for the
/// premultiplied factors of one mode. Where the device has no second source, ordered replay
/// isolates the fractional coverage of a mode that does not fold before such a pipeline is
/// selected, and the folded factors remain exact for binary coverage. Fractional `Plus` is
/// isolated on either device.
pub(crate) struct BlendAssembly {
    pub(crate) shader: ShaderText,
    /// `None` draws without blending.
    pub(crate) blend_state: Option<wgpu::BlendState>,
    /// The fragment entry point of `shader`.
    pub(crate) entry_point: &'static str,
    /// The constants of the fragment stage.
    pub(crate) constants: &'static [(&'static str, f64)],
}

impl BlendAssembly {
    /// The assembly of `sources` for `blend` over a target of `format`.
    pub(crate) fn of(
        blend: BlendKey,
        sources: &CoverageShaderSources,
        format: wgpu::TextureFormat,
    ) -> Self {
        match blend {
            BlendKey::Opaque => Self {
                shader: sources.folded,
                blend_state: None,
                entry_point: "fs_main",
                constants: &[],
            },
            BlendKey::Fixed(mode) => Self {
                shader: sources.folded,
                blend_state: Some(blend_state_for(mode).expect(
                    "BUG: a mode no blend state of one source expresses is mixed with a copy",
                )),
                entry_point: folded_entry_point(mode, format),
                constants: &[],
            },
            BlendKey::UnclippedOver => Self {
                constants: UNCLIPPED,
                ..Self::of(BlendKey::Fixed(BlendMode::SrcOver), sources, format)
            },
            BlendKey::Weighted(factor) => Self {
                shader: sources.weighted,
                blend_state: Some(weighted_blend_state(factor)),
                entry_point: "fs_main",
                constants: &[],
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
    /// How many colours the device's blender takes: with two, modes of one [`SourceFactor`]
    /// share a pipeline, which weighs partial coverage exactly. With one,
    /// partial coverage under a mode that does not fold it uses the portable isolation
    /// pipeline rather than this cache.
    sources: BlendSources,
    // Isolation has no blend state: a pipeline for each sample count and
    // each `DepthUse` of its pass.
    isolation: FxHashMap<(Samples, DepthUse), RenderPipeline>,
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
            sources: BlendSources::of(gpu.device()),
            isolation: FxHashMap::default(),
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
        debug_assert!(
            self.sources.draws_in_place(key.blend_mode()),
            "{:?} is mixed with a copy of what is under it and has no pipeline of its own: \
             `DrawBatcher::add_tessellated_with_key` records it apart",
            key.blend_mode()
        );
        let blend = BlendKey::of_key(key, self.sources);
        if !self.cache.contains_key(&(blend, samples, depth)) {
            let pipeline = self.create_pipeline_inner(gpu, blend, samples, depth, false);
            self.cache.insert((blend, samples, depth), pipeline);
        }
        &self.cache[&(blend, samples, depth)]
    }

    pub(crate) fn isolation_bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.isolation_bind_group_layout
    }

    /// The pipeline that draws a tessellated shape into the isolation pair of a
    /// pass at `samples`, with or without single-coverage `Depth16Unorm`
    /// (ADR-0454 §4, ADR-0481 §3 & §4).
    pub(crate) fn isolation(
        &mut self,
        gpu: PipelineDevice<'_>,
        samples: Samples,
        depth_use: DepthUse,
    ) -> &RenderPipeline {
        let key = (samples, depth_use);
        if !self.isolation.contains_key(&key) {
            let depth = PassDepth::single_coverage(depth_use);
            let built = self.create_pipeline_inner(gpu, BlendKey::Opaque, samples, depth, true);
            self.isolation.insert(key, built);
        }
        &self.isolation[&key]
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
        let (shader, entry_point, targets) = if isolation {
            (
                self.geometry
                    .sources()
                    .isolation
                    .expect("BUG: only a mesh in one colour is isolated"),
                "fs_main",
                isolation_targets(self.format).to_vec(),
            )
        } else {
            let assembly = BlendAssembly::of(blend, &self.geometry.sources(), self.format);
            debug_assert!(
                assembly.constants.is_empty(),
                "BUG: a shape has no constants to its shader"
            );
            let target = wgpu::ColorTargetState {
                format: self.format,
                blend: assembly.blend_state,
                write_mask: wgpu::ColorWrites::ALL,
            };
            (assembly.shader, assembly.entry_point, vec![Some(target)])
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
                fragment: Some((Stage::new(&shader, entry_point), &targets)),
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
    use flui_painting::paint::CoverageClass;

    /// The modes a warm-up builds each keyed cache for are the modes `blend_state_for` has a
    /// state for, in declaration order. One left out of the list would be built on a frame.
    #[test]
    fn the_keyed_modes_are_every_mode_with_a_fixed_function_state() {
        let fixed_function: Vec<BlendMode> = flui_painting::testing::EVERY_BLEND_MODE
            .iter()
            .copied()
            .filter(|mode| blend_state_for(*mode).is_some())
            .collect();
        assert_eq!(
            crate::shaders::keys::COEFFICIENT_MODES.as_slice(),
            fixed_function.as_slice()
        );
    }

    /// `source * factor + destination * weight`, the factor `SourceFactor::of` names and a
    /// weight from 0 to 1 that no destination changes, is what `Color::blend` gives under every mode the
    /// table has a factor for. A mode it leaves out is one a single source draws, or one no
    /// factor reaches (ADR-0527 §1).
    ///
    /// Red-check: move `DstAtop` to `SourceFactor::One`.
    /// ```diff
    /// src/shaders/keys.rs
    /// -            | BlendMode::Modulate => Self::One,
    /// +            | BlendMode::Modulate
    /// +            | BlendMode::DstAtop => Self::One,
    /// @@
    /// -            | BlendMode::DstAtop
    /// -            | BlendMode::Xor
    /// +            | BlendMode::Xor
    /// ```
    ///
    /// Red-check: take `Multiply` out of `SourceFactor::of`.
    /// ```diff
    /// src/shaders/keys.rs
    /// -            | BlendMode::Multiply => Self::OneMinusDestinationAlpha,
    /// +            => Self::OneMinusDestinationAlpha,
    /// +            BlendMode::Multiply => return None,
    /// ```
    #[test]
    fn a_mode_takes_a_second_source_unless_one_draws_it_or_no_factor_does() {
        use crate::tests::blend_oracle::premultiplied;
        use flui_painting::styling::Color;

        const FACTORS: [SourceFactor; 3] = [
            SourceFactor::One,
            SourceFactor::DestinationAlpha,
            SourceFactor::OneMinusDestinationAlpha,
        ];
        let at = |factor, alpha: f32| match factor {
            SourceFactor::One => 1.0,
            SourceFactor::DestinationAlpha => alpha,
            SourceFactor::OneMinusDestinationAlpha => 1.0 - alpha,
        };
        // Dim enough that `Plus` clamps nothing, and one brighter than half, for which the
        // weight of `Exclusion` by the factor `One`, `1 - 2 * s`, is below nothing.
        let sources = [
            [0.6, 0.2, 0.4, 0.5],
            [0.1, 0.7, 0.3, 0.3],
            [1.0, 0.5, 0.0, 0.6],
        ];
        // Of alpha one half and black, of alpha one half and light, and nothing.
        let probes = [[0.0, 0.0, 0.0, 0.5], [0.8, 0.8, 0.8, 0.5], [0.0; 4]];
        let destinations = [
            [0.3, 0.6, 0.9, 0.4],
            [0.7, 0.1, 0.2, 0.25],
            [0.2, 0.9, 0.5, 0.4],
            [0.45, 0.5, 0.3, 0.1],
        ];
        let blended = |mode, source, destination| {
            let [source, destination] = [source, destination].map(Color::from_rgba_f32_array);
            premultiplied(source.blend(destination, mode), 1.0)
        };
        let is_reached_by = |mode, factor| {
            sources.into_iter().all(|source| {
                let [black, light, nothing] = probes.map(|under| blended(mode, source, under));
                (0..3).all(|channel| {
                    // Two unknowns of one source, its term and the weight, from three probes.
                    let weight = (light[channel] - black[channel]) / (0.8 * 0.5);
                    let term = if factor == SourceFactor::DestinationAlpha {
                        black[channel] / 0.5
                    } else {
                        nothing[channel]
                    };
                    (-1e-4..=1.0001).contains(&weight)
                        && destinations.into_iter().all(|under| {
                            let expected = blended(mode, source, under)[channel];
                            let alpha = under[3];
                            let got = term * at(factor, alpha) + under[channel] * alpha * weight;
                            (got - expected).abs() < 1e-4
                        })
                })
            })
        };
        for &mode in flui_painting::testing::EVERY_BLEND_MODE {
            if let Some(factor) = SourceFactor::of(mode) {
                assert!(is_reached_by(mode, factor), "{mode:?} by {factor:?}");
                continue;
            }
            // A mode one source draws needs no second: two make no coverage exact that one does
            // not. Any other is one that no factor reaches.
            let is_drawn_by_one = matches!(
                mode.coverage_class(),
                CoverageClass::Absorbing | CoverageClass::Saturating
            );
            assert!(
                is_drawn_by_one
                    || !FACTORS
                        .into_iter()
                        .any(|factor| is_reached_by(mode, factor)),
                "{mode:?} asks for a second source"
            );
        }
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
            // The destination factors the class allows.
            let expected = match class {
                CoverageClass::Absorbing => Some(
                    [
                        BlendFactor::One,
                        BlendFactor::OneMinusSrcAlpha,
                        BlendFactor::OneMinusSrc,
                    ]
                    .as_slice(),
                ),
                CoverageClass::Saturating => Some([BlendFactor::One].as_slice()),
                CoverageClass::Replacing => Some([BlendFactor::Zero].as_slice()),
                CoverageClass::Masking => Some([BlendFactor::SrcAlpha].as_slice()),
                CoverageClass::Advanced => None,
            };
            match (expected, state) {
                (None, state) => {
                    assert_eq!(state, None, "{mode:?} has no fixed-function state");
                }
                (Some(_), None) => panic!("{mode:?} is {class:?} and has a fixed-function state"),
                (Some(factors), Some(state)) => {
                    assert!(
                        factors.contains(&state.color.dst_factor)
                            && factors.contains(&state.alpha.dst_factor),
                        "{mode:?} is {class:?}, but blend_state_for gives destination \
                         factors {:?} / {:?}",
                        state.color.dst_factor,
                        state.alpha.dst_factor
                    );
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
                crate::shaders::keys::coverage_must_not_fold(mode),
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
