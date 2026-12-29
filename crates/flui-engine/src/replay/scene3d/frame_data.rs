//! The buffer a frame's 3D scenes write their uniforms and mesh instances
//! into (ADR-0434).
//!
//! Each scene takes one region: its [`Scene3dUniforms`](super::uniforms::Scene3dUniforms)
//! padded to `SCENE_UNIFORMS_STRIDE`, the matrix of each view its lights cast from,
//! `SHADOW_VIEW_STRIDE` apart, then one `MeshInstance` per drawn
//! instance in batch order. The region is written by one `queue.write_buffer`,
//! bound at dynamic offsets as uniforms and as the instance vertex
//! buffer after it. The buffer persists across frames, so the bind groups
//! that name it persist too; the cursor rewinds once per frame, after the
//! frame's final submit, the seam where the uniform ring rewinds.
//!
//! Within a frame the cursor only advances, so two scenes never share bytes.
//! A region that does not fit replaces the buffer with one large enough for
//! the whole frame so far; the scenes already prepared keep a clone of the
//! old one, which wgpu frees once their commands have run.

/// Regions start on the uniform offset alignment every backend accepts.
const REGION_ALIGN: u64 = 256;

/// The first buffer's size: a scene and about four hundred instances.
const INITIAL_CAPACITY: u64 = 64 * 1024;

/// A scene's region of the frame buffer.
pub(super) struct Region {
    pub(super) buffer: wgpu::Buffer,
    /// The region's first byte: the scene uniforms' dynamic offset.
    pub(super) offset: u64,
}

/// The frame buffer and its cursor, owned by `Scene3dResources`.
#[derive(Default)]
pub(super) struct FrameData {
    buffer: Option<wgpu::Buffer>,
    capacity: u64,
    cursor: u64,
}

impl FrameData {
    /// The largest frame buffer on `device`: its buffer size limit, and at
    /// most `u32::MAX` bytes, since a region's offset is a `u32` dynamic offset.
    fn max_buffer(device: &wgpu::Device) -> u64 {
        device.limits().max_buffer_size.min(u64::from(u32::MAX))
    }

    /// The most bytes one region may take on `device`: the buffer size limit,
    /// less the alignment a region may need.
    pub(super) fn max_region(device: &wgpu::Device) -> u64 {
        Self::max_buffer(device).saturating_sub(REGION_ALIGN)
    }

    /// Writes `bytes`, a multiple of four bytes no longer than
    /// [`Self::max_region`], into a region of their own.
    pub(super) fn write(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bytes: &[u8],
    ) -> Region {
        let size = bytes.len() as u64;
        debug_assert!(
            size.is_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT),
            "BUG: a region is whole 4-byte words"
        );
        let mut start = self.cursor.next_multiple_of(REGION_ALIGN);
        let fits = self.buffer.is_some() && start.saturating_add(size) <= self.capacity;
        if !fits {
            // Large enough for every region of this frame so far and this
            // one, so the next frame of the same scenes fits in one buffer.
            let capacity = start
                .saturating_add(size)
                .max(self.capacity.saturating_mul(2))
                .max(INITIAL_CAPACITY)
                .checked_next_power_of_two()
                .unwrap_or(u64::MAX)
                .min(Self::max_buffer(device));
            self.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("FLUI Scene3d Frame Buffer"),
                size: capacity,
                usage: wgpu::BufferUsages::VERTEX
                    | wgpu::BufferUsages::UNIFORM
                    | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.capacity = capacity;
            start = 0;
        }
        let buffer = self
            .buffer
            .as_ref()
            .expect("BUG: the frame buffer exists after the size check");
        if !bytes.is_empty() {
            queue.write_buffer(buffer, start, bytes);
        }
        self.cursor = start.saturating_add(size);
        Region {
            buffer: buffer.clone(),
            offset: start,
        }
    }

    /// Rewinds the cursor. Called once per frame, after its final submit.
    pub(super) fn end_frame(&mut self) {
        self.cursor = 0;
    }

    /// Drops the buffer; the next region creates one of the initial size.
    pub(super) fn reclaim(&mut self) {
        *self = Self::default();
    }
}
