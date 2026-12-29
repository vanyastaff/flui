//! What a producer's memory says of itself, against what its surface declares.
//!
//! A buffer that names another size, format or layout than its surface would be
//! read as texels it does not hold, so an import reads the buffer's own
//! description before wgpu wraps it. The descriptions are held as plain values:
//! the checks run, and are tested, on every host.

/// The fields of an Apple `IOSurface` that decide whether Metal may wrap it
/// as a surface's planes, tested on every host.
#[cfg(any(target_os = "macos", target_os = "ios", test))]
#[derive(Clone, Copy, Debug)]
pub(super) struct IoSurfaceShape {
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) plane_count: usize,
    pub(super) pixel_format: u32,
    pub(super) plane0_size: (usize, usize),
    pub(super) plane1_size: Option<(usize, usize)>,
}

#[cfg(any(target_os = "macos", target_os = "ios", test))]
impl IoSurfaceShape {
    const RGBA: u32 = u32::from_be_bytes(*b"RGBA");
    const BGRA: u32 = u32::from_be_bytes(*b"BGRA");
    const NV12_VIDEO: u32 = u32::from_be_bytes(*b"420v");
    const NV12_FULL: u32 = u32::from_be_bytes(*b"420f");
    const P010_VIDEO: u32 = u32::from_be_bytes(*b"x420");
    const P010_FULL: u32 = u32::from_be_bytes(*b"xf20");

    pub(super) fn is_sampled_as(
        self,
        format: flui_layer::SurfaceFormat,
        (width, height): (u32, u32),
    ) -> bool {
        let (w, h) = (width as usize, height as usize);
        if self.width != w || self.height != h || self.plane0_size != (w, h) {
            return false;
        }
        let chroma = (width.div_ceil(2) as usize, height.div_ceil(2) as usize);
        match format {
            flui_layer::SurfaceFormat::Rgba8(_) => {
                self.plane_count <= 1 && self.pixel_format == Self::RGBA
            }
            flui_layer::SurfaceFormat::Bgra8(_) => {
                self.plane_count <= 1 && self.pixel_format == Self::BGRA
            }
            flui_layer::SurfaceFormat::Nv12(_) => {
                self.plane_count == 2
                    && matches!(self.pixel_format, Self::NV12_VIDEO | Self::NV12_FULL)
                    && self.plane1_size == Some(chroma)
            }
            flui_layer::SurfaceFormat::P010(_) => {
                self.plane_count == 2
                    && matches!(self.pixel_format, Self::P010_VIDEO | Self::P010_FULL)
                    && self.plane1_size == Some(chroma)
            }
            _ => false,
        }
    }
}

/// The fields of an Android `AHardwareBuffer_Desc` that decide whether Vulkan
/// may wrap it as a single-plane sampled RGBA/BGRA texture, tested on every
/// host.
#[cfg(any(target_os = "android", test))]
#[derive(Clone, Copy, Debug)]
pub(super) struct AndroidBufferShape {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) layers: u32,
    pub(super) format: u32,
    pub(super) usage: u64,
}

#[cfg(any(target_os = "android", test))]
impl AndroidBufferShape {
    /// `AHARDWAREBUFFER_FORMAT_R8G8B8A8_UNORM`.
    const R8G8B8A8_UNORM: u32 = 1;
    /// `AHARDWAREBUFFER_FORMAT_R8G8B8X8_UNORM`.
    const R8G8B8X8_UNORM: u32 = 2;
    /// `AHARDWAREBUFFER_FORMAT_B8G8R8A8_UNORM` (Android HAL `BGRA_8888`).
    const B8G8R8A8_UNORM: u32 = 5;
    /// `AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE`.
    const GPU_SAMPLED_IMAGE: u64 = 1 << 8;

    pub(super) fn is_sampled_as(
        self,
        format: wgpu::TextureFormat,
        (width, height): (u32, u32),
    ) -> bool {
        if self.width != width
            || self.height != height
            || self.layers != 1
            || self.usage & Self::GPU_SAMPLED_IMAGE == 0
        {
            return false;
        }
        match format {
            wgpu::TextureFormat::Rgba8Unorm => {
                matches!(self.format, Self::R8G8B8A8_UNORM | Self::R8G8B8X8_UNORM)
            }
            wgpu::TextureFormat::Bgra8Unorm => self.format == Self::B8G8R8A8_UNORM,
            _ => false,
        }
    }
}

/// The fields of a shared resource's `D3D12_RESOURCE_DESC` that decide
/// whether wgpu may wrap it as a surface's texture, as their raw values so
/// that the check runs, and is tested, on every host.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug)]
pub(super) struct SharedResource {
    pub(super) dimension: i32,
    pub(super) width: u64,
    pub(super) height: u32,
    pub(super) layers: u16,
    pub(super) levels: u16,
    pub(super) samples: u32,
    pub(super) format: i32,
    pub(super) layout: i32,
    pub(super) flags: i32,
}

