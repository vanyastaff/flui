//! The pipelines a window's frames can ask a format's [`PipelineSet`] for, in the order a
//! warm-up asks for them ahead of the frames (ADR-0513 §4).

use flui_painting::paint::BlendMode;
use smallvec::SmallVec;

use crate::{
    device::samples::{DepthUse, PassDepth, Samples},
    filters::pass_set::FilterKind,
    pipelines::{
        effects::GradientKind,
        fragment_program::FillOutput,
        runs::{EarlyZPipeline, RunPipeline},
        textures::{ChainedQuadKey, TextureCompositeKey},
        variants::{BlendKey, ShapeGeometry, needs_portable},
    },
    record::image_source::ImageSourceFilter,
    replay::{pipeline_set::PipelineSet, portable_coverage::PortableCoveragePipeline},
    resources::texture_cache::TexelRoute,
    shaders::keys::{
        BlendSources, COEFFICIENT_MODES, PipelineKey, ShaderGeometryKind, lays_a_mask,
    },
};

/// A pipeline, or the few of one route: what a thread of a warm-up asks for at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum DeferredPipeline {
    /// What the early-Z pass draws with.
    EarlyZ(EarlyZPipeline),
    /// What a pass at this count and stroke depth draws a run with.
    Run(RunPipeline, Samples, DepthUse),
    /// The draws a four-sample pass opens and closes with.
    SampleSeed(DepthUse),
    /// The shapes of this geometry under this key, sample count and depth mode.
    Shape(ShapeGeometry, PipelineKey, Samples, PassDepth),
    /// A gradient of this kind under this blend mode, sample count and depth mode.
    Gradient(GradientKind, BlendKey, Samples, PassDepth),
    /// A texture by this blend, in this pass.
    TextureComposite(TextureCompositeKey),
    /// The two-plane Y'CbCr pipeline of an external texture, in a pass at this count and stroke
    /// depth.
    ExternalYuv(Samples, DepthUse),
    /// A quad that applies several colour filters, under `SrcOver`: a layer has either filters or a mode, and
    /// one of filters is never drawn in halves, since a native view under it is not shown (ADR-0577).
    ChainedQuad(ChainedQuadKey),
    /// A pane of glass that bends its backdrop, in a pass of these samples and stroke depth.
    Lens(Samples, DepthUse),
    /// A quad mixed with a copy of what is under it, in a pass of these samples and stroke depth.
    Reading(Samples, DepthUse),
    /// An image shader over this geometry, in a pass of this stroke depth.
    ImageShader {
        /// What the draw leaves of a pixel.
        output: FillOutput,
        /// What the draw covers: its rounded box, a mesh or a textured mesh.
        geometry: ShaderGeometryKind,
        /// Whether this draw uses single-coverage `Depth16Unorm`.
        depth_use: DepthUse,
    },
    /// A gradient over a vertex mesh under `SrcOver`, in a pass with no stroke depth. The other
    /// modes of one are built as a frame asks: next to no draw does.
    MeshGradient,
    /// A gradient over a grid of points, as [`Self::MeshGradient`] is.
    GradientPatches,
    /// The lines of a mesh, as [`Self::MeshGradient`] is.
    LineMesh,
    /// The same by a pattern.
    LinePattern,
    /// The areas of a mesh, as [`Self::MeshGradient`] is. Their edge is [`Self::LineMesh`]'s.
    AreaMesh,
    /// The clear a partial frame opens with.
    BackgroundClear,
    /// The clip mask.
    ClipMasks,
    /// A filter's.
    Filter(FilterKind),
    /// The mask, blur and tile pipelines of a path shadow.
    PathShadow,
    /// The composite of an isolated source and its coverage.
    PortableCoverage,
    /// The shapes of this geometry drawn into the isolation targets, with or without
    /// single-coverage `Depth16Unorm` (ADR-0481 §4).
    ShapeIsolation(ShapeGeometry, Samples, DepthUse),
    /// A decoded image drawn into the isolation targets.
    ImageIsolation {
        /// How its texels are read.
        route: TexelRoute,
        /// Through the image-source filter.
        filtered: bool,
    },
    /// A gradient of this kind drawn into the isolation targets, with or without
    /// single-coverage `Depth16Unorm` (ADR-0481 §4).
    GradientIsolation(GradientKind, Samples, DepthUse),
    /// Every pipeline of a 3D scene but those of cut-outs.
    Scene3d,
    /// Those of a 3D scene with cut-outs (ADR-0583).
    Scene3dCutouts,
}

/// The passes a frame opens.
const PASSES: [(Samples, DepthUse); 3] = [
    (Samples::One, DepthUse::Absent),
    FOUR_SAMPLES,
    (Samples::Four, DepthUse::Strokes),
];

/// The pass a frame whose opaque boxes hide much of it opens (ADR-0427 §3).
const OCCLUDED: (Samples, DepthUse) = (Samples::One, DepthUse::Occluders);

/// Every pass a draw at the depth of its run is in.
const EVERY_PASS: [(Samples, DepthUse); 4] = [PASSES[0], PASSES[1], PASSES[2], OCCLUDED];

/// The pass a frame that draws a path opens (ADR-0454 §1).
const FOUR_SAMPLES: (Samples, DepthUse) = (Samples::Four, DepthUse::Absent);

