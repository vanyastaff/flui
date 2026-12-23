//! Multi-format [`PipelineSet`] registry owned by a `FramePainter` or `GpuContext`.
//!
//! [`PipelineLibrary`] holds one [`PipelineSet`] per target `wgpu::TextureFormat`
//! drawn so far (ADR-0305 §1) alongside the format-independent
//! [`GpuMipmapGenerator`] used by the decoded-image cache.

use std::cell::Cell;

use crate::{
    device::pipeline_device::{PipelineDevice, PipelineSource},
    pipelines::registered::Programs,
    replay::pipeline_set::PipelineSet,
    resources::mipmap::GpuMipmapGenerator,
};

/// The pipeline sets of one painter, one per target format it has drawn to
/// (ADR-0305 §1: a pipeline is keyed by its key and the target format).
///
/// A set is built the first time its format is selected and kept for the
/// painter's life, so a painter that serves targets of two formats in turn
/// builds each set once. Every set's bind-group layouts have the same entries,
/// so a bind group made against one set's layout binds under another's
/// pipelines (WebGPU's group equivalence); the painter's viewport and glyph
/// atlas bind groups rely on that when it changes format.
pub(crate) struct PipelineLibrary {
    /// The built sets; never empty, the first is the painter's first format.
    sets: Vec<(wgpu::TextureFormat, PipelineSet)>,
    /// Index into `sets` of the set the next frame draws with.
    current: usize,
    /// The downsampler the image cache generates mip levels with. It draws
    /// into the image format, whatever the target's, so the library holds one.
    mipmaps: GpuMipmapGenerator,
    /// Whether pipelines were built on the owner thread since the last
    /// non-worker completion save.
    #[cfg(not(target_arch = "wasm32"))]
    unsaved_builds: bool,
}

