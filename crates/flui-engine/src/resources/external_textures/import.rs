//! Platform memory imported as textures of the engine's device, without
//! copying a texel (ADR-0444).
//!
//! Each platform's import goes through `wgpu::hal`: the backend wraps the
//! producer's memory in its own texture object, and wgpu takes that object
//! as a `wgpu::Texture` the registry validates and samples like any other.
//! Linux DMA-BUFs on Vulkan and Windows DXGI shared handles on Direct3D 12 are
//! built; a surface of any other memory, or on a device without the import, is
//! refused with a typed [`SurfaceRefusal`].

use flui_layer::{SurfaceAccess, SurfaceRefusal};

/// The textures a surface's planes were imported as.
#[derive(Debug)]
pub(crate) struct SurfacePlanes {
    /// The only plane of an RGB surface, or the luma plane.
    pub(crate) first: wgpu::Texture,
    /// The interleaved chroma plane of a two-plane Y'CbCr surface.
    pub(crate) chroma: Option<wgpu::Texture>,
}

/// Imports a surface's memory on a device. A slot holds one, the platform's
/// ([`import_surface`]) outside tests.
pub(crate) type SurfaceImporter =
    fn(&wgpu::Device, &SurfaceAccess) -> Result<SurfacePlanes, SurfaceRefusal>;

/// Imports `access`'s memory on `device` through the backend that can.
///
/// # Errors
/// [`SurfaceRefusal::Unsupported`] where the device's backend has no import
/// for the memory, [`SurfaceRefusal::Layout`] for memory that does not fit the
/// format, [`SurfaceRefusal::Driver`] when the driver refuses.
pub(crate) fn import_surface(
    device: &wgpu::Device,
    access: &SurfaceAccess,
) -> Result<SurfacePlanes, SurfaceRefusal> {
    match access.memory() {
        #[cfg(target_os = "linux")]
        flui_layer::SurfaceMemory::DmaBuf(buffer) => dma_buf::import(device, access, buffer),
        #[cfg(windows)]
        flui_layer::SurfaceMemory::DxgiSharedHandle(shared) => dxgi::import(device, access, shared),
        _ => {
            let _ = device;
            Err(SurfaceRefusal::Unsupported)
        }
    }
}

/// Stands in for a platform import in a test: blank textures of the
/// surface's planes on `device`, made without a queue write.
///
/// # Errors
/// [`SurfaceRefusal::Unsupported`] for P010 on a device without
/// `TEXTURE_FORMAT_16BIT_NORM`.
#[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
pub(crate) fn blank_planes(
    device: &wgpu::Device,
    access: &SurfaceAccess,
) -> Result<SurfacePlanes, SurfaceRefusal> {
    use flui_layer::SurfaceFormat;

    let (width, height) = access.size();
    let plane = |label, (width, height): (u32, u32), format| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    };
    Ok(match access.format() {
        SurfaceFormat::Nv12(_) => SurfacePlanes {
            first: plane(
                "blank luma plane",
                (width, height),
                wgpu::TextureFormat::R8Unorm,
            ),
            chroma: Some(plane(
                "blank chroma plane",
                (width.div_ceil(2), height.div_ceil(2)),
                wgpu::TextureFormat::Rg8Unorm,
            )),
        },
        SurfaceFormat::P010(_) => {
            if !device
                .features()
                .contains(wgpu::Features::TEXTURE_FORMAT_16BIT_NORM)
            {
                return Err(SurfaceRefusal::Unsupported);
            }
            SurfacePlanes {
                first: plane(
                    "blank P010 luma plane",
                    (width, height),
                    wgpu::TextureFormat::R16Unorm,
                ),
                chroma: Some(plane(
                    "blank P010 chroma plane",
                    (width.div_ceil(2), height.div_ceil(2)),
                    wgpu::TextureFormat::Rg16Unorm,
                )),
            }
        }
        SurfaceFormat::Bgra8(_) => SurfacePlanes {
            first: plane(
                "blank surface",
                (width, height),
                wgpu::TextureFormat::Bgra8Unorm,
            ),
            chroma: None,
        },
        _ => SurfacePlanes {
            first: plane(
                "blank surface",
                (width, height),
                wgpu::TextureFormat::Rgba8Unorm,
            ),
            chroma: None,
        },
    })
}

/// Whether a device imports DMA-BUFs, for a test that expects its refusal.
#[cfg(all(test, feature = "testing", target_os = "linux"))]
pub(crate) use dma_buf::imports_dma_buf;

#[cfg(target_os = "linux")]
mod dma_buf {
    use flui_layer::{DmaBuf, DmaBufPlane, SurfaceAccess, SurfaceFormat, SurfaceRefusal};