impl DeferredPipeline {
    /// What a plain first frame draws with, the cheapest to compile first: rectangles, rounded
    /// boxes, circles among them, and text without a clip, the same under one, an icon, then what takes a
    /// driver a quarter of a second.
    pub(crate) const LIKELY: [Self; 25] = {
        use EarlyZPipeline as Z;
        use RunPipeline as R;

        const fn run(kind: RunPipeline) -> DeferredPipeline {
            DeferredPipeline::Run(kind, Samples::One, DepthUse::Absent)
        }
        const fn gradient(kind: GradientKind) -> DeferredPipeline {
            DeferredPipeline::Gradient(kind, UNCLIPPED_OVER, Samples::One, PassDepth::None)
        }
        [
            Self::EarlyZ(Z::OpaqueRect),
            Self::EarlyZ(Z::RoundedRect),
            Self::EarlyZ(Z::Glyph),
            run(R::RectUnclipped),
            run(R::GlyphUnclipped),
            Self::EarlyZ(Z::GlyphClipped),
            run(R::Glyph),
            run(R::Rect),
            Self::EarlyZ(Z::RoundedRectClipped),
            Self::Shape(
                ShapeGeometry::Tiles,
                PipelineKey::alpha_blend(),
                Samples::One,
                PassDepth::None,
            ),
            Self::composite(UNCLIPPED_OVER, TexelRoute::Sampled, PASSES[0]),
            Self::composite(OVER, TexelRoute::Sampled, PASSES[0]),
            Self::Shape(
                ShapeGeometry::Tiles,
                PipelineKey::alpha_blend(),
                Samples::One,
                PassDepth::Tested,
            ),
            Self::composite(UNCLIPPED_OVER, TexelRoute::Sampled, OCCLUDED),
            Self::composite(OVER, TexelRoute::Sampled, OCCLUDED),
            run(R::ShadowUnclipped),
            Self::EarlyZ(Z::Shadow),
            Self::EarlyZ(Z::LinearGradient),
            gradient(GradientKind::Linear),
            run(R::EllipticalRect),
            // A ring, an oval or a border of four widths on a page whose boxes hide much of it.
            Self::Run(R::EllipticalRect, OCCLUDED.0, OCCLUDED.1),
            run(R::Arc),
            gradient(GradientKind::Radial),
            gradient(GradientKind::Sweep),
            run(R::Shadow),
        ]
    };

    /// How many of [`Self::stripes`] a page of text may ask for in its first frame.
    pub(crate) const STRIPES_LIKELY: usize = 4;

    /// What draws the glyphs of a window whose display has stripes, those of a page of text
    /// first; none where `device` has no second blend source (ADR-0528 §3).
    pub(crate) fn stripes(device: &wgpu::Device) -> Vec<Self> {
        if BlendSources::of(device) == BlendSources::One {
            return Vec::new();
        }
        let early = [
            EarlyZPipeline::GlyphStripes,
            EarlyZPipeline::GlyphClippedStripes,
        ];
        let runs = [
            RunPipeline::GlyphUnclippedStripes,
            RunPipeline::GlyphStripes,
            RunPipeline::PlacedGlyphUnclippedStripes,
            RunPipeline::PlacedGlyphStripes,
            RunPipeline::GlyphGradientStripes,
        ];
        early
            .into_iter()
            .map(Self::EarlyZ)
            .chain(
                PASSES
                    .into_iter()
                    .chain([OCCLUDED])
                    .flat_map(move |(samples, depth_use)| {
                        runs.into_iter()
                            .filter(move |kind| {
                                depth_use != DepthUse::Occluders
                                    || !kind.is_compact_among_occluders()
                            })
                            .map(move |kind| Self::Run(kind, samples, depth_use))
                    }),
            )
            .collect()
    }

    const fn composite(
        blend: BlendKey,
        route: TexelRoute,
        (samples, depth_use): (Samples, DepthUse),
    ) -> Self {
        Self::TextureComposite(TextureCompositeKey {
            blend,
            route,
            filtered: false,
            samples,
            depth_use,
        })
    }

    /// A decoded image through a colour filter.
    const fn filtered(
        blend: BlendKey,
        route: TexelRoute,
        (samples, depth_use): (Samples, DepthUse),
    ) -> Self {
        Self::TextureComposite(TextureCompositeKey {
            blend,
            route,
            filtered: true,
            samples,
            depth_use,
        })
    }

    const fn chained(blend: BlendKey, (samples, depth_use): (Samples, DepthUse)) -> Self {
        Self::ChainedQuad(ChainedQuadKey {
            blend,
            samples,
            depth_use,
        })
    }

    /// The entry that stands for every one that draws with this one's shaders: two entries with
    /// the same answer differ in the state of their pipelines or in a constant ([`Self::reads_no_clip`]), or
    /// one draws with the other's and some that no third entry has.
    pub(crate) fn shaders(self) -> Self {
        match self {
            Self::EarlyZ(EarlyZPipeline::Shadow) => {
                Self::Run(RunPipeline::ShadowUnclipped, Samples::One, DepthUse::Absent)
            }
            Self::Run(kind, ..) => Self::Run(kind, Samples::One, DepthUse::Absent),
            Self::SampleSeed(_) => Self::SampleSeed(DepthUse::Absent),
            Self::Shape(geometry, ..) => Self::Shape(
                geometry,
                PipelineKey::alpha_blend(),
                Samples::One,
                PassDepth::None,
            ),
            Self::Gradient(kind, ..) => Self::Gradient(kind, OVER, Samples::One, PassDepth::None),
            Self::TextureComposite(key) if key.filtered => {
                Self::filtered(OVER, key.route, PASSES[0])
            }
            Self::TextureComposite(key) => Self::composite(OVER, key.route, PASSES[0]),
            Self::ChainedQuad(_) => Self::chained(OVER, PASSES[0]),
            Self::ExternalYuv(..) => Self::ExternalYuv(Samples::One, DepthUse::Absent),
            Self::Lens(..) => Self::Lens(Samples::One, DepthUse::Absent),
            Self::Reading(..) => Self::Reading(Samples::One, DepthUse::Absent),
            Self::ImageShader { .. } => Self::ImageShader {
                output: FillOutput::Folded(BlendMode::SrcOver),
                geometry: ShaderGeometryKind::Quad,
                depth_use: DepthUse::Absent,
            },
            Self::ShapeIsolation(geometry, ..) => {
                Self::ShapeIsolation(geometry, Samples::One, DepthUse::Absent)
            }
            Self::GradientIsolation(kind, ..) => {
                Self::GradientIsolation(kind, Samples::One, DepthUse::Absent)
            }
            Self::EarlyZ(_)
            | Self::MeshGradient
            | Self::GradientPatches
            | Self::LineMesh
            | Self::LinePattern
            | Self::AreaMesh
            | Self::BackgroundClear
            | Self::ClipMasks
            | Self::Filter(_)
            | Self::PathShadow
            | Self::PortableCoverage
            | Self::ImageIsolation { .. } => self,
            Self::Scene3d | Self::Scene3dCutouts => Self::Scene3d,
        }
    }

