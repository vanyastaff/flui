//! Reusable per-frame uniform ring buffer for filter, clip, and composite passes.
//!
//! Every GPU filter pass (blur, morphology, colour chain,
//! resample), tessellated clip, and segment
//! clip table writes a small uniform block. Instead of creating dozens of
//! per-size `wgpu::Buffer` objects, this pool bump-allocates 256-byte-aligned
//! slices out of a single persistent `UNIFORM | COPY_DST` ring buffer.
//!
//! ## Within-frame write-after-read safety
//!
//! `queue.write_buffer` writes are applied at submit time before the command
//! buffer executes. Within a frame, `ring_cursor` only advances monotonically,
//! so every `alloc` / `alloc_bound` call writes a disjoint 256-byte-aligned
//! slice and can never alias another pass in the same frame. When the ring
//! grows mid-frame, the previous buffer is moved to `retired_rings` until
//! [`UniformPool::reset_frame`] runs once after the final submit.

use std::num::NonZeroU64;
use std::sync::Arc;

use flui_foundation::MemoryHolderKind;

use crate::resources::memory::{
    DrawTick, DroppedBytes, EvictionResult, HolderReport, MemoryClass, MemoryHolder,
};

/// Universal uniform-buffer offset alignment across WebGPU, DX12, Vulkan,
/// Metal, and WebGL2 (`min_uniform_buffer_offset_alignment <= 256`).
const UNIFORM_ALIGN: u64 = 256;

/// Total padded byte size of `array<ClipShape, 160>` (`160 * 96` bytes),
/// asserted to equal `record::clip_table::CLIP_TABLE_UNIFORM_BYTES` there.
pub(crate) const CLIP_TABLE_UNIFORM_BYTES: u64 = 160 * CLIP_UNIFORM_BYTES;

/// Byte size of a path batch's clip, asserted to equal the size of a
/// `record::clip_slot::ClipSlot` there.
pub(crate) const CLIP_UNIFORM_BYTES: u64 = 96;

/// Size in bytes of `ImageShaderUniforms` (`image_shader.wgsl`), which
/// `pipelines::fragment_program` lays out and asserts.
pub(crate) const IMAGE_FILL_UNIFORM_BYTES: u64 = 240;

/// Size in bytes of `MeshGradient` (`mesh_gradient.wgsl`), which
/// `pipelines::fragment_program` lays out and asserts.
pub(crate) const MESH_GRADIENT_UNIFORM_BYTES: u64 = 208;

/// Size in bytes of `GradientPatches` (`gradient_patches.wgsl`), which
/// `pipelines::fragment_program` lays out and asserts.
pub(crate) const GRADIENT_PATCHES_UNIFORM_BYTES: u64 = 176;

/// Size in bytes of `MeshPen` (`include/mesh_pen.wgsl`), which
/// `pipelines::fragment_program` lays out and asserts.
pub(crate) const LINE_MESH_UNIFORM_BYTES: u64 = 160;

/// Size in bytes of `FragmentProgramHost` (`fragment_program_host.wgsl`), which
/// `pipelines::fragment_program` lays out and asserts.
pub(crate) const PROGRAM_HOST_UNIFORM_BYTES: u64 = 4512;

/// Size in bytes of `ImageSourceFilter` (`color_filter.wgsl`), which
/// `record::image_source` lays out and asserts.
pub(crate) const IMAGE_FILTER_UNIFORM_BYTES: u64 = 112;

/// Size in bytes of `ImageSourceFilters` (`image_source_filters.wgsl`), which
/// `record::image_source` lays out and asserts.
pub(crate) const QUAD_FILTERS_UNIFORM_BYTES: u64 = 1808;

/// Initial ring capacity (64 KiB = 256 aligned 256-byte slots): four clip tables, each bound
/// whole.
const INITIAL_RING_CAPACITY: u64 = 64 * 1024;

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

