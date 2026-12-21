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

use flui_foundation::MemoryHolderKind;

use crate::resources::memory::{
    DrawTick, DroppedBytes, Evicted, HolderReport, MemoryClass, MemoryHolder,
};

/// Universal uniform-buffer offset alignment across WebGPU, DX12, Vulkan,
/// Metal, and WebGL2 (`min_uniform_buffer_offset_alignment <= 256`).
const UNIFORM_ALIGN: u64 = 256;

/// Total padded byte size of `array<ClipEntry, 64>` (`64 * 96` bytes),
/// asserted to equal `record::clip_table::CLIP_TABLE_UNIFORM_BYTES` there.
pub(crate) const CLIP_TABLE_UNIFORM_BYTES: u64 = 64 * 96;

/// Byte size of `ClipUniform` (6 x 16 bytes), asserted to equal
/// `size_of::<record::command_ir::ClipUniform>()` there.
pub(crate) const CLIP_UNIFORM_BYTES: u64 = 96;

/// Initial ring capacity (16 KiB = 64 aligned 256-byte slots).
const INITIAL_RING_CAPACITY: u64 = 16 * 1024;

/// One 256-byte-aligned slice inside [`UniformPool`]'s ring buffer.
#[derive(Clone)]
pub(crate) struct UniformSlice {
    pub(crate) buffer: wgpu::Buffer,
    pub(crate) offset: u64,
    pub(crate) size: Option<NonZeroU64>,
}

/// A persistent bind group over [`UniformPool`]'s active ring buffer and the
/// aligned dynamic offset of one allocation inside it.
#[derive(Clone, Debug)]
pub(crate) struct DynamicUniformBinding {
    pub(crate) bind_group: wgpu::BindGroup,
    pub(crate) offset: u32,
}

impl DynamicUniformBinding {
    /// Wraps a static identity bind group bound at dynamic offset zero.
    pub(crate) fn identity(bind_group: wgpu::BindGroup) -> Self {
        Self {
            bind_group,
            offset: 0,
        }
    }

    /// Binds this uniform at group `index` on `pass`.
    pub(crate) fn bind(&self, index: u32, pass: &mut crate::device::encoder::CountedPass<'_>) {
        pass.set_bind_group(index, &self.bind_group, &[self.offset]);
    }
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
}

/// Single-buffer 256-byte-aligned uniform ring rewound once per frame.
///
/// Inside a [`begin_batch`](Self::begin_batch) / [`end_batch`](Self::end_batch)
/// scope, writes accumulate in a reusable CPU staging buffer and flush in a
/// single `queue.write_buffer` call per ring instead of one staging upload per
/// uniform allocation.
pub(crate) struct UniformPool {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    align: u64,
    ring: Option<wgpu::Buffer>,
    ring_capacity: u64,
    ring_cursor: u64,
    /// Offset already uploaded to `ring` in the current frame.
    flushed_cursor: u64,
    /// Reusable CPU staging mirror of the active ring for batched uploads.
    cpu_staging: Vec<u8>,
    /// Nesting depth of active `begin_batch` scopes.
    batch_depth: u32,
    /// Consecutive frames where uniform usage stayed well below `ring_capacity`,
    /// allowing oversized post-spike rings to shrink back to `INITIAL_RING_CAPACITY`.
    low_usage_frames: u32,
    retired_rings: Vec<wgpu::Buffer>,
    /// Persistent dynamic-offset bind groups over `ring`, cleared whenever `ring`
    /// is replaced or evicted so no bind group outlives its backing buffer.
    clip_table_bind_group: Option<wgpu::BindGroup>,
    tess_clip_bind_group: Option<wgpu::BindGroup>,
    background_clear_bind_group: Option<wgpu::BindGroup>,
    bind_group_creations: u64,
    /// The draw the pool serves, and the last that allocated from the ring.
    now: DrawTick,
    last_used: DrawTick,
    /// The rings dropped since the last report, which work already
    /// submitted may still read.
    dropped: DroppedBytes,
    /// Bytes written to uniform rings since the last call to
    /// [`Self::take_uploaded_bytes`], reported as part of
    /// `GpuWork::uploaded_bytes` (ADR-0466 §3).
    uploaded_bytes: u64,
    #[cfg(all(test, feature = "testing"))]
    write_buffer_calls: u64,
}