    /// Whether its shaders are compiled with no clip in them. The gradients over a grid and over a
    /// mesh are compiled with and without one by a single entry.
    pub(crate) fn reads_no_clip(self) -> bool {
        match self {
            Self::TextureComposite(key) => key.blend == UNCLIPPED_OVER,
            Self::ChainedQuad(key) => key.blend == UNCLIPPED_OVER,
            Self::Gradient(_, blend, ..) => blend == UNCLIPPED_OVER,
            Self::ImageShader { output, .. } => output == FillOutput::UnclippedOver,
            _ => false,
        }
    }

    /// Every pipeline a frame in `format` can ask for beside [`Self::LIKELY`], the likeliest to
    /// be drawn first: the closed key space of the set (ADR-0456 §6), narrowed to what `device`
    /// can build.
    pub(crate) fn unlikely(device: &wgpu::Device, format: wgpu::TextureFormat) -> Vec<Self> {
        let can_isolate = PortableCoveragePipeline::validate_device_limits(device, format).is_ok();
        let can_filter_image = ImageSourceFilter::can_build_pipelines(device);
        let sources = BlendSources::of(device);
        // An unfiltered texture under a mode, in each pass a frame opens.
        let composites = |blend, route| EVERY_PASS.map(|pass| Self::composite(blend, route, pass));
        let filtered = |blend, route| EVERY_PASS.map(|pass| Self::filtered(blend, route, pass));

        let mut list = Vec::new();
        // Text that is turned, scaled or on its way: the first frame of a motion asks for it.
        list.extend(
            [RunPipeline::PlacedGlyphUnclipped, RunPipeline::PlacedGlyph]
                .map(|kind| Self::Run(kind, Samples::One, DepthUse::Absent)),
        );
        list.extend(
            GradientKind::ALL.map(|kind| Self::Gradient(kind, OVER, Samples::One, PassDepth::None)),
        );
        list.extend(occluded_twins());
        // The four-sample twins of the likely ones: a frame that draws a path opens a
        // four-sample pass. Then the background clear every partial frame draws.
        list.extend(four_sample_twins(DepthUse::Absent));
        list.extend([Self::BackgroundClear, Self::ClipMasks]);
        list.extend(FilterKind::ALL.map(Self::Filter));
        if can_filter_image {
            list.extend(
                [UNCLIPPED_OVER, OVER]
                    .map(|blend| filtered(blend, TexelRoute::Sampled))
                    .into_iter()
                    .flatten(),
            );
            list.extend(
                [UNCLIPPED_OVER, OVER]
                    .into_iter()
                    .flat_map(|blend| EVERY_PASS.map(|pass| Self::chained(blend, pass))),
            );
        }
        // A live texture with straight alpha and a compressed one with an alpha channel draw
        // through the walk.
        list.extend(
            [UNCLIPPED_OVER, OVER]
                .into_iter()
                .flat_map(|blend| composites(blend, TexelRoute::Walked)),
        );
        list.push(Self::PathShadow);
        list.extend(
            PASSES.map(|(samples, depth_use)| {
                Self::Run(RunPipeline::GlyphGradient, samples, depth_use)
            }),
        );
        // A path in a gradient, as tiles or as the triangles of a frame that draws its paths so.
        for geometry in [
            ShapeGeometry::GradientTiles,
            ShapeGeometry::GradientResident,
        ] {
            list.extend(TILE_PASSES.map(|(samples, depth)| {
                Self::Shape(geometry, PipelineKey::alpha_blend(), samples, depth)
            }));
        }
        list.extend(four_sample_twins(DepthUse::Strokes));
        if can_isolate {
            list.extend([
                Self::PortableCoverage,
                Self::ImageIsolation {
                    route: TexelRoute::Sampled,
                    filtered: false,
                },
            ]);
            // A shape on pixels is isolated at one sample, and the edges of the rest at
            // four (ADR-0454 §4). No mesh the path cache keeps lies on pixels.
            for (samples, depth_use) in PASSES {
                list.push(Self::ShapeIsolation(
                    ShapeGeometry::Baked,
                    samples,
                    depth_use,
                ));
                if samples == Samples::Four {
                    list.push(Self::ShapeIsolation(
                        ShapeGeometry::Resident,
                        samples,
                        depth_use,
                    ));
                }
                list.extend(
                    GradientKind::ALL.map(|kind| Self::GradientIsolation(kind, samples, depth_use)),
                );
            }
        }
        // A mesh draws at four samples: at one only in a pass downgraded for lack of a
        // four-sample target (ADR-0454 §3).
        for geometry in MESHES {
            list.extend(
                [PipelineKey::alpha_blend(), PipelineKey::opaque()]
                    .map(|key| Self::Shape(geometry, key, Samples::One, PassDepth::None)),
            );
        }
        // On a device with two blend sources one pipeline draws a shape, a gradient or an image
        // under each mode of a source factor (ADR-0527 §2): the first such mode names it, and the
        // rest have no entry. `Plus` first: it is the mode an additive glow or a cross-fade draws.
        let mut blends: Vec<(BlendMode, BlendKey)> = Vec::new();
        for mode in std::iter::once(BlendMode::Plus).chain(COEFFICIENT_MODES) {
            let blend = BlendKey::of_mode(mode, sources);
            if mode != BlendMode::SrcOver && blends.iter().all(|(_, listed)| *listed != blend) {
                blends.push((mode, blend));
            }
        }
        for &(mode, blend) in &blends {
            for geometry in MESHES {
                let shape = |samples, depth| {
                    Self::Shape(geometry, PipelineKey::with_blend(mode), samples, depth)
                };
                list.extend([
                    shape(Samples::One, PassDepth::None),
                    shape(Samples::Four, PassDepth::None),
                    shape(Samples::Four, PassDepth::Passthrough),
                ]);
                // Unclipped `Clear` and `Src` are idempotent (`SingleCoverage::NotNeeded`),
                // and under an antialiased clip on a one-source device they divert to
                // `isolation_pass` (`ShapeIsolation`), so a four-sample `SingleCoverage`
                // pipeline for them is only reachable on a two-source device.
                if sources == BlendSources::Two
                    || !matches!(mode, BlendMode::Clear | BlendMode::Src)
                {
                    list.push(shape(Samples::Four, PassDepth::SingleCoverage));
                }
            }
            // A fill is drawn as tiles under the modes its coverage reaches the blender
            // exactly under, and asks no single-coverage step.
            if let Some(key) = PipelineKey::for_tiles(mode, sources) {
                let occluded = (OCCLUDED.0, PassDepth::Tested);
                let passes = TILE_PASSES.into_iter().chain([occluded]);
                list.extend(passes.map(|(samples, depth)| {
                    Self::Shape(ShapeGeometry::Tiles, key, samples, depth)
                }));
            }
            list.extend(composites(blend, TexelRoute::Sampled));
            let is_mixed_apart = needs_portable(device, mode);
            if !is_mixed_apart || lays_a_mask(mode) {
                // Only a stroke steps, and its edge is mixed apart.
                let steps = (Samples::Four, PassDepth::SingleCoverage);
                let passes = [
                    (Samples::One, PassDepth::None),
                    (OCCLUDED.0, PassDepth::Tested),
                    (Samples::Four, PassDepth::None),
                    (Samples::Four, PassDepth::Passthrough),
                ];
                for kind in GradientKind::ALL {
                    let passes = passes.into_iter().chain((!is_mixed_apart).then_some(steps));
                    list.extend(
                        passes.map(|(samples, depth)| Self::Gradient(kind, blend, samples, depth)),
                    );
                }
            }
            if can_filter_image && mode == BlendMode::Plus {
                list.extend(filtered(blend, TexelRoute::Sampled));
            }
        }
        for (geometry, depth_use) in [
            (ShaderGeometryKind::Quad, DepthUse::Absent),
            (ShaderGeometryKind::Mesh, DepthUse::Absent),
            (ShaderGeometryKind::Tiles, DepthUse::Absent),
            (ShaderGeometryKind::TexturedMesh, DepthUse::Absent),
            (ShaderGeometryKind::Mesh, DepthUse::Strokes),
        ] {
            let mut outputs = SmallVec::<[FillOutput; 16]>::new();
            for output in COEFFICIENT_MODES
                .into_iter()
                .flat_map(|mode| FillOutput::all_of(mode, geometry))
            {
                let drawn = can_isolate || output != FillOutput::Isolated;
                if drawn && !outputs.contains(&output) {
                    outputs.push(output);
                }
            }
            list.extend(outputs.into_iter().map(|output| Self::ImageShader {
                output,
                geometry,
                depth_use,
            }));
        }
        list.extend([
            Self::MeshGradient,
            Self::GradientPatches,
            Self::LineMesh,
            Self::LinePattern,
            Self::AreaMesh,
        ]);
        list.extend(PASSES.map(|(samples, depth_use)| Self::Lens(samples, depth_use)));
        list.extend(PASSES.map(|(samples, depth_use)| Self::Reading(samples, depth_use)));
        list.extend(PASSES.map(|(samples, depth_use)| Self::ExternalYuv(samples, depth_use)));
        list.extend([Self::Scene3d, Self::Scene3dCutouts]);
        if can_isolate && can_filter_image {
            list.push(Self::ImageIsolation {
                route: TexelRoute::Sampled,
                filtered: true,
            });
        }
        if can_filter_image {
            list.extend(
                blends
                    .iter()
                    .filter(|(mode, _)| *mode != BlendMode::Plus)
                    .flat_map(|(_, blend)| filtered(*blend, TexelRoute::Sampled)),
            );
        }
        // Last, what else the shader reads texel by texel.
        if can_isolate {
            list.extend(
                [false, true]
                    .into_iter()
                    .filter(|filtered| can_filter_image || !filtered)
                    .map(|filtered| Self::ImageIsolation {
                        route: TexelRoute::Walked,
                        filtered,
                    }),
            );
        }
        list.extend(
            blends
                .iter()
                .flat_map(|(_, blend)| composites(*blend, TexelRoute::Walked)),
        );
        if can_filter_image {
            list.extend(
                [UNCLIPPED_OVER, OVER]
                    .into_iter()
                    .flat_map(|blend| filtered(blend, TexelRoute::Walked)),
            );
            list.extend(
                blends
                    .iter()
                    .flat_map(|(_, blend)| filtered(*blend, TexelRoute::Walked)),
            );
        }
        list
    }
}

