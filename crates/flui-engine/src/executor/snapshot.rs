//! Ticketed window snapshots of a slot's retained image (ADR-0472).
//!
//! Each snapshot request travels on the slot's bounded lifecycle queue under a
//! [`SnapshotTicket`] minted by the window's owner. The executor copies the
//! slot's retained image in a standalone submission, maps the staging buffer
//! without blocking, and writes each answer into the slot's separate four-place
//! [`SnapshotAnswers`] record beside its frame settlement ring.

use std::{collections::VecDeque, fmt, num::NonZeroU64, sync::Arc, time::Duration};

use flui_foundation::{FrameStamp, panic::FirstPanic};

/// Maximum number of snapshot requests pending at once per window, and the
/// capacity of a slot's snapshot answer record (ADR-0472 §1).
pub const MAX_PENDING_SNAPSHOTS: usize = 4;

/// Maximum staging buffer size in bytes for one snapshot copy: 64 MiB
/// (ADR-0472 §2). A request whose staging copy exceeds this is refused
/// [`SnapshotRefusal::TooLarge`].
pub const MAX_SNAPSHOT_BYTES: u64 = 64 * 1024 * 1024;

/// How long a submitted snapshot map may remain pending before the executor
/// answers [`SnapshotRefusal::TimedOut`] and drops its staging buffer without
/// reusing it (ADR-0472 §3).
pub const SNAPSHOT_MAP_DEADLINE: Duration = Duration::from_secs(2);

/// Idle wait deadline while at least one snapshot map is pending, so an idle
/// executor polls the device until the map completes or times out
/// (ADR-0472 §3).
pub const SNAPSHOT_POLL_INTERVAL: Duration = Duration::from_millis(1);

/// Identity of one snapshot request, minted per window by its owner through
/// [`flui_foundation::IdMint`] (ADR-0472 §1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SnapshotTicket(NonZeroU64);

impl SnapshotTicket {
    /// Wraps a non-zero ticket minted by the owner's `IdMint<NonZeroU64>`.
    #[must_use]
    pub const fn new(raw: NonZeroU64) -> Self {
        Self(raw)
    }

    /// The underlying non-zero value.
    #[must_use]
    pub const fn raw(self) -> NonZeroU64 {
        self.0
    }

    /// The ticket's integer value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

impl fmt::Display for SnapshotTicket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Unpadded pixel rows copied from a slot's retained working image, together
/// with the stamp of the frame that last drew it (ADR-0472 §2).
#[non_exhaustive]
#[derive(Clone, PartialEq, Eq)]
pub struct SnapshotPixels {
    /// Working texture format of the copied pixels (`Rgba8Unorm`, `Bgra8Unorm`,
    /// `Rgba16Float`, or `Rgb10a2Unorm`).
    pub format: wgpu::TextureFormat,
    /// Width of the copied region in device pixels.
    pub width: u32,
    /// Height of the copied region in device pixels.
    pub height: u32,
    /// Tightly packed row-major pixel bytes (`width * height * bytes_per_pixel`),
    /// with wgpu row padding removed.
    pub bytes: Vec<u8>,
    /// Stamp of the frame that last drew the retained image.
    pub frame: FrameStamp,
}

impl fmt::Debug for SnapshotPixels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SnapshotPixels")
            .field("format", &self.format)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("bytes_len", &self.bytes.len())
            .field("frame", &self.frame)
            .finish()
    }
}

impl SnapshotPixels {
    /// Builds a `SnapshotPixels` value from tightly packed row-major bytes.
    #[must_use]
    pub const fn new(
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        bytes: Vec<u8>,
        frame: FrameStamp,
    ) -> Self {
        Self {
            format,
            width,
            height,
            bytes,
            frame,
        }
    }

