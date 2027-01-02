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
//! # Memory
//!
//! The pool is a transient holder of the memory ledger (ADR-0461): its
//! buffers' capacity is charged, and the ledger's one order drops
//! least-recently-used **free** buffers, so a transient spike (one huge
//! frame) does not pin VRAM forever. Dropping a `wgpu::Buffer` only schedules
//! the GPU free once outstanding submissions finish (wgpu ref-counts the
//! resource), so eviction never frees memory the in-flight frame still reads.
//!
//! # Reset vs eviction
//!
//! [`BufferPool::reset`] runs at `FramePainter::finish_frame`, after submission or
//! encoder discard. Every encoded flush in that frame keeps separate buffers,
//! including multiple flushes recorded before one submission. Later frames reuse
//! buffers through ordered queue writes. Eviction is the ledger's pass.

use std::{num::NonZeroU64, sync::Arc};
use wgpu::{Buffer, BufferDescriptor, BufferUsages, Device};

use flui_foundation::MemoryHolderKind;

use crate::resources::memory::{
    DrawTick, DroppedBytes, EvictionResult, HolderReport, MemoryClass, MemoryHolder,
};

/// Floor for bucket capacity. Requests below this round up to it, so tiny
/// uniform-sized payloads don't each spawn their own bucket.
const MIN_BUCKET_BYTES: usize = 256;

/// Chunk size for [`wgpu::util::StagingBelt`] sub-allocations (64 KiB).
const STAGING_BELT_CHUNK_BYTES: wgpu::BufferAddress = 64 * 1024;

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
    /// The draw that last acquired it: drives LRU eviction.
    last_used: DrawTick,
}

/// Number of power-of-two capacity buckets: `256 B` (`2^8`) through `4 GiB` (`2^32`).
const NUM_BUCKETS: usize = 25;

#[inline]
fn bucket_index(capacity: usize) -> usize {
    (capacity.trailing_zeros().saturating_sub(8) as usize).min(NUM_BUCKETS - 1)
}

/// The buffers of one capacity. A frame takes them from the front, and a draw
/// that begins while a frame still holds some stamps those as its own, so an
/// entry was never used later than the one before it and the last free entry
/// is the least recently used one.
#[derive(Default)]
struct SizeBucket {
    entries: Vec<PooledBuffer>,
    /// Cursor of the first free buffer in `entries`: `0..next_free` are in use
    /// this frame, `next_free..entries.len()` are free for O(1) reuse.
    next_free: usize,
}

impl SizeBucket {
    /// The draw that last used the bucket's least recently used free buffer.
    fn oldest_free(&self) -> Option<DrawTick> {
        self.entries[self.next_free..]
            .last()
            .map(|entry| entry.last_used)
    }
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

    /// Counts the buffers a frame has not given back as used by the draw
    /// `now`, which begins: a frame that ended without [`Self::reset`] leaves
    /// them taken.
    fn begin_draw(&mut self, now: DrawTick) {
        for bucket in &mut self.buckets {
            for taken in &mut bucket.entries[..bucket.next_free] {
                taken.last_used = now;
            }
        }
    }

    /// A buffer of at least `size` bytes that no draw of this frame uses, and
    /// whether it was made for this call.
    fn take(
        &mut self,
        device: &Device,
        label: &str,
        usage: BufferUsages,
        size: usize,
        now: DrawTick,
    ) -> (&Buffer, bool) {
        let capacity = bucket_capacity(size);
        let bucket = &mut self.buckets[bucket_index(capacity)];
        let index = bucket.next_free;
        bucket.next_free += 1;
        let made = index == bucket.entries.len();
        if made {
            bucket.entries.push(PooledBuffer {
                buffer: device.create_buffer(&BufferDescriptor {
                    label: Some(label),
                    size: capacity as u64,
                    usage,
                    mapped_at_creation: false,
                }),
                capacity,
                last_used: now,
            });
            self.total_capacity += capacity;
        } else {
            bucket.entries[index].last_used = now;
        }
        debug_assert!(
            index == 0 || bucket.entries[index - 1].last_used == now,
            "BUG: a buffer still taken when a draw begins is stamped with that draw"
        );
        (&bucket.entries[index].buffer, made)
    }