impl PipelineLibrary {
    /// A library holding the set for `format`, its pipelines and those of
    /// every later set created through `gpu`'s cache.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn new(gpu: PipelineDevice<'_>, format: wgpu::TextureFormat) -> Self {
        Self::over(gpu, format, PipelineSet::new(gpu, format))
    }

    /// A library over `set`, which was built for `format` through `gpu`'s
    /// cache.
    pub(crate) fn over(
        gpu: PipelineDevice<'_>,
        format: wgpu::TextureFormat,
        set: PipelineSet,
    ) -> Self {
        Self::with_mipmaps(format, set, GpuMipmapGenerator::new(gpu))
    }

    /// A library over `set` and an already-constructed `mipmaps` generator.
    pub(crate) fn with_mipmaps(
        format: wgpu::TextureFormat,
        set: PipelineSet,
        mipmaps: GpuMipmapGenerator,
    ) -> Self {
        Self {
            sets: vec![(format, set)],
            current: 0,
            mipmaps,
            #[cfg(not(target_arch = "wasm32"))]
            unsaved_builds: true,
        }
    }

    /// A library of the pipelines this one holds, as if it had built them through `source`:
    /// what either builds later, the other does not hold.
    #[cfg(test)]
    pub(crate) fn copied_through(&self, source: &PipelineSource) -> Self {
        let mut sets = self.sets.clone();
        for (_, set) in &mut sets {
            set.source = source.clone();
        }
        Self {
            sets,
            current: self.current,
            mipmaps: self.mipmaps.copied_through(source),
            #[cfg(not(target_arch = "wasm32"))]
            unsaved_builds: self.unsaved_builds,
        }
    }

    /// The downsampler a painter's image cache generates mip levels with.
    pub(crate) fn mipmaps(&self) -> &GpuMipmapGenerator {
        &self.mipmaps
    }

    /// The set this library holds for `format`.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn set(&self, format: wgpu::TextureFormat) -> Option<&PipelineSet> {
        self.sets
            .iter()
            .find_map(|(built, set)| (*built == format).then_some(set))
    }

    /// A library holding the set for `format`, built by the frame that
    /// draws with it: every pipeline of it counts as that frame's build.
    pub(crate) fn on_frame(
        device: &wgpu::Device,
        source: &PipelineSource,
        format: wgpu::TextureFormat,
    ) -> Self {
        let set = PipelineSet::on_frame(device, source, format);
        let mipmaps = Cell::new(0);
        let library = Self::over(source.on_frame(device, &mipmaps), format, set);
        let builds = &library.sets[0].1.mid_frame_builds;
        builds.set(builds.get().saturating_add(mipmaps.get()));
        library
    }

    /// Whether this library holds a set for `format`.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn has(&self, format: wgpu::TextureFormat) -> bool {
        self.sets.iter().any(|(built, _)| *built == format)
    }

    /// Takes `set`, which a warm-up built for `format`: the set itself when
    /// the library holds none for the format (adopting this library's
    /// registered programs), and otherwise the pipelines it holds that the
    /// library's set does not. The selected format stays.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn adopt(&mut self, format: wgpu::TextureFormat, mut set: PipelineSet) {
        if let Some((_, held)) = self.sets.iter_mut().find(|(built, _)| *built == format) {
            held.absorb(set);
        } else {
            set.adopt_programs(&self.sets[0].1.programs);
            self.sets.push((format, set));
            self.unsaved_builds = true;
        }
    }

    /// Takes every set of `other`, a library a warm-up built on the same
    /// device, as [`Self::adopt`] takes one, sharing `other`'s mipmap generator
    /// when this library has not built its wide mipmap pipeline yet.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn adopt_library(&mut self, other: Self) {
        if !self.mipmaps.has_wide_pipeline() {
            self.mipmaps = other.mipmaps;
        }
        for (format, set) in other.sets {
            self.adopt(format, set);
        }
    }

    /// Draw with `format`'s set from now on, building it the first time
    /// through the cache the first set was built with.
    pub(crate) fn select(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat) {
        if let Some(index) = self.sets.iter().position(|(built, _)| *built == format) {
            self.current = index;
            return;
        }
        let mut set = PipelineSet::on_frame(device, &self.sets[0].1.source, format);
        set.adopt_programs(&self.sets[0].1.programs);
        self.sets.push((format, set));
        self.current = self.sets.len() - 1;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.unsaved_builds = true;
        }
    }

    /// The set of the selected format.
    pub(crate) fn current(&self) -> &PipelineSet {
        &self.sets[self.current].1
    }

    /// The format the selected set draws into.
    pub(crate) fn current_format(&self) -> wgpu::TextureFormat {
        self.sets[self.current].0
    }

    /// The set of the selected format, for the pipelines its caches build on
    /// first use.
    pub(crate) fn current_mut(&mut self) -> &mut PipelineSet {
        &mut self.sets[self.current].1
    }

    /// The pipelines every set compiled on the frame path since this was
    /// last asked, which starts the count again: a set of a format the
    /// painter drew with earlier keeps its count until then.
    pub(crate) fn take_pipeline_builds(&self) -> u32 {
        self.sets
            .iter()
            .fold(self.mipmaps.take_pipeline_builds(), |builds, (_, set)| {
                builds.saturating_add(set.take_pipeline_builds())
            })
    }

    /// Whether every held set has finished its deferred warm-up and the wide
    /// mipmap downsampler is built whenever `can_mipmap_wide` holds.
    pub(crate) fn is_deferred_complete(&self, can_mipmap_wide: bool) -> bool {
        (!can_mipmap_wide || self.mipmaps.has_wide_pipeline())
            && self.sets.iter().all(|(_, set)| set.is_deferred_complete())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn mark_unsaved_builds(&mut self) {
        self.unsaved_builds = true;
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn take_unsaved_builds(&mut self) -> bool {
        std::mem::take(&mut self.unsaved_builds)
    }

    /// How many sets this library has built: one per distinct format selected.
    #[cfg(test)]
    pub(crate) fn sets_built(&self) -> usize {
        self.sets.len()
    }

    /// Gives every set `programs` as the programs the context registered
    /// (ADR-0456 §1), building nothing.
    pub(crate) fn adopt_programs(&mut self, programs: &Programs) {
        for (_, set) in &mut self.sets {
            set.adopt_programs(programs);
        }
    }

    /// Builds in every set the pipelines of the registered programs it does
    /// not keep, ahead of the frames: a registration's work, not a frame's,
    /// an unwind included.
    ///
    /// # Errors
    /// [`Error::InvalidFragmentShader`](crate::error::Error::InvalidFragmentShader)
    /// when `naga` rejects a program.
    pub(crate) fn build_programs(&mut self, device: &wgpu::Device) -> crate::error::Result<()> {
        for (_, set) in &mut self.sets {
            let counted = set.mid_frame_builds.get();
            let restore = RestoreBuilds(set, counted);
            let added = restore.0.build_programs(device)?;
            #[cfg(not(target_arch = "wasm32"))]
            if added || restore.0.mid_frame_builds.get() > counted {
                self.unsaved_builds = true;
            }
            #[cfg(target_arch = "wasm32")]
            let _ = added;
        }
        Ok(())
    }

    /// Every set this library holds, to build further.
    pub(crate) fn sets_mut(&mut self) -> impl Iterator<Item = &mut PipelineSet> {
        self.sets.iter_mut().map(|(_, set)| set)
    }

    pub(crate) fn reclaim_fragment_programs(&mut self) {
        for (_, set) in &mut self.sets {
            if let Some(fp) = set.fragment_programs.as_mut() {
                fp.reclaim();
            }
        }
    }
}

/// Restores a set's `mid_frame_builds` counter when an off-frame build
/// returns or unwinds (ADR-0456 §5).
pub(crate) struct RestoreBuilds<'a>(pub(crate) &'a mut PipelineSet, pub(crate) u32);

