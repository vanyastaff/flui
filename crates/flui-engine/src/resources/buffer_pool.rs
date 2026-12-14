//! The vertex and index buffers a frame's draws upload into, reused across
//! frames so a draw does not create a GPU buffer of its own.
//!
//! # Reuse model
//!
//! Buffers are bucketed by **capacity rounded up to a power of two** (floor
//! [`MIN_BUCKET_BYTES`]). A request reuses any free buffer in its bucket, so
//! geometry whose byte size fluctuates frame to frame (a growing/shrinking
//! instance count) still reuses a buffer instead of forcing a fresh allocation
//! on every size change. The data is written at offset 0 and draws use explicit vertex/index
//! counts (or sub-range slices), so a buffer larger than its payload renders
//! identically; the unused tail is never read.
//!
//! # Memory budget
//!
//! [`BufferPool::evict_over_budget`] drops least-recently-used **free** buffers
//! once total capacity exceeds a byte budget, so a transient spike (one huge
//! frame) does not pin VRAM forever. Call it once per frame at the end-of-frame
//! seam (`FramePainter::end_frame_maintenance`), after the final submit: every
//! buffer is then free, and dropping a `wgpu::Buffer` only schedules the GPU
//! free once outstanding submissions finish (wgpu ref-counts the resource), so
//! eviction never frees memory the in-flight frame still reads.
//!
//! # Reset vs eviction
//!
//! [`BufferPool::reset`] runs at `FramePainter::finish_frame`, after submission or
//! encoder discard. Every encoded flush in that frame keeps separate buffers,
//! including multiple flushes recorded before one submission. Later frames reuse
//! buffers through ordered queue writes. Eviction is the separate budget pass.

use std::{num::NonZeroU64, sync::Arc};
use wgpu::{Buffer, BufferDescriptor, BufferUsages, Device};

/// Floor for bucket capacity. Requests below this round up to it, so tiny
/// uniform-sized payloads don't each spawn their own bucket.
const MIN_BUCKET_BYTES: usize = 256;

/// Chunk size for [`wgpu::util::StagingBelt`] sub-allocations (64 KiB).
const STAGING_BELT_CHUNK_BYTES: wgpu::BufferAddress = 64 * 1024;

/// Default capacity budget for [`BufferPool::evict_over_budget`].
///
/// Generous enough that steady-state UI frames never evict; eviction reclaims
/// only the bloat left by a transient large frame. Tunable.
pub(crate) const DEFAULT_BUDGET_BYTES: usize = 64 * 1024 * 1024;

/// Round a byte size up to its pooling bucket: `next_power_of_two`, floored at
/// [`MIN_BUCKET_BYTES`]. For payloads at or above the floor this bounds waste at
/// < 2×; smaller payloads round up to the 256-byte floor. Collapsing fluctuating
/// sizes onto a shared bucket lets them reuse one buffer.
fn bucket_capacity(size: usize) -> usize {
    size.max(MIN_BUCKET_BYTES).next_power_of_two()
}

/// Buffer pool entry. `capacity` is the buffer's actual byte length (the bucket
/// size), which is what reuse matches on and what eviction accounts.
struct PooledBuffer {
    buffer: Buffer,
    capacity: usize,
    /// Recency clock value at the last acquire — drives LRU eviction.
    last_used_frame: u64,
}

/// Number of power-of-two capacity buckets: `256 B` (`2^8`) through `4 GiB` (`2^32`).
const NUM_BUCKETS: usize = 25;

#[inline]
fn bucket_index(capacity: usize) -> usize {
    (capacity.trailing_zeros().saturating_sub(8) as usize).min(NUM_BUCKETS - 1)
}

#[derive(Default)]
struct SizeBucket {
    entries: Vec<PooledBuffer>,
    /// Cursor of the first free buffer in `entries`: `0..next_free` are in use
    /// this frame, `next_free..entries.len()` are free for O(1) reuse.
    next_free: usize,
}

#[derive(Default)]
struct KindPool {
    buckets: [SizeBucket; NUM_BUCKETS],
    total_capacity: usize,
}

impl KindPool {
    fn reset(&mut self) {
        for bucket in &mut self.buckets {
            bucket.next_free = 0;
        }
    }
}

