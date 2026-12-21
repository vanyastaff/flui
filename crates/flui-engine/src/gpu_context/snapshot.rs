//! Standalone non-blocking GPU readback of a slot's retained working image
//! (ADR-0472 §2, §3).

use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

use flui_foundation::{FrameStamp, geometry::DeviceRect};

use crate::{
    device::domain::DeviceDomain,
    executor::{
        MAX_SNAPSHOT_BYTES, SNAPSHOT_MAP_DEADLINE, SlotId, SnapshotAnswer, SnapshotOutcome,
        SnapshotPixels, SnapshotRefusal, SnapshotTicket, SnapshotWaker, unpack_mapped_rows,
    },
};

const MAP_PENDING: u8 = 0;
const MAP_OK: u8 = 1;
const MAP_ERR: u8 = 2;

/// One in-flight snapshot staging buffer copy awaiting non-blocking
/// `map_async` completion (ADR-0472 §3).
///
/// The staging buffer is owned exclusively by this request and is dropped when
/// the map completes, times out, loses the device, or its slot detaches. It is
/// never returned to any pool, so a callback dropped by wgpu during
/// `Surface::configure` cannot leak a mapped buffer into later frames.
pub(super) struct PendingSnapshot {
    slot: SlotId,
    ticket: SnapshotTicket,
    domain: Arc<DeviceDomain>,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
    unpadded_bytes_per_row: usize,
    padded_bytes_per_row: usize,
    frame: FrameStamp,
    buffer: wgpu::Buffer,
    state: Arc<AtomicU8>,
    submitted_at: web_time::Instant,
}

impl PendingSnapshot {
    pub(super) const fn slot(&self) -> SlotId {
        self.slot
    }

    /// Starts a standalone texture-to-buffer copy of `texture` (clipped to
    /// `region` when `Some`) on `domain` and calls `map_async` without
    /// blocking.
    ///
    /// When `drop_callback` is `true` (test hook), skips calling `map_async`
    /// so the staging buffer remains pending until [`SNAPSHOT_MAP_DEADLINE`]
    /// elapses, simulating wgpu dropping the map callback during
    /// `Surface::configure`.
    #[expect(
        clippy::too_many_arguments,
        reason = "one-shot snapshot submission parameters for a single texture copy"
    )]
    pub(super) fn start(
        slot: SlotId,
        ticket: SnapshotTicket,
        domain: &Arc<DeviceDomain>,
        texture: &wgpu::Texture,
        format: wgpu::TextureFormat,
        tex_size: (u32, u32),
        frame: FrameStamp,
        region: Option<DeviceRect>,
        now: web_time::Instant,
        wake: SnapshotWaker,
        drop_callback: bool,
    ) -> Result<Self, SnapshotRefusal> {
        let (copy_x, copy_y, copy_w, copy_h) = clip_region(tex_size, region)?;
        let bpp = format
            .block_copy_size(None)
            .ok_or(SnapshotRefusal::NoImage)?;
        let unpadded_bytes_per_row = copy_w.checked_mul(bpp).ok_or(SnapshotRefusal::TooLarge)?;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bytes_per_row = unpadded_bytes_per_row
            .checked_add(align - 1)
            .map(|n| (n / align) * align)
            .ok_or(SnapshotRefusal::TooLarge)?;
        let buffer_size = u64::from(padded_bytes_per_row)
            .checked_mul(u64::from(copy_h))
            .ok_or(SnapshotRefusal::TooLarge)?;
        if buffer_size > MAX_SNAPSHOT_BYTES {
            return Err(SnapshotRefusal::TooLarge);
        }

        let buffer = domain.device().create_buffer(&wgpu::BufferDescriptor {
            label: Some("FLUI Window Snapshot Staging"),
            size: buffer_size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let mut encoder = domain
            .device()
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("FLUI Window Snapshot Copy"),
            });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: copy_x,
                    y: copy_y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bytes_per_row),
                    rows_per_image: Some(copy_h),
                },
            },
            wgpu::Extent3d {
                width: copy_w,
                height: copy_h,
                depth_or_array_layers: 1,
            },
        );
        domain.queue().submit([encoder.finish()]);

        let state = Arc::new(AtomicU8::new(MAP_PENDING));
        if !drop_callback {
            let map_state = Arc::clone(&state);
            buffer
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |result| {
                    map_state.store(
                        if result.is_ok() { MAP_OK } else { MAP_ERR },
                        Ordering::Release,
                    );
                    wake.wake();
                });
        }

        Ok(Self {
            slot,
            ticket,
            domain: Arc::clone(domain),
            format,
            width: copy_w,
            height: copy_h,
            unpadded_bytes_per_row: unpadded_bytes_per_row as usize,
            padded_bytes_per_row: padded_bytes_per_row as usize,
            frame,
            buffer,
            state,
            submitted_at: now,
        })
    }
}

