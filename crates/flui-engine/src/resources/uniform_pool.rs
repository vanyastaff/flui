//! Reusable per-frame uniform ring buffer for filter, clip, and composite passes.
//!
//! Every GPU filter pass (gamma, blur, morphology, color_matrix, mode,
//! advanced_blend, resample), clip-mask tape, tessellated clip, and segment
//! clip table writes a small uniform block. Instead of creating dozens of
//! per-size `wgpu::Buffer` objects, this pool bump-allocates 256-byte-aligned
//! slices out of a single persistent `UNIFORM | COPY_DST` ring buffer.
//!
//! ## Within-frame write-after-read safety
//!
//! `queue.write_buffer` writes are applied at submit time before the command
//! buffer executes. Within a frame, `ring_cursor` only advances monotonically,
//! so every `alloc` / `alloc_padded` call receives a disjoint 256-byte-aligned
//! slice and can never alias another pass in the same frame. When the ring
//! grows mid-frame, the previous buffer is moved to `retired_rings` until
//! [`UniformPool::reset_frame`] runs once after the final submit.

use std::num::NonZeroU64;
use std::sync::Arc;

/// Universal uniform-buffer offset alignment across WebGPU, DX12, Vulkan,
/// Metal, and WebGL2 (`min_uniform_buffer_offset_alignment <= 256`).
const UNIFORM_ALIGN: u64 = 256;

/// Initial ring capacity (16 KiB = 64 aligned 256-byte slots).
const INITIAL_RING_CAPACITY: u64 = 16 * 1024;

/// Appends `value` to the byte run `run`, padded so the next element starts on
/// a uniform offset boundary, and answers the element's offset in the run.
/// A run written by one [`UniformPool::alloc`] costs one queue write however
/// many elements it holds; [`UniformSlice::element`] binds each.
pub(crate) fn push_run_element(run: &mut Vec<u8>, value: &[u8]) -> u64 {
    let offset = run.len() as u64;
    let stride = (value.len() as u64)
        .max(UNIFORM_ALIGN)
        .next_multiple_of(UNIFORM_ALIGN);
    run.extend_from_slice(value);
    run.resize(
        usize::try_from(offset + stride).expect("BUG: a uniform run is far below usize::MAX"),
        0,
    );
    offset
}

/// One 256-byte-aligned slice inside [`UniformPool`]'s ring buffer.
#[derive(Clone)]
pub(crate) struct UniformSlice {
    pub(crate) buffer: wgpu::Buffer,
    pub(crate) offset: u64,
    pub(crate) size: Option<NonZeroU64>,
}

impl UniformSlice {
    /// Returns a [`wgpu::BufferBinding`] covering this exact slice.
    #[inline]
    pub(crate) fn as_binding(&self) -> wgpu::BufferBinding<'_> {
        wgpu::BufferBinding {
            buffer: &self.buffer,
            offset: self.offset,
            size: self.size,
        }
    }

    /// Returns a [`wgpu::BindingResource`] covering this exact slice.
    #[inline]
    pub(crate) fn as_binding_resource(&self) -> wgpu::BindingResource<'_> {
        wgpu::BindingResource::Buffer(self.as_binding())
    }

    /// The binding of the `size` bytes at `offset` inside this slice: an
    /// element [`push_run_element`] placed in a run this slice holds.
    pub(crate) fn element(&self, offset: u64, size: u64) -> wgpu::BindingResource<'_> {
        debug_assert!(
            offset.is_multiple_of(UNIFORM_ALIGN),
            "BUG: run elements start on the boundary"
        );
        wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: &self.buffer,
            offset: self.offset + offset,
            size: NonZeroU64::new(size),
        })
    }
}

/// Single-buffer 256-byte-aligned uniform ring rewound once per frame.
pub(crate) struct UniformPool {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    ring: Option<wgpu::Buffer>,
    ring_capacity: u64,
    ring_cursor: u64,
    retired_rings: Vec<wgpu::Buffer>,
}

impl UniformPool {
    /// Create an empty pool. The ring buffer is created lazily on first
    /// [`alloc`](Self::alloc).
    pub(crate) fn new(device: Arc<wgpu::Device>, queue: Arc<wgpu::Queue>) -> Self {
        Self {
            device,
            queue,
            ring: None,
            ring_capacity: 0,
            ring_cursor: 0,
            retired_rings: Vec::new(),
        }
    }

