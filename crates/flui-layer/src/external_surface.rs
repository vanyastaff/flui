//! A GPU surface its producer owns, lent to the raster side for one access
//! (ADR-0444).
//!
//! A decoder, a camera or another renderer builds an [`ExternalSurface`] over
//! a buffer whose writes are finished and hands it to
//! [`TextureRegistration::submit_surface`](crate::TextureRegistration::submit_surface).
//! The registry wraps it in a [`SurfaceAccess`], the bracket Dawn's
//! `SharedTextureMemory` calls `BeginAccess`/`EndAccess`: the raster side
//! imports the buffer's memory as a texture without copying its texels, and
//! every frame that samples it holds a clone of the access until the GPU has
//! run that frame. The access ends when its last clone drops, and only then is
//! the producer told ([`ExternalSurface::ended`]) that the buffer is its own
//! again, with what became of it ([`SurfaceEnd`]).

use std::{fmt, sync::Arc};

use flui_foundation::sync::CrossThreadMutex;

/// How an RGB surface's components represent coverage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "encoded coverage is opaque, premultiplied or straight"
)]
pub enum SurfaceAlpha {
    /// Coverage is one; the stored alpha channel is ignored.
    Opaque,
    /// RGB has been multiplied by alpha, as a renderer's output is.
    Premultiplied,
    /// RGB is independent of alpha.
    Straight,
}

/// The luma coefficients a Y'CbCr surface was encoded with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum YuvMatrix {
    /// ITU-R BT.601, standard-definition video and JPEG.
    Bt601,
    /// ITU-R BT.709, high-definition video.
    Bt709,
    /// ITU-R BT.2020 non-constant luminance, ultra-high-definition video.
    Bt2020,
}

impl YuvMatrix {
    /// The red and blue luma coefficients `(Kr, Kb)`; green is the rest of one.
    const fn coefficients(self) -> (f64, f64) {
        match self {
            Self::Bt601 => (0.299, 0.114),
            Self::Bt709 => (0.2126, 0.0722),
            Self::Bt2020 => (0.2627, 0.0593),
        }
    }
}

/// The code range of a Y'CbCr surface's samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a sample uses the studio range or all of its codes"
)]
pub enum YuvRange {
    /// Studio range: 16..=235 luma and 16..=240 chroma in 8-bit, or 64..=940
    /// luma and 64..=960 chroma in 10-bit broadcast video.
    Limited,
    /// Full range: 0..=255 in 8-bit, or 0..=1023 in 10-bit.
    Full,
}

/// The colour primaries of a Y'CbCr surface's RGB channels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum YuvPrimaries {
    /// ITU-R BT.601 525-line (SMPTE 170M, D65), standard-definition NTSC broadcast.
    Bt601,
    /// ITU-R BT.709 and sRGB (D65), high-definition video and JPEG.
    #[default]
    Bt709,
    /// ITU-R BT.2020 and BT.2100 (D65), ultra-high-definition and HDR video.
    Bt2020,
}

impl YuvPrimaries {
    /// The linear luminance weights `[Yr, Yg, Yb]` of these primaries under D65.
    #[must_use]
    pub const fn luminance(self) -> [f32; 3] {
        match self {
            Self::Bt601 => [0.212_395_2, 0.701_049_5, 0.086_555_3],
            Self::Bt709 => [0.2126, 0.7152, 0.0722],
            Self::Bt2020 => [0.2627, 0.6780, 0.0593],
        }
    }

    /// The 3x3 matrix mapping linear RGB in these primaries to linear BT.709 /
    /// sRGB primaries (both D65).
    #[must_use]
    pub const fn to_bt709_matrix(self) -> [[f32; 3]; 3] {
        match self {
            Self::Bt601 => BT601_TO_BT709,
            Self::Bt709 => [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            Self::Bt2020 => BT2020_TO_BT709,
        }
    }
}

/// The electro-optical transfer function of a Y'CbCr surface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum YuvTransfer {
    /// Standard dynamic range (sRGB / ITU-R BT.709, SDR white at `1.0`).
    #[default]
    Sdr,
    /// Perceptual Quantizer (SMPTE ST 2084 / ITU-R BT.2100 PQ), absolute
    /// `0..=10_000` nits scaled relative to 203-nit HDR reference white (ITU-R BT.2408).
    Pq,
    /// Hybrid Log-Gamma (ARIB STD-B67 / ITU-R BT.2100 HLG), inverse OETF and
    /// 1000-nit OOTF (`gamma = 1.2`) relative to 203-nit HDR reference white.
    Hlg,
}

/// How a Y'CbCr surface's samples become working-space colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct YuvColor {
    /// The luma coefficients.
    pub matrix: YuvMatrix,
    /// The code range.
    pub range: YuvRange,
    /// The colour primaries of the decoded RGB channels.
    pub primaries: YuvPrimaries,
    /// The electro-optical transfer function of the decoded RGB channels.
    pub transfer: YuvTransfer,
}

impl YuvColor {
    /// The SDR configuration of `matrix` and `range`: `YuvMatrix::Bt2020`
    /// defaults to [`YuvPrimaries::Bt2020`], while [`YuvMatrix::Bt601`] (as
    /// JPEG and camera streams produce) and [`YuvMatrix::Bt709`] default to
    /// [`YuvPrimaries::Bt709`]. Override either with [`Self::with_primaries`]
    /// or [`Self::with_transfer`].
    #[must_use]
    pub const fn new(matrix: YuvMatrix, range: YuvRange) -> Self {
        let primaries = match matrix {
            YuvMatrix::Bt2020 => YuvPrimaries::Bt2020,
            YuvMatrix::Bt601 | YuvMatrix::Bt709 => YuvPrimaries::Bt709,
        };
        Self {
            matrix,
            range,
            primaries,
            transfer: YuvTransfer::Sdr,
        }
    }