impl UniformPool {
    /// Create an empty pool. The ring buffer is created lazily on first
    /// [`alloc`](Self::alloc).
    pub(crate) fn new(device: Arc<wgpu::Device>, queue: Arc<wgpu::Queue>) -> Self {
        let align = u64::from(device.limits().min_uniform_buffer_offset_alignment)
            .max(UNIFORM_ALIGN)
            .next_power_of_two();
        Self {
            device,
            queue,
            align,
            ring: None,
            ring_capacity: 0,
            ring_cursor: 0,
            flushed_cursor: 0,
            cpu_staging: Vec::new(),
            batch_depth: 0,
            low_usage_frames: 0,
            retired_rings: Vec::new(),
            clip_table_bind_group: None,
            tess_clip_bind_group: None,
            background_clear_bind_group: None,
            bind_group_creations: 0,
            now: DrawTick::default(),
            last_used: DrawTick::default(),
            dropped: DroppedBytes::default(),
            uploaded_bytes: 0,
            #[cfg(all(test, feature = "testing"))]
            write_buffer_calls: 0,
        }
    }

    fn clear_dynamic_bindings(&mut self) {
        self.clip_table_bind_group = None;
        self.tess_clip_bind_group = None;
        self.background_clear_bind_group = None;
    }

    /// Bind groups this pool created for its active rings since the last read.
    pub(crate) fn take_bind_group_creations(&mut self) -> u64 {
        std::mem::take(&mut self.bind_group_creations)
    }

    /// Begin a batched uniform-upload scope. Allocations made while a batch is
    /// active accumulate in `cpu_staging` and flush in one `queue.write_buffer`
    /// call when the outermost [`end_batch`](Self::end_batch) runs (or before a
    /// mid-batch ring growth retires the previous ring).
    pub(crate) fn begin_batch(&mut self) {
        self.batch_depth = self.batch_depth.saturating_add(1);
    }

    /// End a batched uniform-upload scope, flushing all staged uniform bytes
    /// when the outermost scope closes.
    pub(crate) fn end_batch(&mut self) {
        debug_assert!(self.batch_depth > 0, "unmatched UniformPool::end_batch");
        self.batch_depth = self.batch_depth.saturating_sub(1);
        if self.batch_depth == 0 {
            self.flush();
        }
    }

    /// Upload any CPU-staged uniform bytes `[flushed_cursor..ring_cursor]` to
    /// the active ring buffer in a single `queue.write_buffer` call.
    pub(crate) fn flush(&mut self) {
        if self.ring_cursor <= self.flushed_cursor {
            return;
        }
        let Some(buffer) = self.ring.as_ref() else {
            return;
        };
        let start = self.flushed_cursor as usize;
        let end = self.ring_cursor as usize;
        if end <= self.cpu_staging.len() {
            let slice = &self.cpu_staging[start..end];
            self.queue.write_buffer(buffer, self.flushed_cursor, slice);
            self.uploaded_bytes = self.uploaded_bytes.saturating_add(slice.len() as u64);
            #[cfg(all(test, feature = "testing"))]
            {
                self.write_buffer_calls += 1;
            }
        }
        self.flushed_cursor = self.ring_cursor;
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
        self.last_used = self.now;
        let align = self.align;
        let aligned_stride = total_size.max(align).next_multiple_of(align);

        let needs_grow = self.ring.is_none()
            || self.ring_cursor.saturating_add(aligned_stride) > self.ring_capacity
            || self.ring_cursor.saturating_add(aligned_stride) > u64::from(u32::MAX);
        if needs_grow {
            // Flush any pending staged writes into the current ring before retiring it.
            self.flush();
            self.clear_dynamic_bindings();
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
                .next_multiple_of(align);
            let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Uniform Ring Buffer"),
                size: new_cap,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.ring = Some(buffer);
            self.ring_capacity = new_cap;
            self.ring_cursor = 0;
            self.flushed_cursor = 0;
        }

        let offset = self.ring_cursor;
        let next_cursor = offset + aligned_stride;
        self.ring_cursor = next_cursor;
        if self.batch_depth > 0 {
            let end = next_cursor as usize;
            if self.cpu_staging.len() < end {
                self.cpu_staging.resize(end, 0);
            }
            if !data.is_empty() {
                let start = offset as usize;
                self.cpu_staging[start..start + data.len()].copy_from_slice(data);
            }
        } else {
            let buffer = self
                .ring
                .as_ref()
                .expect("BUG: uniform ring buffer initialized above");
            if !data.is_empty() {
                self.queue.write_buffer(buffer, offset, data);
                self.uploaded_bytes = self.uploaded_bytes.saturating_add(data.len() as u64);
                #[cfg(all(test, feature = "testing"))]
                {
                    self.write_buffer_calls += 1;
                }
            }
            self.flushed_cursor = next_cursor;
        }
        let buffer = self
            .ring
            .as_ref()
            .expect("BUG: uniform ring buffer initialized above");
        UniformSlice {
            buffer: buffer.clone(),
            offset,
            size: NonZeroU64::new(total_size),
        }
    }

