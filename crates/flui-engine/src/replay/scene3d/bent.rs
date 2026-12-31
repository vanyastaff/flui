//! The vertices of the instances whose morph targets and joints move them, bent once for all the passes of a
//! scene (ADR-0592, ADR-0600).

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
    /// Whether it is [mirrored](MeshInstance3d::is_mirrored), so that its triangles are the mesh's with their
    /// corners the other way around.
    pub(super) is_mirrored: bool,
}

impl DrawnMesh {
    /// That of `instance`, the scene's one at `index`.
    pub(super) fn of(index: usize, instance: &MeshInstance3d) -> Self {
        let index = || u32::try_from(index).expect("BUG: a scene's drawn instances fit a buffer");
        Self {
            mesh: instance.mesh.id(),
            bent: instance.is_bent().then(index),
            is_mirrored: instance.is_mirrored(),
        }
    }
}

/// The draws without a bent mesh after which the room for one goes: more than an animation slower than the
/// screen leaves between two of its frames.
const KEPT_DRAWS: u32 = 8;

/// The bent vertices of the scene being prepared, in a buffer the scenes of a frame share. The room for them
/// stays while meshes bend.
#[derive(Default)]
pub(super) struct BentVertices {
    data: FrameData,
    vertices: Vec<GpuVertex3d>,
    /// The run of `vertices` of each bent instance, by its place in the scene, ascending.
    runs: Vec<(u32, Range<usize>)>,
    /// Where `vertices` went.
    region: Option<super::frame_data::Region>,
    /// The draws since one bent a mesh.
    unused: u32,
}

impl BentVertices {
    /// Bends each of `instances` that is bent, in place of those of the scene before; answers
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
            self.vertices.extend(GpuVertex3d::all(&instance.mesh, bent));
            let index = DrawnMesh::of(index, instance).bent;
            self.runs
                .extend(index.map(|index| (index, start..self.vertices.len())));
        }
        if !self.vertices.is_empty() {
            let bytes = bytemuck::cast_slice(&self.vertices);
            self.region = Some(self.data.write(device, queue, bytes));
            self.unused = 0;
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
        self.unused += 1;
        if self.unused > KEPT_DRAWS {
            *self = Self::default();
        }
        self.region = None;
        self.data.end_frame();
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use flui_foundation::geometry::Matrix4;
    use flui_painting::scene3d::{Mesh3d, PbrMaterial, SkinPose3d, VertexJoints};

    use super::*;
    use crate::tests::support::{noop_device_and_queue, noop_device_and_queue_of_buffers};

    /// A posed sphere of `(sectors + 1) * 21` vertices.
    fn sphere(sectors: u32) -> MeshInstance3d {
        let mesh = Mesh3d::uv_sphere(1.0, sectors, 20);
        let joints = std::iter::repeat_n(VertexJoints::whole(0), mesh.vertices().len()).collect();
        let mesh = mesh.with_joints(joints).expect("a joint for each vertex");
        MeshInstance3d::new(mesh, PbrMaterial::default(), Matrix4::IDENTITY)
            .posed(SkinPose3d::new([Matrix4::IDENTITY]))
    }

    /// What does not fit a buffer of the device is not there, and what comes after it is.
    ///
    /// Red-check: a scene that lacks a mesh says that it has all of them
    /// ```diff
    /// src/replay/scene3d/bent.rs
    /// -                complete = false;
    /// +                complete = true;
    /// ```
    #[test]
    fn what_a_buffer_does_not_hold_is_left_out() {
        // 1360 vertices and the alignment of a region.
        let (device, queue) = noop_device_and_queue_of_buffers(64 * 1024);
        let mut bent = BentVertices::default();
        let instances = [sphere(39), sphere(39), sphere(19)];
        assert!(!bent.bend(&instances, &device, &queue));
        let is_there =
            |bent: &BentVertices| [0, 1, 2].map(|at| bent.holds(DrawnMesh::of(at, &instances[at])));
        assert_eq!(is_there(&bent), [true, false, true]);
        assert!(bent.of(1).is_none());
        assert!(bent.bend(&instances[1..], &device, &queue));
    }

    /// The room for bent vertices goes when no mesh has bent for a while, and not between two frames of
    /// an animation.
    ///
    /// Red-check: the room stays for as long as the window does
    /// ```diff
    /// src/replay/scene3d/bent.rs
    /// -        self.unused += 1;
    /// +        self.unused = 1;
    /// ```
    #[test]
    fn the_room_for_bent_vertices_goes_when_nothing_bends() {
        let (device, queue) = noop_device_and_queue();
        let mut bent = BentVertices::default();
        let room = |bent: &BentVertices| bent.vertices.capacity();
        for _ in 0..3 {
            assert!(bent.bend(&[sphere(39)], &device, &queue));
            for _ in 0..KEPT_DRAWS {
                bent.end_frame();
                assert!(room(&bent) >= 40 * 21);
            }
        }
        bent.end_frame();
        assert_eq!(room(&bent), 0);
        assert!(bent.region.is_none());
    }
}
