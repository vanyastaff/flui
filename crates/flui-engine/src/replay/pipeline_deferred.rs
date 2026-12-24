//! Deferred pipeline enumeration, background warm-up building, and set
//! absorption for [`PipelineSet`] (ADR-0456 §6).

use flui_painting::paint::BlendMode;

use crate::{
    device::samples::{PassDepth, Samples, StrokeDepth},
    pipelines::{
        effects::GradientKind,
        textures::TextureCompositeKey,
        variants::{BlendKey, folds_porter_duff},
    },
    replay::pipeline_set::PipelineSet,
    resources::texture_cache::TexelRoute,
    shaders::keys::{PORTER_DUFF_MODES, PipelineKey, ShaderGeometryKind},
};

/// A pipeline, or the few one builder makes together, that
/// [`PipelineSet::new`] leaves to first use: a warm-up builds each ahead of
/// the frames ([`PipelineSet::deferred`], ADR-0456 §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeferredPipeline {
    /// Every pipeline the programs the context registered ask for
    /// (ADR-0456 §1).
    Programs,
    /// The pipeline of the clip mask.
    ClipMasks,
    /// The filter and advanced blend pipelines (ADR-0456 §3).
    Filters,
    /// The mask, blur and tile pipelines of a path shadow.
    PathShadow,
    /// The clear a partial frame opens with: first, since every partial
    /// frame draws it.
    BackgroundClear,
    /// The composite of an isolated source and its coverage.
    PortableCoverage,
    /// The tessellated shape drawn into the isolation targets, with or without
    /// single-coverage `Depth16Unorm` (ADR-0481 §4).
    ShapeIsolation(StrokeDepth),
    /// A decoded image drawn into the isolation targets.
    ImageIsolation {
        /// How its texels are read.
        route: TexelRoute,
        /// Through the image-source filter.
        filtered: bool,
    },
    /// A gradient of this kind drawn into the isolation targets, with or
    /// without single-coverage `Depth16Unorm` (ADR-0481 §4).
    GradientIsolation(GradientKind, StrokeDepth),
    /// The image-shader and fragment-program layouts, with the image-shader
    /// pipelines their constructor builds.
    ImageShaders,
    /// The run pipelines, the seeding draw and the empty draw of a four-sample
    /// pass, with the four-sample twins of the shape and gradient pipelines
    /// the set builds at one sample (ADR-0454 §1).
    FourSample,
    /// The `Depth16Unorm` passthrough run/seed/empty-draw pipelines and
    /// `SrcOver`/opaque shape & gradient pipelines of a four-sample
    /// `StrokeDepth::Present` pass (ADR-0481 §4).
    FourSampleStrokeDepth,
    /// The tessellated shape under this blend mode, sample count and depth mode.
    Shape(BlendMode, Samples, PassDepth),
    /// The tiles of a path's fill under this blend mode, sample count and
    /// depth mode (ADR-0512).
    PathTiles(BlendMode, Samples, PassDepth),
    /// A texture with no colour filter under this blend mode, in this pass.
    TextureComposite(TextureCompositeKey),
    /// A gradient of this kind under this blend mode, sample count and depth
    /// mode.
    Gradient(GradientKind, BlendMode, Samples, PassDepth),
    /// A filtered decoded image under this blend mode, its texels read this way.
    FilteredComposite(BlendMode, TexelRoute),
    /// An image shader under this blend mode, geometry and stroke depth.
    ImageShader {
        /// The blend mode of the draw.
        mode: BlendMode,
        /// What the draw covers: its rounded box, a mesh or a textured mesh.
        geometry: ShaderGeometryKind,
        /// Whether this draw uses single-coverage `Depth16Unorm`.
        stroke_depth: StrokeDepth,
    },
    /// The pipeline of glyphs drawn in gradients (ADR-0509), in a pass at this
    /// count and stroke depth.
    GlyphGradient(Samples, StrokeDepth),
    /// The two-plane Y'CbCr pipeline of an external texture, in a pass at
    /// this count and stroke depth.
    ExternalYuv(Samples, StrokeDepth),
    /// Every pipeline of a 3D scene.
    Scene3d,
}

/// The passes a frame opens.
const PASSES: [(Samples, StrokeDepth); 3] = [
    (Samples::One, StrokeDepth::Absent),
    (Samples::Four, StrokeDepth::Absent),
    (Samples::Four, StrokeDepth::Present),
];

/// Takes into `mine`, indexed by sample count and stroke depth, what `theirs`
/// holds and it does not.
#[cfg(not(target_arch = "wasm32"))]
fn absorb_passes<T>(mine: &mut [[Option<T>; 2]; 2], theirs: [[Option<T>; 2]; 2]) {
    let theirs = theirs.into_iter().flatten();
    for (mine, theirs) in mine.as_flattened_mut().iter_mut().zip(theirs) {
        if mine.is_none() {
            *mine = theirs;
        }
    }
}

impl DeferredPipeline {
    /// The entry that stands for every one that draws with this one's shaders: two entries
    /// with the same answer differ in the state of their pipelines alone.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn shaders(self) -> Self {
        match self {
            Self::FourSampleStrokeDepth | Self::Shape(..) | Self::PathTiles(..) => Self::FourSample,
            Self::ShapeIsolation(_) => Self::ShapeIsolation(StrokeDepth::Absent),
            Self::Gradient(kind, ..) => {
                Self::Gradient(kind, BlendMode::SrcOver, Samples::One, PassDepth::None)
            }
            Self::GradientIsolation(kind, _) => Self::GradientIsolation(kind, StrokeDepth::Absent),
            Self::TextureComposite(key) => Self::TextureComposite(TextureCompositeKey {
                mode: BlendMode::SrcOver,
                route: key.route,
                samples: Samples::One,
                stroke_depth: StrokeDepth::Absent,
            }),
            Self::FilteredComposite(_, route) => Self::FilteredComposite(BlendMode::SrcOver, route),
            Self::Programs | Self::ImageShader { .. } => Self::ImageShaders,
            Self::GlyphGradient(..) => Self::GlyphGradient(Samples::One, StrokeDepth::Absent),
            Self::ExternalYuv(..) => Self::ExternalYuv(Samples::One, StrokeDepth::Absent),
            Self::ClipMasks
            | Self::Filters
            | Self::PathShadow
            | Self::BackgroundClear
            | Self::PortableCoverage
            | Self::ImageIsolation { .. }
            | Self::ImageShaders
            | Self::FourSample
            | Self::Scene3d => self,
        }
    }

    /// Whether the warm-up hands its set over as soon as this entry is
    /// built: the head of the list, which the set a first frame waits for
    /// leaves to it and which a first frame is likeliest to draw
    /// (ADR-0456 §3). The rest are handed over in batches.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(dead_code, reason = "wasm32 has no worker to hand a set over")
    )]
    pub(crate) fn hands_over_at_once(self) -> bool {
        matches!(
            self,
            Self::Programs
                | Self::FourSample
                | Self::BackgroundClear
                | Self::ClipMasks
                | Self::Filters
                | Self::FilteredComposite(BlendMode::SrcOver, TexelRoute::Sampled)
                | Self::TextureComposite(TextureCompositeKey {
                    mode: BlendMode::SrcOver,
                    route: TexelRoute::Walked,
                    ..
                })
                | Self::PathShadow
        )
    }
}