    /// Converts the copied working pixels into tightly packed 8-bit sRGB RGBA
    /// (`width * height * 4` bytes), clipping extended channels to `[0.0, 1.0]`
    /// as ADR-0470 specifies for a narrow target (ADR-0472 §4).
    ///
    /// Returns `None` if `format` is not a supported colour format or if
    /// `bytes` does not match `width * height * bytes_per_pixel`.
    #[must_use]
    pub fn to_rgba8_srgb(&self) -> Option<Vec<u8>> {
        let pixels = usize::try_from(self.width)
            .ok()?
            .checked_mul(usize::try_from(self.height).ok()?)?;
        let out_len = pixels.checked_mul(4)?;
        match self.format {
            wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb => {
                if self.bytes.len() != out_len {
                    return None;
                }
                Some(self.bytes.clone())
            }
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb => {
                if self.bytes.len() != out_len {
                    return None;
                }
                let mut out = vec![0u8; out_len];
                for (src, dst) in self
                    .bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(out.as_chunks_mut::<4>().0.iter_mut())
                {
                    dst[0] = src[2];
                    dst[1] = src[1];
                    dst[2] = src[0];
                    dst[3] = src[3];
                }
                Some(out)
            }
            wgpu::TextureFormat::Rgba16Float => {
                let expected = pixels.checked_mul(8)?;
                if self.bytes.len() != expected {
                    return None;
                }
                let mut out = vec![0u8; out_len];
                for (src, dst) in self
                    .bytes
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .zip(out.as_chunks_mut::<4>().0.iter_mut())
                {
                    for channel in 0..4 {
                        let bits = u16::from_le_bytes([src[channel * 2], src[channel * 2 + 1]]);
                        dst[channel] = quantize_srgb_channel(f16_to_f32(bits));
                    }
                }
                Some(out)
            }
            wgpu::TextureFormat::Rgb10a2Unorm => {
                if self.bytes.len() != out_len {
                    return None;
                }
                let mut out = vec![0u8; out_len];
                for (src, dst) in self
                    .bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(out.as_chunks_mut::<4>().0.iter_mut())
                {
                    let packed = u32::from_le_bytes(*src);
                    let r10 = packed & 0x3FF;
                    let g10 = (packed >> 10) & 0x3FF;
                    let b10 = (packed >> 20) & 0x3FF;
                    let a2 = (packed >> 30) & 0x3;
                    dst[0] = ((r10 * 255 + 511) / 1023) as u8;
                    dst[1] = ((g10 * 255 + 511) / 1023) as u8;
                    dst[2] = ((b10 * 255 + 511) / 1023) as u8;
                    dst[3] = (a2 * 85) as u8;
                }
                Some(out)
            }
            _ => None,
        }
    }
}

/// Answer to one ticketed snapshot request (ADR-0472 §1).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SnapshotAnswer {
    /// Copied working pixels of the slot's retained image.
    Pixels(SnapshotPixels),
    /// The snapshot was refused.
    Refused(SnapshotRefusal),
}

/// Why a snapshot request was refused (ADR-0472 §1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SnapshotRefusal {
    /// No valid retained image: no frame yet, a direct frame, or a surface
    /// changed since.
    NoImage,
    /// The requested copy exceeds [`MAX_SNAPSHOT_BYTES`].
    TooLarge,
    /// The GPU device was lost before the copy completed.
    DeviceLost,
    /// The buffer map did not complete within [`SNAPSHOT_MAP_DEADLINE`].
    TimedOut,
    /// Refused by the owner: its slot detached or its executor stopped.
    SlotGone,
    /// Refused by the owner: four requests of this window are pending, or the
    /// lifecycle queue is full.
    Busy,
}

impl fmt::Display for SnapshotRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoImage => "the window holds no valid retained image",
            Self::TooLarge => "the requested snapshot exceeds the 64 MiB limit",
            Self::DeviceLost => "the GPU device was lost before the snapshot completed",
            Self::TimedOut => "the snapshot buffer map timed out",
            Self::SlotGone => "the window slot detached or the raster executor stopped",
            Self::Busy => "too many snapshot requests are pending or the lifecycle queue is full",
        })
    }
}

impl std::error::Error for SnapshotRefusal {}

/// One answered snapshot ticket written into a slot's snapshot answer record.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SnapshotOutcome {
    /// The ticket this answer belongs to.
    pub ticket: SnapshotTicket,
    /// The copied pixels or refusal.
    pub answer: SnapshotAnswer,
}

