//! Reusable per-frame uniform-buffer pool for the filter/composite passes.
//!
//! Every GPU filter pass (gamma, blur, morphology, color_matrix, mode,
//! advanced_blend) needs a small `#[repr(C)]` uniform block bound at group 0.
//! Creating a `wgpu::Buffer` per pass would cost one driver allocation and
//! tracking object per pass, per frame, for a 16–80 byte payload, so this pool
//! hands out **reusable** buffers instead, the same persistent-uniform pattern
//! as the painter's viewport uniform.
//!
//! ## The write-after-read hazard this design avoids
//!
//! `queue.write_buffer` writes are applied at submit time, *before* the command
//! buffer executes.  If two passes in the **same submit** referenced one reused
//! buffer that was `write_buffer`-rewritten between them, both would read the
//! last write — silently wrong output.  The engine submits per pass-group
//! (clear / each backdrop-filter flush / final render are separate submits), but
//! a single submit (the final render) can hold many filter passes, and the
//! backdrop-flush submits run earlier in the *same frame*.
//!
//! So the pool hands out a **distinct buffer per `alloc` call within a frame**
//! (the cursor only rewinds on [`UniformPool::reset_frame`], called once
//! per frame after the final submit).  No buffer is reused within a frame →
//! no within-frame `write_buffer` collapse.  Across frames the same buffers are
//! rewritten — the standard, wgpu-synchronised "update a persistent uniform each
//! frame" pattern (the next frame's write is queued after the previous frame's
//! submit, so the GPU read completes first).
//!
//! [`UniformPool::reset_frame`] therefore belongs at the **once-per-frame** seam
//! (`WgpuPainter::end_frame_maintenance`), **not** the per-`render` buffer-pool
//! reset — a per-`render` rewind would alias a backdrop-flush buffer with a
//! final-render buffer in the same frame.

use rustc_hash::FxHashMap;
use std::sync::Arc;

/// One size class: reusable buffers all exactly `size` bytes, handed out in
/// order and rewound by [`UniformPool::reset_frame`].
#[derive(Default)]
struct Bucket {
    buffers: Vec<wgpu::Buffer>,
    /// Index of the next buffer to hand out this frame.
    next: usize,
}

/// Pool of reusable `UNIFORM | COPY_DST` buffers, bucketed by exact byte size.
///
/// Bucketing by exact size keeps every buffer's length equal to its uniform
/// block's size, so a whole-buffer binding (`BufferBinding { offset: 0, size:
/// None }`) still satisfies the generated layout's `min_binding_size` — no
/// dynamic offsets, no 256-byte alignment math.
pub(crate) struct UniformPool {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    buckets: FxHashMap<u64, Bucket>,
    /// Cumulative count of buffers ever created — plateaus once a repeating
    /// workload's buffers are all reused.  Nothing reads it: no test pins reuse.
    total_created: u64,
}

impl UniformPool {
    /// Create an empty pool.  Buffers are allocated lazily on first [`alloc`].
    ///
    /// [`alloc`]: Self::alloc
    pub(crate) fn new(device: Arc<wgpu::Device>, queue: Arc<wgpu::Queue>) -> Self {
        Self {
            device,
            queue,
            buckets: FxHashMap::default(),
            total_created: 0,
        }
    }

    /// Write `data` into a reusable uniform buffer and return it for binding.
    ///
    /// Returns a buffer distinct from every other live `alloc` this frame, so
    /// callers may bind several uniforms in one submit without aliasing.  The
    /// returned borrow ends once the bind group is built, freeing the pool for
    /// the next `alloc`.
    pub(crate) fn alloc(&mut self, data: &[u8]) -> &wgpu::Buffer {
        self.alloc_padded(data, data.len() as u64)
    }

    /// Like [`Self::alloc`], but allocates a buffer of `total_size` bytes and
    /// writes only `data` at offset 0. Avoids zero-initializing tail padding
    /// when shaders bound their reads by an explicit element count.
    pub(crate) fn alloc_padded(&mut self, data: &[u8], total_size: u64) -> &wgpu::Buffer {
        debug_assert!(data.len() as u64 <= total_size);
        let size = total_size;
        // Split the borrow into disjoint fields: `device`/`total_created` are held
        // while `buckets` is borrowed mutably by `entry`. Buckets are keyed by
        // exact size, so different filter types that share a size (blur+mode at
        // 32 B, color_matrix+advanced_blend at 80 B) share a bucket — still safe,
        // because the cursor advances per `alloc` regardless of caller, so every
        // live uniform this frame gets a distinct buffer.
        let device = &self.device;
        let total_created = &mut self.total_created;
        let bucket = self.buckets.entry(size).or_default();

        if bucket.next == bucket.buffers.len() {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Pooled Uniform Buffer"),
                size,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            bucket.buffers.push(buffer);
            *total_created += 1;
        }

        let index = bucket.next;
        bucket.next += 1;
        if !data.is_empty() {
            self.queue.write_buffer(&bucket.buffers[index], 0, data);
        }
        &bucket.buffers[index]
    }

    /// Rewind every size class so the next frame reuses the same buffers.
    ///
    /// Call EXACTLY ONCE per frame, after the final submit — never between
    /// passes or per `WgpuPainter::render` (see the module docs for the
    /// within-frame aliasing hazard that would cause).
    pub(crate) fn reset_frame(&mut self) {
        const MAX_RETAINED_PER_BUCKET: usize = 64;
        for bucket in self.buckets.values_mut() {
            let keep = MAX_RETAINED_PER_BUCKET.max(bucket.next);
            bucket.next = 0;
            if bucket.buffers.len() > keep {
                bucket.buffers.truncate(keep);
            }
        }
    }
}