    /// Bytes written to uniform rings since the last call, reported as part of
    /// `GpuWork::uploaded_bytes` (ADR-0466 §3).
    pub(crate) fn take_uploaded_bytes(&mut self) -> u64 {
        std::mem::take(&mut self.uploaded_bytes)
    }

    /// Allocates a segment clip table in the uniform ring and returns its
    /// persistent dynamic-offset binding, creating one only when the ring
    /// buffer itself was newly allocated or grown.
    pub(crate) fn alloc_clip_table(
        &mut self,
        data: &[u8],
        layout: &wgpu::BindGroupLayout,
    ) -> DynamicUniformBinding {
        let total_size = CLIP_TABLE_UNIFORM_BYTES;
        let slice = self.alloc_padded(data, total_size);
        let bind_group = if let Some(bg) = &self.clip_table_bind_group {
            bg.clone()
        } else {
            self.bind_group_creations = self.bind_group_creations.saturating_add(1);
            let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Dynamic Segment Clip Table Bind Group"),
                layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &slice.buffer,
                        offset: 0,
                        size: NonZeroU64::new(total_size),
                    }),
                }],
            });
            self.clip_table_bind_group = Some(bg.clone());
            bg
        };
        let offset = u32::try_from(slice.offset)
            .expect("BUG: uniform ring offset stays within u32 dynamic offset range");
        DynamicUniformBinding { bind_group, offset }
    }

    /// Allocates a tessellated-shape clip uniform in the ring and returns its
    /// persistent dynamic-offset binding.
    pub(crate) fn alloc_tess_clip(
        &mut self,
        data: &[u8],
        layout: &wgpu::BindGroupLayout,
    ) -> DynamicUniformBinding {
        let total_size = CLIP_UNIFORM_BYTES;
        let slice = self.alloc_padded(data, total_size);
        let bind_group = if let Some(bg) = &self.tess_clip_bind_group {
            bg.clone()
        } else {
            self.bind_group_creations = self.bind_group_creations.saturating_add(1);
            let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Dynamic Tessellated Clip Bind Group"),
                layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &slice.buffer,
                        offset: 0,
                        size: NonZeroU64::new(total_size),
                    }),
                }],
            });
            self.tess_clip_bind_group = Some(bg.clone());
            bg
        };
        let offset = u32::try_from(slice.offset)
            .expect("BUG: uniform ring offset stays within u32 dynamic offset range");
        DynamicUniformBinding { bind_group, offset }
    }

    /// Allocates a partial-frame background clear colour in the ring and
    /// returns its persistent dynamic-offset binding.
    pub(crate) fn alloc_background_clear(
        &mut self,
        data: &[u8],
        layout: &wgpu::BindGroupLayout,
    ) -> DynamicUniformBinding {
        let total_size = std::mem::size_of::<[f32; 4]>() as u64;
        let slice = self.alloc_padded(data, total_size);
        let bind_group = if let Some(bg) = &self.background_clear_bind_group {
            bg.clone()
        } else {
            self.bind_group_creations = self.bind_group_creations.saturating_add(1);
            let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Dynamic Background Clear Bind Group"),
                layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &slice.buffer,
                        offset: 0,
                        size: NonZeroU64::new(total_size),
                    }),
                }],
            });
            self.background_clear_bind_group = Some(bg.clone());
            bg
        };
        let offset = u32::try_from(slice.offset)
            .expect("BUG: uniform ring offset stays within u32 dynamic offset range");
        DynamicUniformBinding { bind_group, offset }
    }

    /// Rewind the ring cursor and release any mid-frame retired buffers.
    ///
    /// Call once per frame after the final submit (`FramePainter::finish_frame`).
    pub(crate) fn reset_frame(&mut self) {
        const SHRINK_HYSTERESIS_FRAMES: u32 = 120;
        let used = self.ring_cursor;
        self.ring_cursor = 0;
        self.flushed_cursor = 0;
        self.batch_depth = 0;
        let retired: u64 = self.retired_rings.iter().map(wgpu::Buffer::size).sum();
        self.dropped.add(MemoryClass::Transient, retired);
        self.retired_rings.clear();
        if self.ring_capacity > INITIAL_RING_CAPACITY * 4 && used * 4 <= self.ring_capacity {
            self.low_usage_frames = self.low_usage_frames.saturating_add(1);
            if self.low_usage_frames >= SHRINK_HYSTERESIS_FRAMES {
                self.dropped.add(MemoryClass::Transient, self.ring_capacity);
                self.clear_dynamic_bindings();
                self.ring = None;
                self.ring_capacity = 0;
                self.cpu_staging.clear();
                self.cpu_staging.shrink_to_fit();
                self.low_usage_frames = 0;
            }
        } else {
            self.low_usage_frames = 0;
        }
    }

    /// The bytes of the ring and of the rings retired this frame.
    fn held_bytes(&self) -> u64 {
        let retired: u64 = self.retired_rings.iter().map(wgpu::Buffer::size).sum();
        self.ring_capacity.saturating_add(retired)
    }
}

