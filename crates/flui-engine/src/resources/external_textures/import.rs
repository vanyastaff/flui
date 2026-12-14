//! Platform memory imported as textures of the engine's device, without
//! copying a texel (ADR-0444).
//!
//! Each platform's import goes through `wgpu::hal`: the backend wraps the
//! producer's memory in its own texture object, and wgpu takes that object
//! as a `wgpu::Texture` the registry validates and samples like any other.
//! Linux DMA-BUFs on Vulkan are built; a surface of any other memory, or on a
//! device without the import, is refused with a typed [`SurfaceRefusal`].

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
/// for the memory, [`SurfaceRefusal::Layout`] for planes that do not fit the
/// format, [`SurfaceRefusal::Driver`] when the driver refuses.
pub(crate) fn import_surface(
    device: &wgpu::Device,
    access: &SurfaceAccess,
) -> Result<SurfacePlanes, SurfaceRefusal> {
    match access.memory() {
        #[cfg(target_os = "linux")]
        flui_layer::SurfaceMemory::DmaBuf(buffer) => dma_buf::import(device, access, buffer),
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
/// Never.
#[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the signature is `SurfaceImporter`'s, which a platform import fails through"
)]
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
            (SurfaceFormat::Rgba8(_) | SurfaceFormat::Bgra8(_) | SurfaceFormat::Nv12(_), _) => {
                Err(SurfaceRefusal::Layout)
            }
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