    /// Sets the colour primaries of the surface's RGB channels.
    #[must_use]
    pub const fn with_primaries(mut self, primaries: YuvPrimaries) -> Self {
        self.primaries = primaries;
        self
    }

    /// Sets the electro-optical transfer function of the surface's RGB channels.
    #[must_use]
    pub const fn with_transfer(mut self, transfer: YuvTransfer) -> Self {
        self.transfer = transfer;
        self
    }

    /// The rows of the affine map from `(y, cb, cr, 1)`, each sample an 8-bit
    /// code divided by 255 as a unorm texture returns it, to `(r, g, b)` in
    /// `0.0..=1.0` before clamping.
    ///
    /// The result is nonlinear R'G'B' in the source's primaries: the map
    /// undoes the range scaling and the luma weighting, nothing else.
    #[must_use]
    pub fn rgb_rows(self) -> [[f32; 4]; 3] {
        let (luma_scale, luma_bias, chroma_scale, chroma_bias) = match self.range {
            YuvRange::Limited => (255.0 / 219.0, -16.0 / 219.0, 255.0 / 224.0, -128.0 / 224.0),
            YuvRange::Full => (1.0, 0.0, 1.0, -128.0 / 255.0),
        };
        self.build_rgb_rows(luma_scale, luma_bias, chroma_scale, chroma_bias)
    }

    /// The rows of the affine map from `(y, cb, cr, 1)` for 10-bit P010 samples
    /// stored in the top 10 bits of 16-bit unorm textures (`code10 << 6`,
    /// divided by 65535 as `R16Unorm`/`Rg16Unorm` return them).
    #[must_use]
    pub fn rgb_rows_p010(self) -> [[f32; 4]; 3] {
        // 10-bit limited range: luma 64..=940 (4096..=60160 in u16),
        // chroma 64..=960 (4096..=61440 in u16, zero at 512 << 6 = 32768).
        // 10-bit full range: 0..=1023 (0..=65472 in u16, chroma zero at 32768).
        let (luma_scale, luma_bias, chroma_scale, chroma_bias) = match self.range {
            YuvRange::Limited => (
                65535.0 / 56064.0,
                -4096.0 / 56064.0,
                65535.0 / 57344.0,
                -32768.0 / 57344.0,
            ),
            YuvRange::Full => (
                65535.0 / 65472.0,
                0.0,
                65535.0 / 65472.0,
                -32768.0 / 65472.0,
            ),
        };
        self.build_rgb_rows(luma_scale, luma_bias, chroma_scale, chroma_bias)
    }

    fn build_rgb_rows(
        self,
        luma_scale: f64,
        luma_bias: f64,
        chroma_scale: f64,
        chroma_bias: f64,
    ) -> [[f32; 4]; 3] {
        let (kr, kb) = self.matrix.coefficients();
        let kg = 1.0 - kr - kb;
        let red_cr = 2.0 * (1.0 - kr);
        let blue_cb = 2.0 * (1.0 - kb);
        let green_cb = -blue_cb * kb / kg;
        let green_cr = -red_cr * kr / kg;
        let row = |cb: f64, cr: f64| -> [f32; 4] {
            [
                luma_scale as f32,
                (cb * chroma_scale) as f32,
                (cr * chroma_scale) as f32,
                (luma_bias + (cb + cr) * chroma_bias) as f32,
            ]
        };
        [row(0.0, red_cr), row(green_cb, green_cr), row(blue_cb, 0.0)]
    }

    /// The rows of the 3x3 linear matrix from [`Self::primaries`] to BT.709 /
    /// sRGB primaries, each padded to four lanes `[r, g, b, 0.0]`.
    #[must_use]
    pub const fn primaries_to_srgb_rows(self) -> [[f32; 4]; 3] {
        let m = self.primaries.to_bt709_matrix();
        [
            [m[0][0], m[0][1], m[0][2], 0.0],
            [m[1][0], m[1][1], m[1][2], 0.0],
            [m[2][0], m[2][1], m[2][2], 0.0],
        ]
    }

    /// Converts nonlinear R'G'B' in `[0.0, 1.0]` (after applying [`Self::rgb_rows`]
    /// or [`Self::rgb_rows_p010`] and clamping to unit range) into the working
    /// target's extended-range sRGB encoding for a window of `headroom`
    /// (`1.0` on an SDR target without a presentation blit).
    ///
    /// Matches `shaders/texture_yuv.wgsl`:
    /// - [`YuvTransfer::Pq`] and [`YuvTransfer::Hlg`] decode relative to the
    ///   203-nit HDR reference white (ITU-R BT.2408 / ADR-0477 §1), convert
    ///   from [`Self::primaries`] to linear sRGB primaries, and when
    ///   `headroom <= 1.0` scale any colour whose brightest channel exceeds
    ///   `1.0` by that peak so hue holds on an SDR target (ADR-0477 §2).
    /// - [`YuvTransfer::Sdr`] with [`YuvPrimaries::Bt709`] returns the clamped
    ///   nonlinear R'G'B' unchanged; with other primaries it linearizes,
    ///   converts primaries, and re-encodes into extended-range sRGB.
    #[must_use]
    pub fn to_working_srgb(self, nonlinear_rgb: [f32; 3], headroom: f32) -> [f32; 3] {
        let clamped = nonlinear_rgb.map(|c| c.clamp(0.0, 1.0));
        if matches!(
            (self.primaries, self.transfer),
            (YuvPrimaries::Bt709, YuvTransfer::Sdr)
        ) {
            return clamped;
        }
        let source_linear = match self.transfer {
            YuvTransfer::Sdr => clamped.map(srgb_decode_channel),
            YuvTransfer::Pq => clamped.map(|e| pq_nits(e) / HDR_REFERENCE_WHITE_NITS),
            YuvTransfer::Hlg => {
                let scene = clamped.map(hlg_scene_linear);
                let w = self.primaries.luminance();
                let ys = w[0] * scene[0] + w[1] * scene[1] + w[2] * scene[2];
                let gain = if ys > 0.0 {
                    (HLG_NOMINAL_PEAK_NITS / HDR_REFERENCE_WHITE_NITS)
                        * ys.powf(HLG_SYSTEM_GAMMA - 1.0)
                } else {
                    0.0
                };
                scene.map(|c| c * gain)
            }
        };
        let m = self.primaries.to_bt709_matrix();
        let mut linear = m.map(|row| {
            row[0] * source_linear[0] + row[1] * source_linear[1] + row[2] * source_linear[2]
        });
        if !matches!(self.transfer, YuvTransfer::Sdr) && headroom <= 1.0 {
            let peak = linear[0].max(linear[1]).max(linear[2]);
            if peak > 1.0 {
                linear = linear.map(|c| c / peak);
            }
        }
        linear.map(srgb_encode_channel)
    }
}

