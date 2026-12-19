//! Multi-format [`PipelineSet`] registry owned by a `FramePainter` or `GpuContext`.
//!
//! [`PipelineLibrary`] holds one [`PipelineSet`] per target `wgpu::TextureFormat`
//! drawn so far (ADR-0305 §1) alongside the format-independent
//! [`GpuMipmapGenerator`] used by the decoded-image cache.

use std::cell::Cell;

use crate::{
    pipelines::{PipelineDevice, precompile::RegisteredPrograms, set::PipelineSet},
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
        Self {
            sets: vec![(format, set)],
            current: 0,
            mipmaps: GpuMipmapGenerator::new(gpu),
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
        cache: Option<&wgpu::PipelineCache>,
        format: wgpu::TextureFormat,
    ) -> Self {
        let set = PipelineSet::on_frame(device, cache, format);
        let mipmaps = Cell::new(0);
        let library = Self::over(
            PipelineDevice::on_frame(device, cache, &mipmaps),
            format,
            set,
        );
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
    /// the library holds none for the format, and otherwise the pipelines
    /// it holds that the library's set does not. The selected format stays.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn adopt(&mut self, format: wgpu::TextureFormat, set: PipelineSet) {
        if let Some((_, held)) = self.sets.iter_mut().find(|(built, _)| *built == format) {
            held.absorb(set);
        } else {
            self.sets.push((format, set));
        }
    }

    /// Takes every set of `other`, a library a warm-up built on the same
    /// device, as [`Self::adopt`] takes one.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn adopt_library(&mut self, other: Self) {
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
        let mut set = PipelineSet::on_frame(device, self.sets[0].1.driver_cache.as_ref(), format);
        set.adopt_programs(&self.sets[0].1.programs);
        self.sets.push((format, set));
        self.current = self.sets.len() - 1;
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
        self.sets.iter().fold(0, |builds, (_, set)| {
            builds.saturating_add(set.take_pipeline_builds())
        })
    }

    /// How many sets this library has built: one per distinct format selected.
    #[cfg(test)]
    pub(crate) fn sets_built(&self) -> usize {
        self.sets.len()
    }

    /// Gives every set `programs` as the programs the context registered
    /// (ADR-0456 §1), building nothing.
    pub(crate) fn adopt_programs(&mut self, programs: &RegisteredPrograms) {
        for (_, set) in &mut self.sets {
            set.adopt_programs(programs);
        }
    }

    /// Builds in every set the pipelines of the registered programs it does
    /// not keep, ahead of the frames: a registration's work, not a frame's.
    ///
    /// # Errors
    /// [`Error::InvalidFragmentShader`](crate::error::Error::InvalidFragmentShader)
    /// when `naga` rejects a program.
    pub(crate) fn build_programs(&mut self, device: &wgpu::Device) -> crate::error::Result<()> {
        for (_, set) in &mut self.sets {
            let counted = set.mid_frame_builds.get();
            let built = set.build_programs(device);
            set.mid_frame_builds.set(counted);
            built?;
        }
        Ok(())
    }

    /// The formats of the sets this library holds.
    pub(crate) fn formats(&self) -> impl Iterator<Item = wgpu::TextureFormat> + '_ {
        self.sets.iter().map(|(format, _)| *format)
    }

    /// The set this library holds for `format`, to build further.
    pub(crate) fn set_mut(&mut self, format: wgpu::TextureFormat) -> Option<&mut PipelineSet> {
        self.sets
            .iter_mut()
            .find_map(|(built, set)| (*built == format).then_some(set))
    }

    pub(crate) fn reclaim_fragment_programs(&mut self) {
        for (_, set) in &mut self.sets {
            if let Some(fp) = set.fragment_programs.as_mut() {
                fp.reclaim();
            }
        }
    }
}