/// GPU buffer pool for efficient buffer reuse.
///
/// Maintains separate O(1) power-of-two bucketed pools for vertex and index
/// buffers; over-budget free buffers are evicted LRU-first by
/// [`evict_over_budget`](BufferPool::evict_over_budget).
pub(crate) struct BufferPool {
    device: Arc<Device>,
    staging_belt: wgpu::util::StagingBelt,
    needs_recall_before_write: bool,
    vertex_buffers: KindPool,
    index_buffers: KindPool,

    // Statistics
    allocations: usize,
    reuses: usize,

    /// Monotonic recency clock, advanced once per frame by `evict_over_budget`.
    /// Each acquire stamps its entry with the current value; eviction drops the
    /// smallest (oldest) first.
    current_frame: u64,
}

impl BufferPool {
    /// Create a new buffer pool backed by a [`wgpu::util::StagingBelt`].
    pub(crate) fn new(device: Arc<Device>) -> Self {
        let staging_belt =
            wgpu::util::StagingBelt::new((*device).clone(), STAGING_BELT_CHUNK_BYTES);
        Self {
            device,
            staging_belt,
            needs_recall_before_write: false,
            vertex_buffers: KindPool::default(),
            index_buffers: KindPool::default(),
            allocations: 0,
            reuses: 0,
            current_frame: 0,
        }
    }