/// A uniform block bound through one bind group over the whole ring, at the
/// dynamic offset of each allocation.
#[derive(Clone, Copy, Debug)]
pub(crate) enum RingBlock {
    /// A segment's clip table, `array<ClipShape, 160>`.
    ClipTable,
    /// The clip of a tessellated or resident path batch, a `ClipShape`.
    TessellatedClip,
    /// A fill of an image shader, `ImageShaderUniforms`.
    ImageFill,
    /// A mesh in a gradient, `MeshGradient`.
    MeshGradient,
    /// A gradient over a grid of points, `GradientPatches`.
    GradientPatches,
    /// The lines or the areas of a mesh, `MeshPen`.
    LineMesh,
    /// A draw of a fragment program, `FragmentProgramHost`, of which a draw
    /// writes the rows its program has.
    ProgramHost,
    /// The colour a partial frame clears its region to.
    BackgroundClear,
    /// The colour filter of an image, `ImageSourceFilter`.
    ImageFilter,
    /// The colour filters of a quad that shows a layer, a filter's picture or a backdrop,
    /// `ImageSourceFilters`, of which a draw writes the stages it has.
    QuadFilters,
}

impl RingBlock {
    const COUNT: usize = 10;

    /// The bytes the shader declares, which the binding covers.
    const fn size(self) -> u64 {
        match self {
            Self::ClipTable => CLIP_TABLE_UNIFORM_BYTES,
            Self::TessellatedClip => CLIP_UNIFORM_BYTES,
            Self::ImageFill => IMAGE_FILL_UNIFORM_BYTES,
            Self::MeshGradient => MESH_GRADIENT_UNIFORM_BYTES,
            Self::GradientPatches => GRADIENT_PATCHES_UNIFORM_BYTES,
            Self::LineMesh => LINE_MESH_UNIFORM_BYTES,
            Self::ProgramHost => PROGRAM_HOST_UNIFORM_BYTES,
            Self::BackgroundClear => std::mem::size_of::<[f32; 4]>() as u64,
            Self::ImageFilter => IMAGE_FILTER_UNIFORM_BYTES,
            Self::QuadFilters => QUAD_FILTERS_UNIFORM_BYTES,
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::ClipTable => "Dynamic Segment Clip Table Bind Group",
            Self::TessellatedClip => "Dynamic Tessellated Clip Bind Group",
            Self::ImageFill => "Dynamic Image Fill Bind Group",
            Self::MeshGradient => "Dynamic Mesh Gradient Bind Group",
            Self::GradientPatches => "Dynamic Gradient Patches Bind Group",
            Self::LineMesh => "Dynamic Line Mesh Bind Group",
            Self::ProgramHost => "Dynamic Program Host Bind Group",
            Self::BackgroundClear => "Dynamic Background Clear Bind Group",
            Self::ImageFilter => "Dynamic Image Filter Bind Group",
            Self::QuadFilters => "Dynamic Quad Filters Bind Group",
        }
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
    ring_bind_groups: [Option<wgpu::BindGroup>; RingBlock::COUNT],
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
            ring_bind_groups: [const { None }; RingBlock::COUNT],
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
        self.ring_bind_groups = [const { None }; RingBlock::COUNT];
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
        self.alloc_bound(data, data.len() as u64)
    }