/// HDR reference white in nits (ITU-R BT.2408 / ADR-0477 §1).
const HDR_REFERENCE_WHITE_NITS: f32 = 203.0;
/// Nominal peak luminance for HLG's OOTF in nits (ITU-R BT.2100, Table 5).
const HLG_NOMINAL_PEAK_NITS: f32 = 1000.0;
/// System gamma of HLG's OOTF at a 1000-nit peak (ITU-R BT.2100, Table 5).
const HLG_SYSTEM_GAMMA: f32 = 1.2;

/// Linear RGB in SMPTE 170M (BT.601 525-line, H.273 code point 6) to linear
/// BT.709 / sRGB, both D65 `(0.3127, 0.3290)`.
const BT601_TO_BT709: [[f32; 3]; 3] = [
    [0.939_542_06, 0.050_181_27, 0.010_276_68],
    [0.017_772_22, 0.965_792_83, 0.016_434_95],
    [-0.001_621_60, -0.004_369_75, 1.005_991_3],
];

/// Linear RGB in ITU-R BT.2020 to linear BT.709 / sRGB, both D65 (ITU-R BT.2087,
/// equation 3, matching `flui-painting`'s `BT2020_TO_BT709`).
const BT2020_TO_BT709: [[f32; 3]; 3] = [
    [1.660_491, -0.587_641, -0.072_850],
    [-0.124_550, 1.132_9, -0.008_349],
    [-0.018_151, -0.100_579, 1.118_73],
];

fn srgb_decode_channel(v: f32) -> f32 {
    let a = v.abs();
    let linear = if a <= 0.04045 {
        a / 12.92
    } else {
        ((a + 0.055) / 1.055).powf(2.4)
    };
    linear.copysign(v)
}

fn srgb_encode_channel(v: f32) -> f32 {
    let a = v.abs();
    let encoded = if a <= 0.003_130_8 {
        a * 12.92
    } else {
        1.055 * a.powf(1.0 / 2.4) - 0.055
    };
    encoded.copysign(v)
}

fn pq_nits(encoded: f32) -> f32 {
    const M1: f32 = 2610.0 / 16384.0;
    const M2: f32 = 2523.0 / 4096.0 * 128.0;
    const C1: f32 = 3424.0 / 4096.0;
    const C2: f32 = 2413.0 / 4096.0 * 32.0;
    const C3: f32 = 2392.0 / 4096.0 * 32.0;
    let power = encoded.clamp(0.0, 1.0).powf(1.0 / M2);
    let normalized = ((power - C1).max(0.0) / (C2 - C3 * power)).powf(1.0 / M1);
    normalized * 10_000.0
}

fn hlg_scene_linear(encoded: f32) -> f32 {
    const A: f32 = 0.178_832_77;
    const B: f32 = 0.284_668_92;
    const C: f32 = 0.559_910_7;
    let encoded = encoded.clamp(0.0, 1.0);
    if encoded <= 0.5 {
        encoded * encoded / 3.0
    } else {
        (((encoded - C) / A).exp() + B) / 12.0
    }
}

/// The planes of a surface and what their samples mean.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SurfaceFormat {
    /// One plane of 8-bit R, G, B, A, nonlinear sRGB.
    Rgba8(SurfaceAlpha),
    /// One plane of 8-bit B, G, R, A, nonlinear sRGB.
    Bgra8(SurfaceAlpha),
    /// Two planes: 8-bit luma at the surface's size, then interleaved 8-bit
    /// Cb, Cr at half of it in each direction, rounded up (4:2:0), as a
    /// hardware video decoder or a camera produces.
    Nv12(YuvColor),
    /// Two planes: 10-bit luma stored in the high bits of 16-bit unorm words
    /// (`code << 6`) at the surface's size, then interleaved 10-bit Cb, Cr in
    /// the high bits of 16-bit unorm words at half of it in each direction,
    /// rounded up (4:2:0), as a 10-bit hardware video decoder produces.
    P010(YuvColor),
}

impl SurfaceFormat {
    /// How many planes of memory the format has.
    #[must_use]
    pub const fn plane_count(self) -> usize {
        match self {
            Self::Rgba8(_) | Self::Bgra8(_) => 1,
            Self::Nv12(_) | Self::P010(_) => 2,
        }
    }
}

/// One plane of a DMA-BUF: the buffer and where the plane lies in it.
#[cfg(target_os = "linux")]
#[derive(Debug)]
#[expect(
    clippy::exhaustive_structs,
    reason = "a plane of a DMA-BUF is a file, an offset in it and a stride"
)]
pub struct DmaBufPlane {
    /// The DMA-BUF. Two planes of one buffer each hold a descriptor of it.
    pub fd: std::os::fd::OwnedFd,
    /// The byte offset of the plane's first row in the buffer.
    pub offset: u32,
    /// The bytes from one row to the next.
    pub stride: u32,
}