impl MemoryHolder for UniformPool {
    fn report(&mut self, report: &mut HolderReport<'_>) {
        let bytes = self.held_bytes();
        report.held(MemoryHolderKind::Uniforms, MemoryClass::Transient, bytes);
        report.dropped(MemoryHolderKind::Uniforms, &mut self.dropped);
    }

    fn begin_draw(&mut self, now: DrawTick) {
        self.now = now;
    }

    fn oldest(&self, class: MemoryClass, now: DrawTick) -> Option<DrawTick> {
        // A ring the open frame writes is in use until `reset_frame`.
        (class == MemoryClass::Transient && self.ring.is_some() && self.ring_cursor == 0)
            .then_some(self.last_used)
            .filter(|tick| *tick < now)
    }

    fn evict_oldest(&mut self, class: MemoryClass, before: DrawTick, _need: u64) -> Evicted {
        if class != MemoryClass::Transient
            || self.ring.is_none()
            || self.ring_cursor != 0
            || self.last_used >= before
        {
            return Evicted::default();
        }
        let bytes = self.held_bytes();
        self.dropped.add(MemoryClass::Transient, bytes);
        self.flushed_cursor = 0;
        self.batch_depth = 0;
        self.clear_dynamic_bindings();
        self.retired_rings.clear();
        self.retired_rings.shrink_to_fit();
        self.ring = None;
        self.ring_capacity = 0;
        self.cpu_staging.clear();
        self.cpu_staging.shrink_to_fit();
        Evicted { bytes }
    }

    fn max_age(&self, class: MemoryClass) -> Option<u64> {
        (class == MemoryClass::Transient)
            .then_some(crate::resources::texture_pool::IDLE_EVICTION_DRAWS)
    }
}

impl UniformPool {
    /// Capacity in bytes of the active uniform ring buffer.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn ring_capacity(&self) -> u64 {
        self.ring_capacity
    }

    /// Number of `queue.write_buffer` calls issued by this pool.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn write_buffer_calls(&self) -> u64 {
        self.write_buffer_calls
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;

    #[test]
    fn the_ring_is_charged_and_evicted_only_between_frames() {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let mut pool = UniformPool::new(device, queue);
        let ledger = &mut crate::resources::memory::MemoryLedger::default();
        let payload = vec![0u8; 128 * 1024];
        let _slice = pool.alloc(&payload);
        assert_eq!(
            ledger.measure(&mut [&mut pool]).transient,
            pool.ring_capacity()
        );
        assert!(pool.ring_capacity() >= 128 * 1024);

        ledger.advance_tick();
        let before = ledger.tick();
        let open = pool.evict_oldest(MemoryClass::Transient, before, u64::MAX);
        assert_eq!(open, Evicted::default(), "the open frame writes the ring");

        pool.reset_frame();
        let evicted = pool.evict_oldest(MemoryClass::Transient, before, u64::MAX);
        assert!(evicted.bytes >= 128 * 1024);
        assert_eq!(pool.ring_capacity(), 0);
        let completed = crate::device::domain::SubmissionSerial::default();
        ledger.sweep(completed, completed);
        assert_eq!(ledger.measure(&mut [&mut pool]).transient, 0);
    }

    #[test]
    fn batched_allocations_coalesce_into_single_queue_write() {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let mut pool = UniformPool::new(device, queue);

        pool.begin_batch();
        for i in 0..20u8 {
            let _ = pool.alloc(&[i; 64]);
        }
        assert_eq!(
            pool.write_buffer_calls(),
            0,
            "allocations inside an active batch must stage on CPU without queue.write_buffer"
        );
        pool.end_batch();
        assert_eq!(
            pool.write_buffer_calls(),
            1,
            "closing the outermost batch must flush all staged slices in one write_buffer"
        );

        // Mid-batch ring growth flushes the old ring once, then the new ring on end_batch.
        pool.reset_frame();
        pool.begin_batch();
        let _ = pool.alloc(&[1u8; 64]);
        let _ = pool.alloc(&vec![2u8; (INITIAL_RING_CAPACITY as usize) + 512]);
        assert_eq!(pool.write_buffer_calls(), 2);
        pool.end_batch();
        assert_eq!(pool.write_buffer_calls(), 3);
    }
}