    use super::SurfacePlanes;

    /// Imports each plane of `buffer` as a single-plane Vulkan image: the
    /// only plane of an RGB surface in its own format, the planes of NV12 as
    /// `R8` and `RG8` images over the same memory, which is how its luma and
    /// chroma are laid out.
    pub(super) fn import(
        device: &wgpu::Device,
        access: &SurfaceAccess,
        buffer: &DmaBuf,
    ) -> Result<SurfacePlanes, SurfaceRefusal> {
        if !imports_dma_buf(device) {
            return Err(SurfaceRefusal::Unsupported);
        }
        let (width, height) = access.size();
        let chroma_size = (width.div_ceil(2), height.div_ceil(2));
        let planes = buffer.planes();
        let modifier = buffer.modifier();
        match (access.format(), planes) {
            (SurfaceFormat::Rgba8(_), [plane]) => Ok(SurfacePlanes {
                first: import_plane(
                    device,
                    plane,
                    modifier,
                    wgpu::TextureFormat::Rgba8Unorm,
                    (width, height),
                )?,
                chroma: None,
            }),
            (SurfaceFormat::Bgra8(_), [plane]) => Ok(SurfacePlanes {
                first: import_plane(
                    device,
                    plane,
                    modifier,
                    wgpu::TextureFormat::Bgra8Unorm,
                    (width, height),
                )?,
                chroma: None,
            }),
            (SurfaceFormat::Nv12(_), [luma, chroma]) => Ok(SurfacePlanes {
                first: import_plane(
                    device,
                    luma,
                    modifier,
                    wgpu::TextureFormat::R8Unorm,
                    (width, height),
                )?,
                chroma: Some(import_plane(
                    device,
                    chroma,
                    modifier,
                    wgpu::TextureFormat::Rg8Unorm,
                    chroma_size,
                )?),
            }),
            (SurfaceFormat::P010(_), [luma, chroma]) => {
                if !device
                    .features()
                    .contains(wgpu::Features::TEXTURE_FORMAT_16BIT_NORM)
                {
                    return Err(SurfaceRefusal::Unsupported);
                }
                Ok(SurfacePlanes {
                    first: import_plane(
                        device,
                        luma,
                        modifier,
                        wgpu::TextureFormat::R16Unorm,
                        (width, height),
                    )?,
                    chroma: Some(import_plane(
                        device,
                        chroma,
                        modifier,
                        wgpu::TextureFormat::Rg16Unorm,
                        chroma_size,
                    )?),
                })
            }
            (
                SurfaceFormat::Rgba8(_)
                | SurfaceFormat::Bgra8(_)
                | SurfaceFormat::Nv12(_)
                | SurfaceFormat::P010(_),
                _,
            ) => Err(SurfaceRefusal::Layout),
            _ => Err(SurfaceRefusal::Unsupported),
        }
    }

    /// The device extensions wgpu-hal's DMA-BUF import needs. wgpu-hal enables
    /// each on a device wherever the adapter offers it.
    const DMA_BUF_EXTENSIONS: [&std::ffi::CStr; 3] = [
        c"VK_KHR_external_memory_fd",
        c"VK_EXT_external_memory_dma_buf",
        c"VK_EXT_image_drm_format_modifier",
    ];