/// Polls all pending snapshot maps on `domain` without blocking, writing
/// completed or timed-out answers into `into` and returning whether any maps
/// remain pending (ADR-0472 §3).
pub(super) fn poll_pending(
    pending: &mut Vec<PendingSnapshot>,
    current_domain: &Arc<DeviceDomain>,
    device_lost: bool,
    now: web_time::Instant,
    into: &mut Vec<(SlotId, SnapshotOutcome)>,
) -> bool {
    if pending.is_empty() {
        return false;
    }
    if device_lost {
        for item in pending.drain(..) {
            into.push((
                item.slot,
                SnapshotOutcome {
                    ticket: item.ticket,
                    answer: SnapshotAnswer::Refused(SnapshotRefusal::DeviceLost),
                },
            ));
        }
        return false;
    }

    // Non-blocking poll drives map_async callbacks on native and WebGPU alike.
    let _ = current_domain.device().poll(wgpu::PollType::Poll);

    let mut remaining = Vec::with_capacity(pending.len());
    for item in pending.drain(..) {
        if !Arc::ptr_eq(&item.domain, current_domain) || item.domain.is_lost() {
            into.push((
                item.slot,
                SnapshotOutcome {
                    ticket: item.ticket,
                    answer: SnapshotAnswer::Refused(SnapshotRefusal::DeviceLost),
                },
            ));
            continue;
        }
        match item.state.load(Ordering::Acquire) {
            MAP_OK => {
                let outcome = match item.buffer.slice(..).get_mapped_range() {
                    Ok(view) => {
                        let bytes = unpack_mapped_rows(
                            &view,
                            item.height,
                            item.unpadded_bytes_per_row,
                            item.padded_bytes_per_row,
                        );
                        drop(view);
                        item.buffer.unmap();
                        SnapshotAnswer::Pixels(SnapshotPixels::new(
                            item.format,
                            item.width,
                            item.height,
                            bytes,
                            item.frame,
                        ))
                    }
                    Err(_) => SnapshotAnswer::Refused(SnapshotRefusal::DeviceLost),
                };
                into.push((
                    item.slot,
                    SnapshotOutcome {
                        ticket: item.ticket,
                        answer: outcome,
                    },
                ));
            }
            MAP_ERR => {
                into.push((
                    item.slot,
                    SnapshotOutcome {
                        ticket: item.ticket,
                        answer: SnapshotAnswer::Refused(SnapshotRefusal::DeviceLost),
                    },
                ));
            }
            _ if now.saturating_duration_since(item.submitted_at) >= SNAPSHOT_MAP_DEADLINE => {
                // Drop the staging buffer without unmapping or returning it to
                // any pool: covers a callback wgpu dropped during configure.
                into.push((
                    item.slot,
                    SnapshotOutcome {
                        ticket: item.ticket,
                        answer: SnapshotAnswer::Refused(SnapshotRefusal::TimedOut),
                    },
                ));
            }
            _ => remaining.push(item),
        }
    }
    *pending = remaining;
    !pending.is_empty()
}

/// Clips `region` to `(0, 0, tex_w, tex_h)` in device pixels.
fn clip_region(
    (tex_w, tex_h): (u32, u32),
    region: Option<DeviceRect>,
) -> Result<(u32, u32, u32, u32), SnapshotRefusal> {
    if tex_w == 0 || tex_h == 0 {
        return Err(SnapshotRefusal::NoImage);
    }
    let Some(rect) = region else {
        return Ok((0, 0, tex_w, tex_h));
    };
    let max_x = i64::from(tex_w);
    let max_y = i64::from(tex_h);
    let left = i64::from(rect.left()).clamp(0, max_x);
    let top = i64::from(rect.top()).clamp(0, max_y);
    let right = i64::from(rect.right()).clamp(0, max_x);
    let bottom = i64::from(rect.bottom()).clamp(0, max_y);
    let width = right.saturating_sub(left);
    let height = bottom.saturating_sub(top);
    if width <= 0 || height <= 0 {
        return Err(SnapshotRefusal::NoImage);
    }
    let x = u32::try_from(left).map_err(|_| SnapshotRefusal::NoImage)?;
    let y = u32::try_from(top).map_err(|_| SnapshotRefusal::NoImage)?;
    let w = u32::try_from(width).map_err(|_| SnapshotRefusal::TooLarge)?;
    let h = u32::try_from(height).map_err(|_| SnapshotRefusal::TooLarge)?;
    Ok((x, y, w, h))
}