    /// Write `data` into the next 256-byte-aligned slice of the frame's uniform
    /// ring and return a [`UniformSlice`] for binding.
    pub(crate) fn alloc(&mut self, data: &[u8]) -> UniformSlice {
        self.alloc_padded(data, data.len() as u64)
    }

    /// Reserve a slice of `total_size` bytes in the uniform ring and upload
    /// only `data` at its start offset.
    pub(crate) fn alloc_padded(&mut self, data: &[u8], total_size: u64) -> UniformSlice {
        debug_assert!(data.len() as u64 <= total_size);
        let aligned_stride = total_size
            .max(UNIFORM_ALIGN)
            .next_multiple_of(UNIFORM_ALIGN);

        let needs_grow = self.ring.is_none()
            || self.ring_cursor.saturating_add(aligned_stride) > self.ring_capacity;
        if needs_grow {
            if let Some(old) = self.ring.take() {
                self.retired_rings.push(old);
            }
            let min_cap = if self.ring_capacity == 0 {
                INITIAL_RING_CAPACITY
            } else {
                self.ring_capacity.saturating_mul(2)
            };
            let new_cap = min_cap
                .max(aligned_stride.next_power_of_two())
                .next_multiple_of(UNIFORM_ALIGN);
            let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Uniform Ring Buffer"),
                size: new_cap,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.ring = Some(buffer);
            self.ring_capacity = new_cap;
            self.ring_cursor = 0;
        }

        let offset = self.ring_cursor;
        self.ring_cursor += aligned_stride;
        let buffer = self
            .ring
            .as_ref()
            .expect("BUG: uniform ring buffer initialized above");
        if !data.is_empty() {
            self.queue.write_buffer(buffer, offset, data);
        }
        UniformSlice {
            buffer: buffer.clone(),
            offset,
            size: NonZeroU64::new(total_size),
        }
    }

    /// Rewind the ring cursor and release any mid-frame retired buffers.
    ///
    /// Call once per frame after the final submit (`FramePainter::end_frame_maintenance`).
    pub(crate) fn reset_frame(&mut self) {
        self.ring_cursor = 0;
        self.retired_rings.clear();
    }

    /// Release retained uniform-ring capacity according to `level`.
    pub(crate) fn reclaim(&mut self, level: flui_foundation::memory::MemoryPressureLevel) {
        self.ring_cursor = 0;
        self.retired_rings.clear();
        self.retired_rings.shrink_to_fit();
        if level == flui_foundation::memory::MemoryPressureLevel::Moderate {
            if self.ring_capacity > INITIAL_RING_CAPACITY * 4 {
                self.ring = None;
                self.ring_capacity = 0;
            }
        } else {
            self.ring = None;
            self.ring_capacity = 0;
        }
    }

    /// Capacity in bytes of the active uniform ring buffer.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn ring_capacity(&self) -> u64 {
        self.ring_capacity
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;
    use flui_foundation::memory::MemoryPressureLevel;

    fn noop_device_and_queue() -> (Arc<wgpu::Device>, Arc<wgpu::Queue>) {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::NOOP,
            backend_options: wgpu::BackendOptions {
                noop: wgpu::NoopBackendOptions::enabled(),
                ..Default::default()
            },
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .expect("noop adapter");
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .expect("noop device");
        (Arc::new(device), Arc::new(queue))
    }

    #[test]
    fn reclaim_drops_oversized_and_critical_ring_buffers() {
        let (device, queue) = noop_device_and_queue();
        let mut pool = UniformPool::new(device, queue);
        let payload = vec![0u8; 128 * 1024];
        let _slice = pool.alloc(&payload);
        assert!(pool.ring_capacity() >= 128 * 1024);

        pool.reclaim(MemoryPressureLevel::Moderate);
        assert_eq!(pool.ring_capacity(), 0);

        let _small = pool.alloc(&[1u8; 64]);
        assert_eq!(pool.ring_capacity(), INITIAL_RING_CAPACITY);
        pool.reclaim(MemoryPressureLevel::Moderate);
        assert_eq!(pool.ring_capacity(), INITIAL_RING_CAPACITY);

        pool.reclaim(MemoryPressureLevel::Critical);
        assert_eq!(pool.ring_capacity(), 0);
    }
}