/// What a `map_async` callback calls once a staging buffer map resolves: it
/// rings the executor's doorbell (threaded) or schedules the owner's wake
/// (inline) so an idle executor wakes and polls the device (ADR-0472 §3).
#[derive(Clone)]
pub struct SnapshotWaker(Arc<dyn Fn() + Send + Sync>);

impl SnapshotWaker {
    /// Wraps a thread-safe wake closure.
    #[must_use]
    pub fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self(wake)
    }

    /// Wake the executor so it polls pending snapshot maps.
    pub fn wake(&self) {
        let mut caught = FirstPanic::new();
        let _woken = caught.contain(|| (self.0)());
        if let Some(payload) = caught.into_payload() {
            let text = flui_foundation::panic::payload_text(&*payload)
                .unwrap_or("non-text payload")
                .to_owned();
            flui_foundation::panic::discard_payload(payload);
            tracing::error!(
                target: "flui.gpu",
                panic = %text,
                "the wake of a completed snapshot map panicked",
            );
        }
    }
}

impl fmt::Debug for SnapshotWaker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SnapshotWaker").finish_non_exhaustive()
    }
}

/// Four-place snapshot answer record stored on each slot beside its frame
/// settlement ring (ADR-0472 §1).
///
/// Snapshot answers must never occupy the 1- or 2-deep frame settlement ring:
/// a full frame settlement ring gates the slot's next frame
/// (`settlements.len() < inbox.depth`), so mixing snapshot answers into it
/// would break the placement's frame-in-flight depth and stall frames.
pub(crate) struct SnapshotAnswers {
    answers: VecDeque<SnapshotOutcome>,
}

impl SnapshotAnswers {
    pub(crate) fn new() -> Self {
        Self {
            answers: VecDeque::with_capacity(MAX_PENDING_SNAPSHOTS),
        }
    }

    /// Records `outcome` for the owner's next drain. Bounded at
    /// [`MAX_PENDING_SNAPSHOTS`]; if full, drops the oldest unread answer.
    pub(crate) fn push(&mut self, outcome: SnapshotOutcome) {
        if self.answers.len() >= MAX_PENDING_SNAPSHOTS {
            let _oldest = self.answers.pop_front();
        }
        self.answers.push_back(outcome);
    }

    /// Moves all undrained snapshot answers, oldest first, into `into`, and
    /// returns how many moved.
    pub(crate) fn drain_into(&mut self, into: &mut Vec<SnapshotOutcome>) -> usize {
        let count = self.answers.len();
        into.extend(self.answers.drain(..));
        count
    }
}

/// Unpacks `height` rows of `unpadded_row_bytes` each from mapped GPU memory
/// with row stride `padded_row_bytes` into a tightly packed `Vec<u8>`.
///
/// Copies one whole row at a time via `copy_from_slice` rather than reading
/// mapped GPU memory byte-by-byte: uncached write-combined mapped memory
/// accessed byte-by-byte stalls for 3 to 5 seconds on large frames
/// (emilk/egui#9021).
pub(crate) fn unpack_mapped_rows(
    mapped: &[u8],
    height: u32,
    unpadded_row_bytes: usize,
    padded_row_bytes: usize,
) -> Vec<u8> {
    let rows = height as usize;
    let total = rows.saturating_mul(unpadded_row_bytes);
    if padded_row_bytes == unpadded_row_bytes {
        return mapped[..total].to_vec();
    }
    let mut out = vec![0u8; total];
    for row in 0..rows {
        let src_start = row * padded_row_bytes;
        let dst_start = row * unpadded_row_bytes;
        out[dst_start..dst_start + unpadded_row_bytes]
            .copy_from_slice(&mapped[src_start..src_start + unpadded_row_bytes]);
    }
    out
}

