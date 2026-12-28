//! Platform memory imported as textures of the engine's device, without
//! copying a texel (ADR-0444).
//!
//! Each platform's import goes through `wgpu::hal`: the backend wraps the
//! producer's memory in its own texture object, and wgpu takes that object
//! as a `wgpu::Texture` the registry validates and samples like any other.
//! Linux DMA-BUFs on Vulkan, Windows DXGI shared handles on Direct3D 12,
//! macOS/iOS `IOSurface`s on Metal and Android `AHardwareBuffer`s on Vulkan
//! are built; a surface of any other memory, or on a device without the
//! import, is refused with a typed [`SurfaceRefusal`].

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
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        flui_layer::SurfaceMemory::IoSurface(surface) => {
            io_surface::import(device, access, *surface)
        }
        #[cfg(target_os = "android")]
        flui_layer::SurfaceMemory::AndroidHardwareBuffer(buffer) => {
            android_hardware_buffer::import(device, access, *buffer)
        }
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

#[cfg(any(target_os = "macos", target_os = "ios"))]
mod io_surface {
    use std::ffi::{CStr, c_void};
    use std::ptr::NonNull;

    use flui_layer::{IoSurface, SurfaceAccess, SurfaceFormat, SurfaceRefusal};

    use super::{IoSurfaceShape, SurfacePlanes};

    const MTL_PIXEL_FORMAT_R8_UNORM: usize = 10;
    const MTL_PIXEL_FORMAT_R16_UNORM: usize = 20;
    const MTL_PIXEL_FORMAT_RG8_UNORM: usize = 30;
    const MTL_PIXEL_FORMAT_RG16_UNORM: usize = 60;
    const MTL_PIXEL_FORMAT_RGBA8_UNORM: usize = 70;
    const MTL_PIXEL_FORMAT_BGRA8_UNORM: usize = 80;
    const MTL_TEXTURE_USAGE_SHADER_READ: usize = 1;
    const MTL_TEXTURE_TYPE_2D: usize = 2;