impl PipelineSet {
    /// Every pipeline a frame can ask this set for that [`Self::new`] left
    /// to first use, the likeliest to be drawn first (ADR-0456 §6): the
    /// closed key space of the set, narrowed to what `device` can build.
    pub(crate) fn deferred(&self, device: &wgpu::Device) -> Vec<DeferredPipeline> {
        let can_isolate =
            crate::replay::portable_coverage::PortableCoveragePipeline::validate_device_limits(
                device,
                self.surface_format(),
            )
            .is_ok();
        let can_filter_image = self.textures.can_filter_image();
        let folds = folds_porter_duff(device);
        // An unfiltered texture under a mode, in each pass a frame opens.
        let composites = |mode, route| {
            PASSES.map(|(samples, stroke_depth)| {
                DeferredPipeline::TextureComposite(TextureCompositeKey {
                    mode,
                    route,
                    samples,
                    stroke_depth,
                })
            })
        };
        // The four-sample twins of the first set come first: a frame that
        // draws a path opens a four-sample pass (ADR-0454 §1).
        // Then the background clear every partial frame draws, and the
        // pipelines the first set leaves to this list (ADR-0456 §3).
        // The programs the application registered come before them all: it
        // named them as the ones its frames draw.
        let mut deferred = Vec::new();
        if !self.programs.is_empty() {
            deferred.push(DeferredPipeline::Programs);
        }
        deferred.extend([
            DeferredPipeline::FourSample,
            DeferredPipeline::BackgroundClear,
            DeferredPipeline::ClipMasks,
            DeferredPipeline::Filters,
        ]);
        if can_filter_image {
            deferred.push(DeferredPipeline::FilteredComposite(
                BlendMode::SrcOver,
                TexelRoute::Sampled,
            ));
        }
        // A live texture with straight alpha and a compressed one with an alpha channel draw
        // through the walk.
        deferred.extend(composites(BlendMode::SrcOver, TexelRoute::Walked));
        deferred.push(DeferredPipeline::PathShadow);
        deferred.extend(
            PASSES.map(|(samples, stroke_depth)| {
                DeferredPipeline::GlyphGradient(samples, stroke_depth)
            }),
        );
        deferred.push(DeferredPipeline::FourSampleStrokeDepth);
        if can_isolate {
            deferred.push(DeferredPipeline::PortableCoverage);
            deferred.push(DeferredPipeline::ShapeIsolation(StrokeDepth::Absent));
            deferred.push(DeferredPipeline::ShapeIsolation(StrokeDepth::Present));
            deferred.push(DeferredPipeline::ImageIsolation {
                route: TexelRoute::Sampled,
                filtered: false,
            });
            deferred.extend(
                GradientKind::ALL
                    .map(|kind| DeferredPipeline::GradientIsolation(kind, StrokeDepth::Absent)),
            );
            deferred.extend(
                GradientKind::ALL
                    .map(|kind| DeferredPipeline::GradientIsolation(kind, StrokeDepth::Present)),
            );
        }
        deferred.push(DeferredPipeline::ImageShaders);
        // `Plus` first: it is the mode an additive glow or a cross-fade draws.
        let modes = || {
            std::iter::once(BlendMode::Plus).chain(
                PORTER_DUFF_MODES
                    .into_iter()
                    .filter(|mode| !matches!(mode, BlendMode::SrcOver | BlendMode::Plus)),
            )
        };
        // The shape and the gradients build one pipeline for every mode that
        // folds into the dual-source state (ADR-0456 §2): the first such
        // mode names it, and the rest have no entry.
        let mut shapes: Vec<BlendKey> = Vec::new();
        let mut gradients: Vec<BlendKey> = Vec::new();
        let mut tiles: Vec<BlendKey> = Vec::new();
        for mode in modes() {
            let blend = BlendKey::of_mode(mode, folds);
            if !shapes.contains(&blend) {
                shapes.push(blend);
                deferred.push(DeferredPipeline::Shape(mode, Samples::One, PassDepth::None));
                deferred.push(DeferredPipeline::Shape(
                    mode,
                    Samples::Four,
                    PassDepth::None,
                ));
                deferred.push(DeferredPipeline::Shape(
                    mode,
                    Samples::Four,
                    PassDepth::Passthrough,
                ));
                // Unclipped `Clear` and `Src` are idempotent (`SingleCoverage::NotNeeded`),
                // and under an antialiased clip on a one-source device they divert to
                // `isolation_pass` (`ShapeIsolation`), so a four-sample `SingleCoverage`
                // pipeline for them is only reachable when folded on a two-source device.
                if folds || !matches!(mode, BlendMode::Clear | BlendMode::Src) {
                    deferred.push(DeferredPipeline::Shape(
                        mode,
                        Samples::Four,
                        PassDepth::SingleCoverage,
                    ));
                }
            }
            // A fill is drawn as tiles under the modes its coverage folds
            // into, and its batches ask no single-coverage step.
            if crate::pipelines::variants::coverage_folds(mode) && !tiles.contains(&blend) {
                tiles.push(blend);
                deferred.extend(
                    [
                        (Samples::One, PassDepth::None),
                        (Samples::Four, PassDepth::None),
                        (Samples::Four, PassDepth::Passthrough),
                    ]
                    .map(|(samples, depth)| DeferredPipeline::PathTiles(mode, samples, depth)),
                );
            }
            deferred.extend(composites(mode, TexelRoute::Sampled));
            if !crate::pipelines::variants::needs_portable(device, mode)
                && !gradients.contains(&blend)
            {
                gradients.push(blend);
                deferred.extend(GradientKind::ALL.into_iter().flat_map(|kind| {
                    [
                        DeferredPipeline::Gradient(kind, mode, Samples::One, PassDepth::None),
                        DeferredPipeline::Gradient(kind, mode, Samples::Four, PassDepth::None),
                        DeferredPipeline::Gradient(
                            kind,
                            mode,
                            Samples::Four,
                            PassDepth::Passthrough,
                        ),
                        DeferredPipeline::Gradient(
                            kind,
                            mode,
                            Samples::Four,
                            PassDepth::SingleCoverage,
                        ),
                    ]
                }));
            }
            if can_filter_image && mode == BlendMode::Plus {
                deferred.push(DeferredPipeline::FilteredComposite(
                    mode,
                    TexelRoute::Sampled,
                ));
            }
        }
        for mode in PORTER_DUFF_MODES {
            if !crate::pipelines::variants::coverage_must_not_fold(mode) {
                for geometry in [
                    ShaderGeometryKind::Quad,
                    ShaderGeometryKind::Mesh,
                    ShaderGeometryKind::TexturedMesh,
                ] {
                    deferred.push(DeferredPipeline::ImageShader {
                        mode,
                        geometry,
                        stroke_depth: StrokeDepth::Absent,
                    });
                }
                deferred.push(DeferredPipeline::ImageShader {
                    mode,
                    geometry: ShaderGeometryKind::Mesh,
                    stroke_depth: StrokeDepth::Present,
                });
            }
        }
        deferred.extend(
            PASSES.map(|(samples, stroke_depth)| {
                DeferredPipeline::ExternalYuv(samples, stroke_depth)
            }),
        );
        deferred.push(DeferredPipeline::Scene3d);
        if can_isolate && can_filter_image {
            deferred.push(DeferredPipeline::ImageIsolation {
                route: TexelRoute::Sampled,
                filtered: true,
            });
        }
        if can_filter_image {
            deferred.extend(
                modes()
                    .filter(|mode| *mode != BlendMode::Plus)
                    .map(|mode| DeferredPipeline::FilteredComposite(mode, TexelRoute::Sampled)),
            );
        }
        // Last, what else the shader reads texel by texel.
        if can_isolate {
            deferred.extend(
                [false, true]
                    .into_iter()
                    .filter(|filtered| can_filter_image || !filtered)
                    .map(|filtered| DeferredPipeline::ImageIsolation {
                        route: TexelRoute::Walked,
                        filtered,
                    }),
            );
        }
        deferred.extend(modes().flat_map(|mode| composites(mode, TexelRoute::Walked)));
        if can_filter_image {
            deferred.extend(
                std::iter::once(BlendMode::SrcOver)
                    .chain(modes())
                    .map(|mode| DeferredPipeline::FilteredComposite(mode, TexelRoute::Walked)),
            );
        }
        deferred
    }