    /// Whether `device` is a Vulkan device with every extension of
    /// [`DMA_BUF_EXTENSIONS`] enabled.
    #[expect(
        unsafe_code,
        reason = "a device's Vulkan extensions are read only through wgpu's hal, whose `as_hal` is an `unsafe fn`"
    )]
    pub(crate) fn imports_dma_buf(device: &wgpu::Device) -> bool {
        // SAFETY: `as_hal` asks that the device it hands out is not destroyed
        // through the guard and that wgpu-hal's rules hold. The guard is read
        // for its list of enabled extensions and dropped; nothing is created
        // or destroyed through it.
        let Some(hal_device) = (unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() }) else {
            return false;
        };
        let enabled = hal_device.enabled_device_extensions();
        DMA_BUF_EXTENSIONS
            .iter()
            .all(|needed| enabled.contains(needed))
    }

    #[expect(
        unsafe_code,
        reason = "a DMA-BUF becomes a texture only through wgpu's hal, whose import and wrap are `unsafe fn`s"
    )]
    fn import_plane(
        device: &wgpu::Device,
        plane: &DmaBufPlane,
        modifier: u64,
        format: wgpu::TextureFormat,
        (width, height): (u32, u32),
    ) -> Result<wgpu::Texture, SurfaceRefusal> {
        let texel_bytes = u64::from(format.block_copy_size(None).unwrap_or(4));
        if u64::from(plane.stride) < u64::from(width) * texel_bytes {
            return Err(SurfaceRefusal::Layout);
        }
        // Vulkan takes the descriptor it imports, so it gets a duplicate and
        // the surface keeps its own for a later device.
        let fd = plane.fd.try_clone().map_err(|error| {
            tracing::debug!(target: "flui.gpu", %error, "a DMA-BUF descriptor could not be duplicated");
            SurfaceRefusal::Driver
        })?;
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let hal_descriptor = wgpu::hal::TextureDescriptor {
            label: Some("external surface plane"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUses::RESOURCE,
            memory_flags: wgpu::hal::MemoryFlags::empty(),
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2),
            view_formats: Vec::new(),
        };
        // SAFETY: `as_hal` asks that the device it hands out is not destroyed
        // through the guard and that wgpu-hal's rules hold. The guard is used
        // for one image creation and dropped before `device` is used again;
        // nothing is destroyed through it.
        let Some(hal_device) = (unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() }) else {
            return Err(SurfaceRefusal::Unsupported);
        };
        // SAFETY: the device has every extension of `DMA_BUF_EXTENSIONS`
        // enabled, checked by the caller. `fd` is an owned descriptor the producer states is a
        // DMA-BUF; the driver validates it (`vkGetMemoryFdPropertiesKHR`) and
        // answers an error for any other file, and the call closes it on every
        // failure. `hal_descriptor` describes the image created here, one mip
        // level of one layer, and the modifier, stride and offset are the
        // producer's statement of the plane's layout: a wrong one reads other
        // bytes of the same buffer or is refused by the driver, never memory
        // outside the buffer, whose size the kernel holds.
        let imported = unsafe {
            hal_device.texture_from_dmabuf_fd(
                fd,
                &hal_descriptor,
                modifier,
                u64::from(plane.stride),
                u64::from(plane.offset),
            )
        };
        drop(hal_device);
        let hal_texture = imported.map_err(|error| {
            tracing::debug!(target: "flui.gpu", %error, "the Vulkan driver refused a DMA-BUF plane");
            SurfaceRefusal::Driver
        })?;
        // SAFETY: `hal_texture` was created just above from this device's hal
        // device with the same size, format, mip and sample counts as the
        // descriptor below, and wgpu-hal owns its image and memory. Its
        // texels are the producer's, so it is initialized and `cleared`: a
        // lazy clear would erase them. The image was created in
        // `VK_IMAGE_LAYOUT_UNDEFINED`, which `UNINITIALIZED` names as the
        // state of wgpu's first barrier on it.
        let texture = unsafe {
            device.create_texture_from_hal::<wgpu::hal::api::Vulkan>(
                hal_texture,
                &wgpu::TextureDescriptor {
                    label: Some("external surface plane"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                    texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2),
                },
                wgpu::TextureUses::UNINITIALIZED,
                true,
            )
        };
        Ok(texture)
    }
}

#[cfg(windows)]
mod dxgi {
    use std::os::windows::io::AsRawHandle;

    use flui_layer::{DxgiSharedHandle, SurfaceAccess, SurfaceFormat, SurfaceRefusal};

    use super::SurfacePlanes;