    /// Upload `data` to the next slice of the uniform ring and return the slice
    /// as a binding of `bound_size` bytes. The ring moves on by `data` alone: the
    /// slices after it lie in the rest of the binding, so its shader must read no
    /// further than `data`.
    pub(crate) fn alloc_bound(&mut self, data: &[u8], bound_size: u64) -> UniformSlice {
        debug_assert!(data.len() as u64 <= bound_size);
        self.last_used = self.now;
        let align = self.align;
        let stride = (data.len() as u64).max(align).next_multiple_of(align);
        let bound = bound_size.max(align).next_multiple_of(align);

        let bound_end = self.ring_cursor.saturating_add(bound);
        let needs_grow =
            self.ring.is_none() || bound_end > self.ring_capacity.min(u64::from(u32::MAX));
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
                .max(bound.next_power_of_two())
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
        let next_cursor = offset + stride;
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
            size: NonZeroU64::new(bound_size),
        }
    }

    /// Bytes written to uniform rings since the last call, reported as part of
    /// `GpuWork::uploaded_bytes` (ADR-0466 §3).
    pub(crate) fn take_uploaded_bytes(&mut self) -> u64 {
        std::mem::take(&mut self.uploaded_bytes)
    }

    /// Writes `data` as a `block` in the ring and answers its binding: the
    /// block's one bind group over the ring, made with `layout` the first time
    /// and again only once the ring is replaced, at the allocation's offset.
    pub(crate) fn alloc_block(
        &mut self,
        block: RingBlock,
        data: &[u8],
        layout: &wgpu::BindGroupLayout,
    ) -> DynamicUniformBinding {
        let slice = self.alloc_bound(data, block.size());
        let bind_group = self.ring_bind_groups[block as usize]
            .get_or_insert_with(|| {
                self.bind_group_creations = self.bind_group_creations.saturating_add(1);
                self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some(block.label()),
                    layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &slice.buffer,
                            offset: 0,
                            size: slice.size,
                        }),
                    }],
                })
            })
            .clone();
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

    fn evict_oldest(&mut self, class: MemoryClass, before: DrawTick, _need: u64) -> EvictionResult {
        if class != MemoryClass::Transient
            || self.ring.is_none()
            || self.ring_cursor != 0
            || self.last_used >= before
        {
            return EvictionResult::default();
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
        EvictionResult { bytes }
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
        assert_eq!(
            open,
            EvictionResult::default(),
            "the open frame writes the ring"
        );

        pool.reset_frame();
        let eviction_result = pool.evict_oldest(MemoryClass::Transient, before, u64::MAX);
        assert!(eviction_result.bytes >= 128 * 1024);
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

    /// A clip table is bound as the 160 entries its shader declares and takes
    /// the ring by the entries it holds, so a frame of many small segments fits
    /// one ring; every binding still ends inside the buffer it is made on.
    ///
    /// Red-check: with the ring moved on by the binding, the second table
    /// starts 15360 bytes in.
    /// ```diff
    /// src/resources/uniform_pool.rs
    /// -        let next_cursor = offset + stride;
    /// +        let next_cursor = offset + bound;
    /// ```
    /// With room looked for by the data alone, the last tables of the first
    /// ring are bound past its end.
    /// ```diff
    /// src/resources/uniform_pool.rs
    /// -        let bound_end = self.ring_cursor.saturating_add(bound);
    /// +        let bound_end = self.ring_cursor.saturating_add(stride);
    /// ```
    #[test]
    fn a_clip_table_takes_the_ring_by_what_it_holds() {
        const HELD: usize = 2 * CLIP_UNIFORM_BYTES as usize;
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let mut pool = UniformPool::new(device, queue);
        let bound = RingBlock::ClipTable.size();

        let first = pool.alloc_bound(&[1; HELD], bound);
        let second = pool.alloc_bound(&[2; HELD], bound);
        let step = (HELD as u64).next_multiple_of(pool.align);
        assert_eq!((first.offset, second.offset), (0, step));

        let more = INITIAL_RING_CAPACITY / step;
        for _ in 0..more {
            let table = pool.alloc_bound(&[3; HELD], bound);
            let size = table.size.expect("a binding of a size").get();
            assert_eq!(size, bound);
            assert!(
                table.offset + size <= table.buffer.size(),
                "{size} bytes from {} of a ring of {}",
                table.offset,
                table.buffer.size()
            );
        }
        assert!(
            pool.ring_capacity() > INITIAL_RING_CAPACITY,
            "the tables filled the first ring"
        );
    }
}