/// A Linux DMA-BUF surface, as VA-API, V4L2, PipeWire and GBM export one.
#[cfg(target_os = "linux")]
#[derive(Debug)]
pub struct DmaBuf {
    modifier: u64,
    planes: Vec<DmaBufPlane>,
}

#[cfg(target_os = "linux")]
impl DmaBuf {
    /// The planes of a buffer laid out by the DRM format modifier `modifier`
    /// (`DRM_FORMAT_MOD_LINEAR` is zero), in the order of the surface's
    /// [`SurfaceFormat`].
    ///
    /// # Safety
    ///
    /// Each plane's `fd` must be a DMA-BUF, and `modifier` and the plane's
    /// `offset` and `stride` must be the layout its exporter gave it, whose
    /// rows lie inside the buffer for the size and the format of the
    /// [`ExternalSurface`] it is lent in. The engine hands the four to the
    /// Vulkan driver as they are, which reads the buffer by them and need not
    /// check them.
    #[must_use]
    #[expect(
        unsafe_code,
        reason = "the layout reaches the driver unchecked; the caller vouches for it"
    )]
    pub const unsafe fn new(modifier: u64, planes: Vec<DmaBufPlane>) -> Self {
        Self { modifier, planes }
    }

    /// The DRM format modifier of every plane.
    #[must_use]
    pub const fn modifier(&self) -> u64 {
        self.modifier
    }

    /// The planes, in the format's order.
    #[must_use]
    pub fn planes(&self) -> &[DmaBufPlane] {
        &self.planes
    }
}

/// A Windows DXGI shared NT handle, as `IDXGIResource1::CreateSharedHandle`
/// exports one (ADR-0444 §7).
#[cfg(windows)]
#[derive(Debug)]
pub struct DxgiSharedHandle {
    handle: std::os::windows::io::OwnedHandle,
}

#[cfg(windows)]
impl DxgiSharedHandle {
    /// Wraps an owned NT shared handle to a DXGI texture resource.
    #[must_use]
    pub const fn new(handle: std::os::windows::io::OwnedHandle) -> Self {
        Self { handle }
    }

    /// Borrows the NT handle for the lifetime of this surface.
    #[must_use]
    pub fn as_handle(&self) -> std::os::windows::io::BorrowedHandle<'_> {
        use std::os::windows::io::AsHandle;
        self.handle.as_handle()
    }
}

/// Identifies a producer's reusable backing buffer and its allocation
/// generation so the raster side can reuse an imported GPU texture across
/// frames that cycle through a fixed buffer pool (ADR-0444).
///
/// Two surfaces with the same `(buffer_id, generation)` (and the same size
/// and format) must refer to the same underlying GPU memory object without
/// reallocation. When the producer reallocates a pool slot, it increments
/// `generation` or assigns a new `buffer_id` so the raster side discards the
/// stale import and imports the new backing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct SurfaceBufferKey {
    /// Producer-chosen identifier for a buffer in its pool.
    pub buffer_id: u64,
    /// Allocation generation of `buffer_id`, incremented whenever the
    /// underlying memory object is recreated.
    pub generation: u64,
}

impl SurfaceBufferKey {
    /// A buffer identity and allocation generation.
    #[must_use]
    pub const fn new(buffer_id: u64, generation: u64) -> Self {
        Self {
            buffer_id,
            generation,
        }
    }
}

/// A macOS or iOS `IOSurface` passed across threads by its Mach port send
/// right (`IOSurfaceCreateMachPort`), which the raster side turns back into
/// an `IOSurfaceRef` via `IOSurfaceLookupFromMachPort` (ADR-0444 §7).
///
/// Storing the raw `u32` Mach port name (`mach_port_t`) keeps `flui-layer`
/// free of OS bindings and makes [`ExternalSurface`] `Send` by its fields.
/// The producer owns the send right until [`ExternalSurface::ended`] runs.
#[cfg(any(target_os = "macos", target_os = "ios"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IoSurface {
    mach_port: u32,
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
impl IoSurface {
    /// Wraps the Mach port send right returned by `IOSurfaceCreateMachPort`.
    #[must_use]
    pub const fn from_mach_port(mach_port: u32) -> Self {
        Self { mach_port }
    }

    /// The Mach port send right (`mach_port_t`).
    #[must_use]
    pub const fn mach_port(self) -> u32 {
        self.mach_port
    }
}

/// An Android `AHardwareBuffer` handle passed across threads as its non-zero
/// pointer address (ADR-0444 §7).
///
/// The producer acquires a reference (`AHardwareBuffer_acquire`) before
/// lending the surface and releases it (`AHardwareBuffer_release`) in
/// [`ExternalSurface::ended`]. Only RGBA and BGRA formats import through
/// Vulkan (`VK_ANDROID_external_memory_android_hardware_buffer`); opaque
/// Y'CbCr buffers require `VkSamplerYcbcrConversion`, which wgpu does not
/// expose, and are refused with [`SurfaceRefusal::Unsupported`].
#[cfg(target_os = "android")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AndroidHardwareBuffer {
    raw: std::num::NonZeroUsize,
}