    /// Imports a Windows DXGI shared NT handle on a Direct3D 12 device via
    /// `ID3D12Device::OpenSharedHandle` and `wgpu::hal::dx12::Device::texture_from_raw`
    /// (ADR-0444 §7).
    #[expect(
        unsafe_code,
        reason = "DXGI shared handles are opened through D3D12 COM and wrapped via wgpu::hal::dx12"
    )]
    pub(super) fn import(
        device: &wgpu::Device,
        access: &SurfaceAccess,
        shared: &DxgiSharedHandle,
    ) -> Result<SurfacePlanes, SurfaceRefusal> {
        let (width, height) = access.size();
        let max_dim = device.limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width > max_dim || height > max_dim {
            return Err(SurfaceRefusal::Size);
        }
        let format = match access.format() {
            SurfaceFormat::Rgba8(_) => wgpu::TextureFormat::Rgba8Unorm,
            SurfaceFormat::Bgra8(_) => wgpu::TextureFormat::Bgra8Unorm,
            SurfaceFormat::Nv12(_) => {
                if !device
                    .features()
                    .contains(wgpu::Features::TEXTURE_FORMAT_NV12)
                {
                    return Err(SurfaceRefusal::Unsupported);
                }
                wgpu::TextureFormat::NV12
            }
            SurfaceFormat::P010(_) => {
                if !device
                    .features()
                    .contains(wgpu::Features::TEXTURE_FORMAT_P010)
                {
                    return Err(SurfaceRefusal::Unsupported);
                }
                wgpu::TextureFormat::P010
            }
            _ => return Err(SurfaceRefusal::Unsupported),
        };
        let raw_handle = shared.as_handle().as_raw_handle();
        if raw_handle.is_null() {
            return Err(SurfaceRefusal::Driver);
        }

        // SAFETY: `as_hal` is read only to call `OpenSharedHandle` on the
        // underlying `ID3D12Device` and dropped before any `wgpu::Device` call.
        let Some(hal_device) = (unsafe { device.as_hal::<wgpu::hal::api::Dx12>() }) else {
            return Err(SurfaceRefusal::Unsupported);
        };
        fn constrain_d3d12_resource<R>(
            _: Option<&R>,
            _: unsafe fn(
                R,
                wgpu::TextureFormat,
                wgpu::TextureDimension,
                wgpu::Extent3d,
                u32,
                u32,
                Option<wgpu::hal::DropCallback>,
            ) -> wgpu::hal::dx12::Texture,
        ) {
        }

        let mut resource = None;
        constrain_d3d12_resource(resource.as_ref(), wgpu::hal::dx12::Device::texture_from_raw);
        // SAFETY: `windows::Win32::Foundation::HANDLE` is a `#[repr(transparent)]`
        // wrapper around `*mut c_void`, inferred from `OpenSharedHandle`'s first
        // parameter; `raw_handle` is a borrowed valid NT handle for the duration
        // of this call. D3D12 validates the handle and returns an error for any
        // handle that does not name a compatible shared D3D12 resource.
        let opened = unsafe {
            #[expect(
                clippy::missing_transmute_annotations,
                reason = "`HANDLE` is wgpu-hal's `windows` type, which this crate does not name (ADR-0444 §7)"
            )]
            let nt_handle = std::mem::transmute(raw_handle);
            hal_device
                .raw_device()
                .OpenSharedHandle(nt_handle, &raw mut resource)
        };
        drop(hal_device);
        if let Err(error) = opened {
            tracing::debug!(target: "flui.gpu", %error, "D3D12 refused a DXGI shared handle");
            return Err(SurfaceRefusal::Driver);
        }
        let Some(resource) = resource else {
            return Err(SurfaceRefusal::Driver);
        };

        // SAFETY: `resource` is a live `ID3D12Resource` returned by `OpenSharedHandle`.
        let desc = unsafe { resource.GetDesc() };
        let shape = super::SharedResource {
            dimension: desc.Dimension.0,
            width: desc.Width,
            height: desc.Height,
            layers: desc.DepthOrArraySize,
            levels: desc.MipLevels,
            samples: desc.SampleDesc.Count,
            format: desc.Format.0,
            layout: desc.Layout.0,
            flags: desc.Flags.0,
        };
        if !shape.is_sampled_as(format, (width, height)) {
            return Err(SurfaceRefusal::Layout);
        }

        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        // SAFETY: `resource` was opened on this D3D12 device with the validated
        // 2D dimension, extent, single level and layer, sample count and format
        // checked above, and ownership of this COM reference
        // transfers into `hal_texture`.
        let hal_texture = unsafe {
            wgpu::hal::dx12::Device::texture_from_raw(
                resource,
                format,
                wgpu::TextureDimension::D2,
                size,
                1,
                1,
                None,
            )
        };
        // SAFETY: `hal_texture` wraps the D3D12 resource opened on this device
        // with the size, format, mip count and sample count checked above. Its
        // texels are the producer's, so `cleared = true` preserves them, and
        // `UNINITIALIZED` lets wgpu emit the initial barrier from COMMON.
        let first = unsafe {
            device.create_texture_from_hal::<wgpu::hal::api::Dx12>(
                hal_texture,
                &wgpu::TextureDescriptor {
                    label: Some("DXGI shared external surface"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                    texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2),
                },
                wgpu::TextureUses::UNINITIALIZED,
                true,
            )
        };
        Ok(SurfacePlanes {
            first,
            chroma: None,
        })
    }
}

/// The fields of a shared resource's `D3D12_RESOURCE_DESC` that decide
/// whether wgpu may wrap it as a surface's texture, as their raw values so
/// that the check runs, and is tested, on every host.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug)]
struct SharedResource {
    dimension: i32,
    width: u64,
    height: u32,
    layers: u16,
    levels: u16,
    samples: u32,
    format: i32,
    layout: i32,
    flags: i32,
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
    fn is_sampled_as(self, format: wgpu::TextureFormat, (width, height): (u32, u32)) -> bool {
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
    use super::{SharedResource, dxgi_formats};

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