    /// The bucket whose least recently used free buffer is the oldest of the
    /// kind's, and the draw that last used that buffer.
    fn oldest_free(&self) -> Option<(usize, DrawTick)> {
        self.buckets
            .iter()
            .enumerate()
            .filter_map(|(index, bucket)| Some((index, bucket.oldest_free()?)))
            .min_by_key(|&(_, used)| used)
    }

    /// Drops the least recently used free buffer of `bucket` and answers its
    /// capacity.
    fn drop_oldest_free(&mut self, bucket: usize) -> usize {
        let bucket = &mut self.buckets[bucket];
        if bucket.next_free == bucket.entries.len() {
            return 0;
        }
        let dropped = bucket.entries.pop().map_or(0, |entry| entry.capacity);
        self.total_capacity -= dropped;
        dropped
    }
}

/// GPU buffer pool for efficient buffer reuse.
///
/// Maintains separate O(1) power-of-two bucketed pools for vertex and index
/// buffers; the ledger's one order evicts free buffers LRU-first.
pub(crate) struct BufferPool {
    device: Arc<Device>,
    staging_belt: wgpu::util::StagingBelt,
    needs_recall_before_write: bool,
    vertex_buffers: KindPool,
    index_buffers: KindPool,

    // Statistics
    allocations: usize,
    reuses: usize,
    /// Bytes written to pooled buffers since the last call to
    /// [`Self::take_uploaded_bytes`], reported as part of
    /// `GpuWork::uploaded_bytes` (ADR-0466 §3).
    uploaded_bytes: u64,

    /// The draw the pool serves: each acquire stamps its entry with it, and
    /// eviction drops the oldest first.
    now: DrawTick,
    /// The buffers evicted since the last report, which work already
    /// submitted may still read.
    dropped: DroppedBytes,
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
            uploaded_bytes: 0,
            now: DrawTick::default(),
            dropped: DroppedBytes::default(),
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
        Self::acquire_through_belt(
            device,
            encoder,
            &mut self.staging_belt,
            (
                label,
                contents,
                BufferUsages::VERTEX | BufferUsages::COPY_DST,
            ),
            &mut self.vertex_buffers,
            (
                &mut self.allocations,
                &mut self.reuses,
                &mut self.uploaded_bytes,
            ),
            self.now,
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
        let now = self.now;
        let vertex_buf = Self::acquire_through_belt(
            device,
            encoder,
            &mut self.staging_belt,
            (
                vertex_label,
                vertex_contents,
                BufferUsages::VERTEX | BufferUsages::COPY_DST,
            ),
            &mut self.vertex_buffers,
            (
                &mut self.allocations,
                &mut self.reuses,
                &mut self.uploaded_bytes,
            ),
            now,
        );
        let index_buf = Self::acquire_through_belt(
            device,
            encoder,
            &mut self.staging_belt,
            (
                index_label,
                index_contents,
                BufferUsages::INDEX | BufferUsages::COPY_DST,
            ),
            &mut self.index_buffers,
            (
                &mut self.allocations,
                &mut self.reuses,
                &mut self.uploaded_bytes,
            ),
            now,
        );
        (vertex_buf, index_buf)
    }

    /// Unmaps active `StagingBelt` chunks before `encoder` is submitted to the queue.
    pub(crate) fn finish_belt(&mut self) {
        self.staging_belt.finish();
    }

    /// Bytes written to pooled buffers since the last call, reported as part of
    /// `GpuWork::uploaded_bytes` (ADR-0466 §3).
    pub(crate) fn take_uploaded_bytes(&mut self) -> u64 {
        std::mem::take(&mut self.uploaded_bytes)
    }