/// What an image or a layer composites by unless its paint says otherwise.
const OVER: BlendKey = BlendKey::Fixed(BlendMode::SrcOver);

/// The same where nothing but its scissor cuts it.
const UNCLIPPED_OVER: BlendKey = BlendKey::UnclippedOver;

/// The geometries whose coverage the samples of a pass or an isolated target hold.
const MESHES: [ShapeGeometry; 2] = [ShapeGeometry::Baked, ShapeGeometry::Resident];

/// The sample counts and depths a pass draws tiles at, which ask no single-coverage step.
const TILE_PASSES: [(Samples, PassDepth); 3] = [
    (Samples::One, PassDepth::None),
    (Samples::Four, PassDepth::None),
    (Samples::Four, PassDepth::Passthrough),
];

/// The ordinary draws of a pass with occluders beside those among [`DeferredPipeline::LIKELY`].
/// Its compact instances draw the letters that no mask cuts.
fn occluded_twins() -> impl Iterator<Item = DeferredPipeline> {
    let (samples, depth_use) = OCCLUDED;
    let runs = RunPipeline::ALL
        .into_iter()
        .filter(|kind| !kind.takes_stripes() && !kind.is_compact_among_occluders())
        .map(move |kind| DeferredPipeline::Run(kind, samples, depth_use))
        .filter(|twin| !DeferredPipeline::LIKELY.contains(twin));
    let gradients = GradientKind::ALL.into_iter().flat_map(move |kind| {
        [UNCLIPPED_OVER, OVER]
            .map(|blend| DeferredPipeline::Gradient(kind, blend, samples, PassDepth::Tested))
    });
    runs.chain(gradients).chain([
        DeferredPipeline::Shape(
            ShapeGeometry::GradientTiles,
            PipelineKey::alpha_blend(),
            samples,
            PassDepth::Tested,
        ),
        DeferredPipeline::ExternalYuv(samples, depth_use),
        DeferredPipeline::Lens(samples, depth_use),
    ])
}