impl Drop for RestoreBuilds<'_> {
    fn drop(&mut self) {
        self.0.mid_frame_builds.set(self.1);
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use flui_foundation::panic::{FirstPanic, discard_payload};

    use super::RestoreBuilds;
    use crate::device::pipeline_device::PipelineSource;
    use crate::replay::pipeline_set::PipelineSet;

    /// An off-frame build that unwinds restores `mid_frame_builds` to the
    /// count before it began, so the next frame's report carries none of it.
    ///
    /// Red-check: set the cell back only after the call returns and the set's
    /// `take_pipeline_builds` reads `9` after the caught panic.
    #[test]
    fn restore_builds_resets_the_count_on_an_unwind() {
        let device = crate::tests::support::noop_device();
        let mut set = PipelineSet::on_frame(
            &device,
            &PipelineSource::default(),
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let initial = set.take_pipeline_builds();
        assert!(initial > 0);
        set.mid_frame_builds.set(3);
        let mut caught = FirstPanic::new();
        caught.contain(|| {
            let restore = RestoreBuilds(&mut set, 3);
            restore.0.mid_frame_builds.set(9);
            panic!("off-frame build unwound");
        });
        discard_payload(caught.into_payload().expect("the unwind was caught"));
        assert_eq!(set.take_pipeline_builds(), 3);
    }

    /// Adopting a warmed set for a format the library does not yet hold stamps
    /// the library's current registered programs onto it, dropping any program
    /// the set carried from an earlier order.
    ///
    /// Red-check: push `set` in `PipelineLibrary::adopt` without calling
    /// `adopt_programs` and `bgra` keeps `stale`'s registered pipeline.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn adopt_stamps_current_registered_programs_onto_a_new_format_set() {
        let device = crate::tests::support::noop_device();
        let mut library = super::PipelineLibrary::on_frame(
            &device,
            &PipelineSource::default(),
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let program = flui_painting::paint::FragmentProgram::try_new(
            "stale",
            "fn flui_fragment(_c: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {
                return vec4<f32>(0.0, 0.5, 0.0, 1.0);
            }",
            0,
        )
        .expect("valid program");
        let stale = crate::pipelines::registered::Programs::default()
            .with(crate::ProgramDraws::new(program))
            .expect("list takes program");
        let mut bgra = PipelineSet::on_frame(
            &device,
            &PipelineSource::default(),
            wgpu::TextureFormat::Bgra8Unorm,
        );
        bgra.adopt_programs(&stale);
        bgra.build_programs(&device).expect("program builds");
        assert_eq!(
            bgra.fragment_programs
                .as_ref()
                .map_or(0, |cache| cache.registered_pipelines().len()),
            1,
        );

        library.adopt(wgpu::TextureFormat::Bgra8Unorm, bgra);
        let held = library
            .set(wgpu::TextureFormat::Bgra8Unorm)
            .expect("library adopted bgra");
        assert_eq!(
            held.fragment_programs
                .as_ref()
                .map_or(0, |cache| cache.registered_pipelines().len()),
            0,
            "the adopted set dropped the unregistered program"
        );
    }
}