    fn acquire_through_belt<'a>(
        device: &Device,
        encoder: &mut wgpu::CommandEncoder,
        staging_belt: &mut wgpu::util::StagingBelt,
        payload: (&str, &[u8], BufferUsages),
        pool: &'a mut KindPool,
        counters: (&mut usize, &mut usize, &mut u64),
        now: DrawTick,
    ) -> &'a Buffer {
        let (label, contents, usage) = payload;
        let (allocations, reuses, uploaded_bytes) = counters;
        debug_assert!(
            contents.len().is_multiple_of(4),
            "pooled buffer payload length {} must be 4-byte aligned (wgpu COPY_BUFFER_ALIGNMENT)",
            contents.len()
        );

        let (target_buffer, made) = pool.take(device, label, usage, contents.len(), now);
        *(if made { allocations } else { reuses }) += 1;
        if let Some(size) = NonZeroU64::new(contents.len() as u64) {
            staging_belt
                .write_buffer(encoder, target_buffer, 0, size)
                .copy_from_slice(contents);
            *uploaded_bytes = uploaded_bytes.saturating_add(size.get());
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
        Self::acquire_through_queue(
            device,
            queue,
            (
                label,
                contents,
                BufferUsages::VERTEX | BufferUsages::COPY_DST,
            ),
            &mut self.vertex_buffers,
            (&mut self.allocations, &mut self.reuses),
            self.now,
        )
    }

    // The joint `acquire_vertex_and_index_buffers_with_belt` accessor writes into
    // `vertex_buffers` and `index_buffers` simultaneously via split borrows;
    // uniform data goes through `UniformPool` instead of this pool.

    /// Internal: Get or create a buffer from a specific pool.
    ///
    /// `now` is the recency-clock value stamped onto the acquired
    /// entry (taken by value, so the split-borrow accessor can hand it to both
    /// calls without an extra borrow).
    #[cfg(all(test, feature = "testing"))]
    fn acquire_through_queue<'a>(
        device: &Device,
        queue: &wgpu::Queue,
        payload: (&str, &[u8], BufferUsages),
        pool: &'a mut KindPool,
        counters: (&mut usize, &mut usize),
        now: DrawTick,
    ) -> &'a Buffer {
        let (label, contents, usage) = payload;
        let (allocations, reuses) = counters;
        debug_assert!(
            contents.len().is_multiple_of(4),
            "pooled buffer payload length {} must be 4-byte aligned (wgpu COPY_BUFFER_ALIGNMENT)",
            contents.len()
        );

        let (buffer, made) = pool.take(device, label, usage, contents.len(), now);
        *(if made { allocations } else { reuses }) += 1;
        queue.write_buffer(buffer, 0, contents);
        buffer
    }

    /// Reset pool for next pass/frame and recall submitted `StagingBelt` chunks.
    pub(crate) fn reset(&mut self) {
        self.vertex_buffers.reset();
        self.index_buffers.reset();
        self.staging_belt.recall();
        self.needs_recall_before_write = true;
    }

    /// The kind and bucket of the least recently used free buffer, and the
    /// draw that last used it. Looks at one buffer of each bucket.
    fn oldest_free(&self) -> Option<(BufferKind, usize, DrawTick)> {
        [
            (BufferKind::Vertex, &self.vertex_buffers),
            (BufferKind::Index, &self.index_buffers),
        ]
        .into_iter()
        .filter_map(|(kind, pool)| {
            let (bucket, used) = pool.oldest_free()?;
            Some((kind, bucket, used))
        })
        .min_by_key(|&(_, _, used)| used)
    }

    /// Drops least-recently-used free buffers last used before `before`
    /// until `need` bytes are gone; answers the bytes dropped.
    fn evict(&mut self, before: DrawTick, need: u64) -> u64 {
        let mut freed = 0u64;
        while freed < need
            && let Some((kind, bucket, used)) = self.oldest_free()
            && used < before
        {
            let pool = match kind {
                BufferKind::Vertex => &mut self.vertex_buffers,
                BufferKind::Index => &mut self.index_buffers,
            };
            let bytes = pool.drop_oldest_free(bucket) as u64;
            freed = freed.saturating_add(bytes);
            self.dropped.add(MemoryClass::Transient, bytes);
        }
        if self.total_capacity_bytes() == 0 {
            // Nothing is left to stage for: a fresh belt holds no chunk.
            self.staging_belt.recall();
            self.staging_belt =
                wgpu::util::StagingBelt::new((*self.device).clone(), STAGING_BELT_CHUNK_BYTES);
            self.needs_recall_before_write = false;
            for pool in [&mut self.vertex_buffers, &mut self.index_buffers] {
                for bucket in &mut pool.buckets {
                    if bucket.entries.is_empty() {
                        bucket.entries.shrink_to_fit();
                    }
                }
            }
        }
        freed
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

impl MemoryHolder for BufferPool {
    fn report(&mut self, report: &mut HolderReport<'_>) {
        let bytes = self.total_capacity_bytes() as u64;
        report.held(MemoryHolderKind::Buffers, MemoryClass::Transient, bytes);
        report.dropped(MemoryHolderKind::Buffers, &mut self.dropped);
    }

    fn begin_draw(&mut self, now: DrawTick) {
        self.now = now;
        self.vertex_buffers.begin_draw(now);
        self.index_buffers.begin_draw(now);
    }

    fn oldest(&self, class: MemoryClass, now: DrawTick) -> Option<DrawTick> {
        if class != MemoryClass::Transient {
            return None;
        }
        self.oldest_free()
            .map(|(_, _, tick)| tick)
            .filter(|tick| *tick < now)
    }

    fn evict_oldest(&mut self, class: MemoryClass, before: DrawTick, need: u64) -> EvictionResult {
        if class != MemoryClass::Transient {
            return EvictionResult::default();
        }
        EvictionResult {
            bytes: self.evict(before, need),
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
    use crate::{device::domain::SubmissionSerial, resources::memory::MemoryLedger};

    #[test]
    fn evicting_every_buffer_resets_recall_flag_and_shrinks_empty_buckets() {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let mut pool = BufferPool::new(Arc::clone(&device));
        let ledger = &mut MemoryLedger::default();
        let _ = pool.acquire_vertex_buffer(&device, &queue, "v0", &[0u8; 256]);
        let _ = pool.acquire_vertex_buffer(&device, &queue, "v1", &[0u8; 256]);
        pool.reset();
        assert!(pool.needs_recall_before_write);
        assert!(pool.total_capacity_bytes() >= 512);
        assert_eq!(
            ledger.measure(&mut [&mut pool]).transient,
            pool.total_capacity_bytes() as u64
        );

        ledger.advance_tick();
        let eviction_result = pool.evict_oldest(MemoryClass::Transient, ledger.tick(), u64::MAX);
        assert_eq!(eviction_result.bytes, 512);
        assert_eq!(pool.total_capacity_bytes(), 0);
        ledger.sweep(SubmissionSerial::default(), SubmissionSerial::default());
        assert_eq!(ledger.measure(&mut [&mut pool]).transient, 0);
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

    /// Eviction takes the least recently used free buffer of every kind and
    /// size, and never one a draw of the open frame took.
    #[test]
    fn eviction_takes_the_least_recently_used_free_buffer_first() {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let mut pool = BufferPool::new(Arc::clone(&device));
        // The bytes each draw takes; a buffer's bucket is its size here.
        let draws: [&[usize]; 4] = [&[256, 256, 1024], &[256, 512], &[256, 1024], &[256]];
        for (tick, sizes) in (1_u64..).zip(draws) {
            pool.reset();
            pool.begin_draw(DrawTick::from_count(tick));
            for &size in sizes {
                let _ = pool.acquire_vertex_buffer(&device, &queue, "v", &vec![0; size]);
            }
        }

        // Last used: 256 at 4 (in use) and 1, 512 at 2, 1024 at 3.
        let now = DrawTick::from_count(5);
        let evicted: Vec<_> = std::iter::from_fn(|| {
            let used = pool.oldest(MemoryClass::Transient, now)?;
            Some((used.count(), pool.evict(now, 1)))
        })
        .take(8)
        .collect();
        assert_eq!(evicted, [(1, 256), (2, 512), (3, 1024)]);
        assert_eq!(pool.total_capacity_bytes(), 256, "the open frame's buffer");
    }

    /// A frame that never gave its buffers back, as one that failed, does not
    /// hide an older free buffer from eviction once the next frame does.
    #[test]
    fn a_frame_left_open_keeps_the_eviction_order() {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let mut pool = BufferPool::new(Arc::clone(&device));
        let take = |pool: &mut BufferPool, tick, count| {
            pool.begin_draw(DrawTick::from_count(tick));
            for _ in 0..count {
                let _ = pool.acquire_vertex_buffer(&device, &queue, "v", &[0; 256]);
            }
        };
        take(&mut pool, 1, 2);
        take(&mut pool, 2, 1);
        pool.reset();
        take(&mut pool, 3, 1);
        pool.reset();

        let now = DrawTick::from_count(3);
        assert_eq!(
            pool.oldest(MemoryClass::Transient, now),
            Some(DrawTick::from_count(2))
        );
        assert_eq!(pool.evict(now, u64::MAX), 512, "the two the last draw left");
        assert_eq!(pool.total_capacity_bytes(), 256);
    }
}