    /// Acquire a pooled vertex buffer and stage `contents` into `encoder` via `StagingBelt`.
    pub(crate) fn acquire_vertex_buffer_with_belt<'a>(
        &'a mut self,
        device: &Device,
        encoder: &mut wgpu::CommandEncoder,
        label: &str,
        contents: &[u8],
    ) -> &'a Buffer {
        if std::mem::take(&mut self.needs_recall_before_write) {
            let _ = device.poll(wgpu::PollType::Poll);
            self.staging_belt.recall();
        }
        Self::get_buffer_internal_belt(
            device,
            encoder,
            &mut self.staging_belt,
            (
                label,
                contents,
                BufferUsages::VERTEX | BufferUsages::COPY_DST,
            ),
            &mut self.vertex_buffers,
            (&mut self.allocations, &mut self.reuses),
            self.current_frame,
        )
    }

    /// Acquire a pooled vertex buffer and index buffer simultaneously via `StagingBelt`.
    pub(crate) fn acquire_vertex_and_index_buffers_with_belt<'a>(
        &'a mut self,
        device: &Device,
        encoder: &mut wgpu::CommandEncoder,
        vertex_label: &str,
        vertex_contents: &[u8],
        index_label: &str,
        index_contents: &[u8],
    ) -> (&'a Buffer, &'a Buffer) {
        if std::mem::take(&mut self.needs_recall_before_write) {
            let _ = device.poll(wgpu::PollType::Poll);
            self.staging_belt.recall();
        }
        let current_frame = self.current_frame;
        let vertex_buf = Self::get_buffer_internal_belt(
            device,
            encoder,
            &mut self.staging_belt,
            (
                vertex_label,
                vertex_contents,
                BufferUsages::VERTEX | BufferUsages::COPY_DST,
            ),
            &mut self.vertex_buffers,
            (&mut self.allocations, &mut self.reuses),
            current_frame,
        );
        let index_buf = Self::get_buffer_internal_belt(
            device,
            encoder,
            &mut self.staging_belt,
            (
                index_label,
                index_contents,
                BufferUsages::INDEX | BufferUsages::COPY_DST,
            ),
            &mut self.index_buffers,
            (&mut self.allocations, &mut self.reuses),
            current_frame,
        );
        (vertex_buf, index_buf)
    }

    /// Unmaps active `StagingBelt` chunks before `encoder` is submitted to the queue.
    pub(crate) fn finish_belt(&mut self) {
        self.staging_belt.finish();
    }

    fn get_buffer_internal_belt<'a>(
        device: &Device,
        encoder: &mut wgpu::CommandEncoder,
        staging_belt: &mut wgpu::util::StagingBelt,
        payload: (&str, &[u8], BufferUsages),
        pool: &'a mut KindPool,
        counters: (&mut usize, &mut usize),
        current_frame: u64,
    ) -> &'a Buffer {
        let (label, contents, usage) = payload;
        let (allocations, reuses) = counters;
        debug_assert!(
            contents.len().is_multiple_of(4),
            "pooled buffer payload length {} must be 4-byte aligned (wgpu COPY_BUFFER_ALIGNMENT)",
            contents.len()
        );

        let capacity = bucket_capacity(contents.len());
        let bucket = &mut pool.buckets[bucket_index(capacity)];

        let index = if bucket.next_free < bucket.entries.len() {
            let idx = bucket.next_free;
            bucket.next_free += 1;
            bucket.entries[idx].last_used_frame = current_frame;
            *reuses += 1;
            idx
        } else {
            *allocations += 1;
            let buffer = device.create_buffer(&BufferDescriptor {
                label: Some(label),
                size: capacity as u64,
                usage,
                mapped_at_creation: false,
            });
            let idx = bucket.entries.len();
            bucket.entries.push(PooledBuffer {
                buffer,
                capacity,
                last_used_frame: current_frame,
            });
            bucket.next_free = bucket.entries.len();
            pool.total_capacity += capacity;
            idx
        };

        let target_buffer = &bucket.entries[index].buffer;
        if let Some(size) = NonZeroU64::new(contents.len() as u64) {
            staging_belt
                .write_buffer(encoder, target_buffer, 0, size)
                .copy_from_slice(contents);
        }
        target_buffer
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn acquire_vertex_buffer(
        &mut self,
        device: &Device,
        queue: &wgpu::Queue,
        label: &str,
        contents: &[u8],
    ) -> &Buffer {
        Self::get_buffer_internal(
            device,
            queue,
            (
                label,
                contents,
                BufferUsages::VERTEX | BufferUsages::COPY_DST,
            ),
            &mut self.vertex_buffers,
            (&mut self.allocations, &mut self.reuses),
            self.current_frame,
        )
    }

    // The joint `acquire_vertex_and_index_buffers_with_belt` accessor writes into
    // `vertex_buffers` and `index_buffers` simultaneously via split borrows;
    // uniform data goes through `UniformPool` instead of this pool.

    /// Internal: Get or create a buffer from a specific pool.
    ///
    /// `current_frame` is the recency-clock value stamped onto the acquired
    /// entry (taken by value, so the split-borrow accessor can hand it to both
    /// calls without an extra borrow).
    #[cfg(all(test, feature = "testing"))]
    fn get_buffer_internal<'a>(
        device: &Device,
        queue: &wgpu::Queue,
        payload: (&str, &[u8], BufferUsages),
        pool: &'a mut KindPool,
        counters: (&mut usize, &mut usize),
        current_frame: u64,
    ) -> &'a Buffer {
        let (label, contents, usage) = payload;
        let (allocations, reuses) = counters;
        debug_assert!(
            contents.len().is_multiple_of(4),
            "pooled buffer payload length {} must be 4-byte aligned (wgpu COPY_BUFFER_ALIGNMENT)",
            contents.len()
        );

        let capacity = bucket_capacity(contents.len());
        let bucket = &mut pool.buckets[bucket_index(capacity)];

        if bucket.next_free < bucket.entries.len() {
            let index = bucket.next_free;
            bucket.next_free += 1;
            let entry = &mut bucket.entries[index];
            entry.last_used_frame = current_frame;
            *reuses += 1;
            queue.write_buffer(&entry.buffer, 0, contents);
            return &bucket.entries[index].buffer;
        }

        // No free buffer in this bucket — allocate one at the bucket capacity.
        *allocations += 1;
        let buffer = device.create_buffer(&BufferDescriptor {
            label: Some(label),
            size: capacity as u64,
            usage,
            mapped_at_creation: false,
        });
        queue.write_buffer(&buffer, 0, contents);

        let index = bucket.entries.len();
        bucket.entries.push(PooledBuffer {
            buffer,
            capacity,
            last_used_frame: current_frame,
        });
        bucket.next_free = bucket.entries.len();
        pool.total_capacity += capacity;

        &bucket.entries[index].buffer
    }

    /// Reset pool for next pass/frame and recall submitted `StagingBelt` chunks.
    pub(crate) fn reset(&mut self) {
        self.vertex_buffers.reset();
        self.index_buffers.reset();
        self.staging_belt.recall();
        self.needs_recall_before_write = true;
    }

    /// Drop least-recently-used free buffers until total capacity <= `budget_bytes`,
    /// then advance the recency clock for the next frame.
    pub(crate) fn evict_over_budget(&mut self, budget_bytes: usize) {
        if budget_bytes == 0 {
            self.staging_belt.recall();
            self.staging_belt =
                wgpu::util::StagingBelt::new((*self.device).clone(), STAGING_BELT_CHUNK_BYTES);
            self.needs_recall_before_write = false;
        }
        if self.total_capacity_bytes() > budget_bytes {
            // Sort each bucket's free tail (`entries[next_free..]`) by descending
            // `last_used_frame` so the oldest free entry sits at `last()` for O(1) pops.
            for pool in [&mut self.vertex_buffers, &mut self.index_buffers] {
                for bucket in &mut pool.buckets {
                    if bucket.entries.len() > bucket.next_free + 1 {
                        bucket.entries[bucket.next_free..]
                            .sort_unstable_by_key(|e| std::cmp::Reverse(e.last_used_frame));
                    }
                }
            }
            while self.total_capacity_bytes() > budget_bytes {
                let mut oldest: Option<(BufferKind, usize, u64)> = None;
                for (kind, pool) in [
                    (BufferKind::Vertex, &self.vertex_buffers),
                    (BufferKind::Index, &self.index_buffers),
                ] {
                    for (b_idx, bucket) in pool.buckets.iter().enumerate() {
                        if bucket.entries.len() > bucket.next_free
                            && let Some(entry) = bucket.entries.last()
                            && oldest.is_none_or(|(_, _, frame)| entry.last_used_frame < frame)
                        {
                            oldest = Some((kind, b_idx, entry.last_used_frame));
                        }
                    }
                }

                match oldest {
                    Some((BufferKind::Vertex, b_idx, _)) => {
                        if let Some(removed) = self.vertex_buffers.buckets[b_idx].entries.pop() {
                            self.vertex_buffers.total_capacity -= removed.capacity;
                        }
                    }
                    Some((BufferKind::Index, b_idx, _)) => {
                        if let Some(removed) = self.index_buffers.buckets[b_idx].entries.pop() {
                            self.index_buffers.total_capacity -= removed.capacity;
                        }
                    }
                    None => break,
                }
            }
        }

        if budget_bytes == 0 {
            for pool in [&mut self.vertex_buffers, &mut self.index_buffers] {
                for bucket in &mut pool.buckets {
                    if bucket.entries.is_empty() {
                        bucket.entries.shrink_to_fit();
                    }
                }
            }
        }

        self.current_frame += 1;
    }

    /// Total byte capacity held across vertex and index pools (live + free).
    pub(crate) fn total_capacity_bytes(&self) -> usize {
        self.vertex_buffers.total_capacity + self.index_buffers.total_capacity
    }

    /// Get reuse rate (0.0 to 1.0)
    ///
    /// 1.0 = 100% reuse (perfect)
    /// 0.0 = 0% reuse (all allocations)
    pub(crate) fn reuse_rate(&self) -> f32 {
        let total = self.allocations + self.reuses;
        if total == 0 {
            0.0
        } else {
            self.reuses as f32 / total as f32
        }
    }

    /// Get statistics for the painter's per-frame log line.
    pub(crate) fn stats(&self) -> BufferPoolStats {
        BufferPoolStats {
            reuse_rate: self.reuse_rate(),
        }
    }
}