/// Clips an extended-range sRGB channel to `[0.0, 1.0]` (NaN to `0.0`) and
/// quantizes it to 8-bit unsigned normalized (ADR-0470, ADR-0472 §4).
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to [0.0, 1.0] before scaling by 255.0 and rounding"
)]
fn quantize_srgb_channel(value: f32) -> u8 {
    if !value.is_finite() {
        return if value.is_sign_positive() && value.is_infinite() {
            255
        } else {
            0
        };
    }
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Converts an IEEE 754 binary16 (half-precision float) bit pattern to `f32`.
fn f16_to_f32(bits: u16) -> f32 {
    let sign = u32::from(bits >> 15) << 31;
    let exp = u32::from((bits >> 10) & 0x1F);
    let mant = u32::from(bits & 0x3FF);
    let out_bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            // Subnormal half-float: normalize into single precision.
            let mut m = mant;
            let mut e: i32 = -14;
            while (m & 0x400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x3FF;
            let f32_exp = u32::try_from(e + 127).unwrap_or(0);
            sign | (f32_exp << 23) | (m << 13)
        }
    } else if exp == 31 {
        // Infinity or NaN.
        sign | (0xFF << 23) | (mant << 13)
    } else {
        let f32_exp = exp + (127 - 15);
        sign | (f32_exp << 23) | (mant << 13)
    };
    f32::from_bits(out_bits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flui_foundation::{
        FrameEpoch, PresentationAddress, PresentationId, SurfaceGeneration, UiRuntimeId,
    };

    fn test_stamp() -> FrameStamp {
        FrameStamp::new(
            PresentationAddress {
                ui_runtime_id: UiRuntimeId::new(1),
                presentation_id: PresentationId::new(1),
            },
            FrameEpoch::ZERO.next(),
            SurfaceGeneration::ZERO.next(),
        )
    }

    fn f32_to_f16(value: f32) -> u16 {
        let bits = value.to_bits();
        let sign = ((bits >> 16) & 0x8000) as u16;
        let exp = ((bits >> 23) & 0xFF) as i32;
        let mant = bits & 0x7F_FFFF;
        if exp == 0xFF {
            return sign | 0x7C00 | if mant != 0 { 0x0200 } else { 0 };
        }
        let half_exp = exp - 127 + 15;
        if half_exp >= 31 {
            return sign | 0x7C00;
        }
        if half_exp <= 0 {
            if half_exp < -10 {
                return sign;
            }
            let shift = 14 - half_exp;
            return sign | (((mant | 0x80_0000) >> shift) as u16);
        }
        sign | ((half_exp as u16) << 10) | ((mant >> 13) as u16)
    }

    #[test]
    fn to_rgba8_srgb_converts_bgra8_rgba16f_and_rgb10a2() {
        let bgra = SnapshotPixels::new(
            wgpu::TextureFormat::Bgra8Unorm,
            1,
            1,
            vec![10, 20, 30, 255],
            test_stamp(),
        );
        assert_eq!(bgra.to_rgba8_srgb(), Some(vec![30, 20, 10, 255]));

        let mut f16_bytes = Vec::with_capacity(8);
        for channel in [-0.25_f32, 0.5_f32, 1.75_f32, 1.0_f32] {
            f16_bytes.extend_from_slice(&f32_to_f16(channel).to_le_bytes());
        }
        let wide = SnapshotPixels::new(
            wgpu::TextureFormat::Rgba16Float,
            1,
            1,
            f16_bytes,
            test_stamp(),
        );
        assert_eq!(wide.to_rgba8_srgb(), Some(vec![0, 128, 255, 255]));

        // R=1023 (255), G=512 (128), B=0 (0), A=2 (170)
        let packed: u32 = 1023 | (512 << 10) | (2 << 30);
        let rgb10 = SnapshotPixels::new(
            wgpu::TextureFormat::Rgb10a2Unorm,
            1,
            1,
            packed.to_le_bytes().to_vec(),
            test_stamp(),
        );
        assert_eq!(rgb10.to_rgba8_srgb(), Some(vec![255, 128, 0, 170]));
    }

    #[test]
    fn unpack_mapped_rows_strips_padding_in_bulk() {
        // 2 rows, 8 bytes unpadded, 256 bytes padded stride.
        let mut mapped = vec![0xAAu8; 512];
        mapped[0..8].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        mapped[256..264].copy_from_slice(&[9, 10, 11, 12, 13, 14, 15, 16]);
        let unpacked = unpack_mapped_rows(&mapped, 2, 8, 256);
        assert_eq!(
            unpacked,
            vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]
        );
    }
}