#[cfg(any(windows, test))]
impl SharedResource {
    /// `D3D12_RESOURCE_DIMENSION_TEXTURE2D`.
    const TEXTURE_2D: i32 = 3;
    /// `D3D12_TEXTURE_LAYOUT_UNKNOWN`, the driver's own tiling; a row-major
    /// or swizzled layout cannot be read through a shader resource view.
    const DRIVER_LAYOUT: i32 = 0;
    /// `D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE`.
    const DENY_SHADER_RESOURCE: i32 = 0x8;

    /// Whether wgpu may wrap the resource as a sampled texture of `format`
    /// and `size`: the producer's handle is untrusted, and wgpu reads and
    /// tracks the resource as exactly one 2D level and layer of one sample
    /// in that format, so anything else would be read as texels it does not
    /// hold.
    pub(super) fn is_sampled_as(
        self,
        format: wgpu::TextureFormat,
        (width, height): (u32, u32),
    ) -> bool {
        self.dimension == Self::TEXTURE_2D
            && self.width == u64::from(width)
            && self.height == height
            && self.layers == 1
            && self.levels == 1
            && self.samples == 1
            && dxgi_formats(format).contains(&self.format)
            && self.layout == Self::DRIVER_LAYOUT
            && self.flags & Self::DENY_SHADER_RESOURCE == 0
    }
}