    /// Builds `which` unless this set holds it, through the same builder a
    /// frame that draws with it first would use, and answers how many
    /// pipelines that created without leaving the build counted on this set,
    /// an unwind included.
    pub(crate) fn build_deferred(&mut self, device: &wgpu::Device, which: DeferredPipeline) -> u32 {
        let counted = self.mid_frame_builds.get();
        let restore = crate::replay::pipeline_library::RestoreBuilds(self, counted);
        restore.0.build_counted(device, which);
        let after = restore.0.mid_frame_builds.get();
        drop(restore);
        after.saturating_sub(counted)
    }

    /// A copy of this set for a warm-up to build further. It holds none of
    /// the pipelines of the programs nobody registered, which stay with the
    /// frame's set so that a memory trim of them lets them go, and no build
    /// counted; the registered ones it holds (ADR-0456 §1).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn to_grow(&self) -> Self {
        let mut copy = self.clone();
        if let Some(programs) = copy.fragment_programs.as_mut() {
            programs.reclaim();
        }
        copy.mid_frame_builds.set(0);
        copy
    }

    fn build_counted(&mut self, device: &wgpu::Device, which: DeferredPipeline) {
        match which {
            DeferredPipeline::Programs => {
                // Registration validated every program: a build that fails
                // here leaves the draw to report it.
                let _ = self.build_programs(device);
            }
            DeferredPipeline::ClipMasks => {
                self.clip_mask.build(self.frame_device(device));
            }
            DeferredPipeline::Filters => self.ensure_filters(device),
            DeferredPipeline::PathShadow => {
                let _ = self.path_shadow(device);
            }
            DeferredPipeline::BackgroundClear => {
                let _ = self.background_clear(device);
            }
            DeferredPipeline::PortableCoverage => {
                let _ = self.portable_coverage(device);
            }
            DeferredPipeline::ShapeIsolation(stroke_depth) => {
                self.ensure_shape_isolation(device, stroke_depth);
                self.ensure_resident_shape_isolation(device, stroke_depth);
            }
            DeferredPipeline::ImageIsolation { route, filtered } => {
                let _ = self.image_isolation(device, route, filtered);
            }
            DeferredPipeline::GradientIsolation(kind, stroke_depth) => {
                self.ensure_gradient_isolation(device, kind, stroke_depth);
            }
            DeferredPipeline::ImageShaders => {
                let _ = self.ensure_fragment_programs(device);
            }
            DeferredPipeline::FourSample => {
                self.ensure_four_sample_for(device, StrokeDepth::Absent);
                for key in [
                    PipelineKey::opaque(),
                    PipelineKey::with_blend(BlendMode::SrcOver),
                ] {
                    let _ = self.shape_pipeline(device, key, Samples::Four, PassDepth::None);
                    let _ =
                        self.resident_shape_pipeline(device, key, Samples::Four, PassDepth::None);
                    let _ =
                        self.resident_shape_pipeline(device, key, Samples::One, PassDepth::None);
                }
                // A fill drawn as tiles carries its coverage in its colour,
                // so it blends whatever its paint (ADR-0512).
                let tiles = PipelineKey::with_blend(BlendMode::SrcOver);
                for samples in [Samples::One, Samples::Four] {
                    let _ = self.path_tile_pipeline(device, tiles, samples, PassDepth::None);
                }
                for kind in GradientKind::ALL {
                    self.ensure_gradient(
                        device,
                        kind,
                        BlendMode::SrcOver,
                        Samples::Four,
                        PassDepth::None,
                    );
                }
            }
            DeferredPipeline::FourSampleStrokeDepth => {
                self.ensure_four_sample_for(device, StrokeDepth::Present);
                for key in [
                    PipelineKey::opaque(),
                    PipelineKey::with_blend(BlendMode::SrcOver),
                ] {
                    for depth in [PassDepth::Passthrough, PassDepth::SingleCoverage] {
                        let _ = self.shape_pipeline(device, key, Samples::Four, depth);
                        let _ = self.resident_shape_pipeline(device, key, Samples::Four, depth);
                    }
                }
                let _ = self.path_tile_pipeline(
                    device,
                    PipelineKey::with_blend(BlendMode::SrcOver),
                    Samples::Four,
                    PassDepth::Passthrough,
                );
                for kind in GradientKind::ALL {
                    for depth in [PassDepth::Passthrough, PassDepth::SingleCoverage] {
                        self.ensure_gradient(
                            device,
                            kind,
                            BlendMode::SrcOver,
                            Samples::Four,
                            depth,
                        );
                    }
                }
            }
            DeferredPipeline::Shape(mode, samples, depth) => {
                let key = PipelineKey::with_blend(mode);
                let _ = self.shape_pipeline(device, key, samples, depth);
                let _ = self.resident_shape_pipeline(device, key, samples, depth);
            }
            DeferredPipeline::PathTiles(mode, samples, depth) => {
                let key = PipelineKey::with_blend(mode);
                let _ = self.path_tile_pipeline(device, key, samples, depth);
            }
            DeferredPipeline::TextureComposite(key) => {
                self.ensure_texture_composite(device, key);
            }
            DeferredPipeline::Gradient(kind, mode, samples, depth) => {
                self.ensure_gradient(device, kind, mode, samples, depth);
            }
            DeferredPipeline::FilteredComposite(mode, route) => {
                let _ = self.filtered_texture_composite(device, mode, route);
            }
            DeferredPipeline::ImageShader {
                mode,
                geometry,
                stroke_depth,
            } => {
                if let Some((gpu, programs)) = self.fragment_programs_on(device) {
                    let _ = programs.get_or_build_image_shader(gpu, mode, geometry, stroke_depth);
                }
            }
            DeferredPipeline::GlyphGradient(samples, stroke_depth) => {
                let _ = self.glyph_gradient(device, samples, stroke_depth);
            }
            DeferredPipeline::ExternalYuv(samples, stroke_depth) => {
                let _ = self.external_yuv(device, samples, stroke_depth);
            }
            DeferredPipeline::Scene3d => {
                let _ = self.ensure_scene3d(device);
            }
        }
    }

    /// Takes every pipeline `other` holds that this set does not, `other`
    /// being a clone of this set a warm-up built further (ADR-0456 §6).
    ///
    /// The destructuring names every field, so a cache added to the set is
    /// absorbed here or does not compile.
    ///
    /// The registered programs stay this set's own list: of the registered
    /// pipelines `other` built, it takes those this list asks for.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn absorb(&mut self, other: Self) {
        let Self {
            shape_cache,
            resident_shape_cache,
            path_tile_cache,
            gradients,
            textures,
            fragment_programs,
            programs: other_programs,
            scene3d,
            portable_coverage,
            external_yuv,
            glyph_gradient,
            path_shadow,
            background_clear,
            clip_mask,
            filters,
            // The warm-up's builds are no frame's: its count is not taken.
            mid_frame_builds: _,
            deferred_complete,
            // What `new` built, the same objects in both.
            four_sample,
            runs_stroke_depth,
            runs: _,
            run_layouts: _,
            instanced_rect_opaque_z: _,
            instanced_rrect_unclipped_z: _,
            instanced_rrect_clipped_z: _,
            instanced_circle_unclipped_z: _,
            instanced_glyph_unclipped_z: _,
            instanced_glyph_clipped_z: _,
            linear_gradient_unclipped_z: _,
            shadow_z: _,
            texture_bind_group_layout: _,
            glyph_atlas_bind_group_layout: _,
            gradient_bind_group_layout: _,
            glyph_gradient_bind_group_layout: _,
            surface_format: _,
            clip_table_bind_group_layout: _,
            shape_group_one: _,
            image_filter_layout: _,
            source: _,
        } = other;
        self.shape_cache.absorb(shape_cache);
        self.resident_shape_cache.absorb(resident_shape_cache);
        self.path_tile_cache.absorb(path_tile_cache);
        self.gradients.absorb(gradients);
        self.textures.absorb(textures);
        match (self.fragment_programs.as_mut(), fragment_programs) {
            (Some(mine), Some(theirs)) => mine.absorb(theirs),
            (None, Some(mut theirs)) => {
                theirs.reclaim();
                theirs.keep_registered(self.programs.pipeline_keys());
                self.fragment_programs = Some(theirs);
            }
            (_, None) => {}
        }
        self.clip_mask.absorb(clip_mask);
        if self.scene3d.is_none() {
            self.scene3d = scene3d;
        }
        if self.filters.is_none() {
            self.filters = filters;
        }
        if self.path_shadow.is_none() {
            self.path_shadow = path_shadow;
        }
        if self.background_clear.is_none() {
            self.background_clear = background_clear;
        }
        if self.portable_coverage.is_none() {
            self.portable_coverage = portable_coverage;
        }
        if self.runs_stroke_depth.is_none() {
            self.runs_stroke_depth = runs_stroke_depth;
        }
        for (mine, theirs) in self.four_sample.iter_mut().zip(four_sample) {
            if mine.is_none() {
                *mine = theirs;
            }
        }
        absorb_passes(&mut self.glyph_gradient, glyph_gradient);
        absorb_passes(&mut self.external_yuv, external_yuv);
        self.deferred_complete |= deferred_complete && self.programs.is(&other_programs);
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use std::sync::atomic::AtomicBool;

    use flui_painting::paint::BlendMode;

    use super::DeferredPipeline;
    use crate::device::{
        pipeline_device::{BuildCount, PipelineSource},
        samples::{PassDepth, Samples, StrokeDepth},
    };
    use crate::pipelines::{
        build_pool::Builders, effects::GradientKind, textures::TextureCompositeKey,
    };
    use crate::replay::{pipeline_library::PipelineLibrary, pipeline_set::PipelineSet};
    use crate::resources::texture_cache::TexelRoute;
    use crate::shaders::keys::{PORTER_DUFF_MODES, PipelineKey};

    /// A device that blends from two sources draws the fourteen Porter-Duff
    /// modes of the shape and of each gradient kind with eight pipelines at
    /// a sample count: one for the seven modes that fold into the
    /// dual-source state, `SrcOver` and the six that read the destination's
    /// alpha (ADR-0456 §2). A device without the feature builds fourteen.
    ///
    /// Red-check: answer `BlendKey::Fixed` from `BlendKey::of_mode`
    /// for every mode and the two-source device builds fourteen as well.
    #[test]
    fn a_two_source_device_draws_fourteen_modes_with_eight_pipelines() {
        for (features, per_family) in [
            (wgpu::Features::DUAL_SOURCE_BLENDING, 8),
            (wgpu::Features::empty(), 14),
        ] {
            let (device, _queue) = crate::tests::support::noop_device_and_queue_with(features);
            let mut set = PipelineSet::new(PipelineSource::default().ahead(&device), FORMAT);
            let _ = set.resident_shape_pipeline(
                &device,
                PipelineKey::opaque(),
                Samples::One,
                PassDepth::None,
            );
            for mode in PORTER_DUFF_MODES {
                let _ = set.shape_pipeline(
                    &device,
                    PipelineKey::with_blend(mode),
                    Samples::One,
                    PassDepth::None,
                );
                let _ = set.resident_shape_pipeline(
                    &device,
                    PipelineKey::with_blend(mode),
                    Samples::One,
                    PassDepth::None,
                );
                for kind in GradientKind::ALL {
                    set.ensure_gradient(&device, kind, mode, Samples::One, PassDepth::None);
                }
            }
            assert_eq!(
                set.shape_cache.built(),
                per_family + 1,
                "the shape's modes and its opaque pipeline"
            );
            assert_eq!(
                set.resident_shape_cache.built(),
                per_family + 1,
                "the instanced resident shape's modes and its opaque pipeline"
            );
            for kind in GradientKind::ALL {
                assert_eq!(set.gradients.built(kind), per_family, "{kind:?}");
            }
        }
    }

    const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

    /// The set a first frame draws with (ADR-0456 §3).
    const FIRST_SET_PIPELINES: u32 = 23;
    /// The shaders those are created from.
    const FIRST_SET_SHADERS: usize = 21;
    /// The list a one-source device that isolates and filters builds
    /// (ADR-0456 §2, ADR-0466, ADR-0481 §4, ADR-0512 §4). A two-source device
    /// has an entry and twenty-three pipelines less: unclipped `Clear` and `Src`
    /// are idempotent and clipped ones divert to `isolation_pass` on a
    /// one-source device, so their four-sample `SingleCoverage` shape pipelines
    /// are omitted there, while its folded modes share one pipeline, a fill's
    /// tiles among them.
    const DEFERRED_ENTRIES: usize = 285;
    const DEFERRED_PIPELINES: u32 = 410;

    fn build_every_deferred(set: &mut PipelineSet, device: &wgpu::Device) -> u32 {
        set.deferred(device)
            .into_iter()
            .map(|which| set.build_deferred(device, which))
            .sum()
    }

    /// A fill's tiles are deferred under each mode its coverage folds into
    /// other than `SrcOver`, at the three pairs of sample count and depth a
    /// pass asks them at, and `SrcOver`'s are built with the four-sample
    /// pipelines (ADR-0512 §4). The modes a two-source device folds share a
    /// pipeline.
    #[test]
    fn a_fills_tiles_are_deferred_under_each_mode_its_coverage_folds_into() {
        for (features, modes) in [
            (wgpu::Features::DUAL_SOURCE_BLENDING, 4),
            (wgpu::Features::empty(), 5),
        ] {
            let (device, _queue) = crate::tests::support::noop_device_and_queue_with(features);
            let mut set = PipelineSet::new(PipelineSource::default().ahead(&device), FORMAT);
            let deferred = set.deferred(&device);
            let tiles = deferred
                .iter()
                .filter(|which| matches!(which, DeferredPipeline::PathTiles(..)))
                .count();
            assert_eq!(tiles, modes * 3, "{features:?}");
            let _ = build_every_deferred(&mut set, &device);
            assert_eq!(
                set.path_tile_cache.built(),
                (modes + 1) * 3,
                "{features:?}: the deferred modes and `SrcOver`"
            );
        }
    }

    /// A set built on several threads is the set one thread builds: as many pipelines, those of
    /// the caches where a draw looks for them, so a frame that asks for one builds none; and
    /// every source is compiled once, though two pipelines of one are asked for.
    ///
    /// Red-check: with `GradientPipelines::hold_first` or `PipelineVariants::hold_first` holding
    /// nothing, the frame builds its own.
    #[test]
    fn a_set_built_on_threads_is_the_one_a_thread_builds() {
        let device = crate::tests::support::noop_device();
        for helpers in [0, 1, 7] {
            let source = PipelineSource::default();
            let counted = BuildCount::default();
            let mut set = PipelineSet::on_threads(
                source.on_frame(&device, &counted),
                FORMAT,
                Builders::with_helpers(helpers),
            )
            .expect("nothing stops it");
            assert_eq!(counted.get(), FIRST_SET_PIPELINES, "{helpers} helpers");
            assert_eq!(source.modules().created(), FIRST_SET_SHADERS);
            for key in [
                PipelineKey::opaque(),
                PipelineKey::with_blend(BlendMode::SrcOver),
            ] {
                let _ = set.shape_pipeline(&device, key, Samples::One, PassDepth::None);
            }
            for kind in GradientKind::ALL {
                set.ensure_gradient(
                    &device,
                    kind,
                    BlendMode::SrcOver,
                    Samples::One,
                    PassDepth::None,
                );
            }
            assert_eq!(set.take_pipeline_builds(), 0, "{helpers} helpers");
        }
    }

    /// A set whose builders are stopped is none, and no pipeline of it is built after that.
    ///
    /// Red-check: leave the flag out of `Shared::take` and the set is built to its end.
    #[test]
    fn a_stopped_set_builds_nothing_more() {
        let device = crate::tests::support::noop_device();
        let counted = BuildCount::default();
        let stop = AtomicBool::new(true);
        let set = PipelineSet::on_threads(
            PipelineSource::default().on_frame(&device, &counted),
            FORMAT,
            Builders::with_the_caller(2, &stop),
        );
        assert!(set.is_none());
        assert_eq!(counted.get(), 0);
    }

    /// Two entries of the list that say they draw with different shaders compile none in common
    /// but the first set's, which are compiled by then. The worker builds such two side by side,
    /// and Direct3D 12 compiles a shader once for each of two pipelines that ask at the same
    /// time (`wgpu-hal`).
    ///
    /// Red-check: with `DeferredPipeline::shaders` answering an entry by itself, every mode of
    /// the shape shares its source with the next.
    #[test]
    fn entries_built_side_by_side_compile_no_shader_twice() {
        for features in [
            wgpu::Features::DUAL_SOURCE_BLENDING,
            wgpu::Features::empty(),
        ] {
            let (device, _queue) = crate::tests::support::noop_device_and_queue_with(features);
            let source = PipelineSource::default();
            let set = PipelineSet::new(source.ahead(&device), FORMAT);
            let first = source.modules().texts();
            let mut compiled: Vec<(DeferredPipeline, _)> = Vec::new();
            for which in set.deferred(&device) {
                source.modules().forget();
                set.clone().build_deferred(&device, which);
                let texts = source.modules().texts();
                for (other, others) in &compiled {
                    let common = texts
                        .intersection(others)
                        .filter(|text| !first.contains(*text))
                        .count();
                    assert!(
                        common == 0 || which.shaders() == other.shaders(),
                        "{which:?} and {other:?} share {common} sources"
                    );
                }
                compiled.push((which, texts));
            }
        }
    }

    #[test]
    fn building_every_deferred_pipeline_leaves_none_to_build() {
        let device = crate::tests::support::noop_device();
        let counted = BuildCount::default();
        let mut set = PipelineSet::new(
            PipelineSource::default().on_frame(&device, &counted),
            FORMAT,
        );
        assert_eq!(
            counted.get(),
            FIRST_SET_PIPELINES,
            "the set a first frame draws with"
        );
        let deferred = set.deferred(&device);
        for (index, which) in deferred.iter().enumerate() {
            assert!(
                !deferred[..index].contains(which),
                "{which:?} is deferred twice"
            );
        }
        let (entries, pipelines) = (DEFERRED_ENTRIES, DEFERRED_PIPELINES);
        assert_eq!(deferred.len(), entries);
        let walked = |samples, stroke_depth| {
            DeferredPipeline::TextureComposite(TextureCompositeKey {
                mode: BlendMode::SrcOver,
                route: TexelRoute::Walked,
                samples,
                stroke_depth,
            })
        };
        let head = [
            DeferredPipeline::FourSample,
            DeferredPipeline::BackgroundClear,
            DeferredPipeline::ClipMasks,
            DeferredPipeline::Filters,
            DeferredPipeline::FilteredComposite(BlendMode::SrcOver, TexelRoute::Sampled),
            walked(Samples::One, StrokeDepth::Absent),
            walked(Samples::Four, StrokeDepth::Absent),
            walked(Samples::Four, StrokeDepth::Present),
            DeferredPipeline::PathShadow,
        ];
        assert_eq!(
            deferred[..head.len()],
            head,
            "a frame that draws a path opens a four-sample pass (ADR-0454 §1), every partial \
             frame clears its damage, a rounded clip is the likeliest of the rest, and the \
             filters, the filtered image and the walked one the first set leaves to the list \
             follow (ADR-0456 §3)"
        );
        assert!(
            deferred
                .iter()
                .all(|which| which.hands_over_at_once() == head.contains(which)),
            "the head of the list is handed over entry by entry, the rest in batches"
        );
        let first_mode = deferred
            .iter()
            .find_map(|which| match which {
                DeferredPipeline::Shape(mode, _, _) => Some(mode),
                _ => None,
            })
            .expect("a shape under a blend mode is deferred");
        assert_eq!(
            *first_mode,
            BlendMode::Plus,
            "the likeliest mode comes first"
        );
        let is_walked = |which: &DeferredPipeline| {
            matches!(
                which,
                DeferredPipeline::TextureComposite(TextureCompositeKey {
                    route: TexelRoute::Walked,
                    ..
                }) | DeferredPipeline::FilteredComposite(_, TexelRoute::Walked)
                    | DeferredPipeline::ImageIsolation {
                        route: TexelRoute::Walked,
                        ..
                    }
            )
        };
        let common = deferred[head.len()..]
            .iter()
            .position(is_walked)
            .expect("the rarer images read texel by texel are deferred")
            + head.len();
        assert!(
            deferred[common..].iter().all(is_walked),
            "the rarer images read texel by texel come last"
        );
        assert!(
            deferred[common - 12..common]
                .iter()
                .all(|which| matches!(which, DeferredPipeline::FilteredComposite(..))),
            "after the rarest modes of a filtered image"
        );

        assert_eq!(build_every_deferred(&mut set, &device), pipelines);
        assert_eq!(
            set.take_pipeline_builds(),
            0,
            "a build ahead of the frames is no frame's"
        );
        assert_eq!(build_every_deferred(&mut set, &device), 0);
    }

    /// Every pipeline of a format on the adapter the tests run on, whose driver compiles each:
    /// the other tests of the list count builds on wgpu's no-op backend, which compiles none.
    /// A pipeline the driver refuses is an uncaptured error, which panics. A device with two
    /// blend sources has its list built by the worker in `gpu_context::warm_up_tests`'s
    /// `the_adapter_draws_through_every_cache_with_what_the_worker_built`.
    #[test]
    fn the_adapter_builds_every_pipeline_of_a_one_source_device() {
        let Some((device, _queue)) =
            crate::tests::support::try_test_device_and_queue("one blend source")
        else {
            return;
        };
        let mut set = PipelineSet::new(PipelineSource::default().ahead(&device), FORMAT);
        assert!(build_every_deferred(&mut set, &device) > 0);
    }

    /// The first set's 23 pipelines are drawn with 21 shaders: the shadow's
    /// serves its early-Z twin and the ordered one, and the shape's both of its
    /// blends. A context waits for
    /// them before its first frame, so the shaders only a deferred pipeline
    /// uses are left to the list, on a device with one blend source or two.
    ///
    /// Red-check: ask for a gradient's isolation shader in
    /// `GradientPipelines::new` and the first set holds it.
    #[test]
    fn the_first_set_compiles_only_the_shaders_it_draws_with() {
        for features in [
            wgpu::Features::empty(),
            wgpu::Features::DUAL_SOURCE_BLENDING,
        ] {
            let (device, _queue) = crate::tests::support::noop_device_and_queue_with(features);
            let source = PipelineSource::default();
            let _set = PipelineSet::new(source.ahead(&device), FORMAT);
            let modules = source.modules();
            assert_eq!(modules.created(), FIRST_SET_SHADERS, "{features:?}");
            for sources in [
                crate::shaders::SHAPE,
                crate::shaders::SHAPE_INSTANCED,
                crate::shaders::LINEAR_GRADIENT,
                crate::shaders::RADIAL_GRADIENT,
                crate::shaders::SWEEP_GRADIENT,
            ] {
                assert!(!modules.holds(sources.isolation), "{features:?}");
                assert!(!modules.holds(sources.second_source), "{features:?}");
            }
            assert!(!modules.holds(crate::shaders::SHAPE_INSTANCED.folded));
            assert!(!modules.holds(crate::shaders::CLIP_MASK));
        }
    }

    /// Every pipeline of a format, at each sample count and with each depth
    /// (ADR-0481 §4), is created from one module of its shader, and a second
    /// format's pipelines from the same ones.
    ///
    /// Red-check: compile in `PipelineDevice::shader_module` without asking
    /// the store and the set creates a module a pipeline.
    #[test]
    fn a_shader_is_compiled_once_for_every_pipeline_of_every_format() {
        for features in [
            wgpu::Features::empty(),
            wgpu::Features::DUAL_SOURCE_BLENDING,
        ] {
            let (device, _queue) = crate::tests::support::noop_device_and_queue_with(features);
            let source = PipelineSource::default();
            let mut set = PipelineSet::new(source.ahead(&device), FORMAT);
            assert!(build_every_deferred(&mut set, &device) > 0);
            let created = source.modules().created();
            assert_eq!(created, source.modules().sources(), "{features:?}");

            let mut second =
                PipelineSet::new(source.ahead(&device), wgpu::TextureFormat::Bgra8Unorm);
            assert!(build_every_deferred(&mut second, &device) > 0);
            assert_eq!(source.modules().created(), created, "{features:?}");
        }
    }

    /// The painters of one test start from one set of pipelines and build the rest each for
    /// itself, through a source of its own: a painter compiles no shader to start, finds nothing
    /// an earlier one built later, and leaves nothing in an earlier one's source.
    ///
    /// Red-check: build a library on every call of `KeptLibraries::library`, or keep in
    /// `PipelineLibrary::copied_through` the source the set was built through.
    #[test]
    fn a_library_copied_for_a_second_painter_holds_the_first_set_and_nothing_built_later() {
        let device = crate::tests::support::noop_device();
        // The test's own, so no painter of a test beside this one replaces what is kept.
        let kept = crate::tests::support::KeptLibraries::new();
        let started = |source: &PipelineSource| {
            let mut library = kept.library(&device, FORMAT, source);
            let compiled = source.modules().created();
            assert!(
                library.mipmaps().warm_next(&device, false),
                "the painter finds a downsampler of the warm-up built"
            );
            assert_eq!(
                build_every_deferred(library.current_mut(), &device),
                DEFERRED_PIPELINES,
                "the painter finds deferred pipelines built"
            );
            compiled
        };
        let first = PipelineSource::default();
        assert!(
            started(&first) > 0,
            "the first painter of a device builds the set"
        );
        let through_the_first = first.modules().created();
        for _ in 0..2 {
            let own = PipelineSource::default();
            assert_eq!(started(&own), 0, "a later painter copies the set");
            assert!(own.modules().created() > 1, "and compiles the rest itself");
        }
        assert_eq!(first.modules().created(), through_the_first);
    }

    #[test]
    fn a_set_absorbs_what_a_copy_of_it_built() {
        let device = crate::tests::support::noop_device();
        let mut set = PipelineSet::new(PipelineSource::default().ahead(&device), FORMAT);
        let mut grown = set.to_grow();
        assert_eq!(
            build_every_deferred(&mut grown, &device),
            DEFERRED_PIPELINES
        );
        set.absorb(grown);
        assert_eq!(build_every_deferred(&mut set, &device), 0);
    }

    #[test]
    fn a_library_adopts_a_grown_set_of_a_new_format_with_no_build_counted() {
        const SECOND: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;
        let device = crate::tests::support::noop_device();
        let source = PipelineSource::default();
        let gpu = source.ahead(&device);
        let mut library = PipelineLibrary::new(gpu, FORMAT);
        let mut grown = PipelineSet::new(gpu, SECOND);
        assert!(build_every_deferred(&mut grown, &device) > 0);
        library.adopt(SECOND, grown);
        assert!(library.has(SECOND));
        assert_eq!(library.take_pipeline_builds(), 0);
    }

    #[test]
    fn a_library_a_frame_builds_reports_its_set_and_its_downsampler() {
        let device = crate::tests::support::noop_device();
        let built = PipelineLibrary::on_frame(&device, &PipelineSource::default(), FORMAT);
        assert_eq!(
            built.take_pipeline_builds(),
            FIRST_SET_PIPELINES + crate::resources::mipmap::GpuMipmapGenerator::PIPELINES,
            "a library a frame builds whole reports the set and the RGBA8 downsampler"
        );
        // The downsamplers of straight and of float texels wait for a warm-up, or for the
        // first image that needs one.
        assert!(!built.mipmaps().is_warm(false));
    }

    #[test]
    fn the_copy_a_warm_up_grows_carries_no_program_and_no_count() {
        let device = crate::tests::support::noop_device();
        let mut set = PipelineSet::on_frame(&device, &PipelineSource::default(), FORMAT);
        let program = flui_painting::paint::FragmentProgram::try_new(
            "kept_by_the_frame",
            "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {
                return vec4<f32>(0.0, 0.5, 0.0, 1.0);
            }",
            0,
        )
        .expect("a constant colour is a valid fragment program");
        let (gpu, cache) = set
            .fragment_programs_on(&device)
            .expect("the test device draws fragment programs");
        cache
            .ensure_fragment_program(
                gpu,
                &program,
                BlendMode::SrcOver,
                crate::pipelines::fragment_program::ProgramGeometry::Quad,
                crate::pipelines::fragment_program::ProgramUse::Paint,
            )
            .expect("the program compiles");
        let copy = set.to_grow();
        assert_eq!(copy.take_pipeline_builds(), 0);
        assert_eq!(
            copy.fragment_programs.as_ref().map(
                crate::pipelines::fragment_program::FragmentProgramPipelines::program_pipelines
            ),
            Some(0),
            "the program's pipeline stays with the frame's set"
        );
        assert_eq!(
            set.fragment_programs.as_ref().map(
                crate::pipelines::fragment_program::FragmentProgramPipelines::program_pipelines
            ),
            Some(1)
        );
    }

    fn constant_program(label: &str) -> flui_painting::paint::FragmentProgram {
        flui_painting::paint::FragmentProgram::try_new(
            label,
            "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {
                return vec4<f32>(0.0, 0.5, 0.0, 1.0);
            }",
            0,
        )
        .expect("a constant colour is a valid fragment program")
    }

    fn registered_keys(
        set: &PipelineSet,
    ) -> Vec<crate::pipelines::fragment_program::ProgramPipelineKey> {
        set.fragment_programs
            .as_ref()
            .map_or_else(Vec::new, |cache| {
                cache
                    .registered_pipelines()
                    .keys()
                    .copied()
                    .collect::<Vec<_>>()
            })
    }

    /// A set that absorbs a warm-up's copy takes the registered pipelines
    /// its own list asks for, as the copy built them, and none of a program
    /// its list does not name, whether it holds a program cache yet or not
    /// (ADR-0456 §1).
    ///
    /// Red-check: skip `registered` in `FragmentProgramPipelines::absorb` and
    /// the listing set lacks the pipeline; take every key there, or drop the
    /// `keep_registered` of the set that held no cache, and a set whose list
    /// is empty keeps it.
    #[test]
    fn absorbing_a_copy_takes_the_registered_pipelines_its_own_list_asks_for() {
        let device = crate::tests::support::noop_device();
        let program = constant_program("absorbed");
        let listed = crate::pipelines::registered::Programs::default()
            .with(crate::ProgramDraws::new(program.clone()))
            .expect("an empty list takes a program");
        let key = (
            program.id().get(),
            BlendMode::SrcOver,
            crate::pipelines::fragment_program::ProgramGeometry::Quad,
            crate::pipelines::fragment_program::ProgramUse::Paint,
        );
        let mut built = PipelineSet::new(PipelineSource::default().ahead(&device), FORMAT);
        built.adopt_programs(&listed);
        built.build_programs(&device).expect("the program compiles");
        let pipeline = built
            .fragment_programs
            .as_ref()
            .and_then(|cache| cache.registered_pipelines().get(&key).cloned())
            .expect("the registration built the pipeline");

        let mut listing = PipelineSet::new(PipelineSource::default().ahead(&device), FORMAT);
        listing.adopt_programs(&listed);
        let _cache = listing.ensure_fragment_programs(&device);
        listing.absorb(built.clone());
        assert!(
            listing
                .fragment_programs
                .as_ref()
                .and_then(|cache| cache.registered_pipelines().get(&key))
                == Some(&pipeline),
            "the listing set takes the pipeline the copy built"
        );

        let mut unlisted = PipelineSet::new(PipelineSource::default().ahead(&device), FORMAT);
        let _cache = unlisted.ensure_fragment_programs(&device);
        unlisted.absorb(built.clone());
        assert_eq!(registered_keys(&unlisted), [], "a set with a cache");

        let mut without_cache = PipelineSet::new(PipelineSource::default().ahead(&device), FORMAT);
        without_cache.absorb(built);
        assert!(without_cache.fragment_programs.is_some());
        assert_eq!(registered_keys(&without_cache), [], "a set without one");
    }

    /// A set with registered programs builds them first of all it leaves to
    /// first use, and a warm-up hands the set over as soon as they are
    /// built: the application named them as what its frames draw
    /// (ADR-0456 §1). A set with none lists no entry for them.
    ///
    /// Red-check: push `Programs` after the other head entries, or take it
    /// out of `DeferredPipeline::hands_over_at_once`, and the list's head
    /// differs.
    #[test]
    fn registered_programs_head_the_list_and_are_handed_over_at_once() {
        let device = crate::tests::support::noop_device();
        let mut set = PipelineSet::new(PipelineSource::default().ahead(&device), FORMAT);
        assert!(
            !set.deferred(&device).contains(&DeferredPipeline::Programs),
            "no program is registered"
        );
        let listed = crate::pipelines::registered::Programs::default()
            .with(crate::ProgramDraws::new(constant_program("first")))
            .expect("an empty list takes a program");
        set.adopt_programs(&listed);
        let head: Vec<(DeferredPipeline, bool)> = set.deferred(&device)[..8]
            .iter()
            .map(|which| (*which, which.hands_over_at_once()))
            .collect();
        assert_eq!(
            head,
            [
                (DeferredPipeline::Programs, true),
                (DeferredPipeline::FourSample, true),
                (DeferredPipeline::BackgroundClear, true),
                (DeferredPipeline::ClipMasks, true),
                (DeferredPipeline::Filters, true),
                (
                    DeferredPipeline::FilteredComposite(BlendMode::SrcOver, TexelRoute::Sampled),
                    true
                ),
                (
                    DeferredPipeline::TextureComposite(TextureCompositeKey {
                        mode: BlendMode::SrcOver,
                        route: TexelRoute::Walked,
                        samples: Samples::One,
                        stroke_depth: StrokeDepth::Absent,
                    }),
                    true
                ),
                (
                    DeferredPipeline::TextureComposite(TextureCompositeKey {
                        mode: BlendMode::SrcOver,
                        route: TexelRoute::Walked,
                        samples: Samples::Four,
                        stroke_depth: StrokeDepth::Absent,
                    }),
                    true
                ),
            ]
        );
    }
}
