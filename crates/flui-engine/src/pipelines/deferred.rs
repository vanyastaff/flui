//! Deferred pipeline enumeration, background warm-up building, and set
//! absorption for [`PipelineSet`] (ADR-0420 §2).

use flui_painting::paint::BlendMode;

use crate::pipelines::{
    effects::GradientKind,
    fragment_program::ShaderGeometryKind,
    set::PipelineSet,
    variants::{PORTER_DUFF_MODES, PipelineKey, Samples},
};

/// A pipeline, or the few one builder makes together, that
/// [`PipelineSet::new`] leaves to first use: a warm-up builds each ahead of
/// the frames ([`PipelineSet::deferred`], ADR-0420 §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeferredPipeline {
    /// The three membership pipelines of the clip mask.
    ClipMasks,
    /// The mask, blur and tile pipelines of a path shadow.
    PathShadow,
    /// The clear a partial frame opens with: first, since every partial
    /// frame draws it.
    BackgroundClear,
    /// The composite of an isolated source and its coverage.
    PortableCoverage,
    /// The tessellated shape drawn into the isolation targets.
    ShapeIsolation,
    /// A decoded image drawn into the isolation targets.
    ImageIsolation {
        /// Through the image-source filter.
        filtered: bool,
    },
    /// A gradient of this kind drawn into the isolation targets.
    GradientIsolation(GradientKind),
    /// The image-shader and fragment-program layouts, with the image-shader
    /// pipelines their constructor builds.
    ImageShaders,
    /// The run pipelines, the seeding draw and the empty draw of a four-sample
    /// pass, with the four-sample twins of the shape and gradient pipelines
    /// the set builds at one sample (ADR-0454 §1).
    FourSample,
    /// The tessellated shape under this blend mode, in a pass at this count.
    Shape(BlendMode, Samples),
    /// A premultiplied texture composited under this blend mode, in a pass
    /// at this count.
    TextureComposite(BlendMode, Samples),
    /// A gradient of this kind under this blend mode, in a pass at this
    /// count.
    Gradient(GradientKind, BlendMode, Samples),
    /// A filtered decoded image under this blend mode.
    FilteredComposite(BlendMode),
    /// An image shader under this blend mode.
    ImageShader {
        /// The blend mode of the draw.
        mode: BlendMode,
        /// What the draw covers: its rounded box, a mesh or a textured mesh.
        geometry: crate::pipelines::fragment_program::ShaderGeometryKind,
    },
    /// The two-plane Y'CbCr pipeline of an external texture, in a pass at
    /// this count.
    ExternalYuv(Samples),
    /// Every pipeline of a 3D scene.
    Scene3d,
}