#[cfg(target_os = "android")]
impl AndroidHardwareBuffer {
    /// Wraps a non-zero `AHardwareBuffer*` address whose reference the
    /// producer holds until [`ExternalSurface::ended`] runs.
    ///
    /// # Safety
    ///
    /// `raw` must be the address of a live `AHardwareBuffer`, and the caller
    /// must hold a reference to it (`AHardwareBuffer_acquire`) until the
    /// surface's [`ExternalSurface::ended`] runs. The engine passes the
    /// address to the NDK and to Vulkan as it is, so any other value is a
    /// wild pointer on the raster thread.
    #[must_use]
    #[expect(
        unsafe_code,
        reason = "the address reaches FFI unchecked; the caller vouches for it"
    )]
    pub const unsafe fn from_raw_addr(raw: std::num::NonZeroUsize) -> Self {
        Self { raw }
    }

    /// The raw `AHardwareBuffer*` address.
    #[must_use]
    pub const fn raw_addr(self) -> std::num::NonZeroUsize {
        self.raw
    }
}

/// The platform memory behind a surface.
///
/// Each variant exists on the targets whose GPU backend can import it, so a
/// target with none has no surface to build and its producers feed frames
/// through [`TextureRegistration::submit_frame`](crate::TextureRegistration::submit_frame).
#[derive(Debug)]
#[non_exhaustive]
pub enum SurfaceMemory {
    /// A DMA-BUF, imported by Vulkan (`VK_EXT_external_memory_dma_buf`).
    #[cfg(target_os = "linux")]
    DmaBuf(DmaBuf),
    /// A DXGI shared NT handle, imported by Direct3D 12 (`ID3D12Device::OpenSharedHandle`).
    #[cfg(windows)]
    DxgiSharedHandle(DxgiSharedHandle),
    /// An `IOSurface` Mach port send right, imported by Metal
    /// (`IOSurfaceLookupFromMachPort` and `MTLDevice::newTextureWithDescriptor:iosurface:plane:`).
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    IoSurface(IoSurface),
    /// An Android `AHardwareBuffer`, imported by Vulkan
    /// (`VK_ANDROID_external_memory_android_hardware_buffer`).
    #[cfg(target_os = "android")]
    AndroidHardwareBuffer(AndroidHardwareBuffer),
    /// No memory: a backend's test supplies the planes as textures of its
    /// own device, and the platform's import refuses it.
    #[cfg(any(test, feature = "testing"))]
    Unbacked,
}

/// Why the raster side did not import a surface. The texture keeps the image
/// it showed before, and the producer feeds this window another way.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum SurfaceRefusal {
    /// The window's GPU device has no import for this kind of memory.
    #[error("the GPU device cannot import this kind of surface memory")]
    Unsupported,
    /// A side is zero or past the device's largest texture.
    #[error("the surface's size is outside what the GPU device can sample")]
    Size,
    /// The memory does not fit the format: a plane's count, stride or offset,
    /// or a shared resource's dimension, size, level, layer or sample count,
    /// pixel format, layout or usage.
    #[error("the surface's memory does not fit its format")]
    Layout,
    /// The driver refused the import.
    #[error("the GPU driver refused the surface")]
    Driver,
}

/// What became of a surface, told to its producer once the access has ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SurfaceEnd {
    /// It was imported, and the GPU has run every frame that sampled it.
    Sampled,
    /// No device took it: a newer frame replaced it, its texture was retired
    /// or its window drew nothing while it waited.
    Unused,
    /// A device could not import it, and none did.
    Refused(SurfaceRefusal),
}

type EndCallback = Box<dyn FnOnce(SurfaceEnd) + Send>;

/// A GPU surface and the right to sample it once, built by its producer.
///
/// The producer finishes its writes before it builds one (it waits for its
/// own fence), and leaves the buffer alone until [`Self::ended`]'s callback
/// runs.
pub struct ExternalSurface {
    size: (u32, u32),
    format: SurfaceFormat,
    memory: SurfaceMemory,
    buffer_key: Option<SurfaceBufferKey>,
    ended: Option<EndCallback>,
}

impl ExternalSurface {
    /// A surface of `size` device pixels whose planes are `format`'s, in
    /// `memory`.
    #[must_use]
    pub fn new(size: (u32, u32), format: SurfaceFormat, memory: SurfaceMemory) -> Self {
        Self {
            size,
            format,
            memory,
            buffer_key: None,
            ended: None,
        }
    }

    /// Tags this surface with a reusable `(buffer_id, generation)` key so the
    /// raster side can cache its GPU import across frames cycling through a
    /// decoder or camera buffer pool (ADR-0444).
    #[must_use]
    pub const fn with_buffer_key(mut self, key: SurfaceBufferKey) -> Self {
        self.buffer_key = Some(key);
        self
    }

    /// Calls `ended` once, on whichever thread drops the last use of the
    /// surface, when the raster side is done with it on every exit: sampled,
    /// replaced before a draw, refused, or dropped with its window. From then
    /// on the buffer is the producer's to write again.
    ///
    /// A panic in `ended` is contained and reported; it reaches no frame.
    #[must_use]
    pub fn ended(mut self, ended: impl FnOnce(SurfaceEnd) + Send + 'static) -> Self {
        self.ended = Some(Box::new(ended));
        self
    }
}

impl fmt::Debug for ExternalSurface {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExternalSurface")
            .field("size", &self.size)
            .field("format", &self.format)
            .field("memory", &self.memory)
            .field("buffer_key", &self.buffer_key)
            .finish_non_exhaustive()
    }
}

/// One access to an [`ExternalSurface`], shared by everything on the raster
/// side that still reads the buffer: the texture's waiting or drawn slot and
/// each submitted frame that sampled it. The access ends, and the producer is
/// told, when the last clone drops.
#[derive(Clone)]
pub struct SurfaceAccess(Arc<SurfaceContents>);

