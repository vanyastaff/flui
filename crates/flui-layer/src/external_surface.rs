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

/// The code range of a Y'CbCr surface's 8-bit samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a sample uses the studio range or all of its codes"
)]
pub enum YuvRange {
    /// Luma in 16..=235 and chroma in 16..=240, as broadcast video is.
    Limited,
    /// Luma and chroma in 0..=255, as JPEG and most cameras are.
    Full,
}

/// How a Y'CbCr surface's samples become R'G'B'.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct YuvColor {
    /// The luma coefficients.
    pub matrix: YuvMatrix,
    /// The code range.
    pub range: YuvRange,
}

impl YuvColor {
    /// The matrix and range of `matrix` and `range`.
    #[must_use]
    pub const fn new(matrix: YuvMatrix, range: YuvRange) -> Self {
        Self { matrix, range }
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
    #[must_use]
    pub fn new(modifier: u64, planes: Vec<DmaBufPlane>) -> Self {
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
            ended: None,
        }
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
            .finish_non_exhaustive()
    }
}

/// One access to an [`ExternalSurface`], shared by everything on the raster
/// side that still reads the buffer: the texture's waiting or drawn slot and
/// each submitted frame that sampled it. The access ends, and the producer is
/// told, when the last clone drops.
#[derive(Clone)]
pub struct SurfaceAccess(Arc<Held>);

struct Held {
    size: (u32, u32),
    format: SurfaceFormat,
    memory: SurfaceMemory,
    ending: CrossThreadMutex<Ending>,
}

struct Ending {
    sampled: bool,
    refusal: Option<SurfaceRefusal>,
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
            ended,
        } = surface;
        Self(Arc::new(Held {
            size,
            format,
            memory,
            ending: CrossThreadMutex::new(Ending {
                sampled: false,
                refusal: None,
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

    /// Records that a device imported the surface, so its end is
    /// [`SurfaceEnd::Sampled`] whatever another device answered.
    pub fn mark_sampled(&self) {
        self.0.ending.lock().sampled = true;
    }

    /// Records that a device could not import the surface. The first refusal
    /// is the one reported, and only when no device imported it.
    pub fn refuse(&self, refusal: SurfaceRefusal) {
        self.0.ending.lock().refusal.get_or_insert(refusal);
    }
}

impl fmt::Debug for SurfaceAccess {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SurfaceAccess")
            .field("size", &self.0.size)
            .field("format", &self.0.format)
            .finish_non_exhaustive()
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let ending = self.ending.get_mut();
        let Some(ended) = ending.ended.take() else {
            return;
        };
        let end = match (ending.sampled, ending.refusal) {
            (true, _) => SurfaceEnd::Sampled,
            (false, Some(refusal)) => SurfaceEnd::Refused(refusal),
            (false, None) => SurfaceEnd::Unused,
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
}
