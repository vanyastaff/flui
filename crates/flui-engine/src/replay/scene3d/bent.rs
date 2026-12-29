//! The vertices of the instances whose joints a pose moves, bent once for all the passes of a scene
//! (ADR-0590).

use std::{num::NonZeroU64, ops::Range};

use flui_painting::scene3d::MeshInstance3d;

use super::{frame_data::FrameData, uniforms::GpuVertex3d};

/// The mesh an instance is drawn with. The derived order puts the instances of one mesh together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct DrawnMesh {
    /// The mesh, whose triangles these are.
    pub(super) mesh: NonZeroU64,
    /// The instance, by its place in the scene, whose own vertices they join, where it is bent.
    pub(super) bent: Option<u32>,
}

impl DrawnMesh {
    /// That of `instance`, the scene's one at `index`.
    pub(super) fn of(index: usize, instance: &MeshInstance3d) -> Self {
        let index = || u32::try_from(index).expect("BUG: a scene's drawn instances fit a buffer");
        Self {
            mesh: instance.mesh.id(),
            bent: instance.bent_vertices().is_some().then(index),
        }
    }
}

/// The bent vertices of the scene being prepared, in a buffer the scenes of a frame share.
#[derive(Default)]
pub(super) struct BentVertices {
    data: FrameData,
    vertices: Vec<GpuVertex3d>,
    /// The run of `vertices` of each bent instance, by its place in the scene, ascending.
    runs: Vec<(u32, Range<usize>)>,
    /// Where `vertices` went.
    region: Option<super::frame_data::Region>,
}

impl BentVertices {
    /// Bends each of `instances` that has a pose, in place of those of the scene before; answers
    /// whether all of them are there. One past what a buffer of the device holds is not.
    pub(super) fn bend(
        &mut self,
        instances: &[MeshInstance3d],
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> bool {
        self.vertices.clear();
        self.runs.clear();
        self.region = None;
        let most = FrameData::max_region(device) / size_of::<GpuVertex3d>() as u64;
        let mut complete = true;
        for (index, instance) in instances.iter().enumerate() {
            let Some(bent) = instance.bent_vertices() else {
                continue;
            };
            let start = self.vertices.len();
            if (start + bent.len()) as u64 > most {
                complete = false;
                continue;
            }
            self.vertices.extend(bent.map(GpuVertex3d::from));
            let index = DrawnMesh::of(index, instance).bent;
            self.runs
                .extend(index.map(|index| (index, start..self.vertices.len())));
        }
        if !self.vertices.is_empty() {
            let bytes = bytemuck::cast_slice(&self.vertices);
            self.region = Some(self.data.write(device, queue, bytes));
        }
        complete
    }

    /// Whether the vertices `drawn` has of its own are there. Those of a mesh drawn as it is are the
    /// mesh's.
    pub(super) fn holds(&self, drawn: DrawnMesh) -> bool {
        drawn
            .bent
            .is_none_or(|instance| self.run(instance).is_some())
    }

    /// The buffer with the vertices of `instance` and the bytes they take in it.
    pub(super) fn of(&self, instance: u32) -> Option<(wgpu::Buffer, Range<u64>)> {
        let run = self.run(instance)?;
        let region = self.region.as_ref()?;
        let byte = |vertex: usize| region.offset + (vertex * size_of::<GpuVertex3d>()) as u64;
        Some((region.buffer.clone(), byte(run.start)..byte(run.end)))
    }

    fn run(&self, instance: u32) -> Option<&Range<usize>> {
        let at = self.runs.binary_search_by_key(&instance, |(of, _)| *of);
        Some(&self.runs[at.ok()?].1)
    }

    /// The frame's last scene is submitted: the next one writes from the start.
    pub(super) fn end_frame(&mut self) {
        self.region = None;
        self.data.end_frame();
    }
}