struct SurfaceContents {
    size: (u32, u32),
    format: SurfaceFormat,
    memory: SurfaceMemory,
    buffer_key: Option<SurfaceBufferKey>,
    ending: CrossThreadMutex<Ending>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeviceOutcome {
    Sampled,
    Refused(SurfaceRefusal),
}

struct Ending {
    devices: smallvec::SmallVec<[(u64, DeviceOutcome); 2]>,
    latest_device: Option<u64>,
    ended: Option<EndCallback>,
}

impl SurfaceAccess {
    /// Begins the access to `surface`.
    #[must_use]
    pub fn begin(surface: ExternalSurface) -> Self {
        let ExternalSurface {
            size,
            format,
            memory,
            buffer_key,
            ended,
        } = surface;
        Self(Arc::new(SurfaceContents {
            size,
            format,
            memory,
            buffer_key,
            ending: CrossThreadMutex::new(Ending {
                devices: smallvec::SmallVec::new(),
                latest_device: None,
                ended,
            }),
        }))
    }

    /// The surface's size in device pixels.
    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        self.0.size
    }

    /// The surface's planes and what their samples mean.
    #[must_use]
    pub fn format(&self) -> SurfaceFormat {
        self.0.format
    }

    /// The platform memory to import.
    #[must_use]
    pub fn memory(&self) -> &SurfaceMemory {
        &self.0.memory
    }

    /// The optional reusable `(buffer_id, generation)` key for GPU import
    /// caching.
    #[must_use]
    pub fn buffer_key(&self) -> Option<SurfaceBufferKey> {
        self.0.buffer_key
    }

    /// Records that a device imported the surface.
    pub fn mark_sampled(&self) {
        self.mark_sampled_on(0);
    }

    /// Records that device `device_id` imported the surface.
    pub fn mark_sampled_on(&self, device_id: u64) {
        let mut ending = self.0.ending.lock();
        if let Some((_, outcome)) = ending.devices.iter_mut().find(|(id, _)| *id == device_id) {
            *outcome = DeviceOutcome::Sampled;
        } else {
            ending.devices.push((device_id, DeviceOutcome::Sampled));
        }
        ending.latest_device = Some(device_id);
    }

    /// Records that a device could not import the surface. The first refusal
    /// on a given device is kept until that device imports the surface.
    pub fn refuse(&self, refusal: SurfaceRefusal) {
        self.refuse_on(0, refusal);
    }

    /// Records that device `device_id` could not import the surface. Tracking
    /// outcomes per device ensures a re-import refusal on a replacement device
    /// after recovery (ADR-0444 §6) reaches the producer instead of being
    /// masked by the lost device's earlier `Sampled` outcome.
    pub fn refuse_on(&self, device_id: u64, refusal: SurfaceRefusal) {
        let mut ending = self.0.ending.lock();
        if let Some((_, outcome)) = ending.devices.iter_mut().find(|(id, _)| *id == device_id) {
            if matches!(*outcome, DeviceOutcome::Sampled) {
                *outcome = DeviceOutcome::Refused(refusal);
            }
        } else {
            ending
                .devices
                .push((device_id, DeviceOutcome::Refused(refusal)));
        }
        ending.latest_device = Some(device_id);
    }
}

impl fmt::Debug for SurfaceAccess {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SurfaceAccess")
            .field("size", &self.0.size)
            .field("format", &self.0.format)
            .field("buffer_key", &self.0.buffer_key)
            .finish_non_exhaustive()
    }
}