/// What a four-sample pass with `depth_use` draws under `SrcOver` that a one-sample pass has
/// among [`DeferredPipeline::LIKELY`], and the draws it opens and closes with.
fn four_sample_twins(depth_use: DepthUse) -> impl Iterator<Item = DeferredPipeline> {
    let (depths, tiles_depth): (&'static [PassDepth], _) = match depth_use {
        DepthUse::Absent => (&[PassDepth::None], PassDepth::None),
        DepthUse::Strokes => (
            &[PassDepth::Passthrough, PassDepth::SingleCoverage],
            PassDepth::Passthrough,
        ),
        DepthUse::Occluders => unreachable!("BUG: a pass with occluders draws at one sample"),
    };
    let shape = |geometry, key, depth| DeferredPipeline::Shape(geometry, key, Samples::Four, depth);
    let tiles = shape(
        ShapeGeometry::Tiles,
        PipelineKey::alpha_blend(),
        tiles_depth,
    );
    let shapes = MESHES.into_iter().flat_map(move |geometry| {
        depths.iter().flat_map(move |depth| {
            [PipelineKey::opaque(), PipelineKey::alpha_blend()]
                .map(|key| shape(geometry, key, *depth))
        })
    });
    let runs = RunPipeline::ALL
        .into_iter()
        .filter(|kind| *kind != RunPipeline::GlyphGradient && !kind.takes_stripes())
        .map(move |kind| DeferredPipeline::Run(kind, Samples::Four, depth_use));
    let gradients = GradientKind::ALL.into_iter().flat_map(move |kind| {
        depths.iter().flat_map(move |depth| {
            [UNCLIPPED_OVER, OVER]
                .map(|blend| DeferredPipeline::Gradient(kind, blend, Samples::Four, *depth))
        })
    });
    std::iter::once(DeferredPipeline::SampleSeed(depth_use))
        .chain([tiles])
        .chain(shapes)
        .chain(runs)
        .chain([UNCLIPPED_OVER, OVER].map(|blend| {
            DeferredPipeline::composite(blend, TexelRoute::Sampled, (Samples::Four, depth_use))
        }))
        .chain(gradients)
}