    #[expect(
        unsafe_code,
        reason = "IOSurface framework C entry points for Mach port lookup and plane metadata"
    )]
    #[link(name = "IOSurface", kind = "framework")]
    unsafe extern "C" {
        fn IOSurfaceLookupFromMachPort(port: u32) -> *mut c_void;
        fn IOSurfaceGetWidth(buffer: *mut c_void) -> usize;
        fn IOSurfaceGetHeight(buffer: *mut c_void) -> usize;
        fn IOSurfaceGetPlaneCount(buffer: *mut c_void) -> usize;
        fn IOSurfaceGetWidthOfPlane(buffer: *mut c_void, plane_index: usize) -> usize;
        fn IOSurfaceGetHeightOfPlane(buffer: *mut c_void, plane_index: usize) -> usize;
        fn IOSurfaceGetPixelFormat(buffer: *mut c_void) -> u32;
    }

    #[expect(
        unsafe_code,
        reason = "CoreFoundation CFRelease to release the owned IOSurfaceRef"
    )]
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: *const c_void);
    }

    #[expect(
        unsafe_code,
        reason = "Objective-C runtime entry points to build MTLTextureDescriptor and call MTLDevice"
    )]
    #[link(name = "objc", kind = "dylib")]
    unsafe extern "C" {
        fn objc_getClass(name: *const std::ffi::c_char) -> *mut c_void;
        fn sel_registerName(name: *const std::ffi::c_char) -> *mut c_void;
        fn objc_release(obj: *mut c_void);
        fn objc_msgSend();
    }

    struct ObjcObjectGuard(NonNull<c_void>);

    impl Drop for ObjcObjectGuard {
        #[expect(
            unsafe_code,
            reason = "releasing an owned +1 Objective-C object created via alloc/init"
        )]
        fn drop(&mut self) {
            // SAFETY: `self.0` is an owned +1 Objective-C object created via
            // `[[MTLTextureDescriptor alloc] init]`.
            unsafe { objc_release(self.0.as_ptr()) };
        }
    }

    struct IoSurfaceGuard(NonNull<c_void>);

    impl Drop for IoSurfaceGuard {
        #[expect(
            unsafe_code,
            reason = "releasing the CoreFoundation IOSurfaceRef acquired from IOSurfaceLookupFromMachPort"
        )]
        fn drop(&mut self) {
            // SAFETY: `self.0` is an owned +1 `IOSurfaceRef` returned by
            // `IOSurfaceLookupFromMachPort`.
            unsafe { CFRelease(self.0.as_ptr().cast_const()) };
        }
    }

    /// Imports an Apple `IOSurface` Mach port send right on a Metal device
    /// through `IOSurfaceLookupFromMachPort` and
    /// `MTLDevice::newTextureWithDescriptor:iosurface:plane:` (ADR-0444 §7).
    #[expect(
        unsafe_code,
        reason = "IOSurface lookup and Metal texture wrapping use CoreFoundation/ObjC FFI and wgpu::hal::metal"
    )]
    pub(super) fn import(
        device: &wgpu::Device,
        access: &SurfaceAccess,
        surface: IoSurface,
    ) -> Result<SurfacePlanes, SurfaceRefusal> {
        let (width, height) = access.size();
        let max_dim = device.limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width > max_dim || height > max_dim {
            return Err(SurfaceRefusal::Size);
        }
        if matches!(access.format(), SurfaceFormat::P010(_))
            && !device
                .features()
                .contains(wgpu::Features::TEXTURE_FORMAT_16BIT_NORM)
        {
            return Err(SurfaceRefusal::Unsupported);
        }
        // Check Metal backend before looking up the Mach port.
        // SAFETY: `as_hal` guard is used only to borrow the raw `MTLDevice`
        // pointer for texture creation and dropped before any `wgpu::Device` call.
        let Some(hal_device) = (unsafe { device.as_hal::<wgpu::hal::api::Metal>() }) else {
            return Err(SurfaceRefusal::Unsupported);
        };
        let raw_device_ptr: *mut c_void = {
            let raw_ref = hal_device.raw_device();
            // SAFETY: `objc2::rc::Retained<ProtocolObject<dyn MTLDevice>>` is a
            // `#[repr(transparent)]` wrapper around `NonNull<MTLDevice>`.
            unsafe { *std::ptr::from_ref(raw_ref).cast::<*mut c_void>() }
        };
        drop(hal_device);

        if surface.mach_port() == 0 {
            return Err(SurfaceRefusal::Driver);
        }
        // SAFETY: `IOSurfaceLookupFromMachPort` validates the Mach port and
        // returns a +1 `IOSurfaceRef` or null.
        let io_surface = NonNull::new(unsafe { IOSurfaceLookupFromMachPort(surface.mach_port()) })
            .ok_or(SurfaceRefusal::Driver)?;
        let _guard = IoSurfaceGuard(io_surface);

        // SAFETY: `io_surface` is a live `IOSurfaceRef` owned by `_guard`.
        let shape = unsafe {
            let ptr = io_surface.as_ptr();
            let plane_count = IOSurfaceGetPlaneCount(ptr);
            let (plane0_size, plane1_size) = if plane_count >= 2 {
                (
                    (
                        IOSurfaceGetWidthOfPlane(ptr, 0),
                        IOSurfaceGetHeightOfPlane(ptr, 0),
                    ),
                    Some((
                        IOSurfaceGetWidthOfPlane(ptr, 1),
                        IOSurfaceGetHeightOfPlane(ptr, 1),
                    )),
                )
            } else {
                ((IOSurfaceGetWidth(ptr), IOSurfaceGetHeight(ptr)), None)
            };
            IoSurfaceShape {
                width: IOSurfaceGetWidth(ptr),
                height: IOSurfaceGetHeight(ptr),
                plane_count,
                pixel_format: IOSurfaceGetPixelFormat(ptr),
                plane0_size,
                plane1_size,
            }
        };
        if !shape.is_sampled_as(access.format(), (width, height)) {
            return Err(SurfaceRefusal::Layout);
        }

        let chroma_size = (width.div_ceil(2), height.div_ceil(2));
        match access.format() {
            SurfaceFormat::Rgba8(_) => Ok(SurfacePlanes {
                first: import_plane(
                    device,
                    raw_device_ptr,
                    io_surface.as_ptr(),
                    0,
                    (width, height),
                    MTL_PIXEL_FORMAT_RGBA8_UNORM,
                    wgpu::TextureFormat::Rgba8Unorm,
                )?,
                chroma: None,
            }),
            SurfaceFormat::Bgra8(_) => Ok(SurfacePlanes {
                first: import_plane(
                    device,
                    raw_device_ptr,
                    io_surface.as_ptr(),
                    0,
                    (width, height),
                    MTL_PIXEL_FORMAT_BGRA8_UNORM,
                    wgpu::TextureFormat::Bgra8Unorm,
                )?,
                chroma: None,
            }),
            SurfaceFormat::Nv12(_) => Ok(SurfacePlanes {
                first: import_plane(
                    device,
                    raw_device_ptr,
                    io_surface.as_ptr(),
                    0,
                    (width, height),
                    MTL_PIXEL_FORMAT_R8_UNORM,
                    wgpu::TextureFormat::R8Unorm,
                )?,
                chroma: Some(import_plane(
                    device,
                    raw_device_ptr,
                    io_surface.as_ptr(),
                    1,
                    chroma_size,
                    MTL_PIXEL_FORMAT_RG8_UNORM,
                    wgpu::TextureFormat::Rg8Unorm,
                )?),
            }),
            SurfaceFormat::P010(_) => Ok(SurfacePlanes {
                first: import_plane(
                    device,
                    raw_device_ptr,
                    io_surface.as_ptr(),
                    0,
                    (width, height),
                    MTL_PIXEL_FORMAT_R16_UNORM,
                    wgpu::TextureFormat::R16Unorm,
                )?,
                chroma: Some(import_plane(
                    device,
                    raw_device_ptr,
                    io_surface.as_ptr(),
                    1,
                    chroma_size,
                    MTL_PIXEL_FORMAT_RG16_UNORM,
                    wgpu::TextureFormat::Rg16Unorm,
                )?),
            }),
            _ => Err(SurfaceRefusal::Unsupported),
        }
    }

    #[expect(
        unsafe_code,
        reason = "wraps a +1 id<MTLTexture> created from IOSurface into wgpu::hal::metal::Texture without adding objc2-metal to Cargo.toml"
    )]
    fn import_plane(
        device: &wgpu::Device,
        raw_device: *mut c_void,
        io_surface: *mut c_void,
        plane: usize,
        (width, height): (u32, u32),
        mtl_pixel_format: usize,
        format: wgpu::TextureFormat,
    ) -> Result<wgpu::Texture, SurfaceRefusal> {
        unsafe fn wrap_metal_texture_2d<R, T>(
            raw_tex: NonNull<c_void>,
            format: wgpu::TextureFormat,
            copy_size: wgpu::hal::CopyExtent,
            ctor: unsafe fn(
                R,
                wgpu::TextureFormat,
                T,
                u32,
                u32,
                wgpu::hal::CopyExtent,
                Option<wgpu::hal::DropCallback>,
            ) -> wgpu::hal::metal::Texture,
        ) -> wgpu::hal::metal::Texture {
            // SAFETY: `Retained<ProtocolObject<dyn MTLTexture>>` is
            // `#[repr(transparent)]` around `NonNull<MTLTexture>` and owns the
            // +1 reference returned by `newTextureWithDescriptor:iosurface:plane:`.
            let raw: R = unsafe { std::mem::transmute_copy(&raw_tex) };
            // SAFETY: `MTLTextureType` is `#[repr(transparent)]` around `usize` (`NSUInteger`).
            let raw_type: T = unsafe { std::mem::transmute_copy(&MTL_TEXTURE_TYPE_2D) };
            // SAFETY: `raw` is a live +1 2D `MTLTexture` matching `format` and `copy_size`.
            unsafe { ctor(raw, format, raw_type, 1, 1, copy_size, None) }
        }

        let sel = |name: &CStr| {
            // SAFETY: `name` is a valid NUL-terminated C string selector name.
            unsafe { sel_registerName(name.as_ptr()) }
        };
        // SAFETY: `MTLTextureDescriptor` is a valid NUL-terminated class name.
        let desc_cls = unsafe { objc_getClass(c"MTLTextureDescriptor".as_ptr()) };
        if desc_cls.is_null() {
            return Err(SurfaceRefusal::Driver);
        }
        // Allocate and initialize an owned (+1) `MTLTextureDescriptor` rather
        // than an autoreleased convenience object so raster worker threads
        // without a Cocoa autoreleasepool never leak descriptors.
        // SAFETY: casting `objc_msgSend` to exact non-variadic selector
        // signatures follows the Apple Objective-C ABI on arm64 and x86_64.
        let desc = unsafe {
            type MsgObj = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
            let msg_obj = std::mem::transmute::<*const (), MsgObj>(objc_msgSend as *const ());
            let allocated = msg_obj(desc_cls, sel(c"alloc"));
            if allocated.is_null() {
                return Err(SurfaceRefusal::Driver);
            }
            msg_obj(allocated, sel(c"init"))
        };
        let desc = NonNull::new(desc).ok_or(SurfaceRefusal::Driver)?;
        let _desc_guard = ObjcObjectGuard(desc);

        // SAFETY: `desc` is a live `MTLTextureDescriptor` owned by `_desc_guard`;
        // each setter takes a single `NSUInteger` (`usize`) argument.
        unsafe {
            type SetUsize = unsafe extern "C" fn(*mut c_void, *mut c_void, usize);
            let set_usize = std::mem::transmute::<*const (), SetUsize>(objc_msgSend as *const ());
            let ptr = desc.as_ptr();
            set_usize(ptr, sel(c"setTextureType:"), MTL_TEXTURE_TYPE_2D);
            set_usize(ptr, sel(c"setPixelFormat:"), mtl_pixel_format);
            set_usize(ptr, sel(c"setWidth:"), width as usize);
            set_usize(ptr, sel(c"setHeight:"), height as usize);
            set_usize(ptr, sel(c"setMipmapLevelCount:"), 1);
            set_usize(ptr, sel(c"setUsage:"), MTL_TEXTURE_USAGE_SHADER_READ);
        }
        // `newTextureWithDescriptor:iosurface:plane:` returns an owned (+1) `id<MTLTexture>`.
        // SAFETY: `raw_device`, `desc` and `io_surface` are valid live Metal/CF
        // objects for the duration of this message send.
        let raw_tex = unsafe {
            type NewTex = unsafe extern "C" fn(
                *mut c_void,
                *mut c_void,
                *mut c_void,
                *mut c_void,
                usize,
            ) -> *mut c_void;
            let new_tex = std::mem::transmute::<*const (), NewTex>(objc_msgSend as *const ());
            new_tex(
                raw_device,
                sel(c"newTextureWithDescriptor:iosurface:plane:"),
                desc.as_ptr(),
                io_surface,
                plane,
            )
        };
        let raw_tex = NonNull::new(raw_tex).ok_or(SurfaceRefusal::Driver)?;

        let copy_size = wgpu::hal::CopyExtent {
            width,
            height,
            depth: 1,
        };
        // SAFETY: `raw_tex` is an owned +1 2D `MTLTexture` created on this
        // device for `plane` of `io_surface` with the exact format and extent.
        let hal_texture = unsafe {
            wrap_metal_texture_2d(
                raw_tex,
                format,
                copy_size,
                wgpu::hal::metal::Device::texture_from_raw,
            )
        };
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        // SAFETY: `hal_texture` wraps the IOSurface plane on this Metal device;
        // `cleared = true` preserves the producer's texels.
        let texture = unsafe {
            device.create_texture_from_hal::<wgpu::hal::api::Metal>(
                hal_texture,
                &wgpu::TextureDescriptor {
                    label: Some("IOSurface external plane"),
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

#[cfg(target_os = "android")]
mod android_hardware_buffer {
    use std::ffi::c_void;
    use std::ptr;

    use flui_layer::{AndroidHardwareBuffer, SurfaceAccess, SurfaceFormat, SurfaceRefusal};

    use super::{AndroidBufferShape, SurfacePlanes};

    const VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO: i32 = 14;
    const VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO: i32 = 5;
    const VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO: i32 = 1_000_127_001;
    const VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_IMAGE_CREATE_INFO: i32 = 1_000_072_001;
    const VK_STRUCTURE_TYPE_ANDROID_HARDWARE_BUFFER_PROPERTIES_ANDROID: i32 = 1_000_129_001;
    const VK_STRUCTURE_TYPE_IMPORT_ANDROID_HARDWARE_BUFFER_INFO_ANDROID: i32 = 1_000_129_003;
    const VK_EXTERNAL_MEMORY_HANDLE_TYPE_ANDROID_HARDWARE_BUFFER_BIT_ANDROID: u32 = 0x0000_0400;
    const VK_FORMAT_R8G8B8A8_UNORM: i32 = 37;
    const VK_FORMAT_B8G8R8A8_UNORM: i32 = 44;
    const VK_IMAGE_TYPE_2D: i32 = 1;
    const VK_IMAGE_TILING_OPTIMAL: i32 = 0;
    const VK_IMAGE_USAGE_SAMPLED_BIT: u32 = 0x0000_0004;
    const VK_SHARING_MODE_EXCLUSIVE: i32 = 0;
    const VK_SAMPLE_COUNT_1_BIT: u32 = 1;
    const VK_IMAGE_LAYOUT_UNDEFINED: i32 = 0;

    #[repr(C)]
    struct AHardwareBufferDesc {
        width: u32,
        height: u32,
        layers: u32,
        format: u32,
        usage: u64,
        stride: u32,
        rfu0: u32,
        rfu1: u64,
    }

    #[repr(C)]
    struct VkExtent3D {
        width: u32,
        height: u32,
        depth: u32,
    }

    #[repr(C)]
    struct VkExternalMemoryImageCreateInfo {
        s_type: i32,
        p_next: *const c_void,
        handle_types: u32,
    }

    #[repr(C)]
    struct VkImageCreateInfo {
        s_type: i32,
        p_next: *const c_void,
        flags: u32,
        image_type: i32,
        format: i32,
        extent: VkExtent3D,
        mip_levels: u32,
        array_layers: u32,
        samples: u32,
        tiling: i32,
        usage: u32,
        sharing_mode: i32,
        queue_family_index_count: u32,
        p_queue_family_indices: *const u32,
        initial_layout: i32,
    }

    #[repr(C)]
    struct VkAndroidHardwareBufferProperties {
        s_type: i32,
        p_next: *mut c_void,
        allocation_size: u64,
        memory_type_bits: u32,
    }

    #[repr(C)]
    struct VkImportAndroidHardwareBufferInfo {
        s_type: i32,
        p_next: *const c_void,
        buffer: *mut c_void,
    }

    #[repr(C)]
    struct VkMemoryDedicatedAllocateInfo {
        s_type: i32,
        p_next: *const c_void,
        image: u64,
        buffer: u64,
    }

    #[repr(C)]
    struct VkMemoryAllocateInfo {
        s_type: i32,
        p_next: *const c_void,
        allocation_size: u64,
        memory_type_index: u32,
    }

    #[expect(
        unsafe_code,
        reason = "Android NDK AHardwareBuffer_describe C entry point for buffer metadata validation"
    )]
    #[link(name = "android", kind = "dylib")]
    unsafe extern "C" {
        fn AHardwareBuffer_describe(buffer: *const c_void, out_desc: *mut AHardwareBufferDesc);
    }

    /// Imports an Android `AHardwareBuffer` of an RGBA or BGRA format on a
    /// Vulkan device with `VK_ANDROID_external_memory_android_hardware_buffer`
    /// enabled (ADR-0444 §7).
    ///
    /// Opaque Y'CbCr buffers require `VkSamplerYcbcrConversion`, which wgpu
    /// does not expose, and are refused with [`SurfaceRefusal::Unsupported`].
    #[expect(
        unsafe_code,
        reason = "AHardwareBuffer import calls NDK AHardwareBuffer_describe, Vulkan external memory FFI and wgpu::hal::vulkan::Device::texture_from_raw"
    )]
    #[expect(
        clippy::default_trait_access,
        reason = "`vk::Image` and `vk::DeviceMemory` are wgpu-hal's `ash` types, which this crate does not name"
    )]
    pub(super) fn import(
        device: &wgpu::Device,
        access: &SurfaceAccess,
        buffer: AndroidHardwareBuffer,
    ) -> Result<SurfacePlanes, SurfaceRefusal> {
        let (width, height) = access.size();
        let max_dim = device.limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width > max_dim || height > max_dim {
            return Err(SurfaceRefusal::Size);
        }
        let (format, vk_format) = match access.format() {
            SurfaceFormat::Rgba8(_) => (wgpu::TextureFormat::Rgba8Unorm, VK_FORMAT_R8G8B8A8_UNORM),
            SurfaceFormat::Bgra8(_) => (wgpu::TextureFormat::Bgra8Unorm, VK_FORMAT_B8G8R8A8_UNORM),
            _ => return Err(SurfaceRefusal::Unsupported),
        };

        // SAFETY: `as_hal` guard is held only for the Vulkan import calls and
        // dropped before `device.create_texture_from_hal`.
        let Some(hal_device) = (unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() }) else {
            return Err(SurfaceRefusal::Unsupported);
        };
        if !hal_device
            .enabled_device_extensions()
            .contains(&c"VK_ANDROID_external_memory_android_hardware_buffer")
        {
            return Err(SurfaceRefusal::Unsupported);
        }

        let ahb_ptr = buffer.raw_addr().get() as *mut c_void;
        let mut ahb_desc = AHardwareBufferDesc {
            width: 0,
            height: 0,
            layers: 0,
            format: 0,
            usage: 0,
            stride: 0,
            rfu0: 0,
            rfu1: 0,
        };
        // SAFETY: `ahb_ptr` is a live `AHardwareBuffer*` whose reference the
        // producer holds until `ExternalSurface::ended` runs, as the caller of
        // the `unsafe` `AndroidHardwareBuffer::from_raw_addr` vouched.
        unsafe { AHardwareBuffer_describe(ahb_ptr.cast_const(), &raw mut ahb_desc) };
        let shape = AndroidBufferShape {
            width: ahb_desc.width,
            height: ahb_desc.height,
            layers: ahb_desc.layers,
            format: ahb_desc.format,
            usage: ahb_desc.usage,
        };
        if !shape.is_sampled_as(format, (width, height)) {
            return Err(SurfaceRefusal::Layout);
        }

        let raw_device = hal_device.raw_device();
        let vk_dev = raw_device.handle();
        let fp = raw_device.fp_v1_0();
        // SAFETY: queries the extension entry point on `vk_dev` whose extension
        // was verified enabled above.
        let get_props_fn = unsafe {
            hal_device
                .shared_instance()
                .raw_instance()
                .get_device_proc_addr(
                    vk_dev,
                    c"vkGetAndroidHardwareBufferPropertiesANDROID".as_ptr(),
                )
        };
        let Some(get_props_fn) = get_props_fn else {
            return Err(SurfaceRefusal::Unsupported);
        };
        type GetAhbPropsFn = unsafe extern "system" fn(
            usize,
            *const c_void,
            *mut VkAndroidHardwareBufferProperties,
        ) -> i32;
        // SAFETY: `get_props_fn` is the `PFN_vkGetAndroidHardwareBufferPropertiesANDROID`
        // function pointer returned by `vkGetDeviceProcAddr`.
        let get_ahb_props = unsafe {
            std::mem::transmute::<unsafe extern "system" fn(), GetAhbPropsFn>(get_props_fn)
        };

        let mut ahb_props = VkAndroidHardwareBufferProperties {
            s_type: VK_STRUCTURE_TYPE_ANDROID_HARDWARE_BUFFER_PROPERTIES_ANDROID,
            p_next: ptr::null_mut(),
            allocation_size: 0,
            memory_type_bits: 0,
        };
        // SAFETY: `vk_dev` is a dispatchable `VkDevice` handle (pointer-sized).
        let vk_dev_raw: usize = unsafe { std::mem::transmute_copy(&vk_dev) };
        // SAFETY: `vk_dev_raw` and `ahb_ptr` are valid live Vulkan/AHB handles
        // and `ahb_props` is initialized with the required `sType`.
        let res = unsafe { get_ahb_props(vk_dev_raw, ahb_ptr.cast_const(), &raw mut ahb_props) };
        if res != 0 || ahb_props.memory_type_bits == 0 {
            return Err(SurfaceRefusal::Driver);
        }
        let memory_type_index = ahb_props.memory_type_bits.trailing_zeros();

        let ext_info = VkExternalMemoryImageCreateInfo {
            s_type: VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_IMAGE_CREATE_INFO,
            p_next: ptr::null(),
            handle_types: VK_EXTERNAL_MEMORY_HANDLE_TYPE_ANDROID_HARDWARE_BUFFER_BIT_ANDROID,
        };
        let img_info = VkImageCreateInfo {
            s_type: VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
            p_next: (&raw const ext_info).cast(),
            flags: 0,
            image_type: VK_IMAGE_TYPE_2D,
            format: vk_format,
            extent: VkExtent3D {
                width,
                height,
                depth: 1,
            },
            mip_levels: 1,
            array_layers: 1,
            samples: VK_SAMPLE_COUNT_1_BIT,
            tiling: VK_IMAGE_TILING_OPTIMAL,
            usage: VK_IMAGE_USAGE_SAMPLED_BIT,
            sharing_mode: VK_SHARING_MODE_EXCLUSIVE,
            queue_family_index_count: 0,
            p_queue_family_indices: ptr::null(),
            initial_layout: VK_IMAGE_LAYOUT_UNDEFINED,
        };

        let mut vk_image = Default::default();
        // SAFETY: `img_info` matches the Vulkan C ABI layout of `VkImageCreateInfo`.
        let created = unsafe {
            (fp.create_image)(
                vk_dev,
                (&raw const img_info).cast(),
                ptr::null(),
                &raw mut vk_image,
            )
        };
        if created.as_raw() != 0 {
            return Err(SurfaceRefusal::Driver);
        }
        // SAFETY: `vk::Image` is a `#[repr(transparent)]` non-dispatchable `u64` handle.
        let vk_image_u64: u64 = unsafe { std::mem::transmute_copy(&vk_image) };

        let import_info = VkImportAndroidHardwareBufferInfo {
            s_type: VK_STRUCTURE_TYPE_IMPORT_ANDROID_HARDWARE_BUFFER_INFO_ANDROID,
            p_next: ptr::null(),
            buffer: ahb_ptr,
        };
        let dedicated_info = VkMemoryDedicatedAllocateInfo {
            s_type: VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO,
            p_next: (&raw const import_info).cast(),
            image: vk_image_u64,
            buffer: 0,
        };
        let alloc_info = VkMemoryAllocateInfo {
            s_type: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
            p_next: (&raw const dedicated_info).cast(),
            allocation_size: ahb_props.allocation_size,
            memory_type_index,
        };

        let mut vk_memory = Default::default();
        // SAFETY: `alloc_info` matches `VkMemoryAllocateInfo` with dedicated
        // AHardwareBuffer import chained via `pNext`.
        let allocated = unsafe {
            (fp.allocate_memory)(
                vk_dev,
                (&raw const alloc_info).cast(),
                ptr::null(),
                &raw mut vk_memory,
            )
        };
        if allocated.as_raw() != 0 {
            // SAFETY: `vk_image` was created on `vk_dev` above and has not been bound or wrapped.
            unsafe { (fp.destroy_image)(vk_dev, vk_image, ptr::null()) };
            return Err(SurfaceRefusal::Driver);
        }

        // SAFETY: `vk_image` and `vk_memory` were just created on `vk_dev`.
        let bound = unsafe { (fp.bind_image_memory)(vk_dev, vk_image, vk_memory, 0) };
        if bound.as_raw() != 0 {
            // SAFETY: `vk_image` and `vk_memory` were created on `vk_dev` above and have not been wrapped.
            unsafe {
                (fp.destroy_image)(vk_dev, vk_image, ptr::null());
                (fp.free_memory)(vk_dev, vk_memory, ptr::null());
            }
            return Err(SurfaceRefusal::Driver);
        }

        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let hal_descriptor = wgpu::hal::TextureDescriptor {
            label: Some("AHardwareBuffer external surface"),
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
        // SAFETY: `vk_image` and `vk_memory` were created and bound on this
        // device matching `hal_descriptor`; wgpu-hal takes ownership of both.
        let hal_texture = unsafe {
            hal_device.texture_from_raw(
                vk_image,
                &hal_descriptor,
                None,
                wgpu::hal::vulkan::TextureMemory::Dedicated(vk_memory),
            )
        };
        drop(hal_device);

        // SAFETY: `hal_texture` wraps the imported `AHardwareBuffer` image on
        // this Vulkan device; `cleared = true` preserves the producer's texels.
        let first = unsafe {
            device.create_texture_from_hal::<wgpu::hal::api::Vulkan>(
                hal_texture,
                &wgpu::TextureDescriptor {
                    label: Some("AHardwareBuffer external surface"),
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

/// The fields of an Apple `IOSurface` that decide whether Metal may wrap it
/// as a surface's planes, tested on every host.
#[cfg(any(target_os = "macos", target_os = "ios", test))]
#[derive(Clone, Copy, Debug)]
struct IoSurfaceShape {
    width: usize,
    height: usize,
    plane_count: usize,
    pixel_format: u32,
    plane0_size: (usize, usize),
    plane1_size: Option<(usize, usize)>,
}

#[cfg(any(target_os = "macos", target_os = "ios", test))]
impl IoSurfaceShape {
    const RGBA: u32 = u32::from_be_bytes(*b"RGBA");
    const BGRA: u32 = u32::from_be_bytes(*b"BGRA");
    const NV12_VIDEO: u32 = u32::from_be_bytes(*b"420v");
    const NV12_FULL: u32 = u32::from_be_bytes(*b"420f");
    const P010_VIDEO: u32 = u32::from_be_bytes(*b"x420");
    const P010_FULL: u32 = u32::from_be_bytes(*b"xf20");

    fn is_sampled_as(self, format: flui_layer::SurfaceFormat, (width, height): (u32, u32)) -> bool {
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
struct AndroidBufferShape {
    width: u32,
    height: u32,
    layers: u32,
    format: u32,
    usage: u64,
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

    fn is_sampled_as(self, format: wgpu::TextureFormat, (width, height): (u32, u32)) -> bool {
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