impl Drop for SurfaceContents {
    fn drop(&mut self) {
        let ending = self.ending.get_mut();
        let Some(ended) = ending.ended.take() else {
            return;
        };
        let end = match ending.latest_device.and_then(|latest| {
            ending
                .devices
                .iter()
                .find(|(id, _)| *id == latest)
                .map(|(_, outcome)| *outcome)
        }) {
            Some(DeviceOutcome::Sampled) => SurfaceEnd::Sampled,
            Some(DeviceOutcome::Refused(refusal)) => SurfaceEnd::Refused(refusal),
            None => SurfaceEnd::Unused,
        };
        // The producer's code, run wherever the last clone dropped: a frame's
        // end, a GPU completion callback, a registry replacing a waiting
        // surface. None of those can carry its panic, so it stops here.
        if let Err(panic) = flui_foundation::panic::catch(move || ended(end)) {
            tracing::error!(
                target: "flui.gpu",
                panic = panic.text().unwrap_or("a non-text payload"),
                "an external surface's end callback panicked"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(color: YuvColor, [y, cb, cr]: [u8; 3]) -> [i32; 3] {
        let sample = [
            f32::from(y) / 255.0,
            f32::from(cb) / 255.0,
            f32::from(cr) / 255.0,
            1.0,
        ];
        color.rgb_rows().map(|row| {
            let value: f32 = row.iter().zip(sample).map(|(k, s)| k * s).sum();
            (value.clamp(0.0, 1.0) * 255.0).round() as i32
        })
    }

    /// Each matrix and range decodes its own codes for black, white and the
    /// three primaries to those colours within one code. The codes are the
    /// forward transform of each standard, rounded as an encoder rounds them.
    ///
    /// Fails with two matrices' coefficients swapped, a range's scale or bias
    /// changed, or the green row's signs flipped.
    #[test]
    fn each_matrix_and_range_decodes_its_own_codes() {
        let cases: [(YuvMatrix, YuvRange, [[u8; 3]; 5]); 6] = [
            (
                YuvMatrix::Bt601,
                YuvRange::Limited,
                [
                    [16, 128, 128],
                    [235, 128, 128],
                    [81, 90, 240],
                    [145, 54, 34],
                    [41, 240, 110],
                ],
            ),
            (
                YuvMatrix::Bt601,
                YuvRange::Full,
                [
                    [0, 128, 128],
                    [255, 128, 128],
                    [76, 85, 255],
                    [150, 44, 21],
                    [29, 255, 107],
                ],
            ),
            (
                YuvMatrix::Bt709,
                YuvRange::Limited,
                [
                    [16, 128, 128],
                    [235, 128, 128],
                    [63, 102, 240],
                    [173, 42, 26],
                    [32, 240, 118],
                ],
            ),
            (
                YuvMatrix::Bt709,
                YuvRange::Full,
                [
                    [0, 128, 128],
                    [255, 128, 128],
                    [54, 99, 255],
                    [182, 30, 12],
                    [18, 255, 116],
                ],
            ),
            (
                YuvMatrix::Bt2020,
                YuvRange::Limited,
                [
                    [16, 128, 128],
                    [235, 128, 128],
                    [74, 97, 240],
                    [164, 47, 25],
                    [29, 240, 119],
                ],
            ),
            (
                YuvMatrix::Bt2020,
                YuvRange::Full,
                [
                    [0, 128, 128],
                    [255, 128, 128],
                    [67, 92, 255],
                    [173, 36, 11],
                    [15, 255, 117],
                ],
            ),
        ];
        let expected = [
            [0, 0, 0],
            [255, 255, 255],
            [255, 0, 0],
            [0, 255, 0],
            [0, 0, 255],
        ];
        for (matrix, range, codes) in cases {
            for (code, rgb) in codes.into_iter().zip(expected) {
                let decoded = decode(YuvColor::new(matrix, range), code);
                for (got, want) in decoded.into_iter().zip(rgb) {
                    assert!(
                        (got - want).abs() <= 2,
                        "{matrix:?} {range:?} {code:?} decodes to {decoded:?}, not {rgb:?}"
                    );
                }
            }
        }
    }

    fn encode_p010(color: YuvColor, [r, g, b]: [f64; 3]) -> [u16; 3] {
        let (kr, kb) = color.matrix.coefficients();
        let kg = 1.0 - kr - kb;
        let y_norm = kr * r + kg * g + kb * b;
        let cb_norm = (b - y_norm) / (2.0 * (1.0 - kb));
        let cr_norm = (r - y_norm) / (2.0 * (1.0 - kr));
        let (y10, cb10, cr10) = match color.range {
            YuvRange::Limited => (
                (64.0 + 876.0 * y_norm).round(),
                (512.0 + 896.0 * cb_norm).round(),
                (512.0 + 896.0 * cr_norm).round(),
            ),
            YuvRange::Full => (
                (1023.0 * y_norm).round(),
                (512.0 + 1023.0 * cb_norm).round(),
                (512.0 + 1023.0 * cr_norm).round(),
            ),
        };
        [
            ((y10.clamp(0.0, 1023.0) as u16) << 6),
            ((cb10.clamp(0.0, 1023.0) as u16) << 6),
            ((cr10.clamp(0.0, 1023.0) as u16) << 6),
        ]
    }

    #[test]
    fn each_matrix_and_range_decodes_p010_codes() {
        let matrices = [YuvMatrix::Bt601, YuvMatrix::Bt709, YuvMatrix::Bt2020];
        let ranges = [YuvRange::Limited, YuvRange::Full];
        let colors = [
            ([0.0, 0.0, 0.0], [0, 0, 0]),
            ([1.0, 1.0, 1.0], [255, 255, 255]),
            ([1.0, 0.0, 0.0], [255, 0, 0]),
            ([0.0, 1.0, 0.0], [0, 255, 0]),
            ([0.0, 0.0, 1.0], [0, 0, 255]),
        ];
        for matrix in matrices {
            for range in ranges {
                let yuv_color = YuvColor::new(matrix, range);
                let rows = yuv_color.rgb_rows_p010();
                for (rgb_f, want_rgb) in colors {
                    let [y, cb, cr] = encode_p010(yuv_color, rgb_f);
                    let sample = [
                        f32::from(y) / 65535.0,
                        f32::from(cb) / 65535.0,
                        f32::from(cr) / 65535.0,
                        1.0,
                    ];
                    let decoded = rows.map(|row| {
                        let value: f32 = row.iter().zip(sample).map(|(k, s)| k * s).sum();
                        (value.clamp(0.0, 1.0) * 255.0).round() as i32
                    });
                    for (got, want) in decoded.into_iter().zip(want_rgb) {
                        assert!(
                            (got - want).abs() <= 1,
                            "P010 {matrix:?} {range:?} {rgb_f:?} decodes to {decoded:?}, not {want_rgb:?}"
                        );
                    }
                }
            }
        }
    }

    fn rgb_to_xyz(primaries: [(f64, f64); 3]) -> [[f64; 3]; 3] {
        let cols = primaries.map(|(x, y)| [x / y, 1.0, (1.0 - x - y) / y]);
        let c = [
            [cols[0][0], cols[1][0], cols[2][0]],
            [cols[0][1], cols[1][1], cols[2][1]],
            [cols[0][2], cols[1][2], cols[2][2]],
        ];
        let inv = inv3(c);
        let d65 = [0.3127 / 0.3290, 1.0, (1.0 - 0.3127 - 0.3290) / 0.3290];
        let s: [f64; 3] = inv.map(|row| row[0] * d65[0] + row[1] * d65[1] + row[2] * d65[2]);
        [
            [c[0][0] * s[0], c[0][1] * s[1], c[0][2] * s[2]],
            [c[1][0] * s[0], c[1][1] * s[1], c[1][2] * s[2]],
            [c[2][0] * s[0], c[2][1] * s[1], c[2][2] * s[2]],
        ]
    }

    fn inv3(m: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
        let c00 = m[1][1] * m[2][2] - m[1][2] * m[2][1];
        let c01 = -(m[1][0] * m[2][2] - m[1][2] * m[2][0]);
        let c02 = m[1][0] * m[2][1] - m[1][1] * m[2][0];
        let c10 = -(m[0][1] * m[2][2] - m[0][2] * m[2][1]);
        let c11 = m[0][0] * m[2][2] - m[0][2] * m[2][0];
        let c12 = -(m[0][0] * m[2][1] - m[0][1] * m[2][0]);
        let c20 = m[0][1] * m[1][2] - m[0][2] * m[1][1];
        let c21 = -(m[0][0] * m[1][2] - m[0][2] * m[1][0]);
        let c22 = m[0][0] * m[1][1] - m[0][1] * m[1][0];
        let det = m[0][0] * c00 + m[0][1] * c01 + m[0][2] * c02;
        [
            [c00 / det, c10 / det, c20 / det],
            [c01 / det, c11 / det, c21 / det],
            [c02 / det, c12 / det, c22 / det],
        ]
    }

    fn mul3(a: [[f64; 3]; 3], b: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
        std::array::from_fn(|r| {
            std::array::from_fn(|c| a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c])
        })
    }

    #[test]
    fn primaries_matrices_and_luminance_match_cie_chromaticities() {
        let bt709_xyz = rgb_to_xyz([(0.640, 0.330), (0.300, 0.600), (0.150, 0.060)]);
        let xyz_to_bt709 = inv3(bt709_xyz);
        for (primaries, xy) in [
            (
                YuvPrimaries::Bt601,
                [(0.630, 0.340), (0.310, 0.595), (0.155, 0.070)],
            ),
            (
                YuvPrimaries::Bt709,
                [(0.640, 0.330), (0.300, 0.600), (0.150, 0.060)],
            ),
            (
                YuvPrimaries::Bt2020,
                [(0.708, 0.292), (0.170, 0.797), (0.131, 0.046)],
            ),
        ] {
            let src_xyz = rgb_to_xyz(xy);
            let expected = mul3(xyz_to_bt709, src_xyz);
            let actual = primaries.to_bt709_matrix();
            for r in 0..3 {
                let row_sum = actual[r][0] + actual[r][1] + actual[r][2];
                assert!(
                    (row_sum - 1.0).abs() < 1e-5,
                    "{primaries:?} row {r} preserves D65 white: {row_sum}"
                );
                for c in 0..3 {
                    assert!(
                        (f64::from(actual[r][c]) - expected[r][c]).abs() < 5e-6,
                        "{primaries:?}[{r}][{c}]: got {}, expected {}",
                        actual[r][c],
                        expected[r][c]
                    );
                }
            }
            let lum = primaries.luminance();
            for c in 0..3 {
                assert!(
                    (f64::from(lum[c]) - src_xyz[1][c]).abs() < 1e-4,
                    "{primaries:?} luminance[{c}]: got {}, expected {}",
                    lum[c],
                    src_xyz[1][c]
                );
            }
        }
    }

    #[test]
    fn pq_and_hlg_working_srgb_follow_bt2100_and_headroom() {
        fn pq_encode(nits: f32) -> f32 {
            const M1: f32 = 2610.0 / 16384.0;
            const M2: f32 = 2523.0 / 4096.0 * 128.0;
            const C1: f32 = 3424.0 / 4096.0;
            const C2: f32 = 2413.0 / 4096.0 * 32.0;
            const C3: f32 = 2392.0 / 4096.0 * 32.0;
            let p = (nits / 10_000.0).powf(M1);
            ((C1 + C2 * p) / (1.0 + C3 * p)).powf(M2)
        }

        let pq = YuvColor::new(YuvMatrix::Bt2020, YuvRange::Limited).with_transfer(YuvTransfer::Pq);
        let white_203 = pq.to_working_srgb([pq_encode(203.0); 3], 4.0);
        for channel in white_203 {
            assert!(
                (channel - 1.0).abs() < 1e-3,
                "203-nit PQ white is 1.0: {white_203:?}"
            );
        }
        let bright = [pq_encode(812.0), pq_encode(406.0), pq_encode(203.0)];
        let hdr = pq
            .with_primaries(YuvPrimaries::Bt709)
            .to_working_srgb(bright, 4.0)
            .map(srgb_decode_channel);
        assert!(
            (hdr[0] - 4.0).abs() < 1e-2
                && (hdr[1] - 2.0).abs() < 1e-2
                && (hdr[2] - 1.0).abs() < 1e-2,
            "scene-referred on HDR window: {hdr:?}"
        );
        let sdr = pq
            .with_primaries(YuvPrimaries::Bt709)
            .to_working_srgb(bright, 1.0)
            .map(srgb_decode_channel);
        assert!(
            (sdr[0] - 1.0).abs() < 2e-3
                && (sdr[1] - 0.5).abs() < 2e-3
                && (sdr[2] - 0.25).abs() < 2e-3,
            "hue-preserving scale on SDR window: {sdr:?}"
        );

        let hlg =
            YuvColor::new(YuvMatrix::Bt2020, YuvRange::Limited).with_transfer(YuvTransfer::Hlg);
        let hlg_75 = hlg.to_working_srgb([0.75; 3], 4.0).map(srgb_decode_channel);
        for channel in hlg_75 {
            assert!(
                (channel - 1.0).abs() < 5e-3,
                "75% HLG white lands at 203 nits (1.0): {hlg_75:?}"
            );
        }
        let hlg_peak = hlg.to_working_srgb([1.0; 3], 4.0).map(srgb_decode_channel);
        for channel in hlg_peak {
            assert!(
                (channel - 1000.0 / 203.0).abs() < 1e-2,
                "100% HLG white lands at 1000 / 203: {hlg_peak:?}"
            );
        }

        let wide_red = YuvColor::new(YuvMatrix::Bt2020, YuvRange::Limited)
            .to_working_srgb([1.0, 0.0, 0.0], 4.0);
        assert!(
            wide_red[0] > 1.2 && wide_red[1] < -0.3 && wide_red[2] < -0.1,
            "BT.2020 red leaves sRGB in the working encoding: {wide_red:?}"
        );
    }
}
