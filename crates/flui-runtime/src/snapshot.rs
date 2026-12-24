//! Host seam for ticketed live window snapshots (ADR-0472).
//!
//! `flui-runtime` names no GPU or engine types (ADR-0083). A host that renders
//! pixels (`flui-app`) installs a [`WindowSnapshotHandler`] through
//! [`RuntimeHostServices::with_window_snapshot`](crate::ui_runtime::RuntimeHostServices::with_window_snapshot)
//! that forwards `window.screenshot` requests to the raster host and invokes
//! the callback once on the owner's thread. A host that draws no pixels
//! (headless) installs none, so `window.screenshot` answers `NotSupported`.

use std::rc::Rc;

use flui_foundation::{PresentationAddress, geometry::DeviceRect};

/// Pixel format of a copied retained working image (ADR-0472 §2, §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum WindowSnapshotFormat {
    /// 8-bit sRGB RGBA.
    Rgba8Srgb,
    /// 8-bit sRGB BGRA.
    Bgra8Srgb,
    /// 16-bit floating-point extended-range sRGB RGBA (wide/HDR grant).
    Rgba16Float,
    /// 10-bit RGB + 2-bit alpha unsigned normalized.
    Rgb10a2Unorm,
}

/// Unpadded pixel rows copied from a window's retained working image.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WindowSnapshotPixels {
    /// Working pixel format.
    pub format: WindowSnapshotFormat,
    /// Width in device pixels.
    pub width: u32,
    /// Height in device pixels.
    pub height: u32,
    /// Tightly packed row-major bytes in `format`.
    pub bytes: Vec<u8>,
    /// Epoch of the frame that last drew the retained image.
    pub frame_epoch: u64,
}

impl WindowSnapshotPixels {
    /// Constructs a `WindowSnapshotPixels`.
    #[must_use]
    pub const fn new(
        format: WindowSnapshotFormat,
        width: u32,
        height: u32,
        bytes: Vec<u8>,
        frame_epoch: u64,
    ) -> Self {
        Self {
            format,
            width,
            height,
            bytes,
            frame_epoch,
        }
    }

    /// Converts the working pixels into tightly packed 8-bit sRGB RGBA
    /// (`width * height * 4` bytes), clipping extended channels to `[0.0, 1.0]`
    /// as ADR-0470 does for a narrow target (ADR-0472 §4).
    #[must_use]
    pub fn to_rgba8_srgb(&self) -> Option<Vec<u8>> {
        let pixels = usize::try_from(self.width)
            .ok()?
            .checked_mul(usize::try_from(self.height).ok()?)?;
        let out_len = pixels.checked_mul(4)?;
        match self.format {
            WindowSnapshotFormat::Rgba8Srgb => {
                if self.bytes.len() != out_len {
                    return None;
                }
                Some(self.bytes.clone())
            }
            WindowSnapshotFormat::Bgra8Srgb => {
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
            WindowSnapshotFormat::Rgba16Float => {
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
            WindowSnapshotFormat::Rgb10a2Unorm => {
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
        }
    }
}

/// Why a window snapshot request was refused (ADR-0472 §1, §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum WindowSnapshotRefusal {
    /// No valid retained image (even after the host's one retry with
    /// `keep_image`).
    NoImage,
    /// The copy exceeds the 64 MiB staging limit.
    TooLarge,
    /// The GPU device was lost.
    DeviceLost,
    /// The map timed out.
    TimedOut,
    /// The window slot detached or the executor stopped.
    SlotGone,
    /// Four requests are already pending for this window or the lifecycle
    /// queue is full.
    Busy,
}

/// Answer delivered once on the owner's thread for one snapshot request.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum WindowSnapshotAnswer {
    /// Copied working pixels.
    Pixels(WindowSnapshotPixels),
    /// Refusal reason.
    Refused(WindowSnapshotRefusal),
}

impl From<WindowSnapshotPixels> for WindowSnapshotAnswer {
    fn from(pixels: WindowSnapshotPixels) -> Self {
        Self::Pixels(pixels)
    }
}

impl From<WindowSnapshotRefusal> for WindowSnapshotAnswer {
    fn from(refusal: WindowSnapshotRefusal) -> Self {
        Self::Refused(refusal)
    }
}

/// Owner-thread callback invoked once with the snapshot answer.
pub type WindowSnapshotCallback = Box<dyn FnOnce(WindowSnapshotAnswer)>;

/// Host handler that starts a ticketed window snapshot for `address` and
/// invokes the callback once on the owner's thread.
pub type WindowSnapshotHandler =
    Rc<dyn Fn(PresentationAddress, Option<DeviceRect>, WindowSnapshotCallback)>;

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

fn f16_to_f32(bits: u16) -> f32 {
    let sign = u32::from(bits >> 15) << 31;
    let exp = u32::from((bits >> 10) & 0x1F);
    let mant = u32::from(bits & 0x3FF);
    let out_bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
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
        sign | (0xFF << 23) | (mant << 13)
    } else {
        let f32_exp = exp + (127 - 15);
        sign | (f32_exp << 23) | (mant << 13)
    };
    f32::from_bits(out_bits)
}
