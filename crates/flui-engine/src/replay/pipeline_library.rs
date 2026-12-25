//! The [`PipelineSet`]s of one painter.

use crate::{
    device::pipeline_device::PipelineSource, pipelines::registered::ProgramTable,
    replay::pipeline_set::PipelineSet,
};

/// The pipeline sets of one painter, one per target format it has drawn to
/// (ADR-0305 §1: a pipeline is keyed by its key and the target format).
///
/// A set is made the first time its format is selected and kept for the
/// painter's life. The sets of a device share their layouts, so a bind group
/// made against one set's layout binds under another's pipelines; the
/// painter's viewport and glyph atlas bind groups rely on that when it
/// changes format.
pub(crate) struct PipelineLibrary {
    /// Never empty; the first is the painter's first format.
    sets: Vec<PipelineSet>,
    /// Index into `sets` of the set the next frame draws with.
    current: usize,
    source: PipelineSource,
    programs: ProgramTable,
}

impl PipelineLibrary {
    /// A library holding the set for `format`, whose sets find their
    /// pipelines through `source`, and those of the programs a context's
    /// application registered in `programs`.
    pub(crate) fn new(
        device: &wgpu::Device,
        source: PipelineSource,
        programs: ProgramTable,
        format: wgpu::TextureFormat,
    ) -> Self {
        Self {
            sets: vec![PipelineSet::new(source.ahead(device), format, &programs)],
            current: 0,
            source,
            programs,
        }
    }

    /// Draw with `format`'s set from now on.
    pub(crate) fn select(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat) {
        let held = self
            .sets
            .iter()
            .position(|set| set.surface_format() == format);
        self.current = held.unwrap_or_else(|| {
            self.sets.push(PipelineSet::new(
                self.source.ahead(device),
                format,
                &self.programs,
            ));
            self.sets.len() - 1
        });
    }

    /// The set of the selected format.
    pub(crate) fn current(&self) -> &PipelineSet {
        &self.sets[self.current]
    }

    /// The set of the selected format, for the pipelines its caches find on
    /// first use.
    pub(crate) fn current_mut(&mut self) -> &mut PipelineSet {
        &mut self.sets[self.current]
    }

    /// How many pipelines were not ready when a frame asked for them since
    /// this was last asked, which starts the count again: a set of a format
    /// the painter drew with earlier keeps its count until then.
    pub(crate) fn take_pipeline_builds(&self) -> u32 {
        self.sets.iter().fold(0_u32, |builds, set| {
            builds.saturating_add(set.take_pipeline_builds())
        })
    }

    /// Lets every set go of the pipelines the registered programs ask for no
    /// more (ADR-0513 §5).
    pub(crate) fn follow_registrations(&mut self) {
        for set in &mut self.sets {
            set.follow_registrations();
        }
    }

    pub(crate) fn reclaim_fragment_programs(&mut self) {
        for set in &mut self.sets {
            set.reclaim_fragment_programs();
        }
    }
}