impl PipelineSet {
    /// Asks for `which` as the frame that draws with it first would.
    pub(crate) fn find(&mut self, device: &wgpu::Device, which: DeferredPipeline) {
        match which {
            DeferredPipeline::EarlyZ(kind) => _ = self.early_z(device, kind),
            DeferredPipeline::Run(kind, samples, depth_use) => {
                _ = self.run_pipeline(device, kind, samples, depth_use);
            }
            DeferredPipeline::SampleSeed(depth_use) => {
                _ = self.sample_seed(device, depth_use);
            }
            DeferredPipeline::Shape(geometry, key, samples, depth) => {
                _ = self.shape_pipeline(device, geometry, key, samples, depth);
            }
            DeferredPipeline::Gradient(kind, blend, samples, depth) => {
                _ = self.gradient(device, kind, blend, samples, depth);
            }
            DeferredPipeline::TextureComposite(key) => _ = self.texture_composite(device, key),
            DeferredPipeline::ChainedQuad(key) => _ = self.chained_quad(device, key),
            DeferredPipeline::ExternalYuv(samples, depth_use) => {
                _ = self.external_yuv(device, samples, depth_use);
            }
            DeferredPipeline::Lens(samples, depth_use) => {
                _ = self.lens(device, samples, depth_use);
            }
            DeferredPipeline::Reading(samples, depth_use) => {
                _ = self.reading(device, samples, depth_use);
            }
            DeferredPipeline::ImageShader {
                output,
                geometry,
                depth_use,
            } => {
                let (gpu, programs) = self.fragment_programs_on(device);
                _ = programs.image_shader(gpu, output, geometry, depth_use);
            }
            DeferredPipeline::MeshGradient => {
                let (gpu, programs) = self.fragment_programs_on(device);
                for output in [
                    FillOutput::UnclippedOver,
                    FillOutput::Folded(BlendMode::SrcOver),
                ] {
                    _ = programs.mesh_gradient(gpu, output);
                }
            }
            DeferredPipeline::GradientPatches => {
                let (gpu, programs) = self.fragment_programs_on(device);
                for output in [
                    FillOutput::UnclippedOver,
                    FillOutput::Folded(BlendMode::SrcOver),
                ] {
                    _ = programs.gradient_patches(gpu, output);
                }
            }
            DeferredPipeline::LineMesh | DeferredPipeline::LinePattern => {
                let by_pattern = which == DeferredPipeline::LinePattern;
                let (gpu, programs) = self.fragment_programs_on(device);
                for output in [
                    FillOutput::UnclippedOver,
                    FillOutput::Folded(BlendMode::SrcOver),
                ] {
                    _ = programs.line_mesh(gpu, output, by_pattern);
                }
            }
            DeferredPipeline::AreaMesh => {
                let (gpu, programs) = self.fragment_programs_on(device);
                for output in [
                    FillOutput::UnclippedOver,
                    FillOutput::Folded(BlendMode::SrcOver),
                ] {
                    _ = programs.area_mesh(gpu, output);
                }
            }
            DeferredPipeline::BackgroundClear => _ = self.background_clear(device),
            DeferredPipeline::ClipMasks => _ = self.clip_mask().find(self.frame_device(device)),
            DeferredPipeline::Filter(kind) => self.filters(device).find(kind),
            DeferredPipeline::PathShadow => _ = self.path_shadow(device),
            DeferredPipeline::PortableCoverage => _ = self.portable_coverage(device),
            DeferredPipeline::ShapeIsolation(geometry, samples, depth_use) => {
                _ = self.shape_isolation(device, geometry, samples, depth_use);
            }
            DeferredPipeline::ImageIsolation { route, filtered } => {
                _ = self.image_isolation(device, route, filtered);
            }
            DeferredPipeline::GradientIsolation(kind, samples, depth_use) => {
                _ = self.gradient_isolation(device, kind, samples, depth_use);
            }
            DeferredPipeline::Scene3d => _ = self.ensure_scene3d(device),
            DeferredPipeline::Scene3dCutouts => _ = self.ensure_scene3d_cutouts(device),
        }
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use flui_painting::paint::BlendMode;
    use rustc_hash::FxHashSet;

    use super::{DeferredPipeline, EVERY_PASS, MESHES, OVER, PASSES};
    use crate::{
        device::{
            pipeline_device::PipelineSource,
            samples::{PassDepth, Samples},
        },
        filters::pass_set::FilterKind,
        pipelines::{
            effects::GradientKind,
            registered::ProgramTable,
            runs::RunPipeline,
            textures::TextureCompositeKey,
            variants::{BlendKey, ShapeGeometry, needs_portable},
        },
        replay::pipeline_set::PipelineSet,
        resources::texture_cache::TexelRoute,
        shaders::ShaderText,
        shaders::keys::{BlendSources, PipelineKey, lays_a_mask},
        tests::support,
    };

    const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

    /// A device that blends from two sources, and one that does not.
    const DEVICES: [wgpu::Features; 2] = [
        wgpu::Features::DUAL_SOURCE_BLENDING,
        wgpu::Features::empty(),
    ];

    fn set_of(source: &PipelineSource, device: &wgpu::Device) -> PipelineSet {
        PipelineSet::new(source.ahead(device), FORMAT, &ProgramTable::default())
    }

    fn every_entry(device: &wgpu::Device) -> Vec<DeferredPipeline> {
        DeferredPipeline::LIKELY
            .into_iter()
            .chain(DeferredPipeline::unlikely(device, FORMAT))
            .collect()
    }

    /// How many pipelines were not ready as `entries` were asked for.
    fn find_all(
        set: &mut PipelineSet,
        device: &wgpu::Device,
        entries: impl IntoIterator<Item = DeferredPipeline>,
    ) -> u32 {
        for which in entries {
            set.find(device, which);
        }
        set.take_pipeline_builds()
    }

    /// A device that blends from two sources draws the shape under every mode with a blend state
    /// by seven pipelines at a sample count: one each for `SrcOver`, `SrcAtop`, `Plus` and
    /// `Screen`, and one a source factor for the others (ADR-0527 §2). A gradient has the same
    /// but `Plus`, under which the portable compositor mixes its edge. A device with one source
    /// builds one a mode, and a gradient's are the seven modes that absorb its coverage and the three that
    /// lay a mask.
    ///
    /// Red-check: answer `BlendKey::Fixed` from `BlendKey::of_mode`
    /// for every mode and the two-source device builds fifteen as well.
    /// ```diff
    /// src/pipelines/variants.rs
    /// -            (BlendSources::Two, Some(factor)) => Self::Weighted(factor),
    /// +            (BlendSources::Two, Some(_)) => Self::Fixed(mode),
    /// ```
    #[test]
    fn the_modes_of_a_source_factor_share_a_pipeline() {
        for (features, (of_shape, of_gradient)) in DEVICES.into_iter().zip([(7, 6), (15, 10)]) {
            let (device, _queue) = support::noop_device_and_queue_with(features);
            let mut set = support::pipeline_set(&device, FORMAT);
            let sources = BlendSources::of(&device);
            let in_place = || {
                let modes = flui_painting::testing::EVERY_BLEND_MODE.iter().copied();
                modes.filter(|mode| sources.draws_in_place(*mode))
            };
            let modes = in_place().map(PipelineKey::with_blend);
            for key in std::iter::once(PipelineKey::opaque()).chain(modes) {
                for geometry in MESHES {
                    let _ =
                        set.shape_pipeline(&device, geometry, key, Samples::One, PassDepth::None);
                }
            }
            let drawn = |mode: &BlendMode| lays_a_mask(*mode) || !needs_portable(&device, *mode);
            for mode in in_place().filter(drawn) {
                for kind in GradientKind::ALL {
                    let _ = set.gradient(
                        &device,
                        kind,
                        BlendKey::of_mode(mode, sources),
                        Samples::One,
                        PassDepth::None,
                    );
                }
            }
            for geometry in MESHES {
                assert_eq!(
                    set.shapes[geometry as usize].built(),
                    of_shape + 1,
                    "{geometry:?}: the modes and the opaque pipeline"
                );
            }
            for kind in GradientKind::ALL {
                assert_eq!(set.gradients.built(kind), of_gradient, "{kind:?}");
            }
        }
    }

    /// The tiles of a fill are listed under each mode their coverage is exact under, at the
    /// four pairs of sample count and depth a pass asks them at (ADR-0512 §4): the seven modes
    /// that absorb coverage on a device with one source, and on one with two the three of them
    /// with a pipeline of their own and one a source factor.
    ///
    /// Red-check: list them without asking `PipelineKey::for_tiles` and `Plus` has four too.
    /// ```diff
    /// src/replay/pipeline_deferred.rs
    /// -            if let Some(key) = PipelineKey::for_tiles(mode, sources) {
    /// +            if let Some(key) = Some(PipelineKey::with_blend(mode)) {
    /// ```
    #[test]
    fn a_fills_tiles_are_listed_under_each_mode_their_coverage_is_exact_under() {
        for (features, modes) in DEVICES.into_iter().zip([6, 7]) {
            let (device, _queue) = support::noop_device_and_queue_with(features);
            let of_tiles = |which: &DeferredPipeline| {
                matches!(which, DeferredPipeline::Shape(ShapeGeometry::Tiles, ..))
            };
            let tiles: Vec<_> = every_entry(&device).into_iter().filter(of_tiles).collect();
            assert_eq!(tiles.len(), modes * 4, "{features:?}");
            let mut set = support::pipeline_set(&device, FORMAT);
            assert_eq!(
                find_all(&mut set, &device, tiles.clone()) as usize,
                tiles.len()
            );
        }
    }

    /// The list names the pipeline of an image under each mode drawn in place, unfiltered and
    /// filtered, once: a frame that draws one after the warm-up builds nothing.
    ///
    /// Red-check: leave `BlendKey::Weighted` out of the composites of the list.
    /// ```diff
    /// src/replay/pipeline_deferred.rs
    /// -            list.extend(composites(blend, TexelRoute::Sampled));
    /// +            if !matches!(blend, BlendKey::Weighted(_)) {
    /// +                list.extend(composites(blend, TexelRoute::Sampled));
    /// +            }
    /// ```
    #[test]
    fn an_image_under_a_mode_drawn_in_place_finds_its_pipeline_listed() {
        for features in DEVICES {
            let (device, _queue) = support::noop_device_and_queue_with(features);
            let every = every_entry(&device);
            let listed: FxHashSet<_> = every.iter().map(|which| format!("{which:?}")).collect();
            assert_eq!(
                listed.len(),
                every.len(),
                "{features:?}: one is listed twice"
            );
            let mut set = support::pipeline_set(&device, FORMAT);
            let _ = find_all(&mut set, &device, every);
            let sources = BlendSources::of(&device);
            for &mode in flui_painting::testing::EVERY_BLEND_MODE {
                if !sources.draws_in_place(mode) {
                    continue;
                }
                for route in [TexelRoute::Sampled, TexelRoute::Walked] {
                    let blend = BlendKey::of_mode(mode, sources);
                    let asked = EVERY_PASS.into_iter().flat_map(|pass| {
                        [
                            DeferredPipeline::composite(blend, route, pass),
                            DeferredPipeline::filtered(blend, route, pass),
                        ]
                    });
                    let built = find_all(&mut set, &device, asked);
                    assert_eq!(built, 0, "{features:?} {mode:?} {route:?}");
                }
            }
        }
    }

    /// The list a one-source device that isolates and filters builds beside the likely ones
    /// (ADR-0527 §2, ADR-0466, ADR-0481 §4). A two-source device has fewer, the modes of a
    /// source factor sharing one. Its only one more is the shape's four-sample `SingleCoverage`
    /// pipeline of `Clear` and `Src`, which a device with one source isolates.
    /// `SrcOver` of an image, of a gradient, of a line mesh, whole or by a pattern, and of an area mesh is there
    /// twice, under a clip and under none.
    const UNLIKELY_ENTRIES: usize = 700;
    const UNLIKELY_PIPELINES: u32 = 732;

    /// Every entry names a pipeline no other entry names, and the likeliest to be drawn come
    /// first: a frame that draws a path opens a four-sample pass (ADR-0454 §1), every partial
    /// frame clears its damage, a rounded clip is the likeliest of the rest. An image read texel
    /// by texel is the rarest.
    ///
    /// Red-check: list an entry twice, and the test finds it listed twice.
    /// ```diff
    /// src/replay/pipeline_deferred.rs
    ///          list.push(Self::PathShadow);
    /// +        list.push(Self::PathShadow);
    /// ```
    /// Red-check: list `SrcOver` among the modes, whose pipelines the likely entries name.
    /// ```diff
    /// src/replay/pipeline_deferred.rs
    /// -            if mode != BlendMode::SrcOver && blends.iter().all(|(_, listed)| *listed != blend) {
    /// +            if blends.iter().all(|(_, listed)| *listed != blend) {
    /// ```
    #[test]
    fn building_every_deferred_pipeline_leaves_none_to_build() {
        let device = support::noop_device();
        let mut set = support::pipeline_set(&device, FORMAT);
        let likely = DeferredPipeline::LIKELY;
        assert_eq!(find_all(&mut set, &device, likely) as usize, likely.len());

        let unlikely = DeferredPipeline::unlikely(&device, FORMAT);
        let every: Vec<_> = likely.iter().chain(&unlikely).collect();
        for (index, which) in every.iter().enumerate() {
            assert!(!every[..index].contains(which), "{which:?} is listed twice");
        }
        assert_eq!(unlikely.len(), UNLIKELY_ENTRIES);
        assert_eq!(
            find_all(&mut set, &device, unlikely.iter().copied()),
            UNLIKELY_PIPELINES
        );
        assert_eq!(find_all(&mut set, &device, every_entry(&device)), 0);

        let place = |which: DeferredPipeline| {
            unlikely
                .iter()
                .position(|listed| *listed == which)
                .unwrap_or_else(|| panic!("{which:?} is listed"))
        };
        let composite = |mode, route, pass| DeferredPipeline::composite(mode, route, pass);
        let in_order = [
            composite(OVER, TexelRoute::Sampled, PASSES[1]),
            DeferredPipeline::BackgroundClear,
            DeferredPipeline::ClipMasks,
            DeferredPipeline::Filter(FilterKind::ALL[0]),
            composite(OVER, TexelRoute::Walked, PASSES[0]),
            DeferredPipeline::PathShadow,
            composite(
                BlendKey::Fixed(BlendMode::Plus),
                TexelRoute::Sampled,
                PASSES[0],
            ),
            composite(
                BlendKey::Fixed(BlendMode::Modulate),
                TexelRoute::Sampled,
                PASSES[0],
            ),
        ];
        assert!(in_order.map(place).is_sorted());
        let is_walked = |which: &DeferredPipeline| {
            matches!(
                which,
                DeferredPipeline::TextureComposite(TextureCompositeKey {
                    route: TexelRoute::Walked,
                    ..
                }) | DeferredPipeline::ImageIsolation {
                    route: TexelRoute::Walked,
                    ..
                }
            )
        };
        let shadow = place(DeferredPipeline::PathShadow);
        let rarest = unlikely[shadow..]
            .iter()
            .position(is_walked)
            .expect("the rarer images read texel by texel are listed");
        assert!(unlikely[shadow + rarest..].iter().all(is_walked));
    }

    /// The glyph pipelines of a window whose display has stripes (ADR-0528 §3): one for each
    /// glyph pipeline of each pass, the ones a page of text draws with first. None of them is
    /// among what any other window is built, and a device with one source has none.
    #[test]
    fn a_format_without_stripes_builds_no_twin() {
        for (features, twins) in DEVICES.into_iter().zip([21, 0]) {
            let (device, _queue) = support::noop_device_and_queue_with(features);
            let mut set = support::pipeline_set(&device, FORMAT);
            find_all(&mut set, &device, every_entry(&device));
            let stripes = DeferredPipeline::stripes(&device);
            assert_eq!(stripes.len(), twins, "{features:?}");
            assert_eq!(
                find_all(&mut set, &device, stripes.iter().copied()) as usize,
                twins,
                "{features:?}: each is a pipeline of its own"
            );
            let one_sample = |which: &DeferredPipeline| match which {
                DeferredPipeline::EarlyZ(_) => true,
                DeferredPipeline::Run(kind, samples, _) => {
                    *samples == Samples::One
                        && !matches!(
                            kind,
                            RunPipeline::GlyphGradientStripes
                                | RunPipeline::PlacedGlyphStripes
                                | RunPipeline::PlacedGlyphUnclippedStripes
                        )
                }
                _ => false,
            };
            let first = stripes.iter().take(DeferredPipeline::STRIPES_LIKELY);
            assert!(first.clone().all(one_sample), "{first:?}");
        }
    }

    /// Two entries that say they draw with different shaders compile none in common. A warm-up
    /// builds such two side by side, and Direct3D 12 compiles a shader once for each of two
    /// pipelines that ask at the same time (`wgpu-hal`).
    ///
    /// Red-check: with `DeferredPipeline::shaders` answering an entry by itself, every mode of
    /// the shape shares its source with the next.
    /// ```diff
    /// src/replay/pipeline_deferred.rs
    /// +        if true {
    /// +            return self;
    /// +        }
    ///          match self {
    ///              Self::EarlyZ(EarlyZPipeline::Shadow) => {
    /// ```
    #[test]
    fn entries_built_side_by_side_compile_no_shader_twice() {
        for features in DEVICES {
            let (device, _queue) = support::noop_device_and_queue_with(features);
            let source = PipelineSource::default();
            let mut compiled: Vec<(DeferredPipeline, FxHashSet<_>)> = Vec::new();
            for which in every_entry(&device) {
                source.table().forget();
                set_of(&source, &device).find(&device, which);
                let texts = FxHashSet::from_iter(source.table().watch.take_compiled());
                for (other, others) in &compiled {
                    let common = texts.intersection(others).count();
                    assert!(
                        common == 0 || which.shaders() == other.shaders(),
                        "{which:?} and {other:?} share {common} sources"
                    );
                }
                compiled.push((which, texts));
            }
        }
    }

    /// Every pipeline of a format on the adapter the tests run on, whose driver compiles each:
    /// the other tests of the list count builds on wgpu's no-op backend, which compiles none.
    /// A pipeline the driver refuses is an uncaptured error, which panics. A device with two
    /// blend sources has its list built by the warm-up in `gpu_context::warm_up_tests`'s
    /// `the_adapter_draws_through_every_cache_with_what_the_threads_built`.
    #[test]
    fn the_adapter_builds_every_pipeline_of_a_one_source_device() {
        let Some((device, _queue)) = support::try_test_device_and_queue("one blend source") else {
            return;
        };
        let mut set = support::pipeline_set(&device, FORMAT);
        assert!(find_all(&mut set, &device, every_entry(&device)) > 0);
    }

    /// The shaders [`DeferredPipeline::LIKELY`] draws with.
    const LIKELY_SHADERS: usize = 19;

    /// The likely pipelines are drawn with a shader each but for the unclipped shadow's, which
    /// serves its early-Z twin, and the shape's, which serves both of its blends, as its
    /// instanced twin's does; a frame of plain content may wait for any of them, so those only
    /// another pipeline uses are left to the rest.
    ///
    /// Red-check: find a gradient's isolation pipeline in `GradientPipelines::find` and the
    /// gradients bring its shader.
    /// ```diff
    /// src/pipelines/effects.rs
    /// +        let _ = self.isolation(gpu, kind, samples, DepthUse::Absent);
    ///          self.cache
    ///              .entry((kind, blend, samples, depth))
    /// ```
    #[test]
    fn the_likely_pipelines_compile_only_the_shaders_they_draw_with() {
        for features in DEVICES {
            let (device, _queue) = support::noop_device_and_queue_with(features);
            let source = PipelineSource::default();
            let mut set = set_of(&source, &device);
            let watch = &source.table().watch;
            assert_eq!(watch.take_compiled(), [""; 0], "a set alone compiles none");
            find_all(&mut set, &device, DeferredPipeline::LIKELY);
            let compiled = watch.take_compiled();
            assert_eq!(compiled.len(), LIKELY_SHADERS, "{features:?}");
            let holds = |shader: ShaderText| compiled.iter().any(|text| *text == shader.wgsl());
            for sources in [
                crate::shaders::SHAPE,
                crate::shaders::SHAPE_INSTANCED,
                crate::shaders::LINEAR_GRADIENT,
                crate::shaders::RADIAL_GRADIENT,
                crate::shaders::SWEEP_GRADIENT,
            ] {
                let isolation = sources.isolation.expect("a shader some draw isolates");
                assert!(!holds(isolation), "{features:?}");
                assert!(!holds(sources.weighted), "{features:?}");
            }
            assert!(!holds(crate::shaders::SHAPE_INSTANCED.folded));
            assert!(!holds(crate::shaders::CLIP_MASK));
        }
    }

    /// Every pipeline of a format, at each sample count and with each depth
    /// (ADR-0481 §4), is created from one module of its shader, and a second
    /// format's pipelines from the same ones.
    ///
    /// Red-check: compile in `PipelineDevice::shader` without asking the
    /// table and the set creates a module a pipeline.
    /// ```diff
    /// src/device/pipeline_device.rs
    /// -        self.source.table.shaders().shader(label, text)
    /// +        super::shader::Shaders::default().shader(label, text)
    /// ```
    #[test]
    fn a_shader_is_compiled_once_for_every_pipeline_of_every_format() {
        for features in DEVICES {
            let (device, _queue) = support::noop_device_and_queue_with(features);
            let source = PipelineSource::default();
            assert!(find_all(&mut set_of(&source, &device), &device, every_entry(&device)) > 0);
            let watch = &source.table().watch;
            let compiled = watch.take_compiled();
            let texts: FxHashSet<_> = compiled.iter().collect();
            assert_eq!(compiled.len(), texts.len(), "{features:?}");

            let mut second = PipelineSet::new(
                source.ahead(&device),
                wgpu::TextureFormat::Bgra8Unorm,
                &ProgramTable::default(),
            );
            assert!(find_all(&mut second, &device, every_entry(&device)) > 0);
            assert_eq!(watch.take_compiled(), [""; 0], "{features:?}");
        }
    }
}