impl PipelineSet {
    /// Every pipeline a frame can ask this set for that [`Self::new`] left
    /// to first use, the likeliest to be drawn first (ADR-0420 §2): the
    /// closed key space of the set, narrowed to what `device` can build.
    pub(crate) fn deferred(&self, device: &wgpu::Device) -> Vec<DeferredPipeline> {
        let can_isolate =
            crate::replay::portable_coverage::PortableCoveragePipeline::validate_device_limits(
                device,
                self.surface_format(),
            )
            .is_ok();
        let can_filter_image = self.textures.can_filter_image();
        // The four-sample twins of the first set come first: a frame that
        // draws a path opens a four-sample pass (ADR-0454 §1).
        // Then the background clear every partial frame draws.
        let mut deferred = vec![
            DeferredPipeline::FourSample,
            DeferredPipeline::BackgroundClear,
            DeferredPipeline::ClipMasks,
            DeferredPipeline::PathShadow,
        ];
        if can_isolate {
            deferred.push(DeferredPipeline::PortableCoverage);
            deferred.push(DeferredPipeline::ShapeIsolation);
            deferred.push(DeferredPipeline::ImageIsolation { filtered: false });
            deferred.extend(GradientKind::ALL.map(DeferredPipeline::GradientIsolation));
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
        for mode in modes() {
            for samples in [Samples::One, Samples::Four] {
                deferred.push(DeferredPipeline::Shape(mode, samples));
            }
            for samples in [Samples::One, Samples::Four] {
                deferred.push(DeferredPipeline::TextureComposite(mode, samples));
            }
            if !crate::pipelines::variants::needs_portable(device, mode) {
                deferred.extend(GradientKind::ALL.into_iter().flat_map(|kind| {
                    [Samples::One, Samples::Four]
                        .map(|samples| DeferredPipeline::Gradient(kind, mode, samples))
                }));
            }
            if can_filter_image && mode == BlendMode::Plus {
                deferred.push(DeferredPipeline::FilteredComposite(mode));
            }
        }
        for mode in PORTER_DUFF_MODES {
            if !crate::pipelines::variants::coverage_must_not_fold(mode) {
                for geometry in [
                    ShaderGeometryKind::Quad,
                    ShaderGeometryKind::Mesh,
                    ShaderGeometryKind::TexturedMesh,
                ] {
                    deferred.push(DeferredPipeline::ImageShader { mode, geometry });
                }
            }
        }
        deferred.push(DeferredPipeline::ExternalYuv(Samples::One));
        deferred.push(DeferredPipeline::ExternalYuv(Samples::Four));
        deferred.push(DeferredPipeline::Scene3d);
        if can_isolate && can_filter_image {
            deferred.push(DeferredPipeline::ImageIsolation { filtered: true });
        }
        if can_filter_image {
            deferred.extend(
                modes()
                    .filter(|mode| *mode != BlendMode::Plus)
                    .map(DeferredPipeline::FilteredComposite),
            );
        }
        deferred
    }

    /// Builds `which` unless this set holds it, through the same builder a
    /// frame that draws with it first would use, and answers how many
    /// pipelines that created without leaving the build counted on this set.
    pub(crate) fn build_deferred(&mut self, device: &wgpu::Device, which: DeferredPipeline) -> u32 {
        let counted = self.mid_frame_builds.get();
        self.build_counted(device, which);
        self.mid_frame_builds
            .replace(counted)
            .saturating_sub(counted)
    }

    /// A copy of this set for a warm-up to build further. It holds none of
    /// the application's program pipelines, which stay with the frame's set
    /// so that a memory trim of them lets them go, and no build counted.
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
            DeferredPipeline::ClipMasks => {
                if let Some(clip_mask) = &self.clip_mask {
                    clip_mask.build_all(self.frame_device(device));
                }
            }
            DeferredPipeline::PathShadow => {
                let _ = self.path_shadow(device);
            }
            DeferredPipeline::BackgroundClear => {
                let _ = self.background_clear(device);
            }
            DeferredPipeline::PortableCoverage => {
                let _ = self.portable_coverage(device);
            }
            DeferredPipeline::ShapeIsolation => {
                self.ensure_shape_isolation(device);
            }
            DeferredPipeline::ImageIsolation { filtered } => {
                let _ = self.image_isolation(device, filtered);
            }
            DeferredPipeline::GradientIsolation(kind) => {
                self.ensure_gradient_isolation(device, kind);
            }
            DeferredPipeline::ImageShaders => {
                let _ = self.ensure_fragment_programs(device);
            }
            DeferredPipeline::FourSample => {
                self.ensure_four_sample(device);
                for key in [
                    PipelineKey::opaque(),
                    PipelineKey::with_blend(BlendMode::SrcOver),
                ] {
                    let _ = self.shape_pipeline(device, key, Samples::Four);
                }
                for kind in GradientKind::ALL {
                    self.ensure_gradient(device, kind, BlendMode::SrcOver, Samples::Four);
                }
            }
            DeferredPipeline::Shape(mode, samples) => {
                let _ = self.shape_pipeline(device, PipelineKey::with_blend(mode), samples);
            }
            DeferredPipeline::TextureComposite(mode, samples) => {
                self.ensure_texture_composite(device, mode, samples);
            }
            DeferredPipeline::Gradient(kind, mode, samples) => {
                self.ensure_gradient(device, kind, mode, samples);
            }
            DeferredPipeline::FilteredComposite(mode) => {
                let _ = self.filtered_texture_composite(device, mode);
            }
            DeferredPipeline::ImageShader { mode, geometry } => {
                if let Some((gpu, programs)) = self.fragment_programs_on(device) {
                    let _ = programs.get_or_build_image_shader(gpu, mode, geometry);
                }
            }
            DeferredPipeline::ExternalYuv(samples) => {
                let _ = self.external_yuv(device, samples);
            }
            DeferredPipeline::Scene3d => {
                let _ = self.ensure_scene3d(device);
            }
        }
    }

    /// Takes every pipeline `other` holds that this set does not, `other`
    /// being a clone of this set a warm-up built further (ADR-0420 §2).
    ///
    /// The destructuring names every field, so a cache added to the set is
    /// absorbed here or does not compile.
    pub(crate) fn absorb(&mut self, other: Self) {
        let Self {
            shape_cache,
            gradients,
            textures,
            fragment_programs,
            scene3d,
            portable_coverage,
            external_yuv,
            path_shadow,
            background_clear,
            clip_mask,
            // The warm-up's builds are no frame's: its count is not taken.
            mid_frame_builds: _,
            // What `new` built, the same objects in both.
            four_sample,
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
            advanced_blend: _,
            color_matrix: _,
            morphology: _,
            resample: _,
            mode: _,
            gamma: _,
            blur: _,
            lut: _,
            surface_format: _,
            clip_table_bind_group_layout: _,
            shape_group_one: _,
            image_filter_layout: _,
            driver_cache: _,
        } = other;
        self.shape_cache.absorb(shape_cache);
        self.gradients.absorb(gradients);
        self.textures.absorb(textures);
        match (self.fragment_programs.as_mut(), fragment_programs) {
            (Some(mine), Some(theirs)) => mine.absorb(theirs),
            (None, Some(mut theirs)) => {
                theirs.reclaim();
                self.fragment_programs = Some(theirs);
            }
            (_, None) => {}
        }
        if let (Some(mine), Some(theirs)) = (self.clip_mask.as_ref(), clip_mask) {
            mine.absorb(theirs);
        }
        if self.scene3d.is_none() {
            self.scene3d = scene3d;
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
        if self.four_sample.is_none() {
            self.four_sample = four_sample;
        }
        for (mine, theirs) in self.external_yuv.iter_mut().zip(external_yuv) {
            if mine.is_none() {
                *mine = theirs;
            }
        }
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use flui_painting::paint::BlendMode;

    use super::DeferredPipeline;
    use crate::pipelines::{PipelineDevice, library::PipelineLibrary, set::PipelineSet};

    const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

    const FIRST_SET_PIPELINES: u32 = 36;
    const DEFERRED_ENTRIES: usize = 170;
    const DEFERRED_PIPELINES: u32 = 203;
    const TWO_SOURCE_ENTRIES: usize = 42;

    fn deferred_counts(device: &wgpu::Device) -> (usize, u32) {
        if device
            .features()
            .contains(wgpu::Features::DUAL_SOURCE_BLENDING)
        {
            (DEFERRED_ENTRIES, DEFERRED_PIPELINES)
        } else {
            (
                DEFERRED_ENTRIES - TWO_SOURCE_ENTRIES,
                DEFERRED_PIPELINES - TWO_SOURCE_ENTRIES as u32,
            )
        }
    }

    fn build_every_deferred(set: &mut PipelineSet, device: &wgpu::Device) -> u32 {
        set.deferred(device)
            .into_iter()
            .map(|which| set.build_deferred(device, which))
            .sum()
    }

    #[test]
    fn building_every_deferred_pipeline_leaves_none_to_build() {
        let Some((device, _queue)) =
            crate::tests::support::try_test_device_and_queue("deferred pipelines")
        else {
            return;
        };
        let counted = std::cell::Cell::new(0);
        let mut set = PipelineSet::new(PipelineDevice::on_frame(&device, None, &counted), FORMAT);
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
        let (entries, pipelines) = deferred_counts(&device);
        assert_eq!(deferred.len(), entries);
        assert_eq!(
            deferred[..3],
            [
                DeferredPipeline::FourSample,
                DeferredPipeline::BackgroundClear,
                DeferredPipeline::ClipMasks
            ],
            "a frame that draws a path opens a four-sample pass (ADR-0454 §1), every partial \
             frame clears its damage, and a rounded clip is the likeliest of the rest"
        );
        let first_mode = deferred
            .iter()
            .find_map(|which| match which {
                DeferredPipeline::Shape(mode, _) => Some(*mode),
                _ => None,
            })
            .expect("a shape under a blend mode is deferred");
        assert_eq!(
            first_mode,
            BlendMode::Plus,
            "the likeliest mode comes first"
        );
        assert!(
            deferred[entries - 12..]
                .iter()
                .all(|which| matches!(which, DeferredPipeline::FilteredComposite(_))),
            "the costliest and rarest entries come last"
        );

        assert_eq!(build_every_deferred(&mut set, &device), pipelines);
        assert_eq!(
            set.take_pipeline_builds(),
            0,
            "a build ahead of the frames is no frame's"
        );
        assert_eq!(build_every_deferred(&mut set, &device), 0);
    }

    #[test]
    fn a_set_absorbs_what_a_copy_of_it_built() {
        let Some((device, _queue)) =
            crate::tests::support::try_test_device_and_queue("absorbed pipelines")
        else {
            return;
        };
        let mut set = PipelineSet::new(PipelineDevice::uncached(&device), FORMAT);
        let mut grown = set.to_grow();
        assert_eq!(
            build_every_deferred(&mut grown, &device),
            deferred_counts(&device).1
        );
        set.absorb(grown);
        assert_eq!(build_every_deferred(&mut set, &device), 0);
    }

    #[test]
    fn a_library_adopts_a_grown_set_of_a_new_format_with_no_build_counted() {
        const SECOND: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;
        let Some((device, _queue)) =
            crate::tests::support::try_test_device_and_queue("adopted pipelines")
        else {
            return;
        };
        let gpu = PipelineDevice::uncached(&device);
        let mut library = PipelineLibrary::new(gpu, FORMAT);
        let mut grown = PipelineSet::new(gpu, SECOND);
        assert!(build_every_deferred(&mut grown, &device) > 0);
        library.adopt(SECOND, grown);
        assert!(library.has(SECOND));
        assert_eq!(library.take_pipeline_builds(), 0);
    }

    #[test]
    fn a_library_a_frame_builds_reports_its_set_and_its_downsampler() {
        let Some((device, _queue)) =
            crate::tests::support::try_test_device_and_queue("library built on a frame")
        else {
            return;
        };
        let built = PipelineLibrary::on_frame(&device, None, FORMAT);
        assert_eq!(
            built.take_pipeline_builds(),
            FIRST_SET_PIPELINES + crate::resources::mipmap::GpuMipmapGenerator::PIPELINES,
            "a library a frame builds whole reports the set and the RGBA8 downsampler"
        );
        // An adapter that cannot render `Rgba16Float` builds a library: the float
        // downsampler waits for the first wide image with a mip chain.
        assert!(!built.mipmaps().has_wide_pipeline());
    }

    #[test]
    fn the_copy_a_warm_up_grows_carries_no_program_and_no_count() {
        let Some((device, _queue)) =
            crate::tests::support::try_test_device_and_queue("copy for a warm-up")
        else {
            return;
        };
        let mut set = PipelineSet::on_frame(&device, None, FORMAT);
        let program = flui_painting::paint::FragmentProgram::try_new(
            "kept_by_the_frame",
            "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {
                return vec4<f32>(0.0, 0.5, 0.0, 1.0);
            }",
            0,
        )
        .expect("a constant colour is a valid fragment program");
        set.precompile(&device, &program)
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
}