/// Which sub-pool an entry lives in — used by eviction to remove from the right Vec.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BufferKind {
    Vertex,
    Index,
}

/// Buffer pool statistics surfaced to the painter's per-frame log.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BufferPoolStats {
    /// Reuse rate (0.0 to 1.0)
    pub reuse_rate: f32,
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;

    fn noop_device_and_queue() -> (Arc<Device>, wgpu::Queue) {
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
        (Arc::new(device), queue)
    }

    #[test]
    fn evict_over_budget_zero_resets_recall_flag_and_shrinks_empty_buckets() {
        let (device, queue) = noop_device_and_queue();
        let mut pool = BufferPool::new(Arc::clone(&device));
        let _ = pool.acquire_vertex_buffer(&device, &queue, "v0", &[0u8; 256]);
        let _ = pool.acquire_vertex_buffer(&device, &queue, "v1", &[0u8; 256]);
        pool.reset();
        assert!(pool.needs_recall_before_write);
        assert!(pool.total_capacity_bytes() >= 512);

        pool.evict_over_budget(0);
        assert_eq!(pool.total_capacity_bytes(), 0);
        assert!(
            !pool.needs_recall_before_write,
            "fresh StagingBelt after budget=0 eviction does not need recall before write"
        );
        assert!(
            pool.vertex_buffers
                .buckets
                .iter()
                .all(|b| b.entries.capacity() == 0),
            "empty buckets must shrink to zero capacity on zero-budget eviction"
        );
    }
}