/// The `DXGI_FORMAT` values a shared resource may carry to be read as
/// `format`: its typed `UNORM` value, and for the RGB formats their
/// `TYPELESS` family, which a `UNORM` view reads. An `_SRGB` value is
/// refused: a fully typed resource is read only in its own format.
#[cfg(any(windows, test))]
fn dxgi_formats(format: wgpu::TextureFormat) -> &'static [i32] {
    /// `DXGI_FORMAT_R8G8B8A8_TYPELESS` and `_UNORM`.
    const RGBA8: [i32; 2] = [27, 28];
    /// `DXGI_FORMAT_B8G8R8A8_UNORM` and `_TYPELESS`.
    const BGRA8: [i32; 2] = [87, 90];
    /// `DXGI_FORMAT_NV12`.
    const NV12: [i32; 1] = [103];
    /// `DXGI_FORMAT_P010`.
    const P010: [i32; 1] = [104];
    match format {
        wgpu::TextureFormat::Rgba8Unorm => &RGBA8,
        wgpu::TextureFormat::Bgra8Unorm => &BGRA8,
        wgpu::TextureFormat::NV12 => &NV12,
        wgpu::TextureFormat::P010 => &P010,
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::{AndroidBufferShape, IoSurfaceShape, SharedResource, dxgi_formats};

    /// An Apple `IOSurface` is wrapped only when its extent, plane count,
    /// chroma dimensions and FourCC pixel format match the declared surface.
    #[test]
    fn an_io_surface_of_any_other_shape_is_refused() {
        use flui_layer::{SurfaceAlpha, SurfaceFormat, YuvColor, YuvMatrix, YuvRange};
        let nv12 = SurfaceFormat::Nv12(YuvColor::new(YuvMatrix::Bt709, YuvRange::Limited));
        let p010 = SurfaceFormat::P010(YuvColor::new(YuvMatrix::Bt2020, YuvRange::Limited));
        let bgra = SurfaceFormat::Bgra8(SurfaceAlpha::Premultiplied);
        let rgba = SurfaceFormat::Rgba8(SurfaceAlpha::Opaque);

        let fits_nv12 = IoSurfaceShape {
            width: 64,
            height: 32,
            plane_count: 2,
            pixel_format: IoSurfaceShape::NV12_VIDEO,
            plane0_size: (64, 32),
            plane1_size: Some((32, 16)),
        };
        assert!(fits_nv12.is_sampled_as(nv12, (64, 32)));
        assert!(
            IoSurfaceShape {
                pixel_format: IoSurfaceShape::NV12_FULL,
                ..fits_nv12
            }
            .is_sampled_as(nv12, (64, 32))
        );
        assert!(!fits_nv12.is_sampled_as(p010, (64, 32)));
        assert!(
            !IoSurfaceShape {
                plane_count: 1,
                ..fits_nv12
            }
            .is_sampled_as(nv12, (64, 32))
        );
        assert!(
            !IoSurfaceShape {
                plane1_size: Some((64, 32)),
                ..fits_nv12
            }
            .is_sampled_as(nv12, (64, 32))
        );
        assert!(
            IoSurfaceShape {
                pixel_format: IoSurfaceShape::P010_VIDEO,
                ..fits_nv12
            }
            .is_sampled_as(p010, (64, 32))
        );

        let fits_bgra = IoSurfaceShape {
            width: 64,
            height: 32,
            plane_count: 0,
            pixel_format: IoSurfaceShape::BGRA,
            plane0_size: (64, 32),
            plane1_size: None,
        };
        assert!(fits_bgra.is_sampled_as(bgra, (64, 32)));
        assert!(!fits_bgra.is_sampled_as(rgba, (64, 32)));
        assert!(
            IoSurfaceShape {
                pixel_format: IoSurfaceShape::RGBA,
                ..fits_bgra
            }
            .is_sampled_as(rgba, (64, 32))
        );
    }

    /// An Android `AHardwareBuffer` is wrapped only when it is a single-layer
    /// GPU-sampled RGBA/BGRA buffer of the declared extent.
    #[test]
    fn an_android_buffer_of_any_other_shape_is_refused() {
        let rgba = wgpu::TextureFormat::Rgba8Unorm;
        let bgra = wgpu::TextureFormat::Bgra8Unorm;
        let fits = AndroidBufferShape {
            width: 64,
            height: 32,
            layers: 1,
            format: AndroidBufferShape::R8G8B8A8_UNORM,
            usage: AndroidBufferShape::GPU_SAMPLED_IMAGE,
        };
        assert!(fits.is_sampled_as(rgba, (64, 32)));
        assert!(
            AndroidBufferShape {
                format: AndroidBufferShape::R8G8B8X8_UNORM,
                ..fits
            }
            .is_sampled_as(rgba, (64, 32))
        );
        assert!(!fits.is_sampled_as(bgra, (64, 32)));
        assert!(!AndroidBufferShape { usage: 0, ..fits }.is_sampled_as(rgba, (64, 32)));
        assert!(!AndroidBufferShape { layers: 2, ..fits }.is_sampled_as(rgba, (64, 32)));
        assert!(!AndroidBufferShape { width: 63, ..fits }.is_sampled_as(rgba, (64, 32)));
        assert!(
            AndroidBufferShape {
                format: AndroidBufferShape::B8G8R8A8_UNORM,
                ..fits
            }
            .is_sampled_as(bgra, (64, 32))
        );
        assert!(!fits.is_sampled_as(wgpu::TextureFormat::NV12, (64, 32)));
    }

    /// Each format a surface declares accepts only the `DXGI_FORMAT` values
    /// whose texels it reads: an `_SRGB` twin, the other byte order, the other
    /// Y'CbCr depth and a 16-bit float format are refused.
    #[test]
    fn a_shared_resource_is_read_only_as_its_own_dxgi_format() {
        let rows: [(wgpu::TextureFormat, &[i32], &[i32]); 4] = [
            (wgpu::TextureFormat::Rgba8Unorm, &[27, 28], &[29, 87, 10]),
            (wgpu::TextureFormat::Bgra8Unorm, &[87, 90], &[91, 28, 10]),
            (wgpu::TextureFormat::NV12, &[103], &[104, 28]),
            (wgpu::TextureFormat::P010, &[104], &[103, 105]),
        ];
        for (format, accepted, refused) in rows {
            for value in accepted {
                assert!(
                    dxgi_formats(format).contains(value),
                    "{format:?} reads {value}"
                );
            }
            for value in refused {
                assert!(
                    !dxgi_formats(format).contains(value),
                    "{format:?} refuses {value}"
                );
            }
        }
        assert_eq!(
            dxgi_formats(wgpu::TextureFormat::Rgba16Float),
            &[] as &[i32]
        );
    }

    /// A shared resource is wrapped only when every field of its descriptor
    /// is the surface's: each field changed alone is refused.
    #[test]
    fn a_shared_resource_of_any_other_shape_is_refused() {
        let rgba = wgpu::TextureFormat::Rgba8Unorm;
        let fits = SharedResource {
            dimension: SharedResource::TEXTURE_2D,
            width: 64,
            height: 32,
            layers: 1,
            levels: 1,
            samples: 1,
            format: 28,
            layout: SharedResource::DRIVER_LAYOUT,
            flags: 0,
        };
        assert!(fits.is_sampled_as(rgba, (64, 32)));
        let others: [(&str, SharedResource); 10] = [
            (
                "a 3D texture",
                SharedResource {
                    dimension: 4,
                    ..fits
                },
            ),
            ("another width", SharedResource { width: 63, ..fits }),
            ("another height", SharedResource { height: 33, ..fits }),
            ("two layers", SharedResource { layers: 2, ..fits }),
            ("two levels", SharedResource { levels: 2, ..fits }),
            ("four samples", SharedResource { samples: 4, ..fits }),
            ("an sRGB format", SharedResource { format: 29, ..fits }),
            ("a row-major layout", SharedResource { layout: 1, ..fits }),
            (
                "no shader resource",
                SharedResource {
                    flags: SharedResource::DENY_SHADER_RESOURCE,
                    ..fits
                },
            ),
            (
                "a render target that denies sampling",
                SharedResource {
                    flags: 0x1 | 0x8,
                    ..fits
                },
            ),
        ];
        for (what, other) in others {
            assert!(!other.is_sampled_as(rgba, (64, 32)), "{what} is refused");
        }
        let render_target = SharedResource { flags: 0x1, ..fits };
        assert!(
            render_target.is_sampled_as(rgba, (64, 32)),
            "a render target may be sampled"
        );
    }
}
